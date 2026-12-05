//! Local, uncommitted overrides: `.wormhole/overrides/<repo path>` replaces a
//! file's content when it is pulled into Studio, and push never writes it
//! back. Useful for flags a test worktree always needs but must never commit.
//!
//! `.wormhole/` ignores itself (it holds a `.gitignore` of `*`), so overrides
//! can't be committed by accident.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::project::Project;

pub const DIR: &str = ".wormhole";

/// Real file (absolute) -> override file (absolute).
pub type OverrideMap = HashMap<PathBuf, PathBuf>;

fn overrides_dir(project: &Project) -> PathBuf {
    project.dir.join(DIR).join("overrides")
}

/// Makes sure `.wormhole/` is ignored by git, whatever the repo's .gitignore says.
fn ensure_ignored(project: &Project) -> Result<()> {
    let ignore = project.dir.join(DIR).join(".gitignore");
    if !ignore.is_file() {
        std::fs::create_dir_all(project.dir.join(DIR))?;
        std::fs::write(&ignore, "# Local Wormhole state; never committed.\n*\n")
            .with_context(|| format!("writing {}", ignore.display()))?;
    }
    Ok(())
}

pub fn load(project: &Project) -> Result<OverrideMap> {
    let root = overrides_dir(project);
    let mut map = OverrideMap::new();
    if !root.is_dir() {
        return Ok(map);
    }
    ensure_ignored(project)?;
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?
        {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(&root) {
                map.insert(crate::resolve::normalize(&project.dir.join(relative)), path);
            }
        }
    }
    Ok(map)
}

/// Copies `file` into the overrides folder (if not there yet) and returns the copy.
pub fn create(project: &Project, file: &Path) -> Result<PathBuf> {
    let file = crate::resolve::normalize(&std::path::absolute(file)?);
    let Ok(relative) = file.strip_prefix(&project.dir) else {
        bail!(
            "{} is outside the project directory {}",
            file.display(),
            project.dir.display()
        );
    };
    if relative.starts_with(DIR) {
        bail!("{} is already inside {DIR}", file.display());
    }
    ensure_ignored(project)?;
    let target = overrides_dir(project).join(relative);
    if !target.exists() {
        std::fs::create_dir_all(target.parent().expect("has a parent"))?;
        std::fs::copy(&file, &target).with_context(|| format!("copying {}", file.display()))?;
    }
    Ok(target)
}

pub fn rel(project: &Project, path: &Path) -> String {
    path.strip_prefix(&project.dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}
