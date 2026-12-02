//! Knowing what Studio holds: which project (worktree) and branch its content
//! was last synced with, and how this directory's files differ from it.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::anyhow;

use crate::baseline::{Baseline, Conflict, Drift};
use crate::git::{self, GitInfo};
use crate::project::Project;
use crate::protocol::SyncSource;
use crate::snapshot::Snap;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

pub fn source_here(project: &Project, git: &GitInfo, kind: &str) -> SyncSource {
    SyncSource {
        project: project.file.to_string_lossy().into_owned(),
        branch: git.branch.clone(),
        commit: git.commit.clone(),
        kind: kind.to_string(),
        at: now(),
    }
}

pub fn same_project(source: &SyncSource, project: &Project) -> bool {
    source.project == project.file.to_string_lossy()
}

fn ago(at: u64) -> String {
    let seconds = now().saturating_sub(at);
    match seconds {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86400),
    }
}

/// The project directory for `default.project.json`, otherwise the file itself.
fn project_label(path: &str) -> String {
    let path = std::path::Path::new(path);
    match path.file_name().and_then(|n| n.to_str()) {
        Some("default.project.json") => path.parent().unwrap_or(path).display().to_string(),
        _ => path.display().to_string(),
    }
}

/// "this project (branch main @ 1a2b3c4), by a pull 3 min ago" and similar.
pub fn describe_source(source: &SyncSource, project: Option<&Project>) -> String {
    let who = if project.is_some_and(|p| same_project(source, p)) {
        "this project".to_string()
    } else {
        project_label(&source.project)
    };
    let git = git::describe(source.branch.as_deref(), source.commit.as_deref());
    let git = if git.is_empty() {
        String::new()
    } else {
        format!(" ({git})")
    };
    let kind = if source.kind.is_empty() {
        "sync"
    } else {
        &source.kind
    };
    format!("{who}{git}, by a {kind} {}", ago(source.at))
}

pub fn other_project_error(source: &SyncSource, project: &Project, git: &GitInfo) -> anyhow::Error {
    let here = git::describe(git.branch.as_deref(), git.commit.as_deref());
    let here = if here.is_empty() {
        String::new()
    } else {
        format!(" ({here})")
    };
    anyhow!(
        "Studio holds {}, not this project{here}. Pushing would copy that content over this worktree's files.\n\
         Run `wormhole pull` here first to switch Studio to this worktree (unpushed changes in Studio are replaced), \
         or pass --force to copy Studio's content here anyway.",
        describe_source(source, Some(project))
    )
}

pub fn conflict_error(conflicts: &[Conflict]) -> anyhow::Error {
    let list: Vec<String> = conflicts
        .iter()
        .take(20)
        .map(|c| format!("  {} ({})", c.file, c.reason))
        .collect();
    let more = if conflicts.len() > 20 {
        format!("\n  ... and {} more", conflicts.len() - 20)
    } else {
        String::new()
    };
    anyhow!(
        "refusing to push: {} file(s) changed since Studio last got them, so Studio's copies are older:\n{}{more}\n\
         This usually follows a `git checkout`, `git pull` or a file edit without a `wormhole pull`.\n\
         - To save only what you changed in Studio, push a narrower target that leaves these files out.\n\
         - If the files are right, `wormhole pull` them (this replaces Studio's copies).\n\
         - If Studio's version should win, rerun with --force.",
        conflicts.len(),
        list.join("\n")
    )
}

/// How the files in this directory relate to what Studio holds.
pub enum Freshness {
    /// Nothing has been synced since Studio (or the plugin) started.
    Unknown,
    /// Studio was last synced with another project or worktree.
    OtherProject(SyncSource),
    /// Studio was last synced with this project; `drift` lists what changed since.
    ThisProject(SyncSource, Drift),
}

pub fn freshness(
    project: &Project,
    root: &Snap,
    git: &GitInfo,
    last_sync: Option<&SyncSource>,
) -> Freshness {
    match last_sync {
        None => Freshness::Unknown,
        Some(source) if !same_project(source, project) => Freshness::OtherProject(source.clone()),
        Some(source) => Freshness::ThisProject(
            source.clone(),
            Baseline::load(project, git).drift(project, root),
        ),
    }
}

/// Short notes for commands that run code in Studio (empty when all is well).
pub fn staleness_notes(freshness: &Freshness, project: &Project) -> Vec<String> {
    match freshness {
        Freshness::Unknown => vec![
            "nothing has been synced since Studio started, so Studio may not match this directory; run `wormhole pull` to be sure".into(),
        ],
        Freshness::OtherProject(source) => vec![format!(
            "Studio holds {}, not this directory; run `wormhole pull` to run this worktree's code",
            describe_source(source, Some(project))
        )],
        Freshness::ThisProject(_, drift) if !drift.is_empty() && !drift.never_synced => {
            let mut notes = vec![format!(
                "{} file(s) changed since Studio last got them, so Studio is running older code; run `wormhole pull` first:",
                drift.count()
            )];
            notes.extend(drift.sample(5).into_iter().map(|line| format!("  {line}")));
            notes
        }
        Freshness::ThisProject(..) => Vec::new(),
    }
}

/// One line describing how a pull changed what Studio holds, if it did.
pub fn switch_message(previous: &SyncSource, project: &Project, git: &GitInfo) -> Option<String> {
    let here = git::describe(git.branch.as_deref(), git.commit.as_deref());
    if same_project(previous, project) {
        if previous.branch == git.branch {
            return None;
        }
        let before = git::describe(previous.branch.as_deref(), previous.commit.as_deref());
        return Some(format!("Studio switched from {before} to {here}"));
    }
    let here = if here.is_empty() {
        String::new()
    } else {
        format!(" ({here})")
    };
    Some(format!(
        "Studio switched to this project{here}; it held {}",
        describe_source(previous, None)
    ))
}
