//! Types exchanged with the Studio plugin over HTTP (JSON bodies).
//!
//! Every exchange is started by the plugin:
//!
//! 1. `POST /wormhole/poll` with a [`SessionInfo`] body. The response is
//!    `{"command": null}` or `{"command": {...}}`.
//! 2. After running a command the plugin sends `POST /wormhole/result`
//!    with `{"id": <command id>, ...}`.
//!
//! The CLI only listens while a command is in flight, so when no command is
//! running nothing is listening and the plugin's polls fail fast.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// Bumped whenever the CLI and plugin stop understanding each other.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default port the plugin polls. Rojo uses 34872; we stay clear of the
/// range people typically hand out to multiple Rojo servers.
pub const DEFAULT_PORT: u16 = 34880;

/// One instance, as sent to or received from Studio.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireNode {
    pub name: String,
    pub class_name: String,
    /// `Source` of a LuaSourceContainer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Property values in Rojo's JSON property format (implicit or explicit).
    #[serde(
        default,
        skip_serializing_if = "Map::is_empty",
        deserialize_with = "lenient_map"
    )]
    pub properties: Map<String, Value>,
    /// Attribute values in Rojo's JSON property format.
    #[serde(
        default,
        skip_serializing_if = "Map::is_empty",
        deserialize_with = "lenient_map"
    )]
    pub attributes: Map<String, Value>,
    /// CollectionService tags.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub tags: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub children: Vec<WireNode>,
    /// Base64 `.rbxm` content. When set, the node is opaque: the model holds
    /// the instance and its whole subtree, and `children` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Hash of the model bytes so the plugin can skip unchanged models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_hash: Option<String>,
    /// When false, Studio children that are not in `children` are destroyed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ignore_unknown_instances: bool,
    /// Repo-relative file that defines this instance (informational).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Push only: a child of a project container that the project does not
    /// map. Only its name and class are sent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stub: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Luau encoders cannot tell an empty array from an empty object.
fn lenient_vec<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::Array(items) => items
            .into_iter()
            .map(|item| serde_json::from_value(item).map_err(serde::de::Error::custom))
            .collect(),
        Value::Object(map) if map.is_empty() => Ok(Vec::new()),
        Value::Null => Ok(Vec::new()),
        other => Err(serde::de::Error::custom(format!(
            "expected an array, got {other}"
        ))),
    }
}

/// Roblox's `JSONEncode` turns empty tables into `[]`, so accept that for maps.
fn lenient_map<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Map<String, Value>, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::Object(map) => Ok(map),
        Value::Array(items) if items.is_empty() => Ok(Map::new()),
        Value::Null => Ok(Map::new()),
        other => Err(serde::de::Error::custom(format!(
            "expected an object, got {other}"
        ))),
    }
}

/// Sent by the plugin with every poll.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionInfo {
    pub session_id: String,
    pub place_id: u64,
    pub game_id: u64,
    pub place_name: String,
    pub plugin_version: String,
    pub protocol: u32,
    /// What Studio's content was last synced with. None until the first
    /// pull or push since the plugin started (it is kept in memory only).
    pub last_sync: Option<SyncSource>,
}

/// The project (and git state) a pull or push synced Studio with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncSource {
    /// Absolute path of the project file.
    pub project: String,
    pub branch: Option<String>,
    pub commit: Option<String>,
    /// "pull" or "push".
    pub kind: String,
    /// Unix time in seconds.
    pub at: u64,
}

impl SessionInfo {
    pub fn describe(&self) -> String {
        if self.place_name.is_empty() {
            // The name isn't known yet (or the place has none): show the id only.
            return if self.place_id == 0 {
                format!(
                    "an unpublished place (session {})",
                    short_id(&self.session_id)
                )
            } else {
                format!(
                    "placeId {} (session {})",
                    self.place_id,
                    short_id(&self.session_id)
                )
            };
        }
        let name = &self.place_name;
        if self.place_id == 0 {
            format!(
                "\"{name}\" (unpublished place, session {})",
                short_id(&self.session_id)
            )
        } else {
            format!(
                "\"{name}\" (placeId {}, session {})",
                self.place_id,
                short_id(&self.session_id)
            )
        }
    }
}

pub fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// A DataModel path such as `["ReplicatedStorage", "Shared", "Util"]`.
pub type InstancePath = Vec<String>;

pub fn display_path(path: &[String]) -> String {
    if path.is_empty() {
        "game".to_string()
    } else {
        path.join("/")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullTarget {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub path: InstancePath,
    pub node: WireNode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushTarget {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub path: InstancePath,
    /// Descendant paths (relative to `path`) that are stored as directories
    /// even though their class is not a script or Folder. The plugin must
    /// send these as structured nodes rather than as an opaque model.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub expand: Vec<InstancePath>,
    /// Project containers (relative to `path`) with no files of their own.
    /// Their children not listed in `mapped` are sent as stubs.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub containers: Vec<InstancePath>,
    /// Children of `containers` that the project maps to files.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub mapped: Vec<InstancePath>,
}

/// Result of a pull, as reported by the plugin.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PullResult {
    pub ok: bool,
    pub error: Option<String>,
    pub created: u64,
    pub updated: u64,
    pub removed: u64,
    pub unchanged: u64,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub changes: Vec<Change>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub warnings: Vec<String>,
    /// Properties from the project that Studio doesn't let plugins set
    /// ("Lighting.Technology"), reported once instead of as warnings.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub inaccessible: Vec<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Change {
    /// "+", "~" or "-".
    pub kind: String,
    pub path: String,
    pub class_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PushResult {
    pub ok: bool,
    pub error: Option<String>,
    /// Scripts outside every mapped folder (asked for on dry runs).
    #[serde(default, deserialize_with = "lenient_vec")]
    pub unmapped_scripts: Vec<String>,
    pub unmapped_script_count: u64,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub targets: Vec<PushedTarget>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PushedTarget {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub path: InstancePath,
    /// None when the instance does not exist in Studio.
    pub node: Option<WireNode>,
    /// Whether the target's parent exists in Studio (meaningful when `node` is None).
    pub parent_exists: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PingResult {
    pub ok: bool,
    pub error: Option<String>,
    pub studio_version: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub unmapped_scripts: Vec<String>,
    pub unmapped_script_count: u64,
}

/// Result of `exec`, as reported by the plugin.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExecResult {
    pub ok: bool,
    pub error: Option<String>,
    /// Everything Studio's output received while the code ran.
    #[serde(deserialize_with = "lenient_vec")]
    pub output: Vec<OutputLine>,
    /// The values the code returned, formatted for display.
    #[serde(deserialize_with = "lenient_vec")]
    pub returns: Vec<String>,
    /// True when output was cut off at the plugin's limit.
    pub truncated: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OutputLine {
    /// "output", "info", "warning" or "error".
    pub kind: String,
    pub text: String,
}

/// 32-bit FNV-1a plus length, used to fingerprint model blobs (not security
/// sensitive). The plugin only compares these, it never computes them.
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x01000193);
    }
    format!("{hash:08x}-{}", bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_places_without_guessing_names() {
        let mut session = SessionInfo {
            session_id: "abcdef123456".into(),
            place_id: 97072236148332,
            ..SessionInfo::default()
        };
        assert_eq!(
            session.describe(),
            "placeId 97072236148332 (session abcdef12)"
        );
        session.place_name = "CW - Stratiz".into();
        assert_eq!(
            session.describe(),
            "\"CW - Stratiz\" (placeId 97072236148332, session abcdef12)"
        );
        session.place_id = 0;
        session.place_name.clear();
        assert_eq!(
            session.describe(),
            "an unpublished place (session abcdef12)"
        );
    }

    #[test]
    fn fingerprint_matches_reference() {
        // FNV-1a 32 of "a" is 0xe40c292c.
        assert_eq!(fingerprint(b"a"), "e40c292c-1");
    }

    #[test]
    fn empty_array_is_an_empty_map() {
        let node: WireNode = serde_json::from_str(
            r#"{"name":"A","className":"Folder","properties":[],"attributes":{},"children":[]}"#,
        )
        .unwrap();
        assert!(node.properties.is_empty());
        assert!(node.children.is_empty());
    }
}
