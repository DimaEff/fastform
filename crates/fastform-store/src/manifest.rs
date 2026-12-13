//! Store-owned generation inputs and the persisted `generation.toml`
//! (`design/47 §1.2`, `§3.4`, `§9.6`).
//!
//! The host resolves the profile into a [`GenerationSpec`]; the store validates
//! that contract, hashes the target set and persists the resulting generation.
//! Set-like arrays are normalized by [`TargetSet::new`], so neither comparison
//! nor `target_set_hash` depends on the order the host produced them in.
//!
//! `plugin.toml` is signed by the plugin author and may contain fields this
//! build does not know; [`parse_manifest`] therefore reads only the fields
//! `design/47 §9.6` compares and rejects anything that is present but
//! malformed.

use std::fmt;
use std::str::FromStr;

use fastform_api::{InterfaceRef, PluginId, PluginRef, PrefixVersion};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::StoreError;
use crate::hash::{Hash, bytes_hash};
use crate::host_adapter::{parse_interface_ref, parse_plugin_ref};
use crate::id::GenerationId;
use crate::limits::{
    MAX_CAPABILITIES_PER_PLUGIN, MAX_CONFIG_TOML_BYTES, MAX_INTERFACES_PER_PLUGIN,
    MAX_LOCK_TOML_BYTES, MAX_PLUGINS,
};
use crate::report::GenerationIdentity;
use crate::safepath::SafeRelPath;
use crate::tree::collision_key;
use crate::{STORE_GEN_VERSION, STORE_SUPPORTED_MANIFEST_SCHEMA, SUPPORTED_HOST_API};

/// Where a plugin came from. This is the only trust bit in a target set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceClass {
    /// Shipped inside the host bundle.
    Builtin,
    /// Loaded from a local directory.
    Local,
    /// Installed from a local file.
    File,
    /// Installed from a signed channel.
    Channel,
}

impl SourceClass {
    /// The wire and `generation.toml` spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Local => "local",
            Self::File => "file",
            Self::Channel => "channel",
        }
    }
}

/// One plugin of a resolved target set (`design/47 §1.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationPlugin {
    /// Reverse-DNS identifier.
    pub id: PluginId,
    /// Exact plugin version.
    pub version: PrefixVersion,
    /// Provenance class.
    pub source: SourceClass,
    /// Claimed promotion tier; diagnostic only, never part of identity.
    pub tier_label: String,
    /// Whether the host treats the plugin as required.
    pub required: bool,
    /// Whether the plugin is enabled in this generation.
    pub enabled: bool,
    /// Host API level the artifact targets.
    pub api_level: u32,
    /// Compressed-artifact address; a cache key, not activation identity.
    pub artifact_hash: Hash,
    /// Canonical descriptor-tree hash; this is activation identity.
    pub tree_hash: Hash,
    /// Interfaces the plugin provides.
    pub interfaces: Vec<InterfaceRef>,
    /// Canonical capability vocabulary (`design/47 §9.6`).
    pub capabilities: Vec<String>,
    /// Exact required dependencies.
    pub dependencies: Vec<PluginRef>,
    /// Exact optional dependencies.
    pub optional_dependencies: Vec<PluginRef>,
    /// Opaque settings hash computed by the host.
    pub settings_hash: Hash,
}

impl GenerationPlugin {
    /// True when the plugin ships inside the host bundle.
    #[must_use]
    pub const fn bundled(&self) -> bool {
        matches!(self.source, SourceClass::Builtin)
    }
}

/// A resolved and topologically ordered plugin set.
///
/// The constructor is the only way to obtain one: every set-like array is
/// sorted and checked for duplicates, ids are unique, and every hard
/// dependency of an enabled plugin exists with its exact version and appears
/// earlier in the order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetSet(Vec<GenerationPlugin>);

impl TargetSet {
    /// Validates and normalizes a host-resolved target set.
    ///
    /// # Errors
    ///
    /// [`StoreError::LimitExceeded`] for more than [`MAX_PLUGINS`] plugins,
    /// more than [`MAX_INTERFACES_PER_PLUGIN`] interfaces or more than
    /// [`MAX_CAPABILITIES_PER_PLUGIN`] capabilities of one plugin;
    /// [`StoreError::InvalidArgument`] for a duplicate id, a duplicate
    /// set-like entry, a missing dependency, an inexact dependency version or
    /// a dependency ordered after its dependent.
    pub fn new(plugins: Vec<GenerationPlugin>) -> Result<Self, StoreError> {
        if plugins.len() > MAX_PLUGINS {
            return Err(StoreError::LimitExceeded { limit: "plugins" });
        }

        let mut normalized = plugins;
        for plugin in &mut normalized {
            normalize_plugin(plugin)?;
        }

        let mut positions = std::collections::BTreeMap::new();
        for (index, plugin) in normalized.iter().enumerate() {
            if positions.insert(plugin.id.clone(), index).is_some() {
                return Err(StoreError::InvalidArgument {
                    what: "duplicate_plugin",
                });
            }
        }

        for (index, plugin) in normalized.iter().enumerate() {
            if !plugin.enabled {
                continue;
            }
            for dependency in &plugin.dependencies {
                let Some(&dependency_index) = positions.get(&dependency.id) else {
                    return Err(StoreError::InvalidArgument {
                        what: "dependency_missing",
                    });
                };
                if normalized[dependency_index].version != dependency.version {
                    return Err(StoreError::InvalidArgument {
                        what: "dependency_version",
                    });
                }
                if dependency_index >= index {
                    return Err(StoreError::InvalidArgument {
                        what: "dependency_order",
                    });
                }
            }
            for dependency in &plugin.optional_dependencies {
                if let Some(&dependency_index) = positions.get(&dependency.id)
                    && normalized[dependency_index].version != dependency.version
                {
                    return Err(StoreError::InvalidArgument {
                        what: "optional_dependency_version",
                    });
                }
            }
        }

        Ok(Self(normalized))
    }

    /// The normalized plugins in host topological order.
    #[must_use]
    pub fn plugins(&self) -> &[GenerationPlugin] {
        &self.0
    }
}

/// Sorts every set-like array and rejects duplicates.
fn normalize_plugin(plugin: &mut GenerationPlugin) -> Result<(), StoreError> {
    if plugin.interfaces.len() > MAX_INTERFACES_PER_PLUGIN {
        return Err(StoreError::LimitExceeded {
            limit: "interfaces",
        });
    }
    if plugin.capabilities.len() > MAX_CAPABILITIES_PER_PLUGIN {
        return Err(StoreError::LimitExceeded {
            limit: "capabilities",
        });
    }

    plugin.interfaces.sort();
    if plugin.interfaces.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(StoreError::InvalidArgument {
            what: "duplicate_interface",
        });
    }

    plugin.capabilities.sort();
    if plugin
        .capabilities
        .windows(2)
        .any(|pair| pair[0] == pair[1])
    {
        return Err(StoreError::InvalidArgument {
            what: "duplicate_capability",
        });
    }

    plugin.dependencies.sort();
    if plugin
        .dependencies
        .windows(2)
        .any(|pair| pair[0] == pair[1])
    {
        return Err(StoreError::InvalidArgument {
            what: "duplicate_dependency",
        });
    }

    plugin.optional_dependencies.sort();
    if plugin
        .optional_dependencies
        .windows(2)
        .any(|pair| pair[0] == pair[1])
    {
        return Err(StoreError::InvalidArgument {
            what: "duplicate_optional_dependency",
        });
    }

    Ok(())
}

/// The config and lock bytes a rollback restores verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockSnapshot {
    /// `config.toml` bytes.
    pub config_toml: Vec<u8>,
    /// `lock.toml` bytes.
    pub lock_toml: Vec<u8>,
}

/// A host-resolved generation candidate (`design/47 §1.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationSpec {
    /// Host API level; must be [`SUPPORTED_HOST_API`].
    pub host_api: u32,
    /// Semantic config hash.
    pub config_hash: Hash,
    /// Semantic lock hash.
    pub lock_hash: Hash,
    /// Why this generation is being built.
    pub reason: Reason,
    /// Resolved plugin set.
    pub target: TargetSet,
    /// Snapshot bytes.
    pub snapshot: LockSnapshot,
}

impl GenerationSpec {
    /// Checks the store's side of the input contract.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unsupported`] for a foreign host API,
    /// [`StoreError::LimitExceeded`] for an oversized snapshot, and
    /// [`StoreError::InvalidArgument`] when a plugin targets another API level.
    pub fn validate(&self) -> Result<(), StoreError> {
        if self.host_api != SUPPORTED_HOST_API {
            return Err(StoreError::Unsupported { what: "host_api" });
        }
        if u64::try_from(self.snapshot.config_toml.len()).unwrap_or(u64::MAX)
            > MAX_CONFIG_TOML_BYTES
        {
            return Err(StoreError::LimitExceeded {
                limit: "config_toml",
            });
        }
        if u64::try_from(self.snapshot.lock_toml.len()).unwrap_or(u64::MAX) > MAX_LOCK_TOML_BYTES {
            return Err(StoreError::LimitExceeded { limit: "lock_toml" });
        }
        for plugin in self.target.plugins() {
            if plugin.api_level != self.host_api {
                return Err(StoreError::InvalidArgument { what: "api_level" });
            }
        }
        Ok(())
    }

    /// The identity this generation would have under `quarantine_hash`.
    #[must_use]
    pub fn identity(&self, quarantine_hash: Hash) -> GenerationIdentity {
        GenerationIdentity {
            config_hash: self.config_hash,
            lock_hash: self.lock_hash,
            target_set_hash: crate::hash::target_set_hash(self.target.plugins()),
            quarantine_hash,
        }
    }
}

/// Why a new generation is being built (`design/47 §1.6`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A boot with no reusable generation.
    Boot,
    /// Only the lock changed.
    Lock,
    /// A user action built the generation.
    User {
        /// The action.
        verb: UserVerb,
        /// The plugin it targeted.
        plugin: PluginId,
    },
}

/// The closed set of user actions that build a generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserVerb {
    /// Enable a plugin.
    Enable,
    /// Disable a plugin.
    Disable,
    /// Change plugin settings.
    Settings,
}

impl UserVerb {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Disable => "disable",
            Self::Settings => "settings",
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boot => formatter.write_str("boot"),
            Self::Lock => formatter.write_str("lock"),
            Self::User { verb, plugin } => {
                write!(formatter, "user:{}:{}", verb.as_str(), plugin.as_str())
            }
        }
    }
}

impl FromStr for Reason {
    type Err = StoreError;

    /// Parses `boot`, `lock` or `user:<enable|disable|settings>:<id>`.
    ///
    /// # Errors
    ///
    /// [`StoreError::InvalidArgument`] for any other spelling.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "boot" => return Ok(Self::Boot),
            "lock" => return Ok(Self::Lock),
            _ => {}
        }

        let invalid = || StoreError::InvalidArgument { what: "reason" };
        let mut parts = text.splitn(3, ':');
        if parts.next() != Some("user") {
            return Err(invalid());
        }
        let verb = match parts.next() {
            Some("enable") => UserVerb::Enable,
            Some("disable") => UserVerb::Disable,
            Some("settings") => UserVerb::Settings,
            _ => return Err(invalid()),
        };
        let plugin = parts.next().and_then(PluginId::new).ok_or_else(invalid)?;
        Ok(Self::User { verb, plugin })
    }
}

impl Serialize for Reason {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Reason {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

/// Why the current trial exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialCause {
    /// A normal boot.
    Boot,
    /// A rollback to `to`.
    Rollback {
        /// The generation rolled back to.
        to: GenerationId,
    },
}

/// The persisted form of one plugin in `generation.toml`.
///
/// It carries every [`GenerationPlugin`] field plus the store-produced
/// signature metadata. `Builtin` plugins have no signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPlugin {
    /// Reverse-DNS identifier.
    #[serde(with = "plugin_id_serde")]
    pub id: PluginId,
    /// Exact plugin version.
    #[serde(with = "prefix_version_serde")]
    pub version: PrefixVersion,
    /// Provenance class.
    pub source: SourceClass,
    /// Claimed promotion tier.
    pub tier_label: String,
    /// Whether the host treats the plugin as required.
    pub required: bool,
    /// Whether the plugin is enabled in this generation.
    pub enabled: bool,
    /// Host API level.
    pub api_level: u32,
    /// Compressed-artifact address.
    pub artifact_hash: Hash,
    /// Canonical descriptor-tree hash.
    pub tree_hash: Hash,
    /// Interfaces the plugin provides.
    #[serde(with = "interface_refs_serde")]
    pub interfaces: Vec<InterfaceRef>,
    /// Canonical capability vocabulary.
    pub capabilities: Vec<String>,
    /// Exact required dependencies.
    #[serde(with = "plugin_refs_serde")]
    pub dependencies: Vec<PluginRef>,
    /// Exact optional dependencies.
    #[serde(with = "plugin_refs_serde")]
    pub optional_dependencies: Vec<PluginRef>,
    /// Opaque settings hash.
    pub settings_hash: Hash,
    /// Trusted signing key id, for non-bundled plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_key_id: Option<String>,
    /// `BLAKE3` of the signature bytes, for non-bundled plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_hash: Option<Hash>,
}

impl ManifestPlugin {
    /// The activation-relevant view of this persisted plugin.
    #[must_use]
    pub fn to_generation_plugin(&self) -> GenerationPlugin {
        GenerationPlugin {
            id: self.id.clone(),
            version: self.version,
            source: self.source,
            tier_label: self.tier_label.clone(),
            required: self.required,
            enabled: self.enabled,
            api_level: self.api_level,
            artifact_hash: self.artifact_hash,
            tree_hash: self.tree_hash,
            interfaces: self.interfaces.clone(),
            capabilities: self.capabilities.clone(),
            dependencies: self.dependencies.clone(),
            optional_dependencies: self.optional_dependencies.clone(),
            settings_hash: self.settings_hash,
        }
    }
}

impl From<&GenerationPlugin> for ManifestPlugin {
    fn from(plugin: &GenerationPlugin) -> Self {
        Self {
            id: plugin.id.clone(),
            version: plugin.version,
            source: plugin.source,
            tier_label: plugin.tier_label.clone(),
            required: plugin.required,
            enabled: plugin.enabled,
            api_level: plugin.api_level,
            artifact_hash: plugin.artifact_hash,
            tree_hash: plugin.tree_hash,
            interfaces: plugin.interfaces.clone(),
            capabilities: plugin.capabilities.clone(),
            dependencies: plugin.dependencies.clone(),
            optional_dependencies: plugin.optional_dependencies.clone(),
            settings_hash: plugin.settings_hash,
            signature_key_id: None,
            signature_hash: None,
        }
    }
}

impl From<&ManifestPlugin> for GenerationPlugin {
    fn from(plugin: &ManifestPlugin) -> Self {
        plugin.to_generation_plugin()
    }
}

/// One persisted generation (`design/47 §1.2`, `§3.4`).
#[allow(
    clippy::struct_field_names,
    reason = "`design/47 §3.4` names every identity field with a `hash` suffix"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationManifest {
    /// `generation.toml` format version.
    pub gen_version: u32,
    /// This generation.
    pub r#gen: GenerationId,
    /// The generation this one was derived from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_gen: Option<GenerationId>,
    /// RFC 3339 creation time, produced by the store clock.
    pub created_at: String,
    /// Host API level.
    pub host_api: u32,
    /// Semantic config hash.
    pub config_hash: Hash,
    /// Semantic lock hash.
    pub lock_hash: Hash,
    /// Integrity hash of `config.toml`.
    pub config_bytes_hash: Hash,
    /// Integrity hash of `lock.toml`.
    pub lock_bytes_hash: Hash,
    /// Quarantine snapshot hash.
    pub quarantine_hash: Hash,
    /// Canonical target-set hash.
    pub target_set_hash: Hash,
    /// Why the generation was built.
    pub reason: Reason,
    /// The persisted plugins.
    pub plugins: Vec<ManifestPlugin>,
}

impl GenerationManifest {
    /// The four hashes compared when a generation is reused.
    #[must_use]
    pub fn identity(&self) -> GenerationIdentity {
        GenerationIdentity {
            config_hash: self.config_hash,
            lock_hash: self.lock_hash,
            target_set_hash: self.target_set_hash,
            quarantine_hash: self.quarantine_hash,
        }
    }

    /// Structural validation from `design/47 §4.6`, without the live profile.
    ///
    /// Re-applies every [`TargetSet::new`] invariant (unique ids, normalized
    /// set-like arrays without duplicates, exact dependency versions and
    /// topological order), requires each plugin to target `host_api`, and
    /// finally recomputes `target_set_hash`.
    ///
    /// # Errors
    ///
    /// [`StoreError::FormatTooNew`] for a newer `gen_version`,
    /// [`StoreError::LimitExceeded`] for too many plugins,
    /// [`StoreError::ManifestMismatch`] for the [`TargetSet::new`] invariants
    /// (duplicate id or set-like entry, missing or inexact dependency,
    /// dependency order), an `api_level` that differs from `host_api`, or a
    /// `target_set_hash` that does not match the plugins.
    pub fn validate_structure(&self) -> Result<(), StoreError> {
        if self.gen_version > STORE_GEN_VERSION {
            return Err(StoreError::FormatTooNew {
                file: "generation.toml",
                version: self.gen_version,
            });
        }

        let plugins: Vec<GenerationPlugin> =
            self.plugins.iter().map(GenerationPlugin::from).collect();
        let target = TargetSet::new(plugins).map_err(|error| match error {
            // A persisted generation is not host input: report a structural
            // mismatch, not a caller-argument error.
            StoreError::InvalidArgument { what } => StoreError::ManifestMismatch { field: what },
            other => other,
        })?;

        for plugin in target.plugins() {
            if plugin.api_level != self.host_api {
                return Err(StoreError::ManifestMismatch { field: "api_level" });
            }
        }

        if crate::hash::target_set_hash(target.plugins()) != self.target_set_hash {
            return Err(StoreError::ManifestMismatch {
                field: "target_set_hash",
            });
        }
        Ok(())
    }

    /// Serializes the persisted form.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invariant`] when TOML serialization fails, which the
    /// concrete field types make unreachable in practice.
    pub fn to_toml(&self) -> Result<String, StoreError> {
        toml::to_string(self).map_err(|_| StoreError::Invariant {
            check: "generation_toml_serialize",
        })
    }
}

/// Parses `generation.toml` and checks it describes `expected`.
///
/// The version is read before the schema is decoded, so a future file reports
/// [`StoreError::FormatTooNew`] even when it also contains fields this build
/// does not know.
///
/// # Errors
///
/// [`StoreError::Parse`] for malformed TOML or an unknown field,
/// [`StoreError::FormatTooNew`] for a newer `gen_version`, and
/// [`StoreError::ManifestMismatch`] when `gen` differs from `expected`.
pub fn parse_generation_toml(
    text: &str,
    expected: GenerationId,
) -> Result<GenerationManifest, StoreError> {
    let value: toml::Value = text.parse().map_err(|_| StoreError::Parse {
        file: "generation.toml",
    })?;
    let table = value.as_table().ok_or(StoreError::Parse {
        file: "generation.toml",
    })?;
    let gen_version = table
        .get("gen_version")
        .and_then(toml::Value::as_integer)
        .filter(|version| *version >= 0)
        .ok_or(StoreError::Parse {
            file: "generation.toml",
        })?;
    if gen_version > i64::from(STORE_GEN_VERSION) {
        return Err(StoreError::FormatTooNew {
            file: "generation.toml",
            version: u32::try_from(gen_version).unwrap_or(u32::MAX),
        });
    }

    let manifest: GenerationManifest = toml::from_str(text).map_err(|_| StoreError::Parse {
        file: "generation.toml",
    })?;
    debug_assert_eq!(
        manifest.gen_version,
        u32::try_from(gen_version).unwrap_or(u32::MAX)
    );
    if manifest.r#gen != expected {
        return Err(StoreError::ManifestMismatch { field: "gen" });
    }
    Ok(manifest)
}

/// The `[entry]` table of `plugin.toml` (`design/41 §2`, `design/47 §3.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    /// `wasm-component`, `static-rust`, `core` or `declarative`; the install
    /// policy decides which combinations are allowed.
    pub kind: String,
    /// Relative path of the component; absent or empty for kinds whose code
    /// is linked into the host.
    pub path: Option<SafeRelPath>,
    /// `BLAKE3` of the component file; required by `design/41 §4.2`.
    pub component_hash: Hash,
}

/// The fields of `plugin.toml` that `design/47 §9.6` compares.
///
/// Unknown fields inside schema 1 are deliberately not rejected: the signature
/// covers them, and a store that rejected them could not activate a plugin
/// written by a newer compose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginManifest {
    /// Manifest schema; exactly one this build understands.
    pub schema: u32,
    /// Plugin identity, when the `[plugin]` table is present.
    pub plugin: Option<PluginIdentity>,
    /// `[entry]`, when the table is present.
    pub entry: Option<ManifestEntry>,
    /// `interfaces.provides`, parsed with the `§8.1a` grammar.
    pub provides: Vec<InterfaceRef>,
    /// `dependencies` as exact references.
    pub dependencies: Vec<PluginRef>,
    /// `optional_dependencies` as exact references.
    pub optional_dependencies: Vec<PluginRef>,
    /// Canonical capability projection of `[capabilities]` + `[permissions]`.
    pub capabilities: Vec<String>,
    /// `[signature].file`, the path excluded from `tree_hash`.
    pub signature_file: Option<SafeRelPath>,
    /// `[signature].scheme`; only `minisign` is supported in M3.
    pub signature_scheme: Option<String>,
    /// `[signature].public_key`, the base64 minisign public key.
    pub signature_public_key: Option<String>,
}

/// The `[plugin]` identity of `plugin.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginIdentity {
    /// Reverse-DNS identifier.
    pub id: PluginId,
    /// Exact version.
    pub version: PrefixVersion,
    /// Host API level.
    pub api_level: u32,
    /// Claimed promotion tier.
    pub tier: String,
}

/// Parses the `plugin.toml` fields the store compares.
///
/// # Errors
///
/// [`StoreError::Parse`] for malformed TOML or a known field of the wrong
/// type, [`StoreError::FormatTooNew`] for a newer schema,
/// [`StoreError::ManifestMismatch`] when the capability projection is invalid
/// or `[signature].file` collides with `plugin.toml`, an entry path or an
/// asset path, and the [`SafeRelPath`] errors for an escaping signature path.
pub fn parse_manifest(text: &str) -> Result<PluginManifest, StoreError> {
    let value: toml::Value = text.parse().map_err(|_| parse_error())?;
    let table = value.as_table().ok_or_else(parse_error)?;

    let schema = table
        .get("schema")
        .and_then(toml::Value::as_integer)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(parse_error)?;
    if schema > STORE_SUPPORTED_MANIFEST_SCHEMA {
        return Err(StoreError::FormatTooNew {
            file: "plugin.toml",
            version: schema,
        });
    }
    if schema != STORE_SUPPORTED_MANIFEST_SCHEMA {
        return Err(parse_error());
    }

    let plugin = table.get("plugin").map(parse_identity).transpose()?;
    let entry = table.get("entry").map(parse_entry).transpose()?;
    let provides = table
        .get("interfaces")
        .map(parse_provides)
        .transpose()?
        .unwrap_or_default();
    let dependencies = table
        .get("dependencies")
        .map(parse_dependency_table)
        .transpose()?
        .unwrap_or_default();
    let optional_dependencies = table
        .get("optional_dependencies")
        .map(parse_dependency_table)
        .transpose()?
        .unwrap_or_default();
    let capabilities = project_value(table)?;
    validate_asset_paths(table)?;
    let signature = table
        .get("signature")
        .map(parse_signature)
        .transpose()?
        .unwrap_or_default();
    let signature_file = signature.file;
    let signature_scheme = signature.scheme;
    let signature_public_key = signature.public_key;
    if let Some(signature) = &signature_file
        && signature_conflicts(table, signature)
    {
        return Err(StoreError::ManifestMismatch {
            field: "signature.file",
        });
    }

    Ok(PluginManifest {
        schema,
        plugin,
        entry,
        provides,
        dependencies,
        optional_dependencies,
        capabilities,
        signature_file,
        signature_scheme,
        signature_public_key,
    })
}

/// Projects `[capabilities]` and `[permissions]` into the lock vocabulary.
///
/// # Errors
///
/// [`StoreError::Parse`] for malformed TOML and
/// [`StoreError::ManifestMismatch`] for a non-table section, an unsupported
/// leaf type or a duplicate array value.
pub fn project_capabilities(plugin_toml: &str) -> Result<Vec<String>, StoreError> {
    let value: toml::Value = plugin_toml.parse().map_err(|_| parse_error())?;
    let table = value.as_table().ok_or_else(parse_error)?;
    project_value(table)
}

/// Compares a resolved plugin with the signed manifest of its tree.
///
/// # Errors
///
/// [`StoreError::ManifestMismatch`] naming the first field that differs, and
/// [`StoreError::TierMismatch`] when the claimed tier is above the ceiling of
/// the plugin's source.
#[allow(
    clippy::too_many_lines,
    reason = "one linear §9.6 checklist; splitting it would hide a missing field"
)]
pub fn validate_lock_against_manifest(
    plugin: &GenerationPlugin,
    manifest: &PluginManifest,
) -> Result<(), StoreError> {
    let identity = manifest
        .plugin
        .as_ref()
        .ok_or(StoreError::ManifestMismatch { field: "plugin" })?;
    if identity.id != plugin.id {
        return Err(StoreError::ManifestMismatch { field: "id" });
    }
    if identity.version != plugin.version {
        return Err(StoreError::ManifestMismatch { field: "version" });
    }
    if identity.api_level != plugin.api_level {
        return Err(StoreError::ManifestMismatch { field: "api_level" });
    }
    if identity.tier != plugin.tier_label {
        return Err(StoreError::ManifestMismatch { field: "tier" });
    }
    check_tier_ceiling(plugin, &identity.tier)?;

    let mut provides = manifest.provides.clone();
    provides.sort();
    let mut interfaces = plugin.interfaces.clone();
    interfaces.sort();
    if provides != interfaces {
        return Err(StoreError::ManifestMismatch {
            field: "interfaces",
        });
    }

    let mut dependencies = manifest.dependencies.clone();
    dependencies.sort();
    let mut expected = plugin.dependencies.clone();
    expected.sort();
    if dependencies != expected {
        return Err(StoreError::ManifestMismatch {
            field: "dependencies",
        });
    }

    let mut optional_dependencies = manifest.optional_dependencies.clone();
    optional_dependencies.sort();
    let mut expected = plugin.optional_dependencies.clone();
    expected.sort();
    if optional_dependencies != expected {
        return Err(StoreError::ManifestMismatch {
            field: "optional_dependencies",
        });
    }

    let mut capabilities = manifest.capabilities.clone();
    capabilities.sort();
    let mut expected = plugin.capabilities.clone();
    expected.sort();
    if capabilities != expected {
        return Err(StoreError::ManifestMismatch {
            field: "capabilities",
        });
    }

    Ok(())
}

/// Recomputes the snapshot integrity hashes (`design/47 §3.4`).
///
/// # Errors
///
/// [`StoreError::ManifestMismatch`] naming `config_bytes_hash` or
/// `lock_bytes_hash`.
pub fn validate_snapshot(
    manifest: &GenerationManifest,
    config_toml: &[u8],
    lock_toml: &[u8],
) -> Result<(), StoreError> {
    if bytes_hash(config_toml) != manifest.config_bytes_hash {
        return Err(StoreError::ManifestMismatch {
            field: "config_bytes_hash",
        });
    }
    if bytes_hash(lock_toml) != manifest.lock_bytes_hash {
        return Err(StoreError::ManifestMismatch {
            field: "lock_bytes_hash",
        });
    }
    Ok(())
}

/// The trust ceiling of a source class (`design/47 §9.1`).
fn tier_ceiling(source: SourceClass) -> u8 {
    match source {
        SourceClass::Builtin => 3,
        SourceClass::Local | SourceClass::File => 0,
        SourceClass::Channel => 2,
    }
}

/// Ranks the four promotion tiers; higher means more trusted.
fn tier_rank(tier: &str) -> Option<u8> {
    match tier {
        "core" => Some(3),
        "verified" => Some(2),
        "community" => Some(1),
        "local" => Some(0),
        _ => None,
    }
}

/// Rejects a claimed tier above what the source class can grant.
fn check_tier_ceiling(plugin: &GenerationPlugin, claimed: &str) -> Result<(), StoreError> {
    check_source_tier(plugin.source, &plugin.id, claimed)
}

/// Rejects a claimed tier above what the source class can grant.
///
/// Shared with `install_artifact`, which has no `GenerationPlugin` yet.
pub(crate) fn check_source_tier(
    source: SourceClass,
    id: &PluginId,
    claimed: &str,
) -> Result<(), StoreError> {
    let rank = tier_rank(claimed).ok_or(StoreError::ManifestMismatch { field: "tier" })?;
    if rank > tier_ceiling(source) {
        return Err(StoreError::TierMismatch {
            id: id.as_str().to_owned(),
            claimed: claimed.to_owned(),
            source: source.as_str(),
        });
    }
    Ok(())
}

fn parse_error() -> StoreError {
    StoreError::Parse {
        file: "plugin.toml",
    }
}

fn parse_identity(value: &toml::Value) -> Result<PluginIdentity, StoreError> {
    let table = value.as_table().ok_or_else(parse_error)?;
    let id = table
        .get("id")
        .and_then(toml::Value::as_str)
        .and_then(PluginId::new)
        .ok_or_else(parse_error)?;
    let version = table
        .get("version")
        .and_then(toml::Value::as_str)
        .and_then(parse_prefix_version)
        .ok_or_else(parse_error)?;
    let api_level = table
        .get("api_level")
        .and_then(toml::Value::as_integer)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(parse_error)?;
    let tier = table
        .get("tier")
        .and_then(toml::Value::as_str)
        .ok_or_else(parse_error)?
        .to_owned();
    Ok(PluginIdentity {
        id,
        version,
        api_level,
        tier,
    })
}

fn parse_provides(value: &toml::Value) -> Result<Vec<InterfaceRef>, StoreError> {
    let table = value.as_table().ok_or_else(parse_error)?;
    let Some(provides) = table.get("provides") else {
        return Ok(Vec::new());
    };
    let items = provides.as_array().ok_or_else(parse_error)?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .ok_or_else(parse_error)
                .and_then(parse_interface_ref)
                .map_err(|_| parse_error())
        })
        .collect()
}

fn parse_dependency_table(value: &toml::Value) -> Result<Vec<PluginRef>, StoreError> {
    let table = value.as_table().ok_or_else(parse_error)?;
    table
        .iter()
        .map(|(id, version)| {
            let id = PluginId::new(id).ok_or_else(parse_error)?;
            let version = version
                .as_str()
                .and_then(parse_prefix_version)
                .ok_or_else(parse_error)?;
            Ok(PluginRef { id, version })
        })
        .collect()
}

/// Parses `[entry]`, including the `SafeRelPath` of the component.
fn parse_entry(value: &toml::Value) -> Result<ManifestEntry, StoreError> {
    let table = value.as_table().ok_or_else(parse_error)?;
    let kind = table
        .get("kind")
        .and_then(toml::Value::as_str)
        .ok_or_else(parse_error)?
        .to_owned();
    let path = match table.get("path") {
        Some(value) => {
            let text = value.as_str().ok_or_else(parse_error)?;
            if text.is_empty() {
                None
            } else {
                Some(SafeRelPath::parse(text)?)
            }
        }
        None => None,
    };
    let component_hash = table
        .get("component_hash")
        .and_then(toml::Value::as_str)
        .ok_or_else(parse_error)?
        .parse()
        .map_err(|_| parse_error())?;
    Ok(ManifestEntry {
        kind,
        path,
        component_hash,
    })
}

/// The `[signature]` fields the store reads.
#[derive(Default)]
struct SignatureParts {
    file: Option<SafeRelPath>,
    scheme: Option<String>,
    public_key: Option<String>,
}

/// Parses `[signature]`: the excluded file and the minisign metadata.
fn parse_signature(value: &toml::Value) -> Result<SignatureParts, StoreError> {
    let table = value.as_table().ok_or_else(parse_error)?;
    let file = table
        .get("file")
        .map(|file| {
            file.as_str()
                .ok_or_else(parse_error)
                .and_then(SafeRelPath::parse)
        })
        .transpose()?;
    let scheme = table
        .get("scheme")
        .map(|scheme| scheme.as_str().map(str::to_owned).ok_or_else(parse_error))
        .transpose()?;
    let public_key = table
        .get("public_key")
        .map(|key| key.as_str().map(str::to_owned).ok_or_else(parse_error))
        .transpose()?;
    Ok(SignatureParts {
        file,
        scheme,
        public_key,
    })
}

/// Rejects asset paths that would escape the tree root.
fn validate_asset_paths(table: &toml::Table) -> Result<(), StoreError> {
    let Some(assets) = table.get("assets") else {
        return Ok(());
    };
    let assets = assets.as_table().ok_or_else(parse_error)?;
    for key in ["icons", "params"] {
        if let Some(value) = assets.get(key) {
            let text = value.as_str().ok_or_else(parse_error)?;
            if !text.is_empty() {
                SafeRelPath::parse(text)?;
            }
        }
    }
    Ok(())
}

/// True when excluding `signature` from `tree_hash` would hide signed
/// content: the manifest itself, the entry artifact or an asset.
///
/// Comparison uses the canonical collision key (NFD + full casefold), because
/// APFS maps `PLUGIN.TOML` and `plugin.toml`, or NFC and NFD spellings, onto
/// one file. Exact string equality would let a signature path hide signed
/// content on the default macOS filesystem.
fn signature_conflicts(table: &toml::Table, signature: &SafeRelPath) -> bool {
    if collision_key(signature.as_str()) == collision_key("plugin.toml") {
        return true;
    }

    let mut reserved = Vec::new();
    if let Some(entry) = table.get("entry").and_then(toml::Value::as_table)
        && let Some(path) = entry.get("path").and_then(toml::Value::as_str)
    {
        reserved.push(path);
    }
    if let Some(assets) = table.get("assets").and_then(toml::Value::as_table) {
        for key in ["icons", "params"] {
            if let Some(path) = assets.get(key).and_then(toml::Value::as_str) {
                reserved.push(path);
            }
        }
    }

    reserved
        .into_iter()
        .any(|candidate| path_matches(signature, candidate))
}

/// Compares a candidate manifest path with the signature path.
///
/// A candidate that is not a valid [`SafeRelPath`] is compared verbatim;
/// install validates those paths separately. Valid candidates are normalized
/// only for a leading `./` and then compared by the canonical collision key.
fn path_matches(signature: &SafeRelPath, candidate: &str) -> bool {
    if candidate.is_empty() {
        return false;
    }
    let candidate = match SafeRelPath::parse(candidate) {
        Ok(path) => path.as_str().to_owned(),
        Err(_) => candidate.to_owned(),
    };
    collision_key(signature.as_str()) == collision_key(&candidate)
}

/// Projects both capability sections of a parsed manifest.
fn project_value(table: &toml::Table) -> Result<Vec<String>, StoreError> {
    let mut projected = Vec::new();

    for (section, prefix) in [("capabilities", ""), ("permissions", "permissions")] {
        let Some(value) = table.get(section) else {
            continue;
        };
        let nested = value.as_table().ok_or(StoreError::ManifestMismatch {
            field: "capabilities",
        })?;
        project_table(prefix, nested, &mut projected)?;
    }

    projected.sort();
    if projected.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(StoreError::ManifestMismatch {
            field: "capabilities",
        });
    }
    Ok(projected)
}

/// Walks one capability table and emits sorted leaf lines.
fn project_table(
    prefix: &str,
    table: &toml::Table,
    projected: &mut Vec<String>,
) -> Result<(), StoreError> {
    let invalid = || StoreError::ManifestMismatch {
        field: "capabilities",
    };

    for (key, value) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            toml::Value::Table(nested) => project_table(&path, nested, projected)?,
            toml::Value::String(text) => projected.push(format!("{path}={text}")),
            toml::Value::Integer(number) => projected.push(format!("{path}={number}")),
            toml::Value::Boolean(true) => projected.push(path),
            toml::Value::Boolean(false) => {}
            toml::Value::Array(items) => project_array(&path, items, projected)?,
            toml::Value::Float(_) | toml::Value::Datetime(_) => return Err(invalid()),
        }
    }
    Ok(())
}

/// Emits a non-empty string array as `path=[a,b]` with sorted unique values.
fn project_array(
    path: &str,
    items: &[toml::Value],
    projected: &mut Vec<String>,
) -> Result<(), StoreError> {
    if items.is_empty() {
        return Ok(());
    }

    let invalid = || StoreError::ManifestMismatch {
        field: "capabilities",
    };
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        let value = item.as_str().ok_or_else(invalid)?;
        if value.is_empty() {
            // `[""]` would render as `path=[]`, indistinguishable from an
            // empty array (which is omitted), so reject it.
            return Err(invalid());
        }
        values.push(value.to_owned());
    }
    values.sort();
    if values.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid());
    }
    projected.push(format!("{path}=[{}]", values.join(",")));
    Ok(())
}

/// The canonical `major.minor.patch` form, with no leading zeros.
fn parse_prefix_version(text: &str) -> Option<PrefixVersion> {
    let mut parts = text.split('.');
    let major = parts.next().and_then(parse_version_component)?;
    let minor = parts.next().and_then(parse_version_component)?;
    let patch = parts.next().and_then(parse_version_component)?;
    if parts.next().is_some() {
        return None;
    }
    Some(PrefixVersion::new(major, minor, patch))
}

/// Parses one canonical decimal component: digits only, no leading zero.
fn parse_version_component(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1 && text.starts_with('0') {
        return None;
    }
    text.parse().ok()
}

/// Formats `major.minor.patch`.
fn version_string(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

/// Formats `id@major.minor.patch`.
fn plugin_ref_string(plugin: &PluginRef) -> String {
    format!("{}@{}", plugin.id.as_str(), version_string(plugin.version))
}

/// Formats `name@version`.
fn interface_ref_string(interface: &InterfaceRef) -> String {
    format!("{}@{}", interface.name.as_str(), interface.version)
}

/// Serde for [`PluginId`] as its string form.
mod plugin_id_serde {
    use fastform_api::PluginId;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S>(value: &PluginId, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(value.as_str())
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<PluginId, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        PluginId::new(&text).ok_or_else(|| D::Error::custom("invalid plugin id"))
    }
}

/// Serde for [`PrefixVersion`] as `major.minor.patch`.
mod prefix_version_serde {
    use fastform_api::PrefixVersion;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde's `with` contract passes the field by reference"
    )]
    pub(super) fn serialize<S>(value: &PrefixVersion, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&super::version_string(*value))
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<PrefixVersion, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        super::parse_prefix_version(&text).ok_or_else(|| D::Error::custom("invalid version"))
    }
}

/// Serde for interface lists as `name@version` strings.
mod interface_refs_serde {
    use fastform_api::InterfaceRef;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S>(value: &[InterfaceRef], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut strings: Vec<String> = value.iter().map(super::interface_ref_string).collect();
        strings.sort();
        strings.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<Vec<InterfaceRef>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Vec::<String>::deserialize(deserializer)?
            .iter()
            .map(|text| {
                super::parse_interface_ref(text).map_err(|_| D::Error::custom("invalid interface"))
            })
            .collect()
    }
}

/// Serde for plugin-reference lists as `id@version` strings.
mod plugin_refs_serde {
    use fastform_api::PluginRef;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S>(value: &[PluginRef], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut strings: Vec<String> = value.iter().map(super::plugin_ref_string).collect();
        strings.sort();
        strings.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<Vec<PluginRef>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Vec::<String>::deserialize(deserializer)?
            .iter()
            .map(|text| {
                super::parse_plugin_ref(text).map_err(|_| D::Error::custom("invalid plugin ref"))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use fastform_api::{InterfaceName, PluginId, PrefixVersion};

    use super::*;

    fn plugin_id(text: &str) -> PluginId {
        PluginId::new(text).expect("valid plugin id")
    }

    fn hash(byte: u8) -> Hash {
        Hash::from_bytes([byte; 32])
    }

    fn plugin() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.a"),
            version: PrefixVersion::new(1, 2, 3),
            source: SourceClass::Builtin,
            tier_label: String::from("core"),
            required: true,
            enabled: true,
            api_level: 1,
            artifact_hash: hash(1),
            tree_hash: hash(2),
            interfaces: vec![InterfaceRef {
                name: InterfaceName::new("fastform:brush").expect("valid"),
                version: 1,
            }],
            capabilities: vec![String::from("storage.own")],
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(3),
        }
    }

    #[test]
    fn reason_is_a_closed_string_vocabulary() {
        for (reason, text) in [
            (Reason::Boot, "boot"),
            (Reason::Lock, "lock"),
            (
                Reason::User {
                    verb: UserVerb::Enable,
                    plugin: plugin_id("com.example.a"),
                },
                "user:enable:com.example.a",
            ),
            (
                Reason::User {
                    verb: UserVerb::Disable,
                    plugin: plugin_id("com.example.a"),
                },
                "user:disable:com.example.a",
            ),
            (
                Reason::User {
                    verb: UserVerb::Settings,
                    plugin: plugin_id("com.example.a"),
                },
                "user:settings:com.example.a",
            ),
        ] {
            assert_eq!(reason.to_string(), text);
            assert_eq!(text.parse::<Reason>(), Ok(reason));
        }

        for bad in [
            "",
            "Boot",
            "boot ",
            "user:enable",
            "user:toggle:com.example.a",
            "user:enable:example",
            "user:enable:com..example",
        ] {
            assert!(bad.parse::<Reason>().is_err(), "{bad}");
        }
    }

    #[test]
    fn source_class_wire_names_roundtrip() {
        #[derive(serde::Serialize, serde::Deserialize)]
        struct Wrapper {
            source: SourceClass,
        }

        for (source, text) in [
            (SourceClass::Builtin, "builtin"),
            (SourceClass::Local, "local"),
            (SourceClass::File, "file"),
            (SourceClass::Channel, "channel"),
        ] {
            assert_eq!(source.as_str(), text);
            let toml = toml::to_string(&Wrapper { source }).expect("serialize");
            assert!(toml.contains(&format!("source = \"{text}\"")), "{toml}");
            let back: Wrapper = toml::from_str(&toml).expect("deserialize");
            assert_eq!(back.source, source);
        }
    }

    #[test]
    fn manifest_plugin_serde_roundtrips_every_field() {
        let mut manifest = ManifestPlugin::from(&plugin());
        manifest.signature_key_id = Some(String::from("0123456789abcdef"));
        manifest.signature_hash = Some(hash(4));

        let text = toml::to_string(&manifest).expect("serialize");
        let back: ManifestPlugin = toml::from_str(&text).expect("deserialize");
        assert_eq!(back, manifest);
        assert!(text.contains("fastform:brush@1"));
        assert!(text.contains("signature_key_id"));
    }

    #[test]
    fn target_set_normalizes_dependencies_and_interfaces() {
        let mut first = plugin();
        first.id = plugin_id("com.example.b");
        first.version = PrefixVersion::new(1, 0, 0);
        first.interfaces = vec![
            InterfaceRef {
                name: InterfaceName::new("fastform:z").expect("valid"),
                version: 1,
            },
            InterfaceRef {
                name: InterfaceName::new("fastform:a").expect("valid"),
                version: 1,
            },
        ];

        let mut dependent = plugin();
        dependent.version = PrefixVersion::new(2, 0, 0);
        dependent.dependencies = vec![PluginRef {
            id: plugin_id("com.example.b"),
            version: PrefixVersion::new(1, 0, 0),
        }];

        let set = TargetSet::new(vec![first, dependent]).expect("valid set");
        assert_eq!(set.plugins()[0].interfaces[0].name.as_str(), "fastform:a");
    }
}
