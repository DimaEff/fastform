#![forbid(unsafe_code)]

//! TOML-side contracts for `FastForm`: the plugin manifest, the application
//! config, the lockfile, and the JSON Schemas generated from these types.
//!
//! The Rust types in this crate are the single source of truth. The JSON
//! Schemas under `contracts/schema/v1/` are generated artifacts and are
//! checked byte-for-byte by `xtask codegen --check`.

#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `CapabilitySet` and host requirements contracts"
)]
pub mod capabilities;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `Config`/`ResolvedConfig`; the prefix is the contract name"
)]
pub mod config;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `Lock`; the name is the contract name"
)]
pub mod lock;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `Manifest`; the name is the contract name"
)]
pub mod manifest;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `SafeRelPath`; the name is the contract"
)]
pub mod path;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the schema renderer; the name is the artifact kind"
)]
pub mod schema;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `UiNode` contract helpers; the name is the contract name"
)]
pub mod ui;

use std::path::Path;

use fastform_api::{
    BrushEngine, BrushInfo, BrushResolver, Eraser, PluginIdRef, PluginRef, PrefixVersion, ToolId,
};
use fastform_plugin_brush_eraser::Eraser as EraserTool;
use fastform_plugin_brush_pencil::Pencil;

/// The single static brush registry (`design/46 §7.1`).
static PENCIL: Pencil = Pencil;

/// The single static T0 eraser registry (`design/48 §4.3`).
static ERASER: EraserTool = EraserTool;

/// The tool id of the built-in host T0 selection tool (`design/48 §4.4`).
pub const SELECTION_TOOL_ID: ToolId = ToolId("com.fastform.selection");

/// Capability bit: the brush exposes the common `size` control
/// (`design/49 §5`).
pub const BRUSH_CAPABILITY_SIZE: u32 = 1;

/// Capability bit: the brush exposes the common `opacity` control
/// (`design/49 §5`).
pub const BRUSH_CAPABILITY_OPACITY: u32 = 2;

/// Capability bit: the brush exposes the common `color` control
/// (`design/49 §5`).
pub const BRUSH_CAPABILITY_COLOR: u32 = 4;

/// The common-parameter defaults of a registered brush (`design/48 §2.5`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushDefaults {
    /// Default stroke width.
    pub size: f32,
    /// Default opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Default opaque colour as `RGBA8`.
    pub color: u32,
}

/// Returns the brush registered under `id`.
///
/// The registry lives in `compose` so `ffi` never depends on a plugin crate
/// directly; `id` and the returned trait object are the whole surface.
#[must_use]
pub fn brush_engine(id: PluginIdRef<'_>) -> Option<&'static dyn BrushEngine> {
    if id == PENCIL.id() {
        Some(&PENCIL)
    } else {
        None
    }
}

/// Returns every registered brush in stable registration order.
#[must_use]
pub fn brush_list() -> Vec<&'static dyn BrushEngine> {
    vec![&PENCIL]
}

/// Returns the static brush information from [`BrushEngine::info`].
///
/// `None` means the brush id is not registered.
#[must_use]
pub fn brush_info(id: PluginIdRef<'_>) -> Option<BrushInfo<'static>> {
    let engine = brush_engine(id)?;
    let info = engine.info();
    Some(BrushInfo {
        name: info.name,
        icon: info.icon,
        params_schema: info.params_schema,
    })
}

/// Returns the display name of the brush registered under `id`.
#[must_use]
pub fn brush_name(id: PluginIdRef<'_>) -> Option<&'static str> {
    Some(brush_info(id)?.name)
}

/// Returns the `PNG` icon bytes of the brush registered under `id`.
#[must_use]
pub fn brush_icon(id: PluginIdRef<'_>) -> Option<&'static [u8]> {
    Some(brush_info(id)?.icon)
}

/// Returns the `JSON Schema` of the brush's `extra` parameters.
#[must_use]
pub fn brush_schema(id: PluginIdRef<'_>) -> Option<&'static str> {
    Some(brush_info(id)?.params_schema)
}

/// Returns the canonical-CBOR defaults of the brush's `extra` map.
///
/// The values are taken from the `default` annotations of `params_schema`:
/// `number` defaults are narrowed to `f32` and encoded in their shortest
/// exact CBOR width, `integer` defaults as integers and strings/booleans as
/// themselves. The map is RFC 8949 §4.2.1 canonical.
#[must_use]
pub fn brush_defaults(id: PluginIdRef<'_>) -> Option<Vec<u8>> {
    let schema = brush_schema(id)?;
    schema_defaults_cbor(schema)
}

/// Returns the exact plugin version recorded in a brush id.
#[must_use]
pub fn brush_version(id: PluginIdRef<'_>) -> Option<PrefixVersion> {
    (id == PENCIL.id()).then_some(Pencil::VERSION)
}

/// Returns the exact plugin `api_level` of the brush.
#[must_use]
pub fn brush_api_level(id: PluginIdRef<'_>) -> Option<u32> {
    (id == PENCIL.id()).then_some(Pencil::API_LEVEL)
}

/// Returns the common-control capability bits the brush supports.
#[must_use]
pub fn brush_capabilities(id: PluginIdRef<'_>) -> Option<u32> {
    (id == PENCIL.id())
        .then_some(BRUSH_CAPABILITY_SIZE | BRUSH_CAPABILITY_OPACITY | BRUSH_CAPABILITY_COLOR)
}

/// Resolves strokes against the static brush registry by exact id and version.
///
/// The core receives this resolver as `&dyn BrushResolver`; it never reads the
/// registry directly.
#[derive(Clone, Copy, Debug, Default)]
pub struct RegistryBrushResolver;

impl BrushResolver for RegistryBrushResolver {
    fn resolves(&self, brush: &PluginRef) -> bool {
        let id = PluginIdRef(brush.id.as_str());
        brush_engine(id).is_some() && brush_version(id) == Some(brush.version)
    }
}

/// Returns the brush's default common parameters.
#[must_use]
pub fn brush_default_common(id: PluginIdRef<'_>) -> Option<BrushDefaults> {
    (id == PENCIL.id()).then_some(BrushDefaults {
        size: Pencil::DEFAULT_SIZE,
        opacity: Pencil::DEFAULT_OPACITY,
        color: Pencil::DEFAULT_COLOR,
    })
}

/// Extracts `params_schema` defaults into canonical-CBOR bytes.
fn schema_defaults_cbor(schema: &str) -> Option<Vec<u8>> {
    let value: serde_json::Value = serde_json::from_str(schema).ok()?;
    let properties = value.get("properties")?.as_object()?;
    let mut entries = Vec::new();
    for (key, property) in properties {
        let object = property.as_object()?;
        let Some(default) = object.get("default") else {
            continue;
        };
        let kind = object.get("type")?.as_str()?;
        entries.push((
            cbor2::Value::from(key.as_str()),
            default_value(kind, default)?,
        ));
    }
    cbor2::to_canonical_vec(&cbor2::Value::Map(entries)).ok()
}

/// Encodes one JSON Schema default according to its declared type.
fn default_value(kind: &str, value: &serde_json::Value) -> Option<cbor2::Value> {
    match kind {
        "number" => {
            let narrowed = narrow_f32(value.as_f64()?)?;
            Some(cbor2::Value::from(narrowed))
        }
        "integer" => {
            if let Some(signed) = value.as_i64() {
                Some(cbor2::Value::from(signed))
            } else {
                value.as_u64().map(cbor2::Value::from)
            }
        }
        "boolean" => Some(cbor2::Value::Bool(value.as_bool()?)),
        "string" => Some(cbor2::Value::from(value.as_str()?)),
        _ => None,
    }
}

/// Narrows a finite JSON number to the `f32` parameter domain.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "schema defaults are brush `f32` parameters; the cast is the documented narrowing"
)]
fn narrow_f32(number: f64) -> Option<f32> {
    let value = number as f32;
    value.is_finite().then_some(value)
}

/// Returns the T0 eraser registered under `id`.
///
/// The registry lives in `compose` so `ffi` never depends on a plugin crate
/// directly; `id` and the returned trait object are the whole surface.
#[must_use]
pub fn eraser(id: PluginIdRef<'_>) -> Option<&'static dyn Eraser> {
    if id.as_str() == ERASER.id().as_str() {
        Some(&ERASER)
    } else {
        None
    }
}

/// Returns the tool id of the built-in host T0 selection tool.
///
/// The selection tool itself is implemented in `fastform-core`
/// (`core::tools::selection`); the registry entry records its stable id.
#[must_use]
pub const fn selection() -> ToolId {
    SELECTION_TOOL_ID
}

pub use capabilities::{
    Arch, ArtifactMetadata, CapabilityMapping, CapabilityPermissions, CapabilityRequirements,
    CapabilitySet, HostFeature, HostRequirements, HostRequirementsError, validate_capabilities,
    validate_capability_requirements,
};
pub use config::{
    BUILTIN_PRESETS, Config, ConfigError, Preset, ResolvedConfig, config_hash, config_hash_string,
    resolve_config,
};
pub use lock::Lock;
pub use manifest::{
    Manifest, ManifestV2, ManifestV2Error, parse_manifest_v2, project_capabilities,
};
pub use path::{MAX_PATH_BYTES, MAX_PATH_COMPONENT_BYTES, PathError, SafeRelPath};
pub use schema::{
    capabilities_schema, config_schema, generated_files, generated_json, lock_schema,
    plugin_schema, plugin_v2_schema,
};
pub use ui::{normalize_panel, render_ui_tokens, validate_panel, validate_ui_node};

/// Version of every TOML contract and of the generated schemas.
pub const CONTRACT_VERSION: u32 = 1;

/// Base URL of the generated JSON Schema `$id`s.
pub const SCHEMA_ID_BASE: &str = "https://fastform.dev/schema/v1";

/// Comment written into every generated schema.
pub const SCHEMA_COMMENT: &str = "generated by xtask codegen; do not edit";

/// Repository-relative directory that holds the generated schemas.
pub const SCHEMA_DIR: &str = "contracts/schema/v1";

/// Repository-relative directory that holds the positive and negative TOML
/// examples.
pub const EXAMPLES_DIR: &str = "contracts/examples/v1";

/// Renders and writes every generated artifact under `root`.
///
/// The caller owns the write decision; `xtask codegen --check` compares the
/// in-memory output instead of calling this function.
///
/// # Errors
///
/// Returns the first filesystem error while creating a directory or writing a
/// file.
pub fn generate_all(root: &Path) -> std::io::Result<()> {
    for (relative, contents) in generated_files(root)? {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, contents)?;
    }
    Ok(())
}

/// Lowercase hexadecimal encoding without an external `hex` crate.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut text, "{byte:02x}").expect("writing into a String cannot fail");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::RegistryBrushResolver;
    use fastform_api::{BrushResolver, PluginId, PluginRef, PrefixVersion};

    fn plugin(id: &str, version: PrefixVersion) -> PluginRef {
        PluginRef {
            id: PluginId::new(id).expect("valid plugin id"),
            version,
        }
    }

    #[test]
    fn brush_resolver_matches_exact_id_and_version() {
        let resolver = RegistryBrushResolver;
        let pencil_id = "com.fastform.brush.pencil";
        assert!(resolver.resolves(&plugin(pencil_id, PrefixVersion::new(0, 1, 0))));
        assert!(!resolver.resolves(&plugin(pencil_id, PrefixVersion::new(0, 2, 0))));
        assert!(!resolver.resolves(&plugin("com.example.unknown", PrefixVersion::new(0, 1, 0))));

        // A closure resolver works through the blanket impl in core paths.
        let only_pencil = |brush: &PluginRef| {
            brush.id == PluginId::new(pencil_id).expect("valid id")
                && brush.version == PrefixVersion::new(0, 1, 0)
        };
        assert!(only_pencil.resolves(&plugin(pencil_id, PrefixVersion::new(0, 1, 0))));
        assert!(!only_pencil.resolves(&plugin(pencil_id, PrefixVersion::new(1, 0, 0))));
        let none = |_: &PluginRef| false;
        assert!(!none.resolves(&plugin(pencil_id, PrefixVersion::new(0, 1, 0))));
    }
}
