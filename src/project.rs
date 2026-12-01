//! Parsing of Rojo-compatible `*.project.json` files.
//!
//! Wormhole reuses Rojo's project format so existing projects work unchanged.
//! Only the parts that matter for building an instance tree are read:
//! `name`, `tree`, `servePlaceIds`, `globIgnorePaths` and `emitLegacyScripts`.
//! Everything else (`servePort`, `serveAddress`, ...) is ignored.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct Project {
    /// Absolute path of the project file.
    pub file: PathBuf,
    /// Directory containing the project file. All `$path`s are relative to it.
    pub dir: PathBuf,
    pub name: String,
    pub tree: ProjectNode,
    pub serve_place_ids: Vec<u64>,
    pub glob_ignore: GlobSet,
    pub emit_legacy_scripts: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectNode {
    pub class_name: Option<String>,
    pub path: Option<PathBuf>,
    /// True when `$path` was written as `{ "optional": "..." }`.
    pub path_optional: bool,
    pub properties: Map<String, Value>,
    pub attributes: Map<String, Value>,
    pub ignore_unknown_instances: Option<bool>,
    /// Child nodes in the order they appear in the file.
    pub children: Vec<(String, ProjectNode)>,
}

impl Project {
    pub fn load(file: &Path) -> Result<Project> {
        let file = crate::resolve::normalize(
            &std::path::absolute(file)
                .with_context(|| format!("could not resolve {}", file.display()))?,
        );
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("could not read project file {}", file.display()))?;
        let json: Value = serde_json::from_str(&text)
            .with_context(|| format!("{} is not valid JSON", file.display()))?;
        let Value::Object(root) = json else {
            bail!("{} must contain a JSON object", file.display());
        };

        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();

        let name = match root.get("name") {
            Some(Value::String(s)) => s.clone(),
            _ => default_project_name(&file),
        };

        let tree = match root.get("tree") {
            Some(Value::Object(tree)) => parse_node(tree, "tree")
                .with_context(|| format!("invalid tree in {}", file.display()))?,
            _ => bail!("{} has no \"tree\" object", file.display()),
        };

        let serve_place_ids = match root.get("servePlaceIds") {
            Some(Value::Array(ids)) => ids.iter().filter_map(Value::as_u64).collect(),
            _ => Vec::new(),
        };

        let mut globs = GlobSetBuilder::new();
        if let Some(Value::Array(patterns)) = root.get("globIgnorePaths") {
            for pattern in patterns.iter().filter_map(Value::as_str) {
                let pattern = pattern.trim_start_matches("./");
                globs.add(
                    Glob::new(pattern)
                        .with_context(|| format!("invalid globIgnorePaths entry {pattern:?}"))?,
                );
            }
        }
        let glob_ignore = globs.build()?;

        let emit_legacy_scripts = root
            .get("emitLegacyScripts")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        Ok(Project {
            file,
            dir,
            name,
            tree,
            serve_place_ids,
            glob_ignore,
            emit_legacy_scripts,
        })
    }

    /// Finds the project file to use for a command.
    ///
    /// `hint` may be a project file or a directory. Without a hint the current
    /// directory and its ancestors are searched for `default.project.json`.
    pub fn locate(hint: Option<&Path>) -> Result<PathBuf> {
        if let Some(hint) = hint {
            if hint.is_dir() {
                let candidate = hint.join("default.project.json");
                if candidate.is_file() {
                    return Ok(candidate);
                }
                bail!("no default.project.json in {}", hint.display());
            }
            if hint.is_file() {
                return Ok(hint.to_path_buf());
            }
            bail!("project file {} does not exist", hint.display());
        }

        let cwd = std::env::current_dir()?;
        for dir in cwd.ancestors() {
            let candidate = dir.join("default.project.json");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        bail!(
            "no default.project.json found in {} or any parent directory (use --project)",
            cwd.display()
        )
    }

    /// Returns true if `path` (absolute) matches one of `globIgnorePaths`.
    pub fn is_ignored(&self, path: &Path) -> bool {
        if self.glob_ignore.is_empty() {
            return false;
        }
        match path.strip_prefix(&self.dir) {
            Ok(relative) => {
                let relative = relative.to_string_lossy().replace('\\', "/");
                self.glob_ignore.is_match(&relative)
            }
            Err(_) => false,
        }
    }
}

fn default_project_name(file: &Path) -> String {
    let file_name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match file_name.strip_suffix(".project.json") {
        Some("default") | None => file
            .parent()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project".into()),
        Some(stem) => stem.to_string(),
    }
}

fn parse_node(object: &Map<String, Value>, at: &str) -> Result<ProjectNode> {
    let mut node = ProjectNode::default();
    for (key, value) in object {
        match key.as_str() {
            "$className" => {
                node.class_name = Some(
                    value
                        .as_str()
                        .with_context(|| format!("{at}.$className must be a string"))?
                        .to_string(),
                );
            }
            "$path" => match value {
                Value::String(path) => node.path = Some(PathBuf::from(path)),
                Value::Object(object) => {
                    let path = object
                        .get("optional")
                        .and_then(Value::as_str)
                        .with_context(|| {
                            format!("{at}.$path object needs an \"optional\" string")
                        })?;
                    node.path = Some(PathBuf::from(path));
                    node.path_optional = true;
                }
                _ => bail!("{at}.$path must be a string or {{\"optional\": ...}}"),
            },
            "$properties" => {
                node.properties = value
                    .as_object()
                    .cloned()
                    .with_context(|| format!("{at}.$properties must be an object"))?;
            }
            "$attributes" => {
                node.attributes = value
                    .as_object()
                    .cloned()
                    .with_context(|| format!("{at}.$attributes must be an object"))?;
            }
            "$ignoreUnknownInstances" => {
                node.ignore_unknown_instances = Some(
                    value
                        .as_bool()
                        .with_context(|| format!("{at}.$ignoreUnknownInstances must be a bool"))?,
                );
            }
            other if other.starts_with('$') => {
                // Unknown directives ($id, $schema, ...) are ignored for Rojo compatibility.
            }
            child => {
                let child_object = value
                    .as_object()
                    .with_context(|| format!("{at}.{child} must be an object"))?;
                let child_node = parse_node(child_object, &format!("{at}.{child}"))?;
                node.children.push((child.to_string(), child_node));
            }
        }
    }
    Ok(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tree_and_options() {
        let dir = tempdir();
        let file = dir.join("default.project.json");
        std::fs::write(
            &file,
            r#"{
                "name": "Game",
                "servePlaceIds": [123],
                "emitLegacyScripts": false,
                "globIgnorePaths": ["**/*.spec.luau"],
                "tree": {
                    "$className": "DataModel",
                    "ReplicatedStorage": {
                        "Shared": { "$path": "src/shared" },
                        "Opt": { "$path": { "optional": "missing" } }
                    },
                    "Workspace": { "$properties": { "Gravity": 10 } }
                }
            }"#,
        )
        .unwrap();

        let project = Project::load(&file).unwrap();
        assert_eq!(project.name, "Game");
        assert_eq!(project.serve_place_ids, vec![123]);
        assert!(!project.emit_legacy_scripts);
        assert_eq!(project.tree.class_name.as_deref(), Some("DataModel"));
        let names: Vec<_> = project
            .tree
            .children
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(names, ["ReplicatedStorage", "Workspace"]);
        let rs = &project.tree.children[0].1;
        assert_eq!(
            rs.children[0].1.path.as_deref(),
            Some(Path::new("src/shared"))
        );
        assert!(rs.children[1].1.path_optional);
        assert!(project.is_ignored(&dir.join("src/shared/a.spec.luau")));
        assert!(!project.is_ignored(&dir.join("src/shared/a.luau")));
    }

    fn tempdir() -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wormhole-project-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
