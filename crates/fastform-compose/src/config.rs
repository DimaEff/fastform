//! `config.toml`: the application config and its resolved form.
//!
//! The human edits [`Config`]; the host hashes [`ResolvedConfig`], because the
//! hash must describe the effective set, not the bytes on disk. Resolution
//! materializes defaults and checks registry-independent rules. Preset
//! expansion that needs the plugin registry arrives with it.
//!
//! # `config_hash` encoding
//!
//! `config_hash` is `BLAKE3(canonical_cbor(ResolvedConfig))`, as fixed by
//! `design/45 §9`. [`ResolvedConfig`] keeps the `[[plugin]]` order because it
//! is initialization order; its `Serialize` implementation sorts plugins by
//! `(id, version, source)` only for the hash. Presets are a [`BTreeMap`], and
//! canonical CBOR sorts map keys, so TOML formatting, comments and plugin
//! order cannot change the hash.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use schemars::JsonSchema;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use crate::capabilities::HostFeature;
use crate::hex;

/// Built-in presets defined by the host; they are not editable.
pub const BUILTIN_PRESETS: [&str; 3] = ["full", "minimal", "read-only"];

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
///
/// `plugins` stays in initialization order. The `Serialize` implementation
/// sorts a borrowed view only for hashing.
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
    /// Plugins in initialization order.
    pub plugins: Vec<ResolvedPlugin>,
    /// Safety limits.
    pub safety: Safety,
    /// Presets sorted by name.
    pub presets: BTreeMap<String, Preset>,
}

/// The profile part of [`ResolvedConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedProfile {
    /// Profile name.
    pub name: String,
    /// Effective preset name; never empty.
    pub preset: String,
}

/// One plugin in [`ResolvedConfig`].
#[derive(Debug, Clone, PartialEq, Serialize)]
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
    /// Host features required by the resolved plugin manifest (schema 2).
    ///
    /// Empty for schema-1 manifests and omitted from canonical CBOR, so the
    /// historical `config_hash` vector is unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_requirements: Vec<HostFeature>,
}

/// A config that cannot be loaded.
#[derive(Debug)]
pub enum ConfigError {
    /// Malformed TOML or an unknown field.
    Toml(toml::de::Error),
    /// A registry-independent rule failed.
    Rule {
        /// Stable rule name used by tests and diagnostics.
        rule: &'static str,
        /// Human-readable explanation.
        message: String,
    },
}

impl ConfigError {
    /// Builds a rule violation.
    fn rule(rule: &'static str, message: impl Into<String>) -> Self {
        Self::Rule {
            rule,
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toml(error) => write!(formatter, "{error}"),
            Self::Rule { rule, message } => write!(formatter, "{rule}: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Toml(error) => Some(error),
            Self::Rule { .. } => None,
        }
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(error: toml::de::Error) -> Self {
        Self::Toml(error)
    }
}

impl Config {
    /// Checks the rules that need no plugin registry.
    ///
    /// # Errors
    ///
    /// Rejects a duplicate plugin id, an unknown profile preset, a preset
    /// `extends` that is missing, deeper than one level or cyclic, and a
    /// `set` target that is not part of the effective plugin list.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_plugins()?;
        self.validate_profile_preset()?;
        self.validate_presets()
    }

    /// Materializes defaults; `[[plugin]]` order is preserved.
    #[must_use]
    pub fn resolve(self) -> ResolvedConfig {
        let preset = if self.profile.preset.trim().is_empty() {
            "full".to_owned()
        } else {
            self.profile.preset.trim().to_owned()
        };
        ResolvedConfig {
            config_version: self.config_version,
            host_api: self.host_api,
            profile: ResolvedProfile {
                name: self.profile.name,
                preset,
            },
            sources: self.sources,
            plugins: self
                .plugins
                .into_iter()
                .map(|plugin| ResolvedPlugin {
                    id: plugin.id,
                    source: plugin.source,
                    version: plugin.version,
                    enabled: plugin.enabled,
                    settings: plugin.settings,
                    host_requirements: Vec::new(),
                })
                .collect(),
            safety: self.safety,
            presets: self.preset,
        }
    }

    /// Rejects two entries with the same id, whatever their versions.
    fn validate_plugins(&self) -> Result<(), ConfigError> {
        let mut seen = BTreeSet::new();
        for plugin in &self.plugins {
            if !seen.insert(plugin.id.as_str()) {
                return Err(ConfigError::rule(
                    "duplicate-plugin",
                    format!("plugin `{}` appears more than once", plugin.id),
                ));
            }
        }
        Ok(())
    }

    /// Rejects a profile preset that neither the host nor the file defines.
    fn validate_profile_preset(&self) -> Result<(), ConfigError> {
        let preset = if self.profile.preset.trim().is_empty() {
            "full"
        } else {
            self.profile.preset.trim()
        };
        if is_builtin_preset(preset) || self.preset.contains_key(preset) {
            Ok(())
        } else {
            Err(ConfigError::rule(
                "unknown-preset",
                format!("profile preset `{preset}` is not defined"),
            ))
        }
    }

    /// Rejects a broken preset graph and a `set` target outside the set.
    fn validate_presets(&self) -> Result<(), ConfigError> {
        for (name, preset) in &self.preset {
            if let Some(parent) = preset.extends.as_deref() {
                if parent == name {
                    return Err(ConfigError::rule(
                        "preset-cycle",
                        format!("preset `{name}` extends itself"),
                    ));
                }
                // A user preset shadows a built-in of the same name, so the
                // file's definition wins for depth and cycle checks.
                if let Some(parent_preset) = self.preset.get(parent) {
                    if parent_preset.extends.is_some() {
                        return Err(ConfigError::rule(
                            "preset-depth",
                            format!(
                                "preset `{name}` extends `{parent}`, which already extends a preset"
                            ),
                        ));
                    }
                } else if !is_builtin_preset(parent) {
                    return Err(ConfigError::rule(
                        "preset-parent-missing",
                        format!("preset `{name}` extends unknown `{parent}`"),
                    ));
                }
            }

            let mut effective: BTreeSet<&str> = self
                .plugins
                .iter()
                .map(|plugin| plugin.id.as_str())
                .collect();
            effective.extend(preset.plugins.iter().map(String::as_str));
            if let Some(parent) = preset
                .extends
                .as_deref()
                .and_then(|name| self.preset.get(name))
            {
                effective.extend(parent.plugins.iter().map(String::as_str));
            }
            for target in preset.set.keys() {
                if !effective.contains(target.as_str()) {
                    return Err(ConfigError::rule(
                        "preset-set-target",
                        format!("preset `{name}` replaces unknown plugin `{target}`"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Parses `config.toml`, validates it and resolves it.
///
/// # Errors
///
/// Returns [`ConfigError::Toml`] for malformed TOML, an unknown field or a
/// wrong type, and [`ConfigError::Rule`] for a broken preset graph or a
/// duplicate plugin id.
pub fn resolve_config(text: &str) -> Result<ResolvedConfig, ConfigError> {
    let config: Config = toml::from_str(text)?;
    config.validate()?;
    Ok(config.resolve())
}

/// `BLAKE3(canonical_cbor(ResolvedConfig))`.
///
/// # Panics
///
/// Panics only if the resolved config cannot be serialized into CBOR, which
/// the concrete types make impossible.
#[must_use]
pub fn config_hash(config: &ResolvedConfig) -> [u8; 32] {
    let bytes = cbor2::to_canonical_vec(config)
        .expect("ResolvedConfig is always representable in canonical CBOR");
    *blake3::hash(&bytes).as_bytes()
}

/// `config_hash` in the `blake3:<hex>` form used by `fastform.lock`.
#[must_use]
pub fn config_hash_string(config: &ResolvedConfig) -> String {
    format!("blake3:{}", hex(&config_hash(config)))
}

/// True for a host-defined preset name.
fn is_builtin_preset(name: &str) -> bool {
    BUILTIN_PRESETS.contains(&name)
}

/// The sorted borrow used only for hashing.
#[derive(Serialize)]
struct CanonicalConfig<'a> {
    config_version: u32,
    host_api: u32,
    profile: &'a ResolvedProfile,
    sources: &'a Sources,
    plugins: Vec<&'a ResolvedPlugin>,
    safety: &'a Safety,
    presets: &'a BTreeMap<String, Preset>,
}

impl Serialize for ResolvedConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut plugins: Vec<&ResolvedPlugin> = self.plugins.iter().collect();
        plugins.sort_by(|left, right| {
            left.id
                .cmp(&right.id)
                .then_with(|| left.version.cmp(&right.version))
                .then_with(|| left.source.cmp(&right.source))
        });
        CanonicalConfig {
            config_version: self.config_version,
            host_api: self.host_api,
            profile: &self.profile,
            sources: &self.sources,
            plugins,
            safety: &self.safety,
            presets: &self.presets,
        }
        .serialize(serializer)
    }
}
