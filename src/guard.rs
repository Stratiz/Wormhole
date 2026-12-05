//! Keeps `pull` from throwing away work done in Studio that was never pushed.
//!
//! Before a pull, the same instances are exported from Studio (exactly what a
//! dry-run push does) and compared with the files of the worktree Studio was
//! last synced with, using that worktree's record of what Studio last got
//! (see `Baseline::studio_edits`). This is exact rather than event-based:
//! nothing has to have watched Studio while the edits happened.

use std::path::Path;

use anyhow::{Result, anyhow};
use serde_json::{Map, json};

use crate::Loaded;
use crate::baseline::Baseline;
use crate::bridge::Connection;
use crate::git::{self, GitInfo};
use crate::project::Project;
use crate::protocol::{PushResult, SyncSource};
use crate::snapshot::Snap;
use crate::sync;
use crate::writer::{self, Writer};

#[derive(Default)]
pub struct Guard {
    /// Studio changes the pull would throw away, as push lists them ("M src/a.luau").
    pub edits: Vec<String>,
    /// Model-backed instances whose Studio content differs from their file.
    /// The pull reloads these even if the plugin believes they're current.
    pub changed_models: Vec<Vec<String>>,
    /// Set when the edits belong to another worktree than this one.
    pub other_project: Option<String>,
    /// Why Studio couldn't be checked, when it couldn't.
    pub note: Option<String>,
}

/// Exports `targets` (all mapped folders when None) from Studio and finds the
/// changes Studio holds that the worktree it came from doesn't have.
#[allow(clippy::too_many_arguments)]
pub fn check(
    connection: &mut Connection,
    project: &Project,
    root: &Snap,
    overrides: &crate::overrides::OverrideMap,
    git: &GitInfo,
    last_sync: Option<&SyncSource>,
    targets: Option<&[Vec<String>]>,
) -> Result<Guard> {
    let Some(source) = last_sync else {
        return Ok(Guard {
            note: Some(
                "nothing has been synced since Studio started, so pull couldn't check Studio for unpushed changes (`wormhole push --all --dry-run` lists differences)"
                    .into(),
            ),
            ..Guard::default()
        });
    };

    // Compare against the worktree Studio's content came from.
    let other: Option<(Loaded, GitInfo)> = if sync::same_project(source, project) {
        None
    } else {
        match load_other(Path::new(&source.project)) {
            Ok(loaded) => {
                let git = git::info(&loaded.project.dir);
                Some((loaded, git))
            }
            Err(error) => {
                return Ok(Guard {
                    note: Some(format!(
                        "Studio holds {}, which can't be read ({error:#}), so pull couldn't check Studio for unpushed changes",
                        source.project
                    )),
                    ..Guard::default()
                });
            }
        }
    };
    let (source_project, source_root, source_git, source_overrides) = match &other {
        Some((loaded, git)) => (&loaded.project, &loaded.root, git, &loaded.overrides),
        None => (project, root, git, overrides),
    };

    let paths: Vec<Vec<String>> = match targets {
        None => crate::mapped_roots(source_root),
        Some(paths) => paths
            .iter()
            .filter(|path| source_root.find(path).is_some())
            .cloned()
            .collect(),
    };
    if paths.is_empty() {
        return Ok(Guard::default());
    }
    let export: Vec<_> = paths
        .iter()
        .map(|path| writer::push_target(path, source_root.find(path)))
        .collect();
    let mut payload = Map::new();
    payload.insert("targets".into(), serde_json::to_value(&export)?);

    let mut report = None;
    let mut failure = None;
    connection.send("push", payload, &mut |_, body| {
        match serde_json::from_value::<PushResult>(body.clone()) {
            Ok(result) if result.ok => {
                let mut preview =
                    Writer::new(source_project, source_root, true).with_overrides(source_overrides);
                crate::apply_export(&mut preview, source_root, &result);
                report = Some(preview.report);
            }
            Ok(result) => failure = result.error,
            Err(error) => failure = Some(error.to_string()),
        }
        // A plain acknowledgement: no sync source and no model fingerprints,
        // because nothing was written.
        json!({ "ok": true })
    })?;
    let Some(report) = report else {
        return Ok(Guard {
            note: Some(format!(
                "pull couldn't check Studio for unpushed changes: {}",
                failure.unwrap_or_else(|| "the export failed".into())
            )),
            ..Guard::default()
        });
    };

    let baseline = Baseline::load(source_project, source_git);
    Ok(Guard {
        edits: baseline.studio_edits(source_project, &report),
        changed_models: report.changed_models,
        other_project: other.map(|(loaded, _)| loaded.project.dir.display().to_string()),
        note: None,
    })
}

fn load_other(file: &Path) -> Result<Loaded> {
    crate::load_file(file)
}

/// The error for a pull that would throw away unpushed Studio changes.
pub fn refusal(guard: &Guard) -> anyhow::Error {
    let list: Vec<String> = guard
        .edits
        .iter()
        .take(25)
        .map(|e| format!("  {e}"))
        .collect();
    let more = if guard.edits.len() > 25 {
        format!("\n  ... and {} more", guard.edits.len() - 25)
    } else {
        String::new()
    };
    let (whose, push_from) = match &guard.other_project {
        Some(dir) => (format!(" to {dir}"), format!(" from {dir}")),
        None => (String::new(), String::new()),
    };
    anyhow!(
        "refusing to pull: Studio has {} change(s) that were never pushed{whose}:\n{}{more}\n\
         Pulling would replace them.\n\
         - To keep them, push them first{push_from}: `wormhole push <file or instance path>` (A means Studio added it: push its folder).\n\
         - To throw them away, rerun with --discard.",
        guard.edits.len(),
        list.join("\n")
    )
}
