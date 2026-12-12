//! Contract tests for the TOML-side schemas.
//!
//! The Rust types are the source of truth; these tests prove that the checked
//! examples round-trip through them, that unknown fields are rejected, and
//! that `config_hash` depends on the resolved config rather than on TOML
//! formatting.

use std::path::{Path, PathBuf};

use fastform_compose::{
    Config, Lock, Manifest, config_hash, config_schema, lock_schema, plugin_schema, resolve_config,
};

/// A positive plugin manifest example.
const PLUGIN_EXAMPLE: &str = include_str!("../../../contracts/examples/v1/plugin/minimal.toml");
/// A positive application config example.
const CONFIG_EXAMPLE: &str = include_str!("../../../contracts/examples/v1/config/minimal.toml");
/// A positive lockfile example.
const LOCK_EXAMPLE: &str = include_str!("../../../contracts/examples/v1/lock/minimal.toml");

/// Repository root, derived from this test file's location.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root resolves")
}

/// Converts a TOML value into the JSON data model used by JSON Schema.
///
/// TOML dates and times have no JSON counterpart; the fixtures never use
/// them, so a datetime is a hard error rather than a lossy string.
fn toml_to_json(value: &toml::Value) -> Result<serde_json::Value, String> {
    match value {
        toml::Value::String(text) => Ok(serde_json::Value::String(text.clone())),
        toml::Value::Integer(number) => Ok(serde_json::Value::Number((*number).into())),
        toml::Value::Float(number) => serde_json::Number::from_f64(*number)
            .map(serde_json::Value::Number)
            .ok_or_else(|| format!("float {number} is not representable in JSON")),
        toml::Value::Boolean(flag) => Ok(serde_json::Value::Bool(*flag)),
        toml::Value::Datetime(datetime) => Err(format!("datetime {datetime} has no JSON form")),
        toml::Value::Array(items) => items
            .iter()
            .map(toml_to_json)
            .collect::<Result<Vec<_>, _>>()
            .map(serde_json::Value::Array),
        toml::Value::Table(table) => {
            let mut object = serde_json::Map::new();
            for (key, item) in table {
                object.insert(key.clone(), toml_to_json(item)?);
            }
            Ok(serde_json::Value::Object(object))
        }
    }
}

/// Validates one TOML example against a generated JSON Schema.
fn validate_example(schema: &str, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let toml_value: toml::Value = toml::from_str(&text).map_err(|error| error.to_string())?;
    let instance = toml_to_json(&toml_value)?;
    let schema: serde_json::Value =
        serde_json::from_str(schema).map_err(|error| error.to_string())?;
    let validator = jsonschema::options()
        .should_validate_formats(true)
        .build(&schema)
        .map_err(|error| error.to_string())?;
    validator
        .validate(&instance)
        .map_err(|error| error.to_string())
}

/// Negative fixtures, each invalid for exactly one documented reason.
fn negative_example_paths() -> Vec<PathBuf> {
    let root = repository_root().join("contracts/examples/v1");
    [
        "plugin/unknown-field.toml",
        "config/unknown-field.toml",
        "lock/unknown-field.toml",
    ]
    .into_iter()
    .map(|relative| root.join(relative))
    .collect()
}

#[test]
fn manifest_example_parses_and_unknown_fields_fail() {
    let manifest: Manifest = toml::from_str(PLUGIN_EXAMPLE).expect("minimal manifest parses");
    assert_eq!(manifest.plugin.api_level, 1);
    assert_eq!(manifest.capabilities.document.resources.as_str(), "read");
    assert_eq!(manifest.activation.on_media_type, ["application/pdf"]);
    manifest.validate().expect("minimal manifest is valid");

    let bad = PLUGIN_EXAMPLE.replace("api_level = 1", "api_level = 1\nunknown = true");
    assert!(toml::from_str::<Manifest>(&bad).is_err());
}

#[test]
fn manifest_rejects_invalid_media_type_and_plugin_id() {
    let invalid_media = PLUGIN_EXAMPLE.replace("application/pdf", "Application/PDF");
    let manifest: Manifest = toml::from_str(&invalid_media).expect("schema shape is valid");
    assert!(manifest.validate().is_err());

    let invalid_id = PLUGIN_EXAMPLE.replace("com.example.viewer.pdf", "Not-A-Plugin");
    let manifest: Manifest = toml::from_str(&invalid_id).expect("schema shape is valid");
    assert!(manifest.validate().is_err());
}

#[test]
fn positive_examples_validate_against_their_schemas() {
    let root = repository_root();
    validate_example(
        &plugin_schema(),
        &root.join("contracts/examples/v1/plugin/minimal.toml"),
    )
    .expect("plugin example validates");
    validate_example(
        &config_schema(),
        &root.join("contracts/examples/v1/config/minimal.toml"),
    )
    .expect("config example validates");
    validate_example(
        &lock_schema(),
        &root.join("contracts/examples/v1/lock/minimal.toml"),
    )
    .expect("lock example validates");
}

#[test]
fn negative_examples_fail_validation() {
    let schemas = [
        ("plugin", plugin_schema()),
        ("config", config_schema()),
        ("lock", lock_schema()),
    ];
    for path in negative_example_paths() {
        let name = path
            .parent()
            .and_then(Path::file_name)
            .and_then(std::ffi::OsStr::to_str)
            .expect("example lives in a named directory");
        let schema = schemas
            .iter()
            .find(|(schema, _)| *schema == name)
            .map(|(_, text)| text)
            .expect("schema exists for every example directory");
        assert!(
            validate_example(schema, &path).is_err(),
            "{} must be rejected",
            path.display()
        );
    }
}

#[test]
fn config_hash_ignores_formatting_and_comments() {
    let original = resolve_config(CONFIG_EXAMPLE).expect("config parses");
    let reformatted = CONFIG_EXAMPLE.replace(
        "config_version = 1",
        "config_version = 1\n\n# same config, different bytes",
    );
    let reformatted = resolve_config(&reformatted).expect("reformatted config parses");
    assert_eq!(config_hash(&original), config_hash(&reformatted));
}

#[test]
fn config_hash_is_order_independent_for_plugins() {
    let mut config: Config = toml::from_str(CONFIG_EXAMPLE).expect("config parses");
    assert!(
        config.plugins.len() >= 2,
        "fixture has at least two plugins"
    );
    config.plugins.reverse();
    let reordered_text = toml::to_string(&config).expect("config serializes");
    let original = resolve_config(CONFIG_EXAMPLE).expect("config parses");
    let reordered = resolve_config(&reordered_text).expect("reordered config parses");
    assert_eq!(config_hash(&original), config_hash(&reordered));
}

#[test]
fn config_hash_separates_distinct_configs() {
    let original = resolve_config(CONFIG_EXAMPLE).expect("config parses");
    let changed = CONFIG_EXAMPLE.replace("host_api = 1", "host_api = 2");
    let changed = resolve_config(&changed).expect("changed config parses");
    assert_ne!(config_hash(&original), config_hash(&changed));
}

#[test]
fn config_materializes_the_full_profile_default() {
    let config: Config = toml::from_str(CONFIG_EXAMPLE).expect("config parses");
    assert_eq!(config.profile.name, "default");
    let resolved = resolve_config(CONFIG_EXAMPLE).expect("config resolves");
    assert_eq!(resolved.profile.preset, "full");
}

#[test]
fn lock_generation_is_byte_deterministic() {
    let lock = Lock::fixture();
    assert_eq!(
        toml::to_string(&lock).unwrap(),
        toml::to_string(&lock).unwrap()
    );
    assert_eq!(lock.sorted_packages(), lock.sorted_packages());
    assert_eq!(lock.sorted_channels(), lock.sorted_channels());
    let encoded = toml::to_string(&lock).expect("lock serializes");
    let reparsed: Lock = toml::from_str(&encoded).expect("lock round-trips");
    assert_eq!(lock, reparsed);
    let parsed: Lock = toml::from_str(LOCK_EXAMPLE).expect("lock example parses");
    assert!(parsed.packages.len() >= 2);
}

#[test]
fn schemas_are_2020_12_with_ids_and_stable_comment() {
    for (name, text) in [
        ("plugin", plugin_schema()),
        ("config", config_schema()),
        ("lock", lock_schema()),
    ] {
        let schema: serde_json::Value = serde_json::from_str(&text).expect("schema is JSON");
        assert_eq!(
            schema["$id"],
            format!("https://fastform.dev/schema/v1/{name}.schema.json")
        );
        assert_eq!(
            schema["$comment"],
            "generated by xtask codegen; do not edit"
        );
        assert_eq!(
            schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        assert!(
            integer_maximums_fit_toml(&schema),
            "{name} schema clamps integers to the TOML i64 maximum"
        );
        assert_eq!(
            schema["additionalProperties"],
            serde_json::Value::Bool(false)
        );
    }
    assert!(
        lock_schema().contains("9223372036854775807"),
        "the lock schema contains a u64 field clamped to the TOML i64 maximum"
    );
}

/// True when every integer `maximum` fits a TOML integer.
fn integer_maximums_fit_toml(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => {
            if object.get("type") == Some(&serde_json::Value::String("integer".to_owned()))
                && object
                    .get("maximum")
                    .and_then(serde_json::Value::as_i64)
                    .is_none()
            {
                return false;
            }
            object.values().all(integer_maximums_fit_toml)
        }
        serde_json::Value::Array(items) => items.iter().all(integer_maximums_fit_toml),
        _ => true,
    }
}
