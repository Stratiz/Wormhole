//! Turns command-line targets (file paths or DataModel paths) into instance paths.

use std::path::Path;

use anyhow::{Result, bail};

use crate::project::Project;
use crate::protocol::display_path;
use crate::snapshot::{Backing, Snap};

/// Parses `ReplicatedStorage/Shared/Util`, `game.ReplicatedStorage.Shared` and similar.
/// Segments are split on `/` when present (so names may contain dots), otherwise on `.`.
pub fn parse_instance_path(text: &str) -> Vec<String> {
    let text = text.trim();
    let text = text
        .strip_prefix("game/")
        .or_else(|| text.strip_prefix("game."))
        .unwrap_or(if text == "game" { "" } else { text });
    let separator = if text.contains('/') { '/' } else { '.' };
    text.split(separator)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Resolves a target that must exist in the project (pull, map).
pub fn existing_target(root: &Snap, project: &Project, arg: &str) -> Result<Vec<String>> {
    if let Some(path) = file_target(root, project, arg)? {
        return Ok(path);
    }
    let path = parse_instance_path(arg);
    if root.find(&path).is_none() {
        bail!(
            "{} is not part of {} (targets are repo paths like src/shared/Util.luau or instance paths like ReplicatedStorage/Shared/Util)",
            display_path(&path),
            crate::snapshot::file_name(&project.file)
        );
    }
    Ok(path)
}

/// Resolves a push target. Instances that are not on disk yet are allowed as
/// long as some ancestor can hold them; the returned path may be an ancestor
/// that has to be pushed as a whole (e.g. a script file that must become a folder).
pub fn push_target(
    root: &Snap,
    project: &Project,
    arg: &str,
) -> Result<(Vec<String>, Option<String>)> {
    if let Some(path) = file_target(root, project, arg)? {
        return Ok((path, None));
    }
    let path = parse_instance_path(arg);
    if root.find(&path).is_some() {
        return Ok((path, None));
    }

    let mut depth = path.len();
    while depth > 0 && root.find(&path[..depth]).is_none() {
        depth -= 1;
    }
    let ancestor_path = &path[..depth];
    let ancestor = root.find(ancestor_path).expect("the root always exists");
    let project_file = crate::snapshot::file_name(&project.file);
    match &ancestor.backing {
        Backing::Dir { .. } => Ok((path[..=depth].to_vec(), None)),
        Backing::Script { .. } | Backing::Model { .. } if !ancestor.mount => Ok((
            ancestor_path.to_vec(),
            Some(format!(
                "{} is stored as a single file, so it is pushed as a whole",
                display_path(ancestor_path)
            )),
        )),
        Backing::Script { file, .. } | Backing::Model { file, .. } => bail!(
            "{} is mapped by {project_file} to the single file {}; point its $path at a directory to give it children",
            display_path(ancestor_path),
            file.display()
        ),
        Backing::Virtual => bail!(
            "{} is not mapped by {project_file}: {} has no $path, so there is nowhere on disk to put {}. Add a $path for it to the project file.",
            display_path(&path),
            display_path(ancestor_path),
            path[depth]
        ),
        Backing::Text { file, .. } | Backing::ReadOnly { file, .. } => bail!(
            "{} cannot have children on disk because it is defined by {}",
            display_path(ancestor_path),
            file.display()
        ),
    }
}

/// If `arg` names an existing file or directory, maps it to its instance.
fn file_target(root: &Snap, project: &Project, arg: &str) -> Result<Option<Vec<String>>> {
    let candidate = Path::new(arg);
    if !candidate.exists() || arg.trim().is_empty() {
        return Ok(None);
    }
    let absolute = std::path::absolute(candidate)?;
    let absolute = normalize(&absolute);
    match root.find_by_file(&absolute) {
        Some((path, _)) => Ok(Some(path)),
        None => bail!(
            "{arg} exists but {} does not map it to an instance (outside every $path, or ignored)",
            crate::snapshot::file_name(&project.file)
        ),
    }
}

/// Removes `.` and `..` components without touching the file system.
pub fn normalize(path: &Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paths() {
        assert_eq!(
            parse_instance_path("game.ReplicatedStorage.Shared"),
            ["ReplicatedStorage", "Shared"]
        );
        assert_eq!(
            parse_instance_path("ReplicatedStorage/Shared/Foo.server"),
            ["ReplicatedStorage", "Shared", "Foo.server"]
        );
        assert_eq!(parse_instance_path("game/Workspace/"), ["Workspace"]);
        assert!(parse_instance_path("game").is_empty());
    }
}
