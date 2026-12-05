//! Writes instances received from Studio back to disk (the "push" direction).
//!
//! The existing snapshot tells us where each instance currently lives, so
//! edits land in the file that already defines the instance. New instances
//! are created with Rojo's naming conventions. Within a pushed directory the
//! disk is made to mirror Studio: files for instances that no longer exist in
//! Studio are removed.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::models;
use crate::project::Project;
use crate::protocol::{WireNode, display_path};
use crate::snapshot::{
    Backing, ReadOnlyKind, ScriptKind, Snap, file_name, is_script_class, parse_script_name,
};

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteReport {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    pub unchanged: u64,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    /// Instances defined by files push never writes (data modules, `.model.json`,
    /// nested projects) that were left alone without a warning.
    pub read_only: Vec<ReadOnlySkip>,
    /// Data modules whose Studio copy differs from what their file produces.
    #[serde(skip)]
    pub read_only_differs: Vec<String>,
    /// Hash of the content written (or, in a dry run, that would be written)
    /// to each added or modified file.
    #[serde(skip)]
    pub planned: std::collections::BTreeMap<String, String>,
    /// Instance paths of models whose Studio content differs from their file.
    #[serde(skip)]
    pub changed_models: Vec<Vec<String>>,
    /// Files left alone because they have a local override that Studio matches.
    pub overridden: Vec<String>,
    /// Files with a local override whose Studio version differs from it.
    #[serde(skip)]
    pub override_differs: Vec<String>,
    /// For every model-backed instance written or checked: the fingerprint a
    /// later pull will send for it, so the plugin can skip reloading it.
    #[serde(skip)]
    pub model_fingerprints: Vec<(Vec<String>, String)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOnlySkip {
    pub instance: String,
    pub file: String,
    /// True when Studio's version was compared with the file and matched.
    /// `.model.json` files and nested projects can't be compared.
    pub matches: bool,
}

pub struct Writer<'a> {
    project: &'a Project,
    /// Local overrides (real file -> override); push never writes these files.
    overrides: crate::overrides::OverrideMap,
    default_ext: &'static str,
    dry_run: bool,
    pub report: WriteReport,
}

/// How an instance is stored on disk.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Repr {
    ScriptFile(ScriptKind),
    ScriptDir(ScriptKind),
    Dir,
    Text,
    Model { xml: bool },
}

impl Repr {
    fn is_dir(self) -> bool {
        matches!(self, Repr::ScriptDir(_) | Repr::Dir)
    }
}

impl<'a> Writer<'a> {
    pub fn new(project: &'a Project, root: &Snap, dry_run: bool) -> Writer<'a> {
        Writer {
            overrides: Default::default(),
            project,
            default_ext: preferred_extension(root),
            dry_run,
            report: WriteReport::default(),
        }
    }

    /// Files with a local override are never written: Studio holds the override.
    pub fn with_overrides(mut self, overrides: &crate::overrides::OverrideMap) -> Writer<'a> {
        self.overrides = overrides.clone();
        self
    }

    /// Writes Studio's version of the instance at `path`.
    pub fn push(&mut self, root: &Snap, path: &[String], node: &WireNode) {
        if let Err(error) = self.push_inner(root, path, node) {
            self.report
                .errors
                .push(format!("{}: {error:#}", display_path(path)));
        }
    }

    /// Removes the files of an instance that no longer exists in Studio.
    pub fn delete(&mut self, root: &Snap, path: &[String]) {
        match root.find(path) {
            Some(existing) if existing.mount => self.report.warnings.push(format!(
                "{}: declared in the project but missing in Studio; files left untouched",
                display_path(path)
            )),
            Some(existing) => self.delete_backing(existing, path),
            None => {}
        }
    }

    fn push_inner(&mut self, root: &Snap, path: &[String], node: &WireNode) -> Result<()> {
        if let Some(existing) = root.find(path) {
            return self.reconcile(Some(existing), node, None, path);
        }
        let (_, parent_path) = path.split_last().context("cannot push an empty path")?;
        let parent = root
            .find(parent_path)
            .ok_or_else(|| anyhow!("{} is not mapped by the project", display_path(parent_path)))?;
        match &parent.backing {
            Backing::Dir { dir, .. } => {
                let dir = dir.clone();
                self.reconcile(None, node, Some(&dir), path)
            }
            _ => bail!(
                "{} cannot hold new children on disk",
                display_path(parent_path)
            ),
        }
    }

    fn reconcile(
        &mut self,
        existing: Option<&Snap>,
        node: &WireNode,
        parent_dir: Option<&Path>,
        path: &[String],
    ) -> Result<()> {
        let label = display_path(path);
        if node.stub {
            bail!(
                "Studio only sent a placeholder for this {}",
                node.class_name
            );
        }

        if let Some(existing) = existing {
            match &existing.backing {
                Backing::ReadOnly { file, kind } => {
                    let file = self.rel(file);
                    match kind {
                        // Studio's module can be compared with the source the file produces.
                        ReadOnlyKind::JsonModule | ReadOnlyKind::TomlModule => {
                            if node.source.is_some() && node.source == existing.source {
                                self.report.read_only.push(ReadOnlySkip {
                                    instance: label,
                                    file,
                                    matches: true,
                                });
                            } else {
                                self.report.warnings.push(format!(
                                    "{label}: Studio's version differs from the {} {file}, which push never writes; make the change in that file",
                                    kind.describe()
                                ));
                                self.report.read_only_differs.push(file);
                            }
                        }
                        ReadOnlyKind::ModelJson | ReadOnlyKind::NestedProject => {
                            self.report.read_only.push(ReadOnlySkip {
                                instance: label,
                                file,
                                matches: false,
                            });
                        }
                    }
                    return Ok(());
                }
                Backing::Virtual => return self.reconcile_virtual(existing, node, path),
                _ => {}
            }
        }

        let repr = self.choose_repr(existing, node, &label)?;
        let ext = existing
            .and_then(|e| match &e.backing {
                Backing::Script { file, .. } => Some(file.clone()),
                Backing::Dir {
                    init: Some(init), ..
                } => Some(init.clone()),
                _ => None,
            })
            .and_then(|file| parse_script_name(&file_name(&file)).map(|(_, _, ext)| ext))
            .unwrap_or(self.default_ext);

        // Where the instance should live.
        let primary = match existing {
            Some(existing) if self.keeps_location(existing, repr) => existing
                .backing
                .primary_path()
                .map(Path::to_path_buf)
                .context("instance has no location")?,
            Some(existing) if existing.mount => bail!(
                "the project maps this {} to {}, which cannot hold a {}{}; update the project file",
                existing.class_name,
                self.rel(existing.backing.primary_path().unwrap_or(Path::new("?"))),
                node.class_name,
                if node.children.is_empty() {
                    ""
                } else {
                    " with children"
                }
            ),
            _ => {
                let parent_dir = parent_dir
                    .map(Path::to_path_buf)
                    .or_else(|| {
                        existing
                            .and_then(|e| e.backing.primary_path())
                            .and_then(Path::parent)
                            .map(Path::to_path_buf)
                    })
                    .context("no parent directory to create the instance in")?;
                if let Some(problem) = name_problem(&node.name, repr) {
                    bail!("cannot store {:?} on disk: {problem}", node.name);
                }
                parent_dir.join(match repr {
                    Repr::ScriptFile(kind) => format!("{}{}.{ext}", node.name, kind.suffix()),
                    Repr::ScriptDir(_) | Repr::Dir => node.name.clone(),
                    Repr::Text => format!("{}.txt", node.name),
                    Repr::Model { xml: false } => format!("{}.rbxm", node.name),
                    Repr::Model { xml: true } => format!("{}.rbxmx", node.name),
                })
            }
        };

        let old_meta = existing
            .and_then(|e| e.backing.meta_path())
            .map(read_json_object)
            .transpose()?
            .unwrap_or_default();

        // Moving to a new location (or a file becoming a directory): remove the old files first.
        let in_place = existing.is_some_and(|e| {
            e.backing.primary_path() == Some(primary.as_path())
                && matches!(e.backing, Backing::Dir { .. }) == repr.is_dir()
        });
        let existing_children: &[Snap] = match existing {
            Some(existing) if in_place => &existing.children,
            Some(existing) => {
                self.delete_backing(existing, path);
                &[]
            }
            None => &[],
        };

        match repr {
            Repr::ScriptFile(kind) => {
                let source = node.source.as_deref().unwrap_or_default();
                self.write_text(&primary, source)?;
                let base = parse_script_name(&file_name(&primary))
                    .map(|(base, _, _)| base.to_string())
                    .unwrap_or_default();
                let meta_path = primary.with_file_name(format!("{base}.meta.json"));
                self.write_meta(&meta_path, old_meta, node, MetaKind::Script(kind), existing)?;
            }
            Repr::ScriptDir(kind) => {
                self.ensure_dir(&primary)?;
                let init = match existing {
                    Some(Snap {
                        backing:
                            Backing::Dir {
                                init: Some(init), ..
                            },
                        ..
                    }) if in_place
                        && parse_script_name(&file_name(init)).map(|(_, k, _)| k) == Some(kind) =>
                    {
                        init.clone()
                    }
                    _ => primary.join(format!("init{}.{ext}", kind.suffix())),
                };
                if let Some(Snap {
                    backing:
                        Backing::Dir {
                            init: Some(old_init),
                            ..
                        },
                    ..
                }) = existing
                    && in_place
                    && *old_init != init
                {
                    self.remove_file(old_init)?;
                }
                self.write_text(&init, node.source.as_deref().unwrap_or_default())?;
                self.write_meta(
                    &primary.join("init.meta.json"),
                    old_meta,
                    node,
                    MetaKind::Script(kind),
                    existing,
                )?;
                self.mirror(&primary, existing_children, &node.children, path)?;
            }
            Repr::Dir => {
                self.ensure_dir(&primary)?;
                if let Some(Snap {
                    backing:
                        Backing::Dir {
                            init: Some(old_init),
                            ..
                        },
                    ..
                }) = existing
                    && in_place
                {
                    self.remove_file(old_init)?;
                }
                self.write_meta(
                    &primary.join("init.meta.json"),
                    old_meta,
                    node,
                    MetaKind::Dir,
                    existing,
                )?;
                self.mirror(&primary, existing_children, &node.children, path)?;
            }
            Repr::Text => {
                let value = match node.properties.get("Value") {
                    Some(Value::String(value)) => value.clone(),
                    _ => String::new(),
                };
                self.write_text(&primary, &value)?;
                let stem = file_name(&primary).trim_end_matches(".txt").to_string();
                self.write_meta(
                    &primary.with_file_name(format!("{stem}.meta.json")),
                    old_meta,
                    node,
                    MetaKind::Plain,
                    existing,
                )?;
            }
            Repr::Model { xml } => {
                let encoded = node.model.as_deref().unwrap_or_default();
                let binary = base64::engine::general_purpose::STANDARD
                    .decode(encoded.trim())
                    .context("Studio sent an invalid model encoding")?;
                let existing_binary = match std::fs::read(&primary) {
                    Ok(bytes) if xml => models::xml_to_binary(&bytes).ok(),
                    Ok(bytes) => Some(bytes),
                    Err(_) => None,
                };
                let same = existing_binary
                    .as_deref()
                    .is_some_and(|old| models::same_content(old, &binary));
                if !same {
                    self.report.changed_models.push(path.to_vec());
                }
                let on_disk = match existing_binary {
                    Some(old) if same => {
                        self.report.unchanged += 1;
                        old
                    }
                    _ if xml => {
                        let xml_bytes = models::binary_to_xml(&binary)?;
                        self.write_bytes(&primary, &xml_bytes)?;
                        models::xml_to_binary(&xml_bytes)?
                    }
                    _ => {
                        self.write_bytes(&primary, &binary)?;
                        binary
                    }
                };
                if !self.dry_run {
                    self.report
                        .model_fingerprints
                        .push((path.to_vec(), crate::protocol::fingerprint(&on_disk)));
                }
            }
        }
        Ok(())
    }

    /// Project nodes without a `$path` have nothing on disk; only their children can be written.
    fn reconcile_virtual(
        &mut self,
        existing: &Snap,
        node: &WireNode,
        path: &[String],
    ) -> Result<()> {
        let mut child_path = path.to_vec();
        for child in &node.children {
            child_path.push(child.name.clone());
            match existing.child(&child.name) {
                Some(existing_child) => {
                    self.reconcile(Some(existing_child), child, None, &child_path)?
                }
                None => {
                    let message = format!(
                        "{}: not saved, nothing in {} maps it to a file",
                        display_path(&child_path),
                        file_name(&self.project.file)
                    );
                    if existing.ignore_unknown_instances {
                        self.report.warnings.push(message);
                    } else {
                        self.report.errors.push(message);
                    }
                }
            }
            child_path.pop();
        }
        for existing_child in &existing.children {
            if !node.children.iter().any(|c| c.name == existing_child.name) {
                self.report.warnings.push(format!(
                    "{}/{}: declared in the project but missing in Studio; files left untouched",
                    display_path(path),
                    existing_child.name
                ));
            }
        }
        Ok(())
    }

    fn choose_repr(&self, existing: Option<&Snap>, node: &WireNode, label: &str) -> Result<Repr> {
        if node.model.is_some() {
            let xml = matches!(
                existing,
                Some(Snap {
                    backing: Backing::Model { xml: true, .. },
                    ..
                })
            );
            return Ok(Repr::Model { xml });
        }
        if is_script_class(&node.class_name) {
            let kind = self.script_kind(existing, node);
            let existing_is_dir = matches!(
                existing,
                Some(Snap {
                    backing: Backing::Dir { .. },
                    ..
                })
            );
            return Ok(if node.children.is_empty() && !existing_is_dir {
                Repr::ScriptFile(kind)
            } else {
                Repr::ScriptDir(kind)
            });
        }
        if node.class_name == "StringValue" && node.children.is_empty() {
            return Ok(Repr::Text);
        }
        if node.class_name == "Folder"
            || matches!(
                existing,
                Some(Snap {
                    backing: Backing::Dir { .. },
                    ..
                })
            )
        {
            return Ok(Repr::Dir);
        }
        bail!(
            "{label}: Studio sent a {} without model data",
            node.class_name
        )
    }

    /// Picks the file suffix for a script, keeping the existing one when it means the same thing.
    fn script_kind(&self, existing: Option<&Snap>, node: &WireNode) -> ScriptKind {
        let emit_legacy = self.project.emit_legacy_scripts;
        let run_context = node
            .properties
            .get("RunContext")
            .and_then(Value::as_str)
            .unwrap_or("Legacy");
        let wanted = |kind: ScriptKind| {
            let (class_name, kind_context) = kind.class_and_run_context(emit_legacy);
            class_name == node.class_name
                && (class_name != "Script" || kind_context.unwrap_or("Legacy") == run_context)
        };

        let existing_kind = existing
            .and_then(|e| match &e.backing {
                Backing::Script { file, .. } => Some(file.clone()),
                Backing::Dir {
                    init: Some(init), ..
                } => Some(init.clone()),
                _ => None,
            })
            .and_then(|file| parse_script_name(&file_name(&file)).map(|(_, kind, _)| kind));
        if let Some(kind) = existing_kind
            && wanted(kind)
        {
            return kind;
        }
        for kind in [
            ScriptKind::Module,
            ScriptKind::Server,
            ScriptKind::Client,
            ScriptKind::Plugin,
            ScriptKind::Legacy,
            ScriptKind::Local,
        ] {
            if wanted(kind) {
                return kind;
            }
        }
        // Nothing expresses this RunContext directly; it goes in the meta file instead.
        match node.class_name.as_str() {
            "LocalScript" => {
                if emit_legacy {
                    ScriptKind::Client
                } else {
                    ScriptKind::Local
                }
            }
            "ModuleScript" => ScriptKind::Module,
            _ => ScriptKind::Server,
        }
    }

    fn keeps_location(&self, existing: &Snap, repr: Repr) -> bool {
        match (&existing.backing, repr) {
            (Backing::Script { file, .. }, Repr::ScriptFile(kind)) => {
                parse_script_name(&file_name(file)).map(|(_, k, _)| k) == Some(kind)
            }
            (Backing::Dir { .. }, Repr::ScriptDir(_) | Repr::Dir) => true,
            (Backing::Text { .. }, Repr::Text) => true,
            (Backing::Model { xml, .. }, Repr::Model { xml: wanted }) => *xml == wanted,
            _ => false,
        }
    }

    /// Makes `dir` contain exactly the children Studio sent.
    fn mirror(
        &mut self,
        dir: &Path,
        existing: &[Snap],
        incoming: &[WireNode],
        path: &[String],
    ) -> Result<()> {
        // Names that cannot coexist on disk (exact or case-insensitive duplicates).
        let mut by_folded: HashMap<String, usize> = HashMap::new();
        for child in incoming {
            *by_folded.entry(child.name.to_lowercase()).or_default() += 1;
        }

        for existing_child in existing {
            if incoming.iter().any(|c| c.name == existing_child.name) {
                continue;
            }
            let mut child_path = path.to_vec();
            child_path.push(existing_child.name.clone());
            if existing_child.mount {
                self.report.warnings.push(format!(
                    "{}: declared in the project but missing in Studio; files left untouched",
                    display_path(&child_path)
                ));
            } else {
                self.delete_backing(existing_child, &child_path);
            }
        }

        let mut child_path = path.to_vec();
        for child in incoming {
            child_path.push(child.name.clone());
            if by_folded
                .get(&child.name.to_lowercase())
                .copied()
                .unwrap_or(0)
                > 1
            {
                self.report.errors.push(format!(
                    "{}: several siblings share this name (ignoring case); rename them in Studio so each maps to its own file",
                    display_path(&child_path)
                ));
            } else {
                let existing_child = existing.iter().find(|e| e.name == child.name);
                if let Err(error) = self.reconcile(existing_child, child, Some(dir), &child_path) {
                    self.report
                        .errors
                        .push(format!("{}: {error:#}", display_path(&child_path)));
                }
            }
            child_path.pop();
        }
        Ok(())
    }

    fn delete_backing(&mut self, snap: &Snap, path: &[String]) {
        let result = (|| -> Result<()> {
            match &snap.backing {
                Backing::Virtual => {}
                Backing::Script { file, meta } | Backing::Text { file, meta } => {
                    self.remove_file(file)?;
                    if let Some(meta) = meta {
                        self.remove_file(meta)?;
                    }
                }
                Backing::Model { file, .. } => self.remove_file(file)?,
                Backing::ReadOnly {
                    file,
                    kind: ReadOnlyKind::NestedProject,
                } => {
                    self.report.warnings.push(format!(
                        "{}: missing in Studio, but it is a nested project ({}); left untouched",
                        display_path(path),
                        self.rel(file)
                    ));
                }
                Backing::ReadOnly { file, .. } => self.remove_file(file)?,
                Backing::Dir { dir, init, meta } => {
                    let mut child_path = path.to_vec();
                    for child in &snap.children {
                        child_path.push(child.name.clone());
                        if child.mount {
                            self.report.warnings.push(format!(
                                "{}: declared in the project; files left untouched",
                                display_path(&child_path)
                            ));
                        } else {
                            self.delete_backing(child, &child_path);
                        }
                        child_path.pop();
                    }
                    if let Some(init) = init {
                        self.remove_file(init)?;
                    }
                    if let Some(meta) = meta {
                        self.remove_file(meta)?;
                    }
                    self.remove_dir(dir)?;
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.report
                .errors
                .push(format!("{}: {error:#}", display_path(path)));
        }
    }

    fn write_meta(
        &mut self,
        meta_path: &Path,
        mut meta: Map<String, Value>,
        node: &WireNode,
        kind: MetaKind,
        existing: Option<&Snap>,
    ) -> Result<()> {
        let mut properties = match meta.remove("properties") {
            Some(Value::Object(properties)) => properties,
            _ => Map::new(),
        };
        // A mount's project node already says these; the meta file need not repeat them.
        let project_class = existing.and_then(|e| e.project_class.as_deref());
        let project_says = |key: &str, value: &str| {
            existing
                .and_then(|e| e.project_properties.get(key))
                .and_then(Value::as_str)
                == Some(value)
        };

        if let MetaKind::Script(script_kind) = kind {
            properties.remove("RunContext");
            if node.class_name == "Script" {
                let (_, implied) =
                    script_kind.class_and_run_context(self.project.emit_legacy_scripts);
                let actual = node
                    .properties
                    .get("RunContext")
                    .and_then(Value::as_str)
                    .unwrap_or("Legacy");
                if implied.unwrap_or("Legacy") != actual && !project_says("RunContext", actual) {
                    properties.insert("RunContext".into(), Value::String(actual.into()));
                }
            }
            if node.class_name != "ModuleScript" {
                // Keep the file's spelling: Rojo meta files use either Enabled or Disabled.
                let spelled_enabled = properties.remove("Enabled").is_some();
                properties.remove("Disabled");
                if node.properties.get("Disabled") == Some(&Value::Bool(true)) {
                    if spelled_enabled {
                        properties.insert("Enabled".into(), Value::Bool(false));
                    } else {
                        properties.insert("Disabled".into(), Value::Bool(true));
                    }
                }
            }
        }

        properties.remove("Tags");
        if !node.tags.is_empty() {
            properties.insert(
                "Tags".into(),
                Value::Array(node.tags.iter().cloned().map(Value::String).collect()),
            );
        }
        if !properties.is_empty() {
            meta.insert("properties".into(), Value::Object(properties));
        }

        meta.remove("attributes");
        if !node.attributes.is_empty() {
            meta.insert("attributes".into(), Value::Object(node.attributes.clone()));
        }

        if matches!(kind, MetaKind::Dir) {
            if node.class_name == "Folder" || project_class == Some(node.class_name.as_str()) {
                meta.remove("className");
            } else {
                meta.insert("className".into(), Value::String(node.class_name.clone()));
            }
        } else {
            meta.remove("className");
        }

        if meta.is_empty() {
            if meta_path.exists() {
                self.remove_file(meta_path)?;
            }
            return Ok(());
        }
        let current = if meta_path.is_file() {
            read_json_object(meta_path).ok()
        } else {
            None
        };
        if current.as_ref() == Some(&meta) {
            self.report.unchanged += 1;
            return Ok(());
        }
        let mut text = serde_json::to_string_pretty(&Value::Object(meta))?;
        text.push('\n');
        self.write_bytes(meta_path, text.as_bytes())
    }

    /// Writes text, keeping the file's existing line endings.
    fn write_text(&mut self, path: &Path, text: &str) -> Result<()> {
        if self.was_deleted(path) {
            return self.write_bytes(path, text.as_bytes());
        }
        if let Ok(current) = std::fs::read_to_string(path) {
            let crlf = current.contains("\r\n");
            let normalized = if crlf {
                current.replace("\r\n", "\n")
            } else {
                current
            };
            if normalized == text {
                self.report.unchanged += 1;
                return Ok(());
            }
            let out = if crlf {
                text.replace('\n', "\r\n")
            } else {
                text.to_string()
            };
            return self.write_bytes(path, out.as_bytes());
        }
        self.write_bytes(path, text.as_bytes())
    }

    fn write_bytes(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        if let Some(override_file) = self.overrides.get(path) {
            let rel = self.rel(path);
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
            let wanted = std::fs::read(override_file).unwrap_or_default();
            if text(&wanted) == text(bytes) {
                self.report.unchanged += 1;
                self.report.overridden.push(rel);
            } else {
                self.report.warnings.push(format!(
                    "{rel}: has a local override ({}), so Studio's version was not written; edit the override, or delete it and push again",
                    crate::overrides::rel(self.project, override_file)
                ));
                self.report.override_differs.push(rel);
            }
            return Ok(());
        }
        let existed = path.exists() && !self.was_deleted(path);
        if existed && std::fs::read(path).is_ok_and(|current| current == bytes) {
            self.report.unchanged += 1;
            return Ok(());
        }
        if !self.dry_run {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))?;
        }
        let rel = self.rel(path);
        self.report
            .planned
            .insert(rel.clone(), crate::baseline::hash_bytes(bytes));
        // A file deleted earlier in this push and written again counts as modified.
        if let Some(index) = self.report.deleted.iter().position(|d| *d == rel) {
            self.report.deleted.remove(index);
            self.report.modified.push(rel);
        } else if existed {
            self.report.modified.push(rel);
        } else {
            self.report.added.push(rel);
        }
        Ok(())
    }

    fn was_deleted(&self, path: &Path) -> bool {
        let rel = self.rel(path);
        self.report.deleted.contains(&rel)
    }

    fn ensure_dir(&mut self, dir: &Path) -> Result<()> {
        if !dir.is_dir() && !self.dry_run {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        Ok(())
    }

    fn remove_file(&mut self, path: &Path) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        if !self.dry_run {
            std::fs::remove_file(path).with_context(|| format!("deleting {}", path.display()))?;
        }
        self.report.deleted.push(self.rel(path));
        Ok(())
    }

    fn remove_dir(&mut self, dir: &Path) -> Result<()> {
        if self.dry_run {
            return Ok(());
        }
        let is_empty = std::fs::read_dir(dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if is_empty {
            std::fs::remove_dir(dir).with_context(|| format!("deleting {}", dir.display()))?;
        } else if dir.exists() {
            self.report.warnings.push(format!(
                "kept {}/ because it still contains files Wormhole does not manage",
                self.rel(dir)
            ));
        }
        Ok(())
    }

    fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.project.dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

#[derive(Debug, Clone, Copy)]
enum MetaKind {
    Script(ScriptKind),
    Dir,
    Plain,
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    match serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?
    {
        Value::Object(object) => Ok(object),
        _ => bail!("{} must contain a JSON object", path.display()),
    }
}

/// `.luau` unless the project mostly uses `.lua`.
fn preferred_extension(root: &Snap) -> &'static str {
    let (mut lua, mut luau) = (0usize, 0usize);
    root.walk(&mut Vec::new(), &mut |_, snap| {
        let file = match &snap.backing {
            Backing::Script { file, .. } => Some(file),
            Backing::Dir {
                init: Some(init), ..
            } => Some(init),
            _ => None,
        };
        match file.and_then(|f| parse_script_name(&file_name(f)).map(|(_, _, ext)| ext)) {
            Some("lua") => lua += 1,
            Some(_) => luau += 1,
            None => {}
        }
    });
    if lua > luau { "lua" } else { "luau" }
}

/// Explains why an instance name cannot be used as a file name, if it can't.
fn name_problem(name: &str, repr: Repr) -> Option<String> {
    if name.is_empty() {
        return Some("the name is empty".into());
    }
    if name == "." || name == ".." {
        return Some("the name is reserved".into());
    }
    if let Some(c) = name.chars().find(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    }) {
        return Some(format!(
            "the name contains {c:?}, which is not allowed in file names"
        ));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("file names cannot end with a dot or a space".into());
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Some(format!("{stem} is a reserved file name on Windows"));
    }
    if matches!(repr, Repr::ScriptFile(_)) {
        if name == "init" {
            return Some(
                "a script named \"init\" would be read as its parent's init script".into(),
            );
        }
        for suffix in [".server", ".client", ".plugin", ".legacy", ".local"] {
            if name.ends_with(suffix) {
                return Some(format!(
                    "a script whose name ends in {suffix} would be read back as a different script type"
                ));
            }
        }
    }
    if name.ends_with(".meta") && matches!(repr, Repr::ScriptFile(_) | Repr::Text) {
        return Some("names ending in .meta clash with Rojo meta files".into());
    }
    None
}

/// Describes the subtree at `root` for the plugin: which descendants must be
/// sent as structured nodes rather than models, and which children of project
/// containers are mapped (the rest are sent as stubs).
pub fn push_target(path: &[String], root: Option<&Snap>) -> crate::protocol::PushTarget {
    let mut target = crate::protocol::PushTarget {
        path: path.to_vec(),
        expand: Vec::new(),
        containers: Vec::new(),
        mapped: Vec::new(),
    };
    let Some(root) = root else {
        return target;
    };
    root.walk(&mut Vec::new(), &mut |relative, snap| match &snap.backing {
        Backing::Virtual => {
            target.expand.push(relative.to_vec());
            target.containers.push(relative.to_vec());
            for child in &snap.children {
                let mut child_path = relative.to_vec();
                child_path.push(child.name.clone());
                target.mapped.push(child_path);
            }
        }
        Backing::Dir { .. }
            if !is_script_class(&snap.class_name) && snap.class_name != "Folder" =>
        {
            target.expand.push(relative.to_vec());
        }
        _ => {}
    });
    target
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TempProject, segments};

    fn module(name: &str, source: &str) -> WireNode {
        WireNode {
            name: name.into(),
            class_name: "ModuleScript".into(),
            source: Some(source.into()),
            ..WireNode::default()
        }
    }

    fn folder(name: &str, children: Vec<WireNode>) -> WireNode {
        WireNode {
            name: name.into(),
            class_name: "Folder".into(),
            children,
            ..WireNode::default()
        }
    }

    const PLACE: &str = r#"{"name": "T", "tree": {"$className": "DataModel",
        "ReplicatedStorage": {"Shared": {"$path": "src"}},
        "ServerScriptService": {"Main": {"$path": "Main.server.luau"}}}}"#;

    fn place() -> TempProject {
        let project = TempProject::new(PLACE);
        project.write("Main.server.luau", "print(0)");
        std::fs::create_dir_all(project.dir.join("src")).unwrap();
        project
    }

    #[test]
    fn dry_run_reports_without_writing() {
        let project = place();
        project.write("src/Old.luau", "return 0");
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, true);
        writer.push(
            &root,
            &segments("ReplicatedStorage/Shared"),
            &folder("Shared", vec![module("New", "return 1")]),
        );
        assert_eq!(writer.report.added, ["src/New.luau"]);
        assert_eq!(writer.report.deleted, ["src/Old.luau"]);
        assert!(project.exists("src/Old.luau"));
        assert!(!project.exists("src/New.luau"));
    }

    #[test]
    fn unrepresentable_names_are_errors_and_keep_files() {
        let project = place();
        project.write("src/Dup.luau", "return 0");
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, false);
        let node = folder(
            "Shared",
            vec![
                module("Dup", "a"),
                module("dup", "b"),
                module("init", "c"),
                module("Bad/Name", "d"),
            ],
        );
        writer.push(&root, &segments("ReplicatedStorage/Shared"), &node);
        assert_eq!(writer.report.errors.len(), 4, "{:?}", writer.report.errors);
        assert_eq!(
            project.read("src/Dup.luau").as_deref(),
            Some("return 0"),
            "duplicates never delete"
        );
        assert!(!project.exists("src/init.luau"));
    }

    #[test]
    fn mounts_keep_their_shape() {
        let project = place();
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, false);
        let mut main = WireNode {
            name: "Main".into(),
            class_name: "Script".into(),
            source: Some("print(1)".into()),
            ..WireNode::default()
        };
        writer.push(&root, &segments("ServerScriptService/Main"), &main);
        assert!(
            writer.report.errors.is_empty(),
            "{:?}",
            writer.report.errors
        );
        assert_eq!(
            project.read("Main.server.luau").as_deref(),
            Some("print(1)")
        );

        main.children.push(module("Child", ""));
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, false);
        writer.push(&root, &segments("ServerScriptService/Main"), &main);
        assert_eq!(writer.report.errors.len(), 1);
        assert!(
            writer.report.errors[0].contains("update the project file"),
            "{:?}",
            writer.report.errors
        );
    }

    #[test]
    fn run_context_without_legacy_scripts() {
        let project = TempProject::new(
            r#"{"name": "T", "emitLegacyScripts": false, "tree": {"$className": "DataModel",
                "ServerScriptService": {"S": {"$path": "src"}}}}"#,
        );
        std::fs::create_dir_all(project.dir.join("src")).unwrap();
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, false);
        let mut client = WireNode {
            name: "C".into(),
            class_name: "Script".into(),
            source: Some(String::new()),
            ..WireNode::default()
        };
        client
            .properties
            .insert("RunContext".into(), "Client".into());
        let local = WireNode {
            name: "L".into(),
            class_name: "LocalScript".into(),
            source: Some(String::new()),
            ..WireNode::default()
        };
        writer.push(
            &root,
            &segments("ServerScriptService/S"),
            &folder("S", vec![client, local]),
        );
        assert!(
            writer.report.errors.is_empty(),
            "{:?}",
            writer.report.errors
        );
        assert!(project.exists("src/C.client.luau"));
        assert!(!project.exists("src/C.meta.json"));
        assert!(project.exists("src/L.local.luau"));
    }

    #[test]
    fn meta_files_skip_what_the_project_declares() {
        let project = TempProject::new(
            r#"{"name": "T", "tree": {"$className": "DataModel",
                "ReplicatedFirst": {"$path": "first"},
                "ServerStorage": {"Source": {"$path": "server", "$properties": {"RunContext": "Server"}}}}}"#,
        );
        project
            .write("first/Loader.client.luau", "")
            .write("server/init.server.luau", "")
            .write("server/Animate.client.luau", "")
            .write(
                "server/Animate.meta.json",
                r#"{"properties": {"Enabled": false}}"#,
            );
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, false);

        let loader = WireNode {
            name: "Loader".into(),
            class_name: "LocalScript".into(),
            source: Some("print(1)".into()),
            ..WireNode::default()
        };
        let first = WireNode {
            name: "ReplicatedFirst".into(),
            class_name: "ReplicatedFirst".into(),
            children: vec![loader],
            ..WireNode::default()
        };
        writer.push(&root, &segments("ReplicatedFirst"), &first);

        let mut animate = WireNode {
            name: "Animate".into(),
            class_name: "LocalScript".into(),
            source: Some(String::new()),
            ..WireNode::default()
        };
        animate.properties.insert("Disabled".into(), true.into());
        let mut source = WireNode {
            name: "Source".into(),
            class_name: "Script".into(),
            source: Some("print(2)".into()),
            children: vec![animate],
            ..WireNode::default()
        };
        source
            .properties
            .insert("RunContext".into(), "Server".into());
        writer.push(&root, &segments("ServerStorage/Source"), &source);

        assert!(
            writer.report.errors.is_empty(),
            "{:?}",
            writer.report.errors
        );
        assert_eq!(
            project.read("first/Loader.client.luau").as_deref(),
            Some("print(1)")
        );
        assert!(!project.exists("first/init.meta.json"));
        assert_eq!(
            project.read("server/init.server.luau").as_deref(),
            Some("print(2)")
        );
        assert!(!project.exists("server/init.meta.json"));
        let animate_meta: Value =
            serde_json::from_str(&project.read("server/Animate.meta.json").unwrap()).unwrap();
        assert_eq!(
            animate_meta,
            serde_json::json!({"properties": {"Enabled": false}})
        );
    }

    #[test]
    fn prefers_the_projects_extension() {
        let project = place();
        project.write("src/A.lua", "").write("src/B.lua", "");
        let (p, root, _) = project.load();
        let mut writer = Writer::new(&p, &root, false);
        writer.push(
            &root,
            &segments("ReplicatedStorage/Shared/C"),
            &module("C", "return 3"),
        );
        assert_eq!(project.read("src/C.lua").as_deref(), Some("return 3"));
    }
}
