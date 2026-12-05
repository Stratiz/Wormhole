mod baseline;
mod bridge;
mod git;
mod luau_literal;
mod models;
mod plugin;
mod project;
mod protocol;
mod resolve;
mod snapshot;
mod sync;
#[cfg(test)]
mod test_util;
mod writer;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::{Map, Value, json};

use crate::baseline::Baseline;
use crate::bridge::{BridgeOptions, Outcome};
use crate::project::Project;
use crate::protocol::{
    DEFAULT_PORT, ExecResult, PingResult, PullResult, PullTarget, PushResult, PushTarget,
    SyncSource, display_path,
};
use crate::snapshot::{Backing, Builder, Snap};
use crate::writer::Writer;

/// Sync a Rojo-style project with Roblox Studio, one command at a time.
///
/// Nothing runs in the background: each command waits for the Wormhole Studio
/// plugin to check in, does its job and exits.
#[derive(Parser)]
#[command(
    name = "wormhole",
    version,
    about,
    long_about = None,
    after_help = "AI agents: run `wormhole agents` for a guide to using Wormhole well."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Copy the project's files into the open Studio place.
    ///
    /// Without targets the whole project is pulled. Targets can be repo paths
    /// (src/shared/Util.luau) or instance paths (ReplicatedStorage/Shared/Util).
    Pull {
        targets: Vec<String>,
        #[command(flatten)]
        project: ProjectArgs,
        /// Report what would change without changing Studio.
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        studio: StudioArgs,
    },
    /// Write instances from the open Studio place back to the project's files.
    ///
    /// Targets can be instance paths (ServerScriptService/Main) or repo paths.
    /// Within a pushed folder the files are made to match Studio exactly:
    /// files for instances deleted in Studio are removed.
    Push {
        targets: Vec<String>,
        /// Push everything the project maps to files.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        project: ProjectArgs,
        /// Report what would change without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Write Studio's version even over files that changed since Studio last
        /// got them, or when Studio holds another worktree's content.
        #[arg(long)]
        force: bool,
        /// List every instance push left alone because its file is read-only.
        #[arg(long)]
        verbose: bool,
        #[command(flatten)]
        studio: StudioArgs,
    },
    /// Run Luau in Studio and print what it printed and returned.
    ///
    /// CODE is Luau source, a path to a .luau/.lua file, or "-" to read it
    /// from stdin. The code runs in the edit DataModel with the plugin's
    /// permissions; its changes to the place are one undo step. Exits with
    /// status 1 when the code fails to compile, errors or times out.
    Exec {
        code: String,
        #[command(flatten)]
        project: ProjectArgs,
        #[command(flatten)]
        studio: StudioArgs,
    },
    /// Check that Studio and the plugin are reachable.
    Status {
        #[command(flatten)]
        project: ProjectArgs,
        #[command(flatten)]
        studio: StudioArgs,
    },
    /// Show how files map to instances (no Studio needed).
    ///
    /// Without arguments, lists every mapping declared by the project file.
    Map {
        targets: Vec<String>,
        #[command(flatten)]
        project: ProjectArgs,
        #[arg(long)]
        json: bool,
    },
    /// Write a Rojo-compatible sourcemap.json for luau-lsp (no Studio needed).
    Sourcemap {
        #[command(flatten)]
        project: ProjectArgs,
        /// Output file (stdout when omitted).
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Include instances that are not scripts and contain no scripts.
        #[arg(long)]
        include_non_scripts: bool,
    },
    /// Print the guide for AI agents: workflows, safety checks and errors.
    Agents,
    /// Manage the Studio plugin.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
}

#[derive(Subcommand)]
enum PluginCommand {
    /// Install (or update) the plugin in Studio's plugins folder.
    Install {
        /// Plugins folder to install into (detected by default).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Print where the plugin gets installed.
    Path,
    /// Write the plugin model to a file.
    Build {
        #[arg(short, long)]
        output: PathBuf,
    },
}

#[derive(Args)]
struct ProjectArgs {
    /// Project file or directory (default: nearest default.project.json).
    #[arg(long)]
    project: Option<PathBuf>,
}

#[derive(Args)]
struct StudioArgs {
    /// Port the Studio plugin polls.
    #[arg(long, env = "WORMHOLE_PORT", default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Address to listen on (use 0.0.0.0 when Studio reaches this machine over a virtual network, e.g. WSL2 without mirrored networking).
    #[arg(long, env = "WORMHOLE_BIND", default_value = "127.0.0.1")]
    bind: String,
    /// Studio session to use when several are open: placeId, place name or session id.
    #[arg(long, env = "WORMHOLE_PLACE")]
    place: Option<String>,
    /// Seconds to wait for Studio to check in.
    #[arg(long, default_value_t = 15)]
    wait: u64,
    /// Seconds Studio may take to finish the command.
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    /// Print machine-readable JSON.
    #[arg(long)]
    json: bool,
}

/// The guide for agents using Wormhole, printed by `wormhole agents`.
const AGENTS_GUIDE: &str = include_str!("../AGENTS.md");

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(1)
        }
    }
}

/// Returns Ok(false) when the command ran but reported errors.
fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Command::Pull {
            targets,
            project,
            dry_run,
            studio,
        } => pull(&targets, &project, dry_run, &studio),
        Command::Push {
            targets,
            all,
            project,
            dry_run,
            force,
            verbose,
            studio,
        } => push(&targets, all, &project, dry_run, force, verbose, &studio),
        Command::Exec {
            code,
            project,
            studio,
        } => exec(&code, &project, &studio),
        Command::Status { project, studio } => status(&project, &studio),
        Command::Map {
            targets,
            project,
            json,
        } => map(&targets, &project, json),
        Command::Sourcemap {
            project,
            output,
            include_non_scripts,
        } => sourcemap(&project, output, include_non_scripts),
        Command::Agents => {
            print!("{AGENTS_GUIDE}");
            Ok(true)
        }
        Command::Plugin { command } => match command {
            PluginCommand::Install { dir } => {
                let file = plugin::install(dir.as_deref())?;
                println!(
                    "Installed the Wormhole plugin v{} to {}",
                    env!("CARGO_PKG_VERSION"),
                    file.display()
                );
                println!("Restart Studio (or reload plugins) if it was already open.");
                Ok(true)
            }
            PluginCommand::Path => {
                println!(
                    "{}",
                    plugin::plugins_dir()?
                        .join(plugin::PLUGIN_FILE_NAME)
                        .display()
                );
                Ok(true)
            }
            PluginCommand::Build { output } => {
                std::fs::write(&output, plugin::PLUGIN_RBXM)
                    .with_context(|| format!("writing {}", output.display()))?;
                println!("Wrote {}", output.display());
                Ok(true)
            }
        },
    }
}

struct Loaded {
    project: Project,
    root: Snap,
    warnings: Vec<String>,
}

fn load(args: &ProjectArgs) -> Result<Loaded> {
    let file = Project::locate(args.project.as_deref())?;
    let project = Project::load(&file)?;
    let mut builder = Builder::default();
    let root = builder.build(&project)?;
    Ok(Loaded {
        project,
        root,
        warnings: builder.warnings,
    })
}

fn bridge_options(studio: &StudioArgs, project: Option<&Project>) -> BridgeOptions {
    let discovery_ms = std::env::var("WORMHOLE_DISCOVERY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1500);
    BridgeOptions {
        bind: studio.bind.clone(),
        port: studio.port,
        connect_timeout: Duration::from_secs(studio.wait),
        result_timeout: Duration::from_secs(studio.timeout),
        queue_timeout: Duration::from_secs(studio.timeout.max(studio.wait) + 60),
        discovery: Duration::from_millis(discovery_ms),
        place: studio.place.clone(),
        serve_place_ids: project
            .map(|p| p.serve_place_ids.clone())
            .unwrap_or_default(),
        sticky_key: project.map(|p| p.file.to_string_lossy().into_owned()),
        quiet: studio.json,
    }
}

fn require_place_project(loaded: &Loaded) -> Result<()> {
    if loaded.root.class_name != "DataModel" {
        bail!(
            "{} describes a {} rather than a place (its tree has no \"$className\": \"DataModel\" root), so it cannot be synced with Studio",
            loaded.project.file.display(),
            loaded.root.class_name
        );
    }
    Ok(())
}

fn pull(
    targets: &[String],
    project_args: &ProjectArgs,
    dry_run: bool,
    studio: &StudioArgs,
) -> Result<bool> {
    let loaded = load(project_args)?;
    require_place_project(&loaded)?;
    let Loaded {
        project,
        root,
        warnings,
    } = &loaded;

    let whole = |out: &mut Vec<PullTarget>| {
        for child in &root.children {
            out.push(PullTarget {
                path: vec![child.name.clone()],
                node: child.to_wire(&project.dir),
            });
        }
    };
    let mut pull_targets = Vec::new();
    let mut pulled: Vec<&Snap> = Vec::new();
    let mut full = targets.is_empty();
    if targets.is_empty() {
        whole(&mut pull_targets);
    }
    for arg in targets {
        let path = resolve::existing_target(root, project, arg)?;
        if path.is_empty() {
            full = true;
            whole(&mut pull_targets);
        } else {
            let snap = root.find(&path).expect("resolved targets exist");
            pulled.push(snap);
            pull_targets.push(PullTarget {
                path,
                node: snap.to_wire(&project.dir),
            });
        }
    }

    let git = git::info(&project.dir);
    let mut payload = Map::new();
    payload.insert("targets".into(), serde_json::to_value(&pull_targets)?);
    payload.insert("dryRun".into(), Value::Bool(dry_run));
    payload.insert("project".into(), Value::String(project.name.clone()));
    payload.insert(
        "source".into(),
        serde_json::to_value(sync::source_here(project, &git, "pull"))?,
    );

    let started = Instant::now();
    let mut previous: Option<SyncSource> = None;
    let Outcome { session, result } = bridge::run(
        &bridge_options(studio, Some(project)),
        "pull",
        payload,
        &mut |session| {
            previous = session.last_sync.clone();
            Ok(())
        },
        &mut |_, _| json!({ "ok": true }),
    )?;
    let result: PullResult =
        serde_json::from_value(result).context("the plugin sent an unexpected pull result")?;

    // Studio now holds these files: remember them for push and staleness checks.
    let mut record_warning = None;
    if result.ok && !dry_run {
        let mut baseline = Baseline::load(project, &git);
        if full {
            baseline.record_pull(project, &[root], true);
        } else {
            baseline.record_pull(project, &pulled, false);
        }
        if let Err(error) = baseline.save() {
            record_warning = Some(format!("could not save Wormhole's sync record: {error:#}"));
        }
    }
    let switched = previous
        .as_ref()
        .filter(|_| result.ok && !dry_run)
        .and_then(|source| sync::switch_message(source, project, &git));

    if studio.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "session": session,
                "result": result,
                "previousSync": previous,
                "projectWarnings": warnings,
            }))?
        );
        return Ok(result.ok);
    }
    // Non-fatal output goes to stdout: some shells (PowerShell 5.1 with 2>&1)
    // show anything on stderr as a failure. The exit code says whether it worked.
    if let Some(warning) = record_warning {
        println!("warning: {warning}");
    }

    for warning in warnings {
        println!("warning: {warning}");
    }
    if !result.ok {
        bail!(
            "Studio could not apply the pull: {}",
            result.error.unwrap_or_else(|| "unknown error".into())
        );
    }
    let verb = if dry_run {
        "Dry run: pulling"
    } else {
        "Pulled"
    };
    println!(
        "{verb} {} into {} ({:.1}s)",
        snapshot::file_name(&project.file),
        session.describe(),
        started.elapsed().as_secs_f32()
    );
    print_list(
        result
            .changes
            .iter()
            .map(|c| format!("{} {} ({})", c.kind, c.path, c.class_name)),
    );
    let would = if dry_run { "would be " } else { "" };
    println!(
        "  instances: {} {would}created, {} {would}updated, {} {would}removed, {} unchanged",
        result.created, result.updated, result.removed, result.unchanged
    );
    if let Some(message) = switched {
        println!("  {message}");
    }
    if !result.inaccessible.is_empty() {
        println!(
            "  note: skipped {} propert{} plugins can't set (rojo build applies them): {}",
            result.inaccessible.len(),
            if result.inaccessible.len() == 1 { "y" } else { "ies" },
            result.inaccessible.join(", ")
        );
    }
    for warning in &result.warnings {
        println!("warning: {warning}");
    }
    Ok(true)
}

fn push(
    targets: &[String],
    all: bool,
    project_args: &ProjectArgs,
    dry_run: bool,
    force: bool,
    verbose: bool,
    studio: &StudioArgs,
) -> Result<bool> {
    let loaded = load(project_args)?;
    require_place_project(&loaded)?;
    let Loaded {
        project,
        root,
        warnings,
    } = &loaded;

    let mut notes = Vec::new();
    let mut paths: Vec<Vec<String>> = Vec::new();
    if all {
        collect_path_mounts(root, &mut Vec::new(), &mut paths);
    }
    for arg in targets {
        let (path, note) = resolve::push_target(root, project, arg)?;
        notes.extend(note);
        paths.push(path);
    }
    if paths.is_empty() {
        bail!("nothing to push: name instances or files to push, or use --all");
    }
    // Drop duplicates and targets already covered by an ancestor target.
    paths.sort();
    paths.dedup();
    let all_paths = paths.clone();
    paths.retain(|path| {
        !all_paths
            .iter()
            .any(|other| other.len() < path.len() && path.starts_with(other))
    });

    let push_targets: Vec<PushTarget> = paths
        .iter()
        .map(|path| writer::push_target(path, root.find(path)))
        .collect();

    let mut payload = Map::new();
    payload.insert("targets".into(), serde_json::to_value(&push_targets)?);
    if dry_run {
        payload.insert("mappedRoots".into(), json!(mapped_roots(root)));
    }

    // Files are written as soon as Studio's export arrives. First a dry run finds
    // files that changed since Studio last got them (Studio's copy would be
    // older); unless --force, those stop the push before anything is written.
    // The reply tells the plugin the fingerprint of every model now on disk, so
    // later pulls can skip them, and that Studio now matches this project.
    let started = Instant::now();
    let git = git::info(&project.dir);
    let mut baseline = Baseline::load(project, &git);
    let mut writer = Writer::new(project, root, dry_run);
    let mut conflicts = Vec::new();
    let mut unmapped: (Vec<String>, u64) = (Vec::new(), 0);
    let mut failure: Option<anyhow::Error> = None;
    let outcome = bridge::run(
        &bridge_options(studio, Some(project)),
        "push",
        payload,
        &mut |session| match &session.last_sync {
            Some(source) if !force && !sync::same_project(source, project) => {
                Err(sync::other_project_error(source, project, &git))
            }
            _ => Ok(()),
        },
        &mut |_, body| {
            let result: PushResult = match serde_json::from_value(body.clone()) {
                Ok(result) => result,
                Err(error) => {
                    failure = Some(anyhow::anyhow!(
                        "the plugin sent an unexpected push result: {error}"
                    ));
                    return json!({ "ok": false });
                }
            };
            if !result.ok {
                failure = Some(anyhow::anyhow!(
                    "Studio could not export the instances: {}",
                    result
                        .error
                        .clone()
                        .unwrap_or_else(|| "unknown error".into())
                ));
                return json!({ "ok": false });
            }
            let apply = |writer: &mut Writer| {
                for target in &result.targets {
                    match (&target.node, &target.error) {
                        (_, Some(error)) => writer
                            .report
                            .errors
                            .push(format!("{}: {error}", display_path(&target.path))),
                        (Some(node), None) => writer.push(root, &target.path, node),
                        (None, None) if target.parent_exists => writer.delete(root, &target.path),
                        (None, None) => writer.report.errors.push(format!(
                            "{}: neither it nor its parent exists in Studio (pull first?)",
                            display_path(&target.path)
                        )),
                    }
                }
                writer
                    .report
                    .warnings
                    .extend(result.warnings.iter().cloned());
            };

            unmapped = (result.unmapped_scripts.clone(), result.unmapped_script_count);
            let mut preview = Writer::new(project, root, true);
            apply(&mut preview);
            conflicts = baseline.conflicts(project, &preview.report);
            if dry_run {
                writer = preview;
                return json!({ "ok": true });
            }
            if !conflicts.is_empty() && !force {
                failure = Some(sync::conflict_error(&conflicts));
                return json!({ "ok": false });
            }

            apply(&mut writer);
            let fingerprints: Vec<Value> = writer
                .report
                .model_fingerprints
                .iter()
                .map(|(path, fingerprint)| json!({ "path": path, "fingerprint": fingerprint }))
                .collect();
            json!({
                "ok": true,
                "modelFingerprints": fingerprints,
                "source": sync::source_here(project, &git, "push"),
            })
        },
    )?;
    if let Some(error) = failure {
        return Err(error);
    }
    let mut record_warning = None;
    if !dry_run {
        baseline.record_push(project, &writer.report);
        if let Err(error) = baseline.save() {
            record_warning = Some(format!("could not save Wormhole's sync record: {error:#}"));
        }
    }
    let session = outcome.session;
    let report = writer.report;
    let ok = report.errors.is_empty();

    if studio.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "session": session,
                "dryRun": dry_run,
                "report": report,
                "conflicts": conflicts,
                "unmappedScripts": unmapped.0,
                "unmappedScriptCount": unmapped.1,
                "notes": notes,
                "projectWarnings": warnings,
            }))?
        );
        return Ok(ok);
    }

    for warning in warnings {
        println!("warning: {warning}");
    }
    for note in &notes {
        println!("note: {note}");
    }
    let verb = if dry_run {
        "Dry run: pushing"
    } else {
        "Pushed"
    };
    let target_list: Vec<String> = paths.iter().map(|p| display_path(p)).collect();
    println!(
        "{verb} {} from {} ({:.1}s)",
        target_list.join(", "),
        session.describe(),
        started.elapsed().as_secs_f32()
    );
    print_list(
        report
            .added
            .iter()
            .map(|f| format!("A {f}"))
            .chain(report.modified.iter().map(|f| format!("M {f}")))
            .chain(report.deleted.iter().map(|f| format!("D {f}"))),
    );
    let would = if dry_run { "would be " } else { "" };
    println!(
        "  files: {} {would}added, {} {would}modified, {} {would}deleted, {} unchanged",
        report.added.len(),
        report.modified.len(),
        report.deleted.len(),
        report.unchanged
    );
    print_read_only(&report.read_only, verbose);
    if dry_run {
        print_unmapped(&unmapped.0, unmapped.1);
    }
    for warning in report.warnings.iter().chain(&record_warning) {
        println!("warning: {warning}");
    }
    if !conflicts.is_empty() {
        let what = if dry_run {
            "a real push would refuse (or need --force) because these changed since Studio last got them"
        } else {
            "--force overwrote files that changed since Studio last got them"
        };
        println!("warning: {what}:");
        for conflict in &conflicts {
            println!("  {} ({})", conflict.file, conflict.reason);
        }
    }
    for error in &report.errors {
        eprintln!("error: {error}");
    }
    Ok(ok)
}

/// Instance paths of the top-most project nodes backed by files.
fn mapped_roots(root: &Snap) -> Vec<Vec<String>> {
    let mut roots = Vec::new();
    collect_path_mounts(root, &mut Vec::new(), &mut roots);
    roots
}

/// Lists scripts that no mapped folder contains, which push and pull ignore.
fn print_unmapped(scripts: &[String], count: u64) {
    if count == 0 {
        println!("  no scripts outside the mapped folders");
        return;
    }
    let more = count.saturating_sub(scripts.len() as u64);
    let more = if more > 0 { format!(", and {more} more") } else { String::new() };
    println!(
        "  {count} script(s) outside the mapped folders (push and pull ignore them): {}{more}",
        scripts.join(", ")
    );
}

/// Summarizes instances push left alone because their files are read-only.
fn print_read_only(skipped: &[writer::ReadOnlySkip], verbose: bool) {
    let (matching, unchecked): (Vec<_>, Vec<_>) = skipped.iter().partition(|s| s.matches);
    let hint = if verbose { "" } else { " (--verbose lists them)" };
    if !matching.is_empty() {
        println!(
            "  {} data module(s) (.json/.toml) match their files and were left alone{hint}",
            matching.len()
        );
    }
    if !unchecked.is_empty() {
        println!(
            "  {} instance(s) from .model.json files or nested projects were left alone; push never writes those, so change them in their files{hint}",
            unchecked.len()
        );
    }
    if verbose {
        for skip in skipped {
            println!("    {} <- {}", skip.instance, skip.file);
        }
    }
}

/// The top-most project nodes that are backed by files.
fn collect_path_mounts(snap: &Snap, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    if snap.mount && !matches!(snap.backing, Backing::Virtual) {
        out.push(path.clone());
        return;
    }
    for child in &snap.children {
        path.push(child.name.clone());
        collect_path_mounts(child, path, out);
        path.pop();
    }
}

fn exec(code: &str, project_args: &ProjectArgs, studio: &StudioArgs) -> Result<bool> {
    let (source, chunk_name) = if code == "-" {
        let mut source = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut source)
            .context("reading code from stdin")?;
        (source, "exec".to_string())
    } else if Path::new(code).is_file() {
        let source = std::fs::read_to_string(code).with_context(|| format!("reading {code}"))?;
        (source, snapshot::file_name(Path::new(code)))
    } else {
        (code.to_string(), "exec".to_string())
    };
    let source = source.replace("\r\n", "\n");

    // The plugin stops the code a little before the CLI would give up waiting.
    let limit = studio.timeout.saturating_sub(2).max(1);
    let mut payload = Map::new();
    payload.insert("code".into(), Value::String(source));
    payload.insert("chunkName".into(), Value::String(format!("={chunk_name}")));
    payload.insert("timeout".into(), json!(limit));

    let loaded = load(project_args).ok();
    let project = loaded.as_ref().map(|loaded| &loaded.project);
    let Outcome { session, result } = bridge::run(
        &bridge_options(studio, project),
        "exec",
        payload,
        &mut |_| Ok(()),
        &mut |_, _| json!({ "ok": true }),
    )?;
    let result: ExecResult =
        serde_json::from_value(result).context("the plugin sent an unexpected exec result")?;

    // Warn when Studio isn't running this directory's current code.
    let notes = match &loaded {
        Some(loaded) => {
            let git = git::info(&loaded.project.dir);
            let freshness = sync::freshness(
                &loaded.project,
                &loaded.root,
                &git,
                session.last_sync.as_ref(),
            );
            sync::staleness_notes(&freshness, &loaded.project)
        }
        None => Vec::new(),
    };

    if studio.json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({ "session": session, "result": result, "notes": notes })
            )?
        );
        return Ok(result.ok);
    }
    let print_notes = || {
        if let Some((first, rest)) = notes.split_first() {
            println!("note: {first}");
            for line in rest {
                println!("{line}");
            }
        }
    };

    for line in &result.output {
        match line.kind.as_str() {
            "warning" => println!("warning: {}", line.text),
            "error" => println!("error: {}", line.text),
            _ => println!("{}", line.text),
        }
    }
    for value in &result.returns {
        println!("-> {value}");
    }
    if result.truncated {
        println!("note: output was cut off; print less or write results to a file");
    }
    print_notes();
    if !result.ok {
        eprintln!(
            "error: {}",
            result.error.as_deref().unwrap_or("the code failed")
        );
    }
    Ok(result.ok)
}

fn status(project_args: &ProjectArgs, studio: &StudioArgs) -> Result<bool> {
    let loaded = load(project_args).ok();
    let project = loaded.as_ref().map(|loaded| &loaded.project);
    let started = Instant::now();
    let mut payload = Map::new();
    if let Some(loaded) = &loaded {
        payload.insert("mappedRoots".into(), json!(mapped_roots(&loaded.root)));
    }
    let Outcome { session, result } = bridge::run(
        &bridge_options(studio, project),
        "ping",
        payload,
        &mut |_| Ok(()),
        &mut |_, _| json!({ "ok": true }),
    )?;
    let result: PingResult = serde_json::from_value(result).unwrap_or_default();
    let elapsed = started.elapsed().as_secs_f32();

    let here = loaded.as_ref().map(|loaded| {
        let git = git::info(&loaded.project.dir);
        let freshness = sync::freshness(
            &loaded.project,
            &loaded.root,
            &git,
            session.last_sync.as_ref(),
        );
        (loaded, git, freshness)
    });

    if studio.json {
        let (project_json, drift) = match &here {
            Some((loaded, git, freshness)) => (
                json!({
                    "file": loaded.project.file,
                    "branch": git.branch,
                    "commit": git.commit,
                }),
                match freshness {
                    sync::Freshness::ThisProject(_, drift) => serde_json::to_value(drift)?,
                    _ => Value::Null,
                },
            ),
            None => (Value::Null, Value::Null),
        };
        let holds_this_project = here
            .as_ref()
            .map(|(_, _, freshness)| matches!(freshness, sync::Freshness::ThisProject(..)));
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "session": session,
                "result": result,
                "project": project_json,
                "studioHoldsThisProject": holds_this_project,
                "drift": drift,
                "unmappedScripts": result.unmapped_scripts,
                "unmappedScriptCount": result.unmapped_script_count,
            }))?
        );
        return Ok(true);
    }

    println!("Connected to {} in {elapsed:.1}s", session.describe());
    println!(
        "  plugin v{} (protocol {}), CLI v{}",
        session.plugin_version,
        session.protocol,
        env!("CARGO_PKG_VERSION")
    );
    if let Some(version) = result.studio_version {
        println!("  Studio {version}");
    }
    let Some((loaded, git, freshness)) = here else {
        if let Some(source) = &session.last_sync {
            println!("  Studio holds {}", sync::describe_source(source, None));
        }
        return Ok(true);
    };
    let branch = git::describe(git.branch.as_deref(), git.commit.as_deref());
    println!(
        "  project {}{}",
        loaded.project.file.display(),
        if branch.is_empty() {
            String::new()
        } else {
            format!(" ({branch})")
        }
    );
    match &freshness {
        sync::Freshness::Unknown => println!(
            "  Studio holds: unknown (nothing synced since Studio started); run `wormhole pull` before relying on it"
        ),
        sync::Freshness::OtherProject(source) => println!(
            "  Studio holds: {}\n  Run `wormhole pull` here to switch Studio to this project.",
            sync::describe_source(source, Some(&loaded.project))
        ),
        sync::Freshness::ThisProject(source, drift) => {
            println!(
                "  Studio holds: {}",
                sync::describe_source(source, Some(&loaded.project))
            );
            if drift.never_synced || drift.is_empty() {
                println!("  In sync: no files changed since Studio last got them");
            } else {
                println!(
                    "  {} file(s) changed since Studio last got them; run `wormhole pull`:",
                    drift.count()
                );
                for line in drift.sample(10) {
                    println!("    {line}");
                }
            }
        }
    }
    print_unmapped(&result.unmapped_scripts, result.unmapped_script_count);
    Ok(true)
}

fn map(targets: &[String], project_args: &ProjectArgs, as_json: bool) -> Result<bool> {
    let Loaded {
        project,
        root,
        warnings,
    } = load(project_args)?;
    for warning in &warnings {
        eprintln!("warning: {warning}");
    }
    let rel = |path: &Path| {
        path.strip_prefix(&project.dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let describe = |path: &[String], snap: &Snap| {
        let files: Vec<String> = snap.backing.all_paths().into_iter().map(&rel).collect();
        json!({ "instance": display_path(path), "className": snap.class_name, "files": files })
    };

    let mut entries = Vec::new();
    if targets.is_empty() {
        root.walk(&mut Vec::new(), &mut |path, snap| {
            if snap.mount && !matches!(snap.backing, Backing::Virtual) {
                entries.push(describe(path, snap));
            }
        });
    } else {
        for arg in targets {
            let path = resolve::existing_target(&root, &project, arg)?;
            entries.push(describe(&path, root.find(&path).expect("resolved")));
        }
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&entries)?);
    } else {
        for entry in &entries {
            let files: Vec<&str> = entry["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            println!(
                "{} ({}) <- {}",
                entry["instance"].as_str().unwrap_or_default(),
                entry["className"].as_str().unwrap_or_default(),
                if files.is_empty() {
                    "(project file only)".to_string()
                } else {
                    files.join(", ")
                }
            );
        }
    }
    Ok(true)
}

fn sourcemap(
    project_args: &ProjectArgs,
    output: Option<PathBuf>,
    include_non_scripts: bool,
) -> Result<bool> {
    let Loaded {
        project,
        root,
        warnings,
    } = load(project_args)?;
    for warning in &warnings {
        eprintln!("warning: {warning}");
    }
    let cwd = std::env::current_dir()?;
    let rel = |path: &Path| {
        path.strip_prefix(&cwd)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };

    fn node(snap: &Snap, include_all: bool, rel: &dyn Fn(&Path) -> String) -> Option<Value> {
        let children: Vec<Value> = snap
            .children
            .iter()
            .filter_map(|c| node(c, include_all, rel))
            .collect();
        if !include_all && !snapshot::is_script_class(&snap.class_name) && children.is_empty() {
            return None;
        }
        let mut object = Map::new();
        object.insert("name".into(), Value::String(snap.name.clone()));
        object.insert("className".into(), Value::String(snap.class_name.clone()));
        let files: Vec<Value> = match &snap.backing {
            Backing::Dir { init, meta, .. } => init
                .iter()
                .chain(meta.iter())
                .map(|p| Value::String(rel(p)))
                .collect(),
            other => other
                .all_paths()
                .into_iter()
                .map(|p| Value::String(rel(p)))
                .collect(),
        };
        if !files.is_empty() {
            object.insert("filePaths".into(), Value::Array(files));
        }
        if !children.is_empty() {
            object.insert("children".into(), Value::Array(children));
        }
        Some(Value::Object(object))
    }

    let mut map = node(&root, include_non_scripts, &rel)
        .unwrap_or_else(|| json!({ "name": root.name, "className": root.class_name }));
    if let Value::Object(object) = &mut map {
        object.insert("filePaths".into(), json!([rel(&project.file)]));
    }
    let text = serde_json::to_string(&map)?;
    match output {
        Some(output) => std::fs::write(&output, text)
            .with_context(|| format!("writing {}", output.display()))?,
        None => println!("{text}"),
    }
    Ok(true)
}

fn print_list(lines: impl Iterator<Item = String>) {
    const LIMIT: usize = 40;
    let lines: Vec<String> = lines.collect();
    for line in lines.iter().take(LIMIT) {
        println!("  {line}");
    }
    if lines.len() > LIMIT {
        println!(
            "  ... and {} more (use --json for the full list)",
            lines.len() - LIMIT
        );
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    #[test]
    fn agents_guide_mentions_every_command() {
        for command in super::Cli::command().get_subcommands() {
            let name = command.get_name();
            if name == "help" {
                continue;
            }
            assert!(
                super::AGENTS_GUIDE.contains(&format!("wormhole {name}")),
                "AGENTS.md never mentions `wormhole {name}`"
            );
        }
    }
}
