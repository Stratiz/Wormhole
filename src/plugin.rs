//! The Studio plugin, built from `plugin/` by build.rs and embedded in the binary.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

pub const PLUGIN_FILE_NAME: &str = "Wormhole.rbxm";

pub static PLUGIN_RBXM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Wormhole.rbxm"));

/// Studio's local plugins folder.
pub fn plugins_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("WORMHOLE_PLUGINS_DIR") {
        return Ok(PathBuf::from(dir));
    }
    if cfg!(target_os = "windows") {
        let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
        return Ok(Path::new(&local).join("Roblox").join("Plugins"));
    }
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").context("HOME is not set")?;
        return Ok(Path::new(&home)
            .join("Documents")
            .join("Roblox")
            .join("Plugins"));
    }
    if let Some(dir) = wsl_plugins_dir() {
        return Ok(dir);
    }
    bail!(
        "could not find Roblox Studio's plugins folder on this system; pass --dir or set WORMHOLE_PLUGINS_DIR"
    )
}

/// Under WSL, Studio runs on the Windows side.
fn wsl_plugins_dir() -> Option<PathBuf> {
    let version = std::fs::read_to_string("/proc/version").ok()?;
    if !version.to_lowercase().contains("microsoft") {
        return None;
    }
    let output = Command::new("cmd.exe")
        .args(["/C", "echo %LOCALAPPDATA%"])
        .output()
        .ok()?;
    let windows_path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if windows_path.is_empty() || windows_path.contains('%') {
        return None;
    }
    let output = Command::new("wslpath")
        .args(["-u", &windows_path])
        .output()
        .ok()?;
    let unix_path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if unix_path.is_empty() {
        return None;
    }
    Some(Path::new(&unix_path).join("Roblox").join("Plugins"))
}

/// Writes the plugin into Studio's plugins folder (or `dir`). Returns the file written.
pub fn install(dir: Option<&Path>) -> Result<PathBuf> {
    let dir = match dir {
        Some(dir) => dir.to_path_buf(),
        None => plugins_dir()?,
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = dir.join(PLUGIN_FILE_NAME);
    if std::fs::read(&file).is_ok_and(|current| current == PLUGIN_RBXM) {
        return Ok(file);
    }
    std::fs::write(&file, PLUGIN_RBXM).with_context(|| format!("writing {}", file.display()))?;
    Ok(file)
}
