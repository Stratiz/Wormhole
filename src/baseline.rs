//! Remembers what every file looked like when Studio last got it, per
//! worktree, so Wormhole can tell when files and Studio have drifted apart.
//!
//! - After a pull, the pulled files are recorded: Studio now holds them.
//! - After a push, the written files are recorded: they now match Studio.
//! - A push refuses to overwrite or delete a file that changed on disk since
//!   it was recorded (a `git checkout`, or an edit that was never pulled),
//!   because Studio's copy is older than the file.
//! - `status` and `exec` report files that changed since they were recorded,
//!   which means Studio is running older code than the directory holds.
//!
//! The record lives in the worktree's own git directory (or the temp
//! directory outside git), never in the working tree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::git::GitInfo;
use crate::project::Project;
use crate::snapshot::{Backing, Snap};
use crate::writer::WriteReport;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Baseline {
    #[serde(skip)]
    location: PathBuf,
    /// Project-relative path (with `/`) -> content hash when Studio last got it.
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Conflict {
    pub file: String,
    pub reason: &'static str,
}

/// How the files differ from what Studio last got.
#[derive(Debug, Default, Serialize)]
pub struct Drift {
    /// True when nothing from this project has been recorded yet.
    pub never_synced: bool,
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl Drift {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }

    pub fn count(&self) -> usize {
        self.changed.len() + self.added.len() + self.removed.len()
    }

    /// Up to `limit` files, marked M (changed), A (added) or D (removed).
    pub fn sample(&self, limit: usize) -> Vec<String> {
        self.changed
            .iter()
            .map(|f| format!("M {f}"))
            .chain(self.added.iter().map(|f| format!("A {f}")))
            .chain(self.removed.iter().map(|f| format!("D {f}")))
            .take(limit)
            .collect()
    }
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}{:x}", bytes.len())
}

fn hash_file(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| hash_bytes(&bytes))
}

impl Baseline {
    fn location(project: &Project, git: &GitInfo) -> PathBuf {
        let dir = match &git.git_dir {
            Some(git_dir) => git_dir.join("wormhole"),
            None => std::env::temp_dir().join("wormhole"),
        };
        let key = hash_bytes(project.file.to_string_lossy().as_bytes());
        dir.join(format!("baseline-{key}.json"))
    }

    pub fn load(project: &Project, git: &GitInfo) -> Baseline {
        let location = Self::location(project, git);
        let mut baseline: Baseline = std::fs::read_to_string(&location)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        baseline.location = location;
        baseline
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.location.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::write(&self.location, serde_json::to_string(self)?)
            .with_context(|| format!("writing {}", self.location.display()))
    }

    /// Records the files behind `snaps` (after they were pulled into Studio).
    /// With `replace_all`, everything else is forgotten (a full pull).
    pub fn record_pull(&mut self, project: &Project, snaps: &[&Snap], replace_all: bool) {
        let mut pulled = BTreeMap::new();
        for snap in snaps {
            collect_files(project, snap, &mut pulled);
        }
        if replace_all {
            self.files = pulled;
            return;
        }
        // Files that used to be inside a pulled directory but are gone now.
        for snap in snaps {
            if let Backing::Dir { dir, .. } = &snap.backing {
                let prefix = format!("{}/", rel(project, dir));
                self.files
                    .retain(|file, _| !file.starts_with(&prefix) || pulled.contains_key(file));
            }
        }
        self.files.extend(pulled);
    }

    /// Records the files a push wrote or deleted: they now match Studio.
    pub fn record_push(&mut self, project: &Project, report: &WriteReport) {
        for file in report.added.iter().chain(&report.modified) {
            match hash_file(&project.dir.join(file)) {
                Some(hash) => {
                    self.files.insert(file.clone(), hash);
                }
                None => {
                    self.files.remove(file);
                }
            }
        }
        for file in &report.deleted {
            self.files.remove(file);
        }
    }

    /// Files a push would modify or delete although Studio's copy is older.
    pub fn conflicts(&self, project: &Project, planned: &WriteReport) -> Vec<Conflict> {
        let mut conflicts = Vec::new();
        for file in &planned.modified {
            let current = hash_file(&project.dir.join(file));
            if let Some(recorded) = self.files.get(file)
                && current.as_ref() != Some(recorded)
            {
                conflicts.push(Conflict {
                    file: file.clone(),
                    reason: "changed on disk since Studio last got it",
                });
            }
        }
        for file in &planned.deleted {
            let current = hash_file(&project.dir.join(file));
            match self.files.get(file) {
                Some(recorded) if current.as_ref() == Some(recorded) => {}
                Some(_) => conflicts.push(Conflict {
                    file: file.clone(),
                    reason: "changed on disk since Studio last got it",
                }),
                None => conflicts.push(Conflict {
                    file: file.clone(),
                    reason: "never pulled into Studio, so Studio lacking it is not a deletion",
                }),
            }
        }
        conflicts
    }

    /// The changes Studio holds that it never got from these files, judged from
    /// a dry-run push of the same instances: what a pull would throw away.
    ///
    /// A difference only counts when this record shows Studio's side moved:
    /// Studio's version differs from what it last got. Files that changed on
    /// disk while Studio kept what it got (a checkout) are what pulls are for.
    /// Returned as push would list them: "A", "M" or "D" and the file.
    pub fn studio_edits(&self, project: &Project, planned: &WriteReport) -> Vec<String> {
        let is_model = |file: &str| file.ends_with(".rbxm") || file.ends_with(".rbxmx");
        let unchanged_on_disk = |file: &str, recorded: &String| {
            hash_file(&project.dir.join(file)).as_ref() == Some(recorded)
        };
        // Studio's version (as push would write it) differs from what Studio got.
        // Model bytes always differ from Studio's serialization, so for models
        // only "the file didn't change, yet Studio differs from it" can be told.
        let studio_moved = |file: &str, recorded: &String| {
            unchanged_on_disk(file, recorded)
                || (!is_model(file) && planned.planned.get(file) != Some(recorded))
        };

        let mut edits = Vec::new();
        for file in &planned.modified {
            // Without a record, Studio's copy came from somewhere else (another
            // worktree or an older place file), not from edits made here.
            if let Some(recorded) = self.files.get(file)
                && studio_moved(file, recorded)
            {
                edits.push(format!("M {file}"));
            }
        }
        for file in &planned.added {
            let edited = match self.files.get(file) {
                // Studio has an instance no file ever gave it: made in Studio.
                None => true,
                // The file was removed on disk; did Studio change it meanwhile?
                Some(recorded) => !is_model(file) && planned.planned.get(file) != Some(recorded),
            };
            if edited {
                edits.push(format!("A {file}"));
            }
        }
        for file in &planned.deleted {
            // Studio got this file and no longer has its instance.
            if self.files.contains_key(file) {
                edits.push(format!("D {file}"));
            }
        }
        // Studio changed a module that was pulled from a local override.
        for file in &planned.override_differs {
            edits.push(format!(
                "M {file} (it has a local override: copy Studio's change into the override to keep it)"
            ));
        }
        for file in &planned.read_only_differs {
            if let Some(recorded) = self.files.get(file)
                && unchanged_on_disk(file, recorded)
            {
                edits.push(format!("M {file}"));
            }
        }
        edits
    }

    /// Compares the project's files with what Studio last got.
    pub fn drift(&self, project: &Project, root: &Snap) -> Drift {
        let mut current = BTreeMap::new();
        collect_files(project, root, &mut current);
        if self.files.is_empty() {
            return Drift {
                never_synced: true,
                ..Drift::default()
            };
        }
        let mut drift = Drift::default();
        for (file, hash) in &current {
            match self.files.get(file) {
                Some(recorded) if recorded == hash => {}
                Some(_) => drift.changed.push(file.clone()),
                None => drift.added.push(file.clone()),
            }
        }
        for file in self.files.keys() {
            if !current.contains_key(file) {
                drift.removed.push(file.clone());
            }
        }
        drift
    }
}

fn rel(project: &Project, path: &Path) -> String {
    path.strip_prefix(&project.dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Every file (not directory) that defines an instance in the subtree.
fn collect_files(project: &Project, snap: &Snap, out: &mut BTreeMap<String, String>) {
    snap.walk(&mut Vec::new(), &mut |_, snap| {
        for path in snap.backing.all_paths() {
            if path.is_file()
                && let Some(hash) = hash_file(path)
            {
                out.insert(rel(project, path), hash);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TempProject, segments};

    const PLACE: &str = r#"{"name": "T", "tree": {"$className": "DataModel",
        "ReplicatedStorage": {"Shared": {"$path": "src"}}}}"#;

    fn report(modified: &[&str], deleted: &[&str]) -> WriteReport {
        WriteReport {
            modified: modified.iter().map(|s| s.to_string()).collect(),
            deleted: deleted.iter().map(|s| s.to_string()).collect(),
            ..WriteReport::default()
        }
    }

    #[test]
    fn detects_files_changed_since_studio_got_them() {
        let project = TempProject::new(PLACE);
        project.write("src/A.luau", "a1").write("src/B.luau", "b1");
        let (p, root, _) = project.load();
        let mut baseline = Baseline::default();
        baseline.record_pull(&p, &[&root], true);

        // Nothing changed: Studio's edits may overwrite and delete.
        assert!(
            baseline
                .conflicts(&p, &report(&["src/A.luau"], &["src/B.luau"]))
                .is_empty()
        );
        assert!(baseline.drift(&p, &root).is_empty());

        // A changed on disk (say, a checkout) and C appeared: Studio's copy is stale.
        project.write("src/A.luau", "a2").write("src/C.luau", "c");
        let (_, root, _) = project.load();
        let conflicts = baseline.conflicts(&p, &report(&["src/A.luau"], &["src/C.luau"]));
        let files: Vec<_> = conflicts.iter().map(|c| c.file.as_str()).collect();
        assert_eq!(files, ["src/A.luau", "src/C.luau"]);
        let drift = baseline.drift(&p, &root);
        assert_eq!(drift.changed, ["src/A.luau"]);
        assert_eq!(drift.added, ["src/C.luau"]);

        // After a pull of just src/A.luau, only C is still unknown to Studio.
        let a = root.find(&segments("ReplicatedStorage/Shared/A")).unwrap();
        baseline.record_pull(&p, &[a], false);
        assert_eq!(baseline.drift(&p, &root).count(), 1);
    }

    #[test]
    fn tells_studio_edits_from_newer_files() {
        let project = TempProject::new(PLACE);
        project
            .write("src/Edited.luau", "e1")
            .write("src/CheckedOut.luau", "c1")
            .write("src/Both.luau", "b1")
            .write("src/StudioDeleted.luau", "d1")
            .write("src/DiskDeleted.luau", "x1")
            .write("src/Model.rbxm", "m1")
            .write("src/ModelCheckedOut.rbxm", "n1");
        let (p, root, _) = project.load();
        let mut baseline = Baseline::default();
        baseline.record_pull(&p, &[&root], true);

        // On disk since the pull: a checkout changed, added and removed files.
        project
            .write("src/CheckedOut.luau", "c2")
            .write("src/Both.luau", "b2")
            .write("src/DiskNew.luau", "new on disk")
            .write("src/ModelCheckedOut.rbxm", "n2");
        std::fs::remove_file(project.dir.join("src/DiskDeleted.luau")).unwrap();

        // What a dry-run push of Studio would do to the files.
        let planned_hash = |text: &str| hash_bytes(text.as_bytes());
        let mut planned = WriteReport {
            modified: [
                "src/Edited.luau",          // Studio edited it
                "src/CheckedOut.luau",      // Studio still has c1
                "src/Both.luau",            // Studio edited b1, disk has b2
                "src/Model.rbxm",           // file unchanged, Studio differs
                "src/ModelCheckedOut.rbxm", // file changed, can't tell
            ]
            .map(String::from)
            .to_vec(),
            added: ["src/StudioNew.luau", "src/DiskDeleted.luau"]
                .map(String::from)
                .to_vec(),
            deleted: ["src/StudioDeleted.luau", "src/DiskNew.luau"]
                .map(String::from)
                .to_vec(),
            ..WriteReport::default()
        };
        for (file, content) in [
            ("src/Edited.luau", "e2"),
            ("src/CheckedOut.luau", "c1"),
            ("src/Both.luau", "b3"),
            ("src/Model.rbxm", "studio bytes"),
            ("src/ModelCheckedOut.rbxm", "studio bytes"),
            ("src/StudioNew.luau", "made in studio"),
            ("src/DiskDeleted.luau", "x1"),
        ] {
            planned.planned.insert(file.into(), planned_hash(content));
        }

        assert_eq!(
            baseline.studio_edits(&p, &planned),
            [
                "M src/Edited.luau",
                "M src/Both.luau",
                "M src/Model.rbxm",
                "A src/StudioNew.luau",
                "D src/StudioDeleted.luau",
            ]
        );
    }

    #[test]
    fn pushed_files_become_the_baseline() {
        let project = TempProject::new(PLACE);
        project.write("src/A.luau", "a1");
        let (p, root, _) = project.load();
        let mut baseline = Baseline::default();
        baseline.record_pull(&p, &[&root], true);
        project
            .write("src/A.luau", "from studio")
            .write("src/New.luau", "new");
        baseline.record_push(
            &p,
            &WriteReport {
                added: vec!["src/New.luau".into()],
                modified: vec!["src/A.luau".into()],
                ..WriteReport::default()
            },
        );
        let (_, root, _) = project.load();
        assert!(baseline.drift(&p, &root).is_empty());
    }
}
