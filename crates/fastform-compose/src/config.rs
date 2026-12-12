//! `config.toml`: the application config and its resolved form.
//!
//! The human edits [`Config`]; the host hashes [`ResolvedConfig`], because the
//! hash must describe the effective set, not the bytes on disk. Resolution
//! currently materializes defaults and sorts plugins; preset expansion needs
//! the plugin registry and arrives with it.
//!
//! # `config_hash` encoding
//!
//! `config_hash` is BLAKE3 over a canonical, length-prefixed encoding. The
//! encoding is stable and independent of TOML formatting, comments and plugin
//! order:
//!
//! - The stream starts with the domain separator `b"fastform/config/v1\0"`.
//! - Unsigned integers and lengths are 8-byte big-endian.
//! - Strings are their byte length followed by UTF-8 bytes.
//! - Booleans are one byte, `0` or `1`.
//! - `Option<T>` is a presence byte followed by the value when present.
//! - Sequences are a count followed by their items.
//! - Maps are a count followed by key/value pairs sorted by key.
//! - JSON values (plugin settings) carry a one-byte tag: `0` null, `1` bool,
//!   `2` signed integer, `3` unsigned integer, `4` float, `5` string, `6`
//!   array, `7` object. Floats are normalized (`-0.0` becomes `0.0`, every NaN
//!   becomes the canonical NaN) and stored as IEEE-754 bits.
//!
//! When `fastform-api` exposes canonical CBOR, this encoding can be replaced
//! by `BLAKE3(canonical_cbor(ResolvedConfig))` with the same guarantees; the
//! domain separator keeps the two hashes apart.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hex;

/// The editable application config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Config format version.
    pub config_version: u32,
    /// Host API level the config targets.
    pub host_api: u32,
    /// Active profile.
    pub profile: Profile,
    /// Where plugins come from.
    pub sources: Sources,
    /// Configured plugins, in initialization order.
    #[serde(rename = "plugin")]
    pub plugins: Vec<PluginEntry>,
    /// Safety limits.
    pub safety: Safety,
    /// Named plugin sets, including the user-defined ones.
    #[serde(default)]
    pub preset: BTreeMap<String, Preset>,
}

/// The user-visible profile selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Profile name.
    pub name: String,
    /// Preset name; empty means `full`.
    #[serde(default)]
    pub preset: String,
}

/// Plugin sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sources {
    /// Signed channel index URL.
    pub channel: String,
}

/// One `[[plugin]]` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginEntry {
    /// Plugin id.
    pub id: String,
    /// Source selector such as `builtin`, `channel:stable` or `local:./x`.
    pub source: String,
    /// Exact version, when the source does not pin one.
    #[serde(default)]
    pub version: Option<String>,
    /// Whether the plugin activates; disabled plugins stay in the lock.
    pub enabled: bool,
    /// Plugin settings, validated by the plugin's own parameter schema.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
}

/// Safety limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Safety {
    /// Maximum activations per hour.
    pub max_activations_per_hour: u32,
    /// Whether a crash rolls the generation back automatically.
    pub auto_rollback_on_crash: bool,
    /// Network policy when a plugin has no explicit allowlist.
    pub network_default: NetworkDefault,
}

/// Default network policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NetworkDefault {
    /// Allow.
    Allow,
    /// Deny.
    Deny,
}

/// A named plugin set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    /// Plugins added by the preset.
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Parent preset; exactly one level, built-in names allowed.
    #[serde(default)]
    pub extends: Option<String>,
    /// Plugins disabled by the preset; their position is preserved.
    #[serde(default)]
    pub disable: Vec<String>,
    /// Plugins replaced in place.
    #[serde(default)]
    pub set: BTreeMap<String, String>,
}

/// The effective config that `config_hash` describes.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedConfig {
    /// Config format version.
    pub config_version: u32,
    /// Host API level.
    pub host_api: u32,
    /// Profile with the preset default materialized.
    pub profile: ResolvedProfile,
    /// Plugin sources.
    pub sources: Sources,
    /// Plugins sorted by `(id, version, source)`.
    pub plugins: Vec<ResolvedPlugin>,
    /// Safety limits.
    pub safety: Safety,
    /// Presets sorted by name.
    pub presets: BTreeMap<String, Preset>,
}

/// The profile part of [`ResolvedConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProfile {
    /// Profile name.
    pub name: String,
    /// Effective preset name; never empty.
    pub preset: String,
}

/// One plugin in [`ResolvedConfig`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPlugin {
    /// Plugin id.
    pub id: String,
    /// Source selector.
    pub source: String,
    /// Exact version, when specified.
    pub version: Option<String>,
    /// Whether the plugin activates.
    pub enabled: bool,
    /// Plugin settings.
    pub settings: BTreeMap<String, serde_json::Value>,
}

impl Config {
    /// Materializes defaults and sorts the parts that have no meaningful
    /// order.
    #[must_use]
    pub fn resolve(self) -> ResolvedConfig {
        let preset = if self.profile.preset.trim().is_empty() {
            "full".to_owned()
        } else {
            self.profile.preset.trim().to_owned()
        };
        let mut plugins: Vec<ResolvedPlugin> = self
            .plugins
            .into_iter()
            .map(|plugin| ResolvedPlugin {
                id: plugin.id,
                source: plugin.source,
                version: plugin.version,
                enabled: plugin.enabled,
                settings: plugin.settings,
            })
            .collect();
        plugins.sort_by(|left, right| {
            left.id
                .cmp(&right.id)
                .then_with(|| left.version.cmp(&right.version))
                .then_with(|| left.source.cmp(&right.source))
        });
        ResolvedConfig {
            config_version: self.config_version,
            host_api: self.host_api,
            profile: ResolvedProfile {
                name: self.profile.name,
                preset,
            },
            sources: self.sources,
            plugins,
            safety: self.safety,
            presets: self.preset,
        }
    }
}

/// Parses `config.toml` and resolves it.
///
/// # Errors
///
/// Returns the TOML error for an unknown field, a wrong type or malformed
/// syntax.
pub fn resolve_config(text: &str) -> Result<ResolvedConfig, toml::de::Error> {
    let config: Config = toml::from_str(text)?;
    Ok(config.resolve())
}

/// BLAKE3 over the canonical encoding documented at the module level.
#[must_use]
pub fn config_hash(config: &ResolvedConfig) -> [u8; 32] {
    let mut out = Vec::new();
    out.extend_from_slice(b"fastform/config/v1\0");
    put_u64(&mut out, u64::from(config.config_version));
    put_u64(&mut out, u64::from(config.host_api));
    put_str(&mut out, &config.profile.name);
    put_str(&mut out, &config.profile.preset);
    put_str(&mut out, &config.sources.channel);

    put_u64(&mut out, usize_to_u64(config.plugins.len()));
    for plugin in &config.plugins {
        put_str(&mut out, &plugin.id);
        put_str(&mut out, &plugin.source);
        put_option(&mut out, plugin.version.as_deref(), put_str);
        put_bool(&mut out, plugin.enabled);
        put_map(&mut out, &plugin.settings);
    }

    put_u64(&mut out, u64::from(config.safety.max_activations_per_hour));
    put_bool(&mut out, config.safety.auto_rollback_on_crash);
    put_str(
        &mut out,
        match config.safety.network_default {
            NetworkDefault::Allow => "allow",
            NetworkDefault::Deny => "deny",
        },
    );

    put_u64(&mut out, usize_to_u64(config.presets.len()));
    for (name, preset) in &config.presets {
        put_str(&mut out, name);
        put_u64(&mut out, usize_to_u64(preset.plugins.len()));
        for plugin in &preset.plugins {
            put_str(&mut out, plugin);
        }
        put_option(&mut out, preset.extends.as_deref(), put_str);
        put_u64(&mut out, usize_to_u64(preset.disable.len()));
        for plugin in &preset.disable {
            put_str(&mut out, plugin);
        }
        put_u64(&mut out, usize_to_u64(preset.set.len()));
        for (from, to) in &preset.set {
            put_str(&mut out, from);
            put_str(&mut out, to);
        }
    }

    *blake3::hash(&out).as_bytes()
}

/// `config_hash` in the `blake3:<hex>` form used by `fastform.lock`.
#[must_use]
pub fn config_hash_string(config: &ResolvedConfig) -> String {
    format!("blake3:{}", hex(&config_hash(config)))
}

/// Writes an unsigned integer as 8 big-endian bytes.
fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// Writes a length-prefixed string.
fn put_str(out: &mut Vec<u8>, value: &str) {
    put_u64(out, usize_to_u64(value.len()));
    out.extend_from_slice(value.as_bytes());
}

/// Writes a one-byte boolean.
fn put_bool(out: &mut Vec<u8>, value: bool) {
    out.push(u8::from(value));
}

/// Writes an optional value as a presence byte plus the value.
fn put_option<T>(out: &mut Vec<u8>, value: Option<T>, write: fn(&mut Vec<u8>, T)) {
    match value {
        Some(value) => {
            out.push(1);
            write(out, value);
        }
        None => out.push(0),
    }
}

/// Writes a map as a count plus sorted key/value pairs.
fn put_map(out: &mut Vec<u8>, map: &BTreeMap<String, serde_json::Value>) {
    put_u64(out, usize_to_u64(map.len()));
    for (key, value) in map {
        put_str(out, key);
        put_json(out, value);
    }
}

/// Writes a JSON value with a one-byte type tag.
fn put_json(out: &mut Vec<u8>, value: &serde_json::Value) {
    match value {
        serde_json::Value::Null => out.push(0),
        serde_json::Value::Bool(flag) => {
            out.push(1);
            put_bool(out, *flag);
        }
        serde_json::Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                out.push(2);
                out.extend_from_slice(&value.to_be_bytes());
            } else if let Some(value) = number.as_u64() {
                out.push(3);
                put_u64(out, value);
            } else {
                out.push(4);
                let value = number.as_f64().unwrap_or(0.0);
                let value = if value.is_nan() {
                    f64::NAN
                } else {
                    value + 0.0
                };
                out.extend_from_slice(&value.to_bits().to_be_bytes());
            }
        }
        serde_json::Value::String(text) => {
            out.push(5);
            put_str(out, text);
        }
        serde_json::Value::Array(items) => {
            out.push(6);
            put_u64(out, usize_to_u64(items.len()));
            for item in items {
                put_json(out, item);
            }
        }
        serde_json::Value::Object(object) => {
            out.push(7);
            put_u64(out, usize_to_u64(object.len()));
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort();
            for key in keys {
                put_str(out, key);
                if let Some(value) = object.get(key) {
                    put_json(out, value);
                }
            }
        }
    }
}

/// `usize` to `u64`; every platform the host targets has a 64-bit `usize`.
fn usize_to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}
