//! `plugin.toml`: the plugin manifest.
//!
//! The manifest is strict: every unknown field is a load error, because a
//! silently ignored field is a silently disabled protection. Shapes follow
//! `design/41 §2` plus the `design/45 §9` additions (`capabilities.embedded`,
//! `capabilities.document.resources`, `activation.on_media_type`).
//!
//! M1 deferral: `entry.kind = "declarative"` has a kind-dependent shape
//! (`plugin.api_level` and `limits` are absent for data-only packages). M1
//! deliberately keeps one strict shape instead of a large `oneOf`; the host
//! enforces the kind-specific fields at load time. Splitting the schema is
//! deferred to the first declarative package, together with its `tree_hash`
//! rule.

use std::collections::BTreeMap;
use std::fmt;

use fastform_api::{MediaType, PluginId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::capabilities::HostRequirements;

/// A plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Manifest format version.
    pub schema: u32,
    /// Plugin identity and promotion metadata.
    pub plugin: Plugin,
    /// How the host loads the plugin.
    pub entry: Entry,
    /// Interfaces the plugin provides and requires.
    pub interfaces: Interfaces,
    /// Inter-plugin service surface.
    pub services: Services,
    /// Declarative activation triggers.
    pub activation: Activation,
    /// Capabilities checked at every boundary.
    pub capabilities: Capabilities,
    /// What the plugin may do outside the document.
    pub permissions: Permissions,
    /// Upper bounds the host may lower but never raise.
    pub limits: Limits,
    /// Exact plugin dependencies.
    pub dependencies: BTreeMap<String, String>,
    /// Exact optional plugin dependencies.
    pub optional_dependencies: BTreeMap<String, String>,
    /// Optional icons and parameter schema.
    pub assets: Option<Assets>,
    /// Optional reproducibility metadata.
    pub build: Option<Build>,
    /// Artifact signature.
    pub signature: Signature,
}

/// A schema-2 plugin manifest with `[host_requirements]` (`design/48 §4.9`,
/// C4).
///
/// The historical schema 1 lives in [`Manifest`] and in
/// `contracts/schema/v1/plugin.schema.json`; v2 is additive and requires the
/// explicit `[host_requirements]` table so host feature requirements never
/// hide inside `[capabilities]` or `[interfaces]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManifestV2 {
    /// Manifest format version; must be 2.
    pub schema: u32,
    /// Plugin identity and promotion metadata.
    pub plugin: Plugin,
    /// How the host loads the plugin.
    pub entry: Entry,
    /// Interfaces the plugin provides and requires.
    pub interfaces: Interfaces,
    /// Inter-plugin service surface.
    pub services: Services,
    /// Declarative activation triggers.
    pub activation: Activation,
    /// Capabilities checked at every boundary.
    pub capabilities: Capabilities,
    /// Closed host features the plugin requires.
    pub host_requirements: HostRequirements,
    /// What the plugin may do outside the document.
    pub permissions: Permissions,
    /// Upper bounds the host may lower but never raise.
    pub limits: Limits,
    /// Exact plugin dependencies.
    pub dependencies: BTreeMap<String, String>,
    /// Exact optional plugin dependencies.
    pub optional_dependencies: BTreeMap<String, String>,
    /// Optional icons and parameter schema.
    pub assets: Option<Assets>,
    /// Optional reproducibility metadata.
    pub build: Option<Build>,
    /// Artifact signature.
    pub signature: Signature,
}

/// A schema-2 manifest that cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestV2Error {
    /// Field or section that failed.
    pub field: &'static str,
    /// Human-readable explanation.
    pub message: String,
}

impl std::fmt::Display for ManifestV2Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.field, self.message)
    }
}

impl std::error::Error for ManifestV2Error {}

impl ManifestV2 {
    /// Validates the schema version, the host feature list and the semantic
    /// rules shared with schema 1.
    ///
    /// # Errors
    ///
    /// Returns the offending field when the schema is not 2, the host
    /// requirements are invalid, or a plugin id/media type is malformed.
    pub fn validate(&self) -> Result<(), ManifestV2Error> {
        if self.schema != crate::capabilities::HOST_REQUIREMENTS_SCHEMA {
            return Err(ManifestV2Error {
                field: "schema",
                message: format!("expected schema 2, found {}", self.schema),
            });
        }
        self.host_requirements
            .validate()
            .map_err(|error| ManifestV2Error {
                field: "host_requirements.features",
                message: error.to_string(),
            })?;
        validate_common(
            &self.capabilities,
            &self.activation,
            &self.plugin.id,
            &self.dependencies,
            &self.optional_dependencies,
        )
        .map_err(|error| ManifestV2Error {
            field: error.field,
            message: error.reason.to_owned(),
        })
    }

    /// Exact `api_level` equality against the host API level.
    #[must_use]
    pub const fn accepts_host_api(&self, host_api: u32) -> bool {
        self.plugin.api_level == host_api
    }
}

/// Parses and validates a schema-2 `plugin.toml`.
///
/// # Errors
///
/// Returns a parse error for malformed TOML, an unknown field or a type
/// mismatch, and a validation error for an unsupported schema or invalid
/// host requirements.
pub fn parse_manifest_v2(text: &str) -> Result<ManifestV2, ManifestV2Error> {
    let manifest: ManifestV2 = toml::from_str(text).map_err(|error| ManifestV2Error {
        field: "manifest",
        message: error.to_string(),
    })?;
    manifest.validate()?;
    Ok(manifest)
}

/// Plugin identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plugin {
    /// Reverse-DNS id, immutable forever.
    pub id: String,
    /// Human-readable name, at most 48 bytes.
    pub name: String,
    /// Exact semantic version, never a range.
    pub version: String,
    /// API level the plugin is built against.
    pub api_level: u32,
    /// Minimum host version.
    pub min_host: String,
    /// SPDX license expression.
    pub license: String,
    /// Authors.
    pub authors: Vec<String>,
    /// Short description, at most 280 bytes.
    pub description: String,
    /// Optional project page.
    pub homepage: Option<String>,
    /// Claimed promotion tier.
    pub tier: Tier,
}

/// Claimed promotion tier; the host verifies it against the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Bundled with the host.
    Core,
    /// Reviewed by the project.
    Verified,
    /// Published by a third party.
    Community,
    /// Loaded from a local path.
    Local,
}

/// How the host loads the plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Loader kind.
    pub kind: EntryKind,
    /// Artifact path inside the archive; empty for `declarative`.
    pub path: String,
    /// BLAKE3 of the artifact file or of the data tree.
    pub component_hash: String,
    /// BLAKE3 of the `wit/` tree, the contract identity.
    pub wit_hash: String,
    /// Name of the custom section that pins the API level inside the artifact.
    pub api_section: String,
}

/// Loader kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EntryKind {
    /// A WASM component.
    WasmComponent,
    /// Rust code linked into a dedicated host build.
    StaticRust,
    /// A data-only package.
    Declarative,
}

/// Interfaces the plugin provides and requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Interfaces {
    /// Interface names this plugin implements.
    pub provides: Vec<String>,
    /// Interface names this plugin consumes.
    pub requires: Vec<String>,
}

/// Inter-plugin service surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Services {
    /// Services this plugin provides.
    pub provides: Vec<String>,
    /// Services this plugin consumes.
    pub requires: Vec<ServiceRequirement>,
}

/// One required service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceRequirement {
    /// Service identity.
    pub id: String,
    /// Whether the host may start without the service.
    pub optional: bool,
}

/// Declarative activation triggers; no code runs before one fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    /// Tools that activate the plugin.
    pub on_tool: Vec<String>,
    /// Selection kinds that activate the plugin.
    pub on_selection_kind: Vec<String>,
    /// URI patterns that activate the plugin.
    pub on_uri: Vec<String>,
    /// Media types the plugin can present, for example `application/pdf`.
    pub on_media_type: Vec<String>,
}

/// Capabilities checked at every boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Document access.
    pub document: DocumentCapabilities,
    /// Plugin-owned storage.
    pub storage: StorageCapabilities,
    /// UI surface.
    pub ui: UiCapabilities,
    /// AI actions.
    pub ai: AiCapabilities,
    /// Access to other plugins.
    pub interop: InteropCapabilities,
    /// Media types the plugin can render as an embedded document.
    pub embedded: Vec<String>,
}

/// Document access capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocumentCapabilities {
    /// How much of the document may be read.
    pub read: DocumentRead,
    /// How much of the document may be written.
    pub write: DocumentWrite,
    /// History access; always `false` in v0.
    pub history: bool,
    /// Access to resources embedded in the document, not to the filesystem.
    pub resources: DocumentResources,
}

/// Document read scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DocumentRead {
    /// No document access.
    None,
    /// The selected objects only.
    Selection,
    /// The current page.
    Page,
    /// The whole document.
    All,
}

/// Document write scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DocumentWrite {
    /// Read-only.
    None,
    /// Objects the plugin created.
    OwnLayer,
    /// Any object in the scene.
    Scene,
}

/// Access to document-embedded resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DocumentResources {
    /// No embedded resources.
    None,
    /// Read embedded resources such as PDFs.
    Read,
}

impl DocumentResources {
    /// Returns the wire string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Read => "read",
        }
    }
}

/// Plugin-owned storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StorageCapabilities {
    /// Whether the plugin may use its own storage directory.
    pub own: bool,
}

/// UI surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiCapabilities {
    /// Panel kind.
    pub panel: PanelKind,
}

/// Panel kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PanelKind {
    /// No panel.
    None,
    /// A declarative panel.
    Declarative,
    /// A sandboxed iframe, web hosts only.
    SandboxedIframe,
}

/// AI action capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AiCapabilities {
    /// Whether the plugin may invoke AI actions.
    pub invoke: bool,
}

/// Access to other plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InteropCapabilities {
    /// Plugin ids whose services may be called.
    pub other_plugin: Vec<String>,
}

/// What the plugin may do outside the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// Domain allowlist; empty means no network at all.
    pub network: Vec<String>,
    /// Filesystem scope, separate from document resources.
    pub filesystem: Filesystem,
    /// Clipboard access.
    pub clipboard: Clipboard,
}

/// External filesystem scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Filesystem {
    /// No filesystem access.
    None,
    /// The plugin data directory only.
    DataDir,
    /// User-granted paths.
    Scoped,
}

/// Clipboard access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Clipboard {
    /// No clipboard access.
    None,
    /// Write only.
    Write,
    /// Read and write.
    Read,
}

/// Upper bounds the host may lower but never raise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Memory per instance, in megabytes.
    pub memory_mb: u32,
    /// Soft frame budget, in microseconds.
    pub frame_budget_us: u32,
    /// Soft CPU budget per second, in milliseconds.
    pub cpu_ms_per_sec: u32,
    /// Hard wall-clock budget per call, in milliseconds.
    pub wall_ms_per_op: u32,
    /// Storage quota, in megabytes.
    pub storage_mb: u32,
}

/// Optional manifest assets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Assets {
    /// 128×128 PNG icon.
    pub icons: String,
    /// JSON Schema of `[plugin.settings]`.
    pub params: String,
}

/// Optional reproducibility metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Build {
    /// Whether the artifact build is reproducible.
    pub reproducible: bool,
    /// Toolchain that produced the artifact.
    pub toolchain: String,
}

/// Artifact signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    /// Signature scheme.
    pub scheme: String,
    /// Public key in the scheme's encoding.
    pub public_key: String,
    /// Signature file inside the archive.
    pub file: String,
}

/// A semantic manifest error that serde cannot express.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    /// Field that failed validation.
    pub field: &'static str,
    /// Rejected value.
    pub value: String,
    /// Why the value is invalid.
    pub reason: &'static str,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} = {:?}: {}",
            self.field, self.value, self.reason
        )
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    /// Validates the values serde cannot: plugin ids, media types and
    /// dependency ids.
    ///
    /// # Errors
    ///
    /// Returns the first invalid value with the field that contains it.
    pub fn validate(&self) -> Result<(), ManifestError> {
        validate_common(
            &self.capabilities,
            &self.activation,
            &self.plugin.id,
            &self.dependencies,
            &self.optional_dependencies,
        )
    }
}

/// Semantic rules shared by the schema-1 and schema-2 manifests.
fn validate_common(
    capabilities: &Capabilities,
    activation: &Activation,
    plugin_id: &str,
    dependencies: &BTreeMap<String, String>,
    optional_dependencies: &BTreeMap<String, String>,
) -> Result<(), ManifestError> {
    if capabilities.document.history {
        return Err(ManifestError {
            field: "capabilities.document.history",
            value: String::from("true"),
            reason: "history access must stay false in the MVP",
        });
    }
    validate_plugin_id("plugin.id", plugin_id)?;
    for media_type in &activation.on_media_type {
        validate_media_type("activation.on_media_type", media_type)?;
    }
    for media_type in &capabilities.embedded {
        validate_media_type("capabilities.embedded", media_type)?;
    }
    for id in dependencies.keys() {
        validate_plugin_id("dependencies", id)?;
    }
    for id in optional_dependencies.keys() {
        validate_plugin_id("optional_dependencies", id)?;
    }
    for id in &capabilities.interop.other_plugin {
        validate_plugin_id("capabilities.interop.other_plugin", id)?;
    }
    Ok(())
}

/// Rejects a string that is not a reverse-DNS plugin id.
fn validate_plugin_id(field: &'static str, value: &str) -> Result<(), ManifestError> {
    if PluginId::new(value).is_some() {
        Ok(())
    } else {
        Err(ManifestError {
            field,
            value: value.to_owned(),
            reason: "expected a reverse-DNS plugin id over [a-z0-9.-]",
        })
    }
}

/// Rejects a string that is not a lowercase media type.
fn validate_media_type(field: &'static str, value: &str) -> Result<(), ManifestError> {
    if MediaType::new(value).is_some() {
        Ok(())
    } else {
        Err(ManifestError {
            field,
            value: value.to_owned(),
            reason: "expected a lowercase type/subtype media type",
        })
    }
}

/// Projects a `plugin.toml` fragment into the canonical capability vocabulary
/// shared with the store (`design/47 §9.6`).
///
/// This is the lock writer's half of
/// `contracts/fixtures/store/capability_projection.tsv`: the store checker runs
/// the same projection independently, and both are pinned by the fixture. The
/// walk covers `[capabilities]` and `[permissions]`; the latter gets the
/// `permissions.` prefix. Strings and integers render as `path=value`, `true`
/// renders as the bare path, and `false`, `null`, empty arrays and empty tables
/// are omitted. Non-empty arrays render as `path=[sorted,values]`; empty
/// strings and duplicates are rejected because `[""]` would be ambiguous with
/// an omitted array.
///
/// # Errors
///
/// Returns a [`ManifestError`] with `field = "capabilities"` when the fragment
/// is not a TOML table, a leaf is a float or datetime, an array holds a
/// non-string or an empty string, or an array value occurs twice.
pub fn project_capabilities(plugin_toml: &str) -> Result<Vec<String>, ManifestError> {
    let value: toml::Value = plugin_toml.parse().map_err(|_| projection_error())?;
    let table = value.as_table().ok_or_else(projection_error)?;
    project_value(table)
}

/// The single `capabilities` mismatch, matching the store's `ManifestMismatch`.
fn projection_error() -> ManifestError {
    ManifestError {
        field: "capabilities",
        value: String::new(),
        reason: "invalid capability projection",
    }
}

/// Walks the two capability sections and returns sorted unique leaves.
fn project_value(table: &toml::Table) -> Result<Vec<String>, ManifestError> {
    let mut projected = Vec::new();
    for (section, prefix) in [("capabilities", ""), ("permissions", "permissions")] {
        let Some(value) = table.get(section) else {
            continue;
        };
        let nested = value.as_table().ok_or_else(projection_error)?;
        project_table(prefix, nested, &mut projected)?;
    }

    projected.sort();
    if projected.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(projection_error());
    }
    Ok(projected)
}

/// Walks one capability table and emits sorted leaf lines.
fn project_table(
    prefix: &str,
    table: &toml::Table,
    projected: &mut Vec<String>,
) -> Result<(), ManifestError> {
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
            toml::Value::Float(_) | toml::Value::Datetime(_) => {
                return Err(projection_error());
            }
        }
    }
    Ok(())
}

/// Emits a non-empty string array as `path=[a,b]` with sorted unique values.
fn project_array(
    path: &str,
    items: &[toml::Value],
    projected: &mut Vec<String>,
) -> Result<(), ManifestError> {
    if items.is_empty() {
        return Ok(());
    }

    let mut values = Vec::with_capacity(items.len());
    for item in items {
        let value = item.as_str().ok_or_else(projection_error)?;
        if value.is_empty() {
            return Err(projection_error());
        }
        values.push(value.to_owned());
    }
    values.sort();
    if values.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(projection_error());
    }
    projected.push(format!("{path}=[{}]", values.join(",")));
    Ok(())
}
