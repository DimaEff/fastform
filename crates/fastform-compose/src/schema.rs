//! JSON Schema artifacts generated from the Rust contract types.
//!
//! Schemas are JSON Schema 2020-12, key-sorted, with a stable `$id` and
//! `$comment`. `generated.json` records the schema hashes and the hashes of
//! the handwritten CDDL oracles, so a consumer can pin the exact contract
//! bytes. `xtask codegen --check` renders these bytes in memory and compares
//! them with the committed files.

use std::io;
use std::path::{Path, PathBuf};

use schemars::{Schema, schema_for};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::lock::Lock;
use crate::manifest::Manifest;
use crate::{CONTRACT_VERSION, SCHEMA_COMMENT, SCHEMA_DIR, config::Config, hex};

/// File name of the plugin manifest schema.
pub const PLUGIN_SCHEMA_FILE: &str = "plugin.schema.json";

/// File name of the application config schema.
pub const CONFIG_SCHEMA_FILE: &str = "config.schema.json";

/// File name of the lockfile schema.
pub const LOCK_SCHEMA_FILE: &str = "lock.schema.json";

/// File name of the generated-artifact registry.
pub const GENERATED_FILE: &str = "generated.json";

/// Repository-relative directory of the schema-2 manifest.
pub const V2_SCHEMA_DIR: &str = "contracts/schema/v2";

/// Repository-relative path of the schema-2 plugin manifest.
pub const PLUGIN_V2_SCHEMA_PATH: &str = "contracts/schema/v2/plugin.schema.json";

/// Repository-relative path of the capability requirements schema.
pub const CAPABILITIES_SCHEMA_PATH: &str = "contracts/schema/capabilities.schema.json";

/// Handwritten CDDL oracles listed in `generated.json` but never generated.
pub const CDDL_FILES: [&str; 2] = ["changeset.cddl", "document.cddl"];

/// The `plugin.toml` JSON Schema.
#[must_use]
pub fn plugin_schema() -> String {
    render(schema_for!(Manifest), "plugin")
}

/// The schema-2 `plugin.toml` JSON Schema with `[host_requirements]`.
#[must_use]
pub fn plugin_v2_schema() -> String {
    render_for(
        schema_for!(crate::manifest::ManifestV2),
        &format!(
            "{}/{}",
            crate::SCHEMA_ID_BASE.replace("/v1", "/v2"),
            PLUGIN_SCHEMA_FILE
        ),
    )
}

/// The capability requirements JSON Schema (`design/48 §4.9`).
#[must_use]
pub fn capabilities_schema() -> String {
    render_for(
        schema_for!(crate::capabilities::CapabilityRequirements),
        "https://fastform.dev/schema/capabilities.schema.json",
    )
}

/// The `config.toml` JSON Schema.
#[must_use]
pub fn config_schema() -> String {
    render(schema_for!(Config), "config")
}

/// The `fastform.lock` JSON Schema.
#[must_use]
pub fn lock_schema() -> String {
    render(schema_for!(Lock), "lock")
}

/// Validates `value` against the JSON Schema at `root.join(relative)`.
///
/// # Errors
///
/// Returns the read, parse, schema-compilation or validation error as text.
pub fn validate_instance(root: &Path, relative: &str, value: &Value) -> Result<(), String> {
    let path = root.join(relative);
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let schema: Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let validator =
        json_schema_validator(&schema).map_err(|error| format!("{}: {error}", path.display()))?;
    validator
        .validate(value)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Compiles one JSON Schema value with the repository's 2020-12 options.
///
/// # Errors
///
/// Returns the schema compilation error as text.
pub fn json_schema_validator(schema: &Value) -> Result<jsonschema::Validator, String> {
    jsonschema::options()
        .should_validate_formats(true)
        .build(schema)
        .map_err(|error| error.to_string())
}

/// Every generated artifact, as repository-relative paths and exact bytes.
///
/// `root` is needed only to hash the handwritten CDDL oracles into
/// `generated.json`. The order is stable so two runs are directly comparable.
///
/// # Errors
///
/// Returns the filesystem error when a CDDL oracle cannot be read.
pub fn generated_files(root: &Path) -> io::Result<Vec<(PathBuf, String)>> {
    let plugin = plugin_schema();
    let config = config_schema();
    let lock = lock_schema();
    let plugin_v2 = plugin_v2_schema();
    let capabilities = capabilities_schema();
    let generated = registry_json(root, &plugin, &config, &lock, &plugin_v2, &capabilities)?;
    Ok(vec![
        (schema_path(PLUGIN_SCHEMA_FILE), plugin),
        (schema_path(CONFIG_SCHEMA_FILE), config),
        (schema_path(LOCK_SCHEMA_FILE), lock),
        (PathBuf::from(PLUGIN_V2_SCHEMA_PATH), plugin_v2),
        (PathBuf::from(CAPABILITIES_SCHEMA_PATH), capabilities),
        (schema_path(GENERATED_FILE), generated),
    ])
}

/// The generated-artifact registry.
///
/// The registry is a pure function of the schemas and the committed CDDL, so
/// `xtask codegen --check` detects a hand edit of any of them.
///
/// # Errors
///
/// Returns the filesystem error when a CDDL oracle cannot be read.
pub fn generated_json(root: &Path) -> io::Result<String> {
    registry_json(
        root,
        &plugin_schema(),
        &config_schema(),
        &lock_schema(),
        &plugin_v2_schema(),
        &capabilities_schema(),
    )
}

/// Renders the registry from already-rendered schema texts.
fn registry_json(
    root: &Path,
    plugin: &str,
    config: &str,
    lock: &str,
    plugin_v2: &str,
    capabilities: &str,
) -> io::Result<String> {
    let mut schemas = Map::new();
    for (name, id, text) in [
        ("plugin", schema_id("plugin"), plugin),
        ("config", schema_id("config"), config),
        ("lock", schema_id("lock"), lock),
        (
            "plugin_v2",
            "https://fastform.dev/schema/v2/plugin.schema.json".to_owned(),
            plugin_v2,
        ),
        (
            "capabilities",
            "https://fastform.dev/schema/capabilities.schema.json".to_owned(),
            capabilities,
        ),
    ] {
        let mut entry = Map::new();
        entry.insert("id".to_owned(), json!(id));
        entry.insert("sha256".to_owned(), json!(sha256_hex(text.as_bytes())));
        schemas.insert(name.to_owned(), Value::Object(entry));
    }

    let mut handwritten = Map::new();
    for file in CDDL_FILES {
        let bytes = std::fs::read(root.join(schema_path(file)))?;
        handwritten.insert(file.to_owned(), json!(sha256_hex(&bytes)));
    }

    let registry = json!({
        "schema_version": CONTRACT_VERSION,
        "schemas": Value::Object(schemas),
        "handwritten": Value::Object(handwritten),
    });
    Ok(pretty(&registry))
}

/// Renders one schema with its `$id`, `$comment` and TOML-safe integer bounds.
fn render(schema: Schema, name: &str) -> String {
    render_for(schema, &schema_id(name))
}

/// Renders one schema with an explicit `$id`.
fn render_for(schema: Schema, id: &str) -> String {
    let mut value = schema.to_value();
    let object = value
        .as_object_mut()
        .expect("a derived root schema is an object");
    object.insert("$id".to_owned(), json!(id));
    object.insert("$comment".to_owned(), json!(SCHEMA_COMMENT));
    clamp_integer_maximums(&mut value);
    pretty(&value)
}

/// `$id` of a schema by short name.
fn schema_id(name: &str) -> String {
    format!("{}/{name}.schema.json", crate::SCHEMA_ID_BASE)
}

/// Repository-relative path of a generated file.
fn schema_path(file: &str) -> PathBuf {
    PathBuf::from(SCHEMA_DIR).join(file)
}

/// Serializes pretty JSON with sorted keys and a trailing newline.
fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("JSON values always serialize");
    text.push('\n');
    text
}

/// Gives every `integer` schema a `maximum` the Rust type and TOML both
/// allow.
///
/// TOML integers are `i64`, so `u64` clamps to `i64::MAX`; narrower types
/// keep their own bound (`u32` stays `4294967295`). A float `maximum` that is
/// integral and in range is normalized to an integer.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the float branch checks integrality and the i64 range before casting"
)]
fn clamp_integer_maximums(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if object.get("type").and_then(Value::as_str) == Some("integer") {
                let limit = maximum_for_format(object.get("format").and_then(Value::as_str));
                let maximum = object.get("maximum").and_then(normalized_maximum);
                let normalized = maximum.map_or(limit, |maximum| maximum.min(limit));
                if object.get("maximum").and_then(Value::as_i64) != Some(normalized) {
                    object.insert("maximum".to_owned(), json!(normalized));
                }
            }
            for item in object.values_mut() {
                clamp_integer_maximums(item);
            }
        }
        Value::Array(items) => {
            for item in items {
                clamp_integer_maximums(item);
            }
        }
        _ => {}
    }
}

/// The largest value a JSON Schema `format` can carry within TOML.
fn maximum_for_format(format: Option<&str>) -> i64 {
    match format {
        Some("uint8") => i64::from(u8::MAX),
        Some("uint16") => i64::from(u16::MAX),
        Some("uint32") => i64::from(u32::MAX),
        Some("int8") => i64::from(i8::MAX),
        Some("int16") => i64::from(i16::MAX),
        Some("int32") => i64::from(i32::MAX),
        // `uint64`, `int64`, `usize` and unformatted integers all clamp to the
        // TOML integer range.
        _ => i64::MAX,
    }
}

/// Converts a JSON `maximum` into an `i64` when it is integral and in range.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "the branch proves the value is integral and inside the i64 range"
)]
fn normalized_maximum(maximum: &Value) -> Option<i64> {
    if let Some(value) = maximum.as_i64() {
        return Some(value);
    }
    if let Some(value) = maximum.as_u64() {
        return i64::try_from(value).ok();
    }
    let value = maximum.as_f64()?;
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        Some(value as i64)
    } else {
        None
    }
}

/// SHA-256, lowercase hexadecimal.
fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
