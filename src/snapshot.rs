//! Builds an instance tree ("snapshot") from a project file and the files it
//! points at, following Rojo's conventions. Every instance remembers which
//! files define it ([`Backing`]) so that a push can write Studio's version
//! back to the same place.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde_json::{Map, Value};

use crate::luau_literal;
use crate::project::{Project, ProjectNode};
use crate::protocol::{WireNode, fingerprint};

#[derive(Debug, Clone)]
pub struct Snap {
    pub name: String,
    pub class_name: String,
    pub source: Option<String>,
    pub properties: Map<String, Value>,
    pub attributes: Map<String, Value>,
    pub tags: Vec<String>,
    /// `.rbxm` bytes when this instance comes from a model file.
    pub model: Option<Vec<u8>>,
    pub children: Vec<Snap>,
    pub ignore_unknown_instances: bool,
    pub backing: Backing,
    /// True when the instance is declared in a project file (as opposed to
    /// being discovered on disk). Pushes never move or delete these.
    pub mount: bool,
    /// The class a mount gets from its project node (`$className`, or the class
    /// Rojo infers from its name), so push does not repeat it in a meta file.
    pub project_class: Option<String>,
    /// A mount's `$properties`, for the same reason.
    pub project_properties: Map<String, Value>,
}

/// Where an instance lives on disk.
#[derive(Debug, Clone, PartialEq)]
pub enum Backing {
    /// Declared only in a project file (`$className` with no `$path`).
    Virtual,
    /// A directory, optionally with an `init` script and an `init.meta.json`.
    Dir {
        dir: PathBuf,
        init: Option<PathBuf>,
        meta: Option<PathBuf>,
    },
    /// A single script file plus its optional `Name.meta.json`.
    Script {
        file: PathBuf,
        meta: Option<PathBuf>,
    },
    /// A `.txt` file holding a StringValue.
    Text {
        file: PathBuf,
        meta: Option<PathBuf>,
    },
    /// A `.rbxm` or `.rbxmx` model.
    Model { file: PathBuf, xml: bool },
    /// A file Wormhole reads but never writes.
    ReadOnly { file: PathBuf, kind: ReadOnlyKind },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyKind {
    ModelJson,
    JsonModule,
    TomlModule,
    NestedProject,
}

impl ReadOnlyKind {
    pub fn describe(self) -> &'static str {
        match self {
            ReadOnlyKind::ModelJson => ".model.json file",
            ReadOnlyKind::JsonModule => ".json module",
            ReadOnlyKind::TomlModule => ".toml module",
            ReadOnlyKind::NestedProject => "nested project",
        }
    }
}

impl Backing {
    /// The file or directory that primarily defines the instance.
    pub fn primary_path(&self) -> Option<&Path> {
        match self {
            Backing::Virtual => None,
            Backing::Dir { dir, .. } => Some(dir),
            Backing::Script { file, .. }
            | Backing::Text { file, .. }
            | Backing::Model { file, .. }
            | Backing::ReadOnly { file, .. } => Some(file),
        }
    }

    /// Every path that, when named on the command line, refers to this instance.
    pub fn all_paths(&self) -> Vec<&Path> {
        let mut paths = Vec::new();
        match self {
            Backing::Virtual => {}
            Backing::Dir { dir, init, meta } => {
                paths.push(dir.as_path());
                paths.extend(init.as_deref());
                paths.extend(meta.as_deref());
            }
            Backing::Script { file, meta } | Backing::Text { file, meta } => {
                paths.push(file.as_path());
                paths.extend(meta.as_deref());
            }
            Backing::Model { file, .. } | Backing::ReadOnly { file, .. } => paths.push(file),
        }
        paths
    }

    pub fn meta_path(&self) -> Option<&Path> {
        match self {
            Backing::Dir { meta, .. }
            | Backing::Script { meta, .. }
            | Backing::Text { meta, .. } => meta.as_deref(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Server,
    Client,
    Module,
    Plugin,
    Legacy,
    Local,
}

impl ScriptKind {
    pub fn suffix(self) -> &'static str {
        match self {
            ScriptKind::Server => ".server",
            ScriptKind::Client => ".client",
            ScriptKind::Module => "",
            ScriptKind::Plugin => ".plugin",
            ScriptKind::Legacy => ".legacy",
            ScriptKind::Local => ".local",
        }
    }

    /// The class and RunContext a file of this kind becomes.
    pub fn class_and_run_context(self, emit_legacy: bool) -> (&'static str, Option<&'static str>) {
        match (self, emit_legacy) {
            (ScriptKind::Module, _) => ("ModuleScript", None),
            (ScriptKind::Server, true) => ("Script", None),
            (ScriptKind::Server, false) => ("Script", Some("Server")),
            (ScriptKind::Client, true) => ("LocalScript", None),
            (ScriptKind::Client, false) => ("Script", Some("Client")),
            (ScriptKind::Plugin, _) => ("Script", Some("Plugin")),
            (ScriptKind::Legacy, _) => ("Script", Some("Legacy")),
            (ScriptKind::Local, _) => ("LocalScript", None),
        }
    }
}

/// Splits `Foo.server.luau` into `("Foo", Server, "luau")`.
pub fn parse_script_name(file_name: &str) -> Option<(&str, ScriptKind, &'static str)> {
    let (stem, ext) = if let Some(stem) = file_name.strip_suffix(".luau") {
        (stem, "luau")
    } else {
        let stem = file_name.strip_suffix(".lua")?;
        (stem, "lua")
    };
    const SUFFIXES: [(&str, ScriptKind); 5] = [
        (".server", ScriptKind::Server),
        (".client", ScriptKind::Client),
        (".plugin", ScriptKind::Plugin),
        (".legacy", ScriptKind::Legacy),
        (".local", ScriptKind::Local),
    ];
    for (suffix, kind) in SUFFIXES {
        if let Some(base) = stem.strip_suffix(suffix)
            && !base.is_empty()
        {
            return Some((base, kind, ext));
        }
    }
    if stem.is_empty() {
        return None;
    }
    Some((stem, ScriptKind::Module, ext))
}

pub fn is_script_class(class_name: &str) -> bool {
    matches!(class_name, "Script" | "LocalScript" | "ModuleScript")
}

/// Contents of a `.meta.json` file.
#[derive(Debug, Default)]
struct Meta {
    class_name: Option<String>,
    properties: Map<String, Value>,
    attributes: Map<String, Value>,
    ignore_unknown_instances: Option<bool>,
}

fn read_meta(path: &Path) -> Result<Option<Meta>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let Value::Object(object) = value else {
        bail!("{} must contain a JSON object", path.display());
    };
    Ok(Some(Meta {
        class_name: object
            .get("className")
            .and_then(Value::as_str)
            .map(str::to_string),
        properties: object
            .get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        attributes: object
            .get("attributes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        ignore_unknown_instances: object
            .get("ignoreUnknownInstances")
            .and_then(Value::as_bool),
    }))
}

impl Snap {
    fn new(name: impl Into<String>, class_name: impl Into<String>, backing: Backing) -> Snap {
        Snap {
            name: name.into(),
            class_name: class_name.into(),
            source: None,
            properties: Map::new(),
            attributes: Map::new(),
            tags: Vec::new(),
            model: None,
            children: Vec::new(),
            ignore_unknown_instances: false,
            backing,
            mount: false,
            project_class: None,
            project_properties: Map::new(),
        }
    }

    fn apply_meta(&mut self, meta: Meta) {
        for (key, value) in meta.properties {
            if key == "Tags"
                && let Some(tags) = tags_from_value(&value)
            {
                self.tags = tags;
                continue;
            }
            self.properties.insert(key, value);
        }
        self.attributes.extend(meta.attributes);
        if let Some(ignore) = meta.ignore_unknown_instances {
            self.ignore_unknown_instances = ignore;
        }
    }

    pub fn child(&self, name: &str) -> Option<&Snap> {
        self.children.iter().find(|child| child.name == name)
    }

    pub fn find(&self, path: &[String]) -> Option<&Snap> {
        let mut current = self;
        for segment in path {
            current = current.child(segment)?;
        }
        Some(current)
    }

    /// Visits every instance with its DataModel path.
    pub fn walk<'a>(&'a self, path: &mut Vec<String>, visit: &mut dyn FnMut(&[String], &'a Snap)) {
        visit(path, self);
        for child in &self.children {
            path.push(child.name.clone());
            child.walk(path, visit);
            path.pop();
        }
    }

    /// Finds the instance defined by a file or directory on disk.
    pub fn find_by_file(&self, file: &Path) -> Option<(Vec<String>, &Snap)> {
        let mut found = None;
        self.walk(&mut Vec::new(), &mut |path, snap| {
            if found.is_none() && snap.backing.all_paths().contains(&file) {
                found = Some((path.to_vec(), snap));
            }
        });
        found
    }

    pub fn to_wire(&self, project_dir: &Path) -> WireNode {
        let origin = self.backing.primary_path().map(|path| {
            path.strip_prefix(project_dir)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
        });
        WireNode {
            name: self.name.clone(),
            class_name: self.class_name.clone(),
            source: self.source.clone(),
            properties: self.properties.clone(),
            attributes: self.attributes.clone(),
            tags: self.tags.clone(),
            children: self
                .children
                .iter()
                .map(|child| child.to_wire(project_dir))
                .collect(),
            model: self
                .model
                .as_ref()
                .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes)),
            model_hash: self.model.as_ref().map(|bytes| fingerprint(bytes)),
            ignore_unknown_instances: self.ignore_unknown_instances,
            origin,
            stub: false,
        }
    }
}

/// The class Rojo gives a project node that names none, even when its `$path`
/// is a directory: services under the DataModel, StarterPlayer's two script
/// containers and Workspace's Terrain.
fn inferred_class<'a>(name: &'a str, parent_class: Option<&str>) -> Option<&'a str> {
    match (parent_class, name) {
        (Some("DataModel"), _) => Some(name),
        (Some("StarterPlayer"), "StarterPlayerScripts" | "StarterCharacterScripts") => Some(name),
        (Some("Workspace"), "Terrain") => Some(name),
        _ => None,
    }
}

pub fn tags_from_value(value: &Value) -> Option<Vec<String>> {
    let items = match value {
        Value::Array(items) => items,
        Value::Object(object) => object.get("Tags")?.as_array()?,
        _ => return None,
    };
    items
        .iter()
        .map(|tag| tag.as_str().map(str::to_string))
        .collect()
}

/// Builds snapshots. Collects non-fatal problems in `warnings`.
#[derive(Default)]
pub struct Builder {
    pub warnings: Vec<String>,
    /// Local overrides: real file -> file whose content is used instead.
    pub overrides: crate::overrides::OverrideMap,
    /// Real files whose override was used.
    pub applied: Vec<PathBuf>,
    project_stack: Vec<PathBuf>,
}

impl Builder {
    pub fn with_overrides(overrides: crate::overrides::OverrideMap) -> Builder {
        Builder {
            overrides,
            ..Builder::default()
        }
    }

    /// The file to read for `file`: its local override, if there is one.
    fn content_path(&mut self, file: &Path) -> PathBuf {
        match self.overrides.get(file) {
            Some(override_file) => {
                if !self.applied.iter().any(|applied| applied == file) {
                    self.applied.push(file.to_path_buf());
                }
                override_file.clone()
            }
            None => file.to_path_buf(),
        }
    }

    pub fn build(&mut self, project: &Project) -> Result<Snap> {
        self.project_stack.push(project.file.clone());
        let result = self.project_node(project, &project.name, &project.tree, None);
        self.project_stack.pop();
        match result? {
            Some(snap) => Ok(snap),
            None => bail!(
                "the tree of {} produced no instances",
                project.file.display()
            ),
        }
    }

    fn project_node(
        &mut self,
        project: &Project,
        name: &str,
        node: &ProjectNode,
        parent_class: Option<&str>,
    ) -> Result<Option<Snap>> {
        let mut snap = match &node.path {
            Some(relative) => {
                let full = crate::resolve::normalize(&project.dir.join(relative));
                if !full.exists() {
                    if node.path_optional {
                        None
                    } else {
                        bail!(
                            "{name}: $path {} does not exist (in {})",
                            relative.display(),
                            project.file.display()
                        );
                    }
                } else {
                    match self.path(project, &full, Some(name))? {
                        Some(snap) => Some(snap),
                        None => bail!(
                            "{name}: $path {} does not produce an instance (in {})",
                            relative.display(),
                            project.file.display()
                        ),
                    }
                }
            }
            None => None,
        };

        let has_path = snap.is_some();
        let inferred = inferred_class(name, parent_class);
        let mut snap = match snap.take() {
            Some(mut snap) => {
                if let Some(class_name) = node.class_name.as_deref().or(inferred) {
                    if snap.class_name == "Folder" && matches!(snap.backing, Backing::Dir { .. }) {
                        snap.class_name = class_name.to_string();
                    } else if node.class_name.is_some() && class_name != snap.class_name {
                        self.warnings.push(format!(
                            "{name}: $className {class_name} ignored because $path defines a {}",
                            snap.class_name
                        ));
                    }
                }
                snap
            }
            None => {
                let class_name = match (&node.class_name, inferred) {
                    (Some(class_name), _) => class_name.clone(),
                    (None, Some(class_name)) => class_name.to_string(),
                    (None, None) if node.path_optional => return Ok(None),
                    (None, None) => bail!(
                        "{name}: project nodes need a $className or a $path (in {})",
                        project.file.display()
                    ),
                };
                Snap::new(name, class_name, Backing::Virtual)
            }
        };

        snap.name = name.to_string();
        snap.mount = true;
        snap.project_class = node
            .class_name
            .as_deref()
            .or(inferred)
            .filter(|class_name| *class_name == snap.class_name)
            .map(str::to_string);
        snap.project_properties = node.properties.clone();
        snap.ignore_unknown_instances = node.ignore_unknown_instances.unwrap_or(!has_path);
        for (key, value) in &node.properties {
            if key == "Tags"
                && let Some(tags) = tags_from_value(value)
            {
                snap.tags = tags;
                continue;
            }
            snap.properties.insert(key.clone(), value.clone());
        }
        snap.attributes.extend(node.attributes.clone());

        for (child_name, child_node) in &node.children {
            let Some(child) =
                self.project_node(project, child_name, child_node, Some(&snap.class_name))?
            else {
                continue;
            };
            if let Some(existing) = snap.children.iter_mut().find(|c| c.name == *child_name) {
                if !existing.mount {
                    self.warnings.push(format!(
                        "{name}/{child_name} is defined both on disk and in the project file; using the project file"
                    ));
                }
                *existing = child;
            } else {
                snap.children.push(child);
            }
        }

        Ok(Some(snap))
    }

    /// Snapshots a file or directory. `name` overrides the name derived from the path.
    fn path(&mut self, project: &Project, path: &Path, name: Option<&str>) -> Result<Option<Snap>> {
        if project.is_ignored(path) {
            return Ok(None);
        }
        let metadata =
            std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?;
        if metadata.is_dir() {
            self.dir(project, path, name)
        } else {
            self.file(project, path, name)
        }
    }

    fn dir(&mut self, project: &Project, dir: &Path, name: Option<&str>) -> Result<Option<Snap>> {
        let dir_name = file_name(dir);
        let name = name.unwrap_or(&dir_name).to_string();

        let nested_project = dir.join("default.project.json");
        if nested_project.is_file() && nested_project != project.file {
            return self.nested_project(&nested_project, &name);
        }

        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .with_context(|| format!("reading directory {}", dir.display()))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            // Wormhole's own local state is never part of the game.
            .filter(|path| file_name(path) != crate::overrides::DIR)
            .collect();
        entries.sort();

        let mut init: Option<(PathBuf, ScriptKind)> = None;
        let mut children_paths = Vec::new();
        for entry in entries {
            let entry_name = file_name(&entry);
            if entry.is_file() {
                if entry_name == "init.meta.json" || entry_name.ends_with(".meta.json") {
                    continue;
                }
                if let Some(("init", kind, _)) = parse_script_name(&entry_name) {
                    if project.is_ignored(&entry) {
                        continue;
                    }
                    match &init {
                        None => init = Some((entry, kind)),
                        Some((first, _)) => self.warnings.push(format!(
                            "{} has more than one init script; using {}",
                            dir.display(),
                            file_name(first)
                        )),
                    }
                    continue;
                }
                if entry_name == "init.csv" {
                    self.warnings.push(format!(
                        "{}: init.csv is not supported; skipped",
                        dir.display()
                    ));
                    continue;
                }
            }
            children_paths.push(entry);
        }

        let meta_path = dir.join("init.meta.json");
        let meta = read_meta(&meta_path)?;
        let meta_path = meta.as_ref().map(|_| meta_path);

        let mut snap = match &init {
            Some((init_file, kind)) => {
                let (class_name, run_context) =
                    kind.class_and_run_context(project.emit_legacy_scripts);
                let mut snap = Snap::new(
                    name,
                    class_name,
                    Backing::Dir {
                        dir: dir.to_path_buf(),
                        init: Some(init_file.clone()),
                        meta: meta_path,
                    },
                );
                let content = self.content_path(init_file);
                snap.source = Some(read_source(&content)?);
                if let Some(run_context) = run_context {
                    snap.properties
                        .insert("RunContext".into(), Value::String(run_context.into()));
                }
                snap
            }
            None => Snap::new(
                name,
                "Folder",
                Backing::Dir {
                    dir: dir.to_path_buf(),
                    init: None,
                    meta: meta_path,
                },
            ),
        };

        if let Some(meta) = meta {
            if let Some(class_name) = &meta.class_name {
                if init.is_some() {
                    self.warnings.push(format!(
                        "{}: className in init.meta.json is ignored because the directory has an init script",
                        dir.display()
                    ));
                } else {
                    snap.class_name = class_name.clone();
                }
            }
            snap.apply_meta(meta);
        }

        for child_path in children_paths {
            if let Some(child) = self.path(project, &child_path, None)? {
                if snap.children.iter().any(|c| c.name == child.name) {
                    self.warnings.push(format!(
                        "{} contains more than one instance named {:?}; only the first is used",
                        dir.display(),
                        child.name
                    ));
                    continue;
                }
                snap.children.push(child);
            }
        }

        Ok(Some(snap))
    }

    fn nested_project(&mut self, file: &Path, name: &str) -> Result<Option<Snap>> {
        let canonical = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        if self
            .project_stack
            .iter()
            .any(|p| p.canonicalize().unwrap_or_else(|_| p.clone()) == canonical)
        {
            bail!("project {} includes itself", file.display());
        }
        let nested = Project::load(file)?;
        self.project_stack.push(nested.file.clone());
        let result = self.project_node(&nested, name, &nested.tree, None);
        self.project_stack.pop();
        let Some(mut snap) = result? else {
            return Ok(None);
        };
        snap.backing = Backing::ReadOnly {
            file: file.to_path_buf(),
            kind: ReadOnlyKind::NestedProject,
        };
        snap.mount = false;
        Ok(Some(snap))
    }

    fn file(&mut self, project: &Project, file: &Path, name: Option<&str>) -> Result<Option<Snap>> {
        let full_name = file_name(file);
        let parent = file.parent().unwrap_or(Path::new(""));
        let meta_for = |base: &str| parent.join(format!("{base}.meta.json"));

        if full_name.ends_with(".meta.json") {
            return Ok(None);
        }

        if let Some(stem) = full_name.strip_suffix(".project.json") {
            let canonical_self = project.file.canonicalize().ok();
            if canonical_self.is_some() && file.canonicalize().ok() == canonical_self {
                return Ok(None);
            }
            let nested = Project::load(file)?;
            let name = name.map(str::to_string).unwrap_or_else(|| {
                if stem == "default" {
                    nested.name.clone()
                } else {
                    stem.to_string()
                }
            });
            return self.nested_project(file, &name);
        }

        if let Some(stem) = full_name.strip_suffix(".model.json") {
            let name = name.unwrap_or(stem);
            let text = std::fs::read_to_string(self.content_path(file))
                .with_context(|| format!("reading {}", file.display()))?;
            let value: Value = serde_json::from_str(&text)
                .with_context(|| format!("{} is not valid JSON", file.display()))?;
            let snap = model_json(&value, name, file)
                .with_context(|| format!("invalid model file {}", file.display()))?;
            return Ok(Some(snap));
        }

        if let Some((base, kind, _)) = parse_script_name(&full_name) {
            let name = name.unwrap_or(base);
            let (class_name, run_context) = kind.class_and_run_context(project.emit_legacy_scripts);
            let meta_path = meta_for(base);
            let meta = read_meta(&meta_path)?;
            let mut snap = Snap::new(
                name,
                class_name,
                Backing::Script {
                    file: file.to_path_buf(),
                    meta: meta.as_ref().map(|_| meta_path),
                },
            );
            let content = self.content_path(file);
            snap.source = Some(read_source(&content)?);
            if let Some(run_context) = run_context {
                snap.properties
                    .insert("RunContext".into(), Value::String(run_context.into()));
            }
            if let Some(meta) = meta {
                snap.apply_meta(meta);
            }
            return Ok(Some(snap));
        }

        let Some((stem, extension)) = full_name.rsplit_once('.') else {
            return Ok(None);
        };
        let name = name.unwrap_or(stem);
        match extension {
            "rbxm" => {
                let bytes = std::fs::read(self.content_path(file))
                    .with_context(|| format!("reading {}", file.display()))?;
                let mut snap = Snap::new(
                    name,
                    "Model",
                    Backing::Model {
                        file: file.to_path_buf(),
                        xml: false,
                    },
                );
                snap.model = Some(bytes);
                snap.class_name = model_root_class(snap.model.as_deref().unwrap_or_default())
                    .unwrap_or_else(|| "Model".into());
                Ok(Some(snap))
            }
            "rbxmx" => {
                let bytes = std::fs::read(self.content_path(file))
                    .with_context(|| format!("reading {}", file.display()))?;
                let binary = crate::models::xml_to_binary(&bytes)
                    .with_context(|| format!("could not convert {} to binary", file.display()))?;
                let mut snap = Snap::new(
                    name,
                    "Model",
                    Backing::Model {
                        file: file.to_path_buf(),
                        xml: true,
                    },
                );
                snap.class_name = model_root_class(&binary).unwrap_or_else(|| "Model".into());
                snap.model = Some(binary);
                Ok(Some(snap))
            }
            "txt" => {
                let meta_path = meta_for(stem);
                let meta = read_meta(&meta_path)?;
                let mut snap = Snap::new(
                    name,
                    "StringValue",
                    Backing::Text {
                        file: file.to_path_buf(),
                        meta: meta.as_ref().map(|_| meta_path),
                    },
                );
                snap.properties.insert(
                    "Value".into(),
                    Value::String(read_source(&self.content_path(file))?),
                );
                if let Some(meta) = meta {
                    snap.apply_meta(meta);
                }
                Ok(Some(snap))
            }
            "json" => {
                let text = std::fs::read_to_string(self.content_path(file))
                    .with_context(|| format!("reading {}", file.display()))?;
                let value: Value = serde_json::from_str(&text)
                    .with_context(|| format!("{} is not valid JSON", file.display()))?;
                let mut snap = Snap::new(
                    name,
                    "ModuleScript",
                    Backing::ReadOnly {
                        file: file.to_path_buf(),
                        kind: ReadOnlyKind::JsonModule,
                    },
                );
                snap.source = Some(luau_literal::json_module(&value));
                if let Some(meta) = read_meta(&meta_for(stem))? {
                    snap.apply_meta(meta);
                }
                Ok(Some(snap))
            }
            "toml" => {
                let text = std::fs::read_to_string(self.content_path(file))
                    .with_context(|| format!("reading {}", file.display()))?;
                let value: toml::Value = toml::from_str(&text)
                    .with_context(|| format!("{} is not valid TOML", file.display()))?;
                let mut snap = Snap::new(
                    name,
                    "ModuleScript",
                    Backing::ReadOnly {
                        file: file.to_path_buf(),
                        kind: ReadOnlyKind::TomlModule,
                    },
                );
                snap.source = Some(luau_literal::toml_module(&value));
                if let Some(meta) = read_meta(&meta_for(stem))? {
                    snap.apply_meta(meta);
                }
                Ok(Some(snap))
            }
            "csv" => {
                self.warnings.push(format!(
                    "{}: LocalizationTable .csv files are not supported yet; skipped",
                    file.display()
                ));
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

/// Reads a text file, normalizing CRLF line endings to LF like Studio does.
pub fn read_source(file: &Path) -> Result<String> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    Ok(if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text
    })
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Reads the class of the single root instance in an `.rbxm` blob.
fn model_root_class(bytes: &[u8]) -> Option<String> {
    let dom = rbx_binary::from_reader(bytes).ok()?;
    let roots = dom.root().children();
    if roots.len() != 1 {
        return None;
    }
    dom.get_by_ref(roots[0])
        .map(|instance| instance.class.to_string())
}

fn model_json(value: &Value, name: &str, file: &Path) -> Result<Snap> {
    let object = value.as_object().context("expected a JSON object")?;
    let get = |camel: &str, pascal: &str| object.get(camel).or_else(|| object.get(pascal));

    let class_name = get("className", "ClassName")
        .and_then(Value::as_str)
        .context("missing className")?
        .to_string();
    let mut snap = Snap::new(
        name,
        class_name,
        Backing::ReadOnly {
            file: file.to_path_buf(),
            kind: ReadOnlyKind::ModelJson,
        },
    );
    if let Some(properties) = get("properties", "Properties").and_then(Value::as_object) {
        for (key, value) in properties {
            if key == "Tags"
                && let Some(tags) = tags_from_value(value)
            {
                snap.tags = tags;
                continue;
            }
            snap.properties.insert(key.clone(), value.clone());
        }
    }
    if let Some(attributes) = get("attributes", "Attributes").and_then(Value::as_object) {
        snap.attributes = attributes.clone();
    }
    if let Some(children) = get("children", "Children").and_then(Value::as_array) {
        for child in children {
            let child_object = child.as_object().context("children must be objects")?;
            let child_name = child_object
                .get("name")
                .or_else(|| child_object.get("Name"))
                .and_then(Value::as_str)
                .or_else(|| child_object.get("className").and_then(Value::as_str))
                .unwrap_or("Instance")
                .to_string();
            snap.children.push(model_json(child, &child_name, file)?);
        }
    }
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TempProject, segments};

    const PLACE: &str = r#"{
        "name": "Test",
        "globIgnorePaths": ["**/*.spec.luau"],
        "tree": {
            "$className": "DataModel",
            "ReplicatedStorage": {
                "Shared": { "$path": "src/shared" },
                "Packages": { "$path": "Packages" }
            },
            "ServerScriptService": {
                "Main": { "$path": "src/Main.server.luau" }
            }
        }
    }"#;

    #[test]
    fn builds_rojo_style_tree() {
        let project = TempProject::new(PLACE);
        project
            .write("src/shared/A.luau", "return 1")
            .write("src/shared/A.spec.luau", "ignored")
            .write(
                "src/shared/Gui/init.meta.json",
                r#"{"className": "ScreenGui", "properties": {"ResetOnSpawn": false}}"#,
            )
            .write("src/shared/Gui/Button.client.luau", "")
            .write("src/Main.server.luau", "print(1)")
            .write(
                "Packages/Promise/default.project.json",
                r#"{"name": "Promise", "tree": {"$path": "lib"}}"#,
            )
            .write("Packages/Promise/lib/init.luau", "return {}");
        let (_, root, warnings) = project.load();
        assert!(warnings.is_empty(), "{warnings:?}");

        let shared = root.find(&segments("ReplicatedStorage/Shared")).unwrap();
        assert_eq!(shared.class_name, "Folder");
        assert!(shared.mount);
        assert!(shared.child("A.spec").is_none(), "globIgnorePaths applies");
        assert_eq!(shared.child("A").unwrap().class_name, "ModuleScript");

        let gui = shared.child("Gui").unwrap();
        assert_eq!(gui.class_name, "ScreenGui");
        assert_eq!(gui.properties["ResetOnSpawn"], serde_json::json!(false));
        assert_eq!(gui.child("Button").unwrap().class_name, "LocalScript");

        let main = root.find(&segments("ServerScriptService/Main")).unwrap();
        assert_eq!(main.class_name, "Script");
        assert_eq!(main.source.as_deref(), Some("print(1)"));

        let promise = root
            .find(&segments("ReplicatedStorage/Packages/Promise"))
            .unwrap();
        assert_eq!(promise.class_name, "ModuleScript");
        assert!(matches!(
            promise.backing,
            Backing::ReadOnly {
                kind: ReadOnlyKind::NestedProject,
                ..
            }
        ));

        let (path, _) = root
            .find_by_file(&project.path("src/shared/Gui/Button.client.luau"))
            .unwrap();
        assert_eq!(path, segments("ReplicatedStorage/Shared/Gui/Button"));
    }

    #[test]
    fn run_context_scripts() {
        let project = TempProject::new(
            r#"{"name": "T", "emitLegacyScripts": false, "tree": {"$className": "DataModel",
                "ServerScriptService": {"S": {"$path": "src"}}}}"#,
        );
        project
            .write("src/A.server.luau", "")
            .write("src/B.client.luau", "")
            .write("src/C.legacy.luau", "")
            .write("src/D.plugin.luau", "");
        let (_, root, _) = project.load();
        let s = root.find(&segments("ServerScriptService/S")).unwrap();
        let context = |name: &str| {
            let child = s.child(name).unwrap();
            (
                child.class_name.clone(),
                child.properties["RunContext"].as_str().unwrap().to_string(),
            )
        };
        assert_eq!(context("A"), ("Script".into(), "Server".into()));
        assert_eq!(context("B"), ("Script".into(), "Client".into()));
        assert_eq!(context("C"), ("Script".into(), "Legacy".into()));
        assert_eq!(context("D"), ("Script".into(), "Plugin".into()));
    }

    #[test]
    fn infers_service_classes_like_rojo() {
        let project = TempProject::new(
            r#"{"name": "T", "tree": {"$className": "DataModel",
                "ReplicatedFirst": {"$path": "first"},
                "StarterPlayer": {
                    "StarterPlayerScripts": {"$path": "player"},
                    "StarterCharacterScripts": {}
                },
                "ReplicatedStorage": {"Shared": {"$path": "shared"}}}}"#,
        );
        project
            .write("first/Loader.client.luau", "")
            .write("player/Main.client.luau", "")
            .write("shared/A.luau", "return 1");
        let (_, root, warnings) = project.load();
        assert!(warnings.is_empty(), "{warnings:?}");
        let class = |path: &str| root.find(&segments(path)).unwrap().class_name.clone();
        assert_eq!(class("ReplicatedFirst"), "ReplicatedFirst");
        assert_eq!(class("StarterPlayer"), "StarterPlayer");
        assert_eq!(
            class("StarterPlayer/StarterPlayerScripts"),
            "StarterPlayerScripts"
        );
        assert_eq!(
            class("StarterPlayer/StarterCharacterScripts"),
            "StarterCharacterScripts"
        );
        assert_eq!(class("ReplicatedStorage/Shared"), "Folder");
    }

    #[test]
    fn missing_paths_are_errors_unless_optional() {
        let project = TempProject::new(
            r#"{"name": "T", "tree": {"$className": "DataModel",
                "ReplicatedStorage": {"Gone": {"$path": {"optional": "nope"}}}}}"#,
        );
        let (_, root, _) = project.load();
        assert!(root.find(&segments("ReplicatedStorage/Gone")).is_none());

        let broken = TempProject::new(
            r#"{"name": "T", "tree": {"$className": "DataModel",
                "ReplicatedStorage": {"Gone": {"$path": "nope"}}}}"#,
        );
        let project = Project::load(&broken.dir.join("default.project.json")).unwrap();
        assert!(Builder::default().build(&project).is_err());
    }
}
