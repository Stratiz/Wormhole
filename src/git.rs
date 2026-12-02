//! Just enough git to tell worktrees and branches apart. Uses the `git`
//! binary when it is available; everything degrades to "unknown" without it.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct GitInfo {
    /// Current branch, or None when detached or not a repository.
    pub branch: Option<String>,
    /// Short commit hash of HEAD.
    pub commit: Option<String>,
    /// This worktree's own git directory (`.git` or `.git/worktrees/<name>`).
    pub git_dir: Option<PathBuf>,
}

fn rev_parse(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("rev-parse")
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

pub fn info(dir: &Path) -> GitInfo {
    GitInfo {
        branch: rev_parse(dir, &["--abbrev-ref", "HEAD"]).filter(|branch| branch != "HEAD"),
        commit: rev_parse(dir, &["--short", "HEAD"]),
        git_dir: rev_parse(dir, &["--absolute-git-dir"]).map(PathBuf::from),
    }
}

/// "branch main @ 1a2b3c4", "commit 1a2b3c4" or "" when unknown.
pub fn describe(branch: Option<&str>, commit: Option<&str>) -> String {
    match (branch, commit) {
        (Some(branch), Some(commit)) => format!("branch {branch} @ {commit}"),
        (Some(branch), None) => format!("branch {branch}"),
        (None, Some(commit)) => format!("commit {commit}"),
        (None, None) => String::new(),
    }
}
