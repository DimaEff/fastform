//! JSON Schema artifacts generated from the Rust contract types.
//!
//! Schemas are JSON Schema 2020-12, key-sorted, with a stable `$id` and
//! `$comment`. `generated.json` records the schema hash so a consumer can pin
//! the exact bytes. `xtask codegen --check` renders these bytes in memory and
//! compares them with the committed files.

use std::path::PathBuf;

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

/// The `plugin.toml` JSON Schema.
#[must_use]
pub fn plugin_schema() -> String {
    render(schema_for!(Manifest), "plugin")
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

/// Every generated schema plus the artifact registry, as repository-relative
/// paths and their exact bytes.
///
/// The order is stable so two runs are directly comparable.
#[must_use]
pub fn generated_files() -> Vec<(PathBuf, String)> {
    let plugin = plugin_schema();
    let config = config_schema();
    let lock = lock_schema();
    let generated = registry_json(&plugin, &config, &lock);
    vec![
        (schema_path(PLUGIN_SCHEMA_FILE), plugin),
        (schema_path(CONFIG_SCHEMA_FILE), config),
        (schema_path(LOCK_SCHEMA_FILE), lock),
        (schema_path(GENERATED_FILE), generated),
    ]
}

/// The generated-artifact registry.
///
/// The registry is a pure function of the schemas, so `xtask codegen --check`
/// detects a hand edit of either the schemas or the registry.
#[must_use]
pub fn generated_json() -> String {
    registry_json(&plugin_schema(), &config_schema(), &lock_schema())
}

/// Renders the registry from already-rendered schema texts.
fn registry_json(plugin: &str, config: &str, lock: &str) -> String {
    let mut schemas = Map::new();
    for (name, text) in [("plugin", plugin), ("config", config), ("lock", lock)] {
        let mut entry = Map::new();
        entry.insert("id".to_owned(), json!(schema_id(name)));
        entry.insert("sha256".to_owned(), json!(sha256_hex(text)));
        schemas.insert(name.to_owned(), Value::Object(entry));
    }
    let registry = json!({
        "schema_version": CONTRACT_VERSION,
        "schemas": Value::Object(schemas),
    });
    pretty(&registry)
}

/// Renders one schema with its `$id`, `$comment` and TOML-safe integer bounds.
fn render(schema: Schema, name: &str) -> String {
    let mut value = schema.to_value();
    let object = value
        .as_object_mut()
        .expect("a derived root schema is an object");
    object.insert("$id".to_owned(), json!(schema_id(name)));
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

/// Every `integer` schema gets a `maximum` that TOML can express.
///
/// TOML integers are `i64`; a `u64` bound of `18446744073709551615` would
/// advertise values the file format cannot represent.
fn clamp_integer_maximums(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if object.get("type") == Some(&Value::String("integer".to_owned())) {
                let fits = object.get("maximum").and_then(Value::as_i64).is_some();
                if !fits {
                    object.insert("maximum".to_owned(), json!(i64::MAX));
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

/// SHA-256 of a schema text, lowercase hexadecimal.
fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}
