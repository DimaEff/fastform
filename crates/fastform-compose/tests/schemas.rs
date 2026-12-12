//! Contract tests for the TOML-side schemas.
//!
//! The Rust types are the source of truth; these tests prove that the checked
//! examples round-trip through them, that unknown fields are rejected, and
//! that `config_hash` depends on the resolved config rather than on TOML
//! formatting.

use std::path::{Path, PathBuf};

use fastform_compose::{
    Config, Lock, Manifest, config_hash, config_hash_string, config_schema, lock_schema,
    plugin_schema, resolve_config,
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
fn manifest_rejects_history_access() {
    let bad = PLUGIN_EXAMPLE.replace("document.history = false", "document.history = true");
    let manifest: Manifest = toml::from_str(&bad).expect("schema shape is valid");
    let error = manifest.validate().expect_err("history must be false");
    assert_eq!(error.field, "capabilities.document.history");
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
fn config_hash_matches_the_fixed_vector() {
    let resolved = resolve_config(CONFIG_EXAMPLE).expect("config parses");
    assert_eq!(
        config_hash_string(&resolved),
        "blake3:2979682e218d4af9b97610eec7d42cd23a6a6a500296e17420cd063ae69c51e6"
    );
}

#[test]
fn config_materializes_the_full_profile_default() {
    let config: Config = toml::from_str(CONFIG_EXAMPLE).expect("config parses");
    assert_eq!(config.profile.name, "default");
    let resolved = resolve_config(CONFIG_EXAMPLE).expect("config resolves");
    assert_eq!(resolved.profile.preset, "full");
}

#[test]
fn config_rejects_an_unknown_profile_preset() {
    let bad = CONFIG_EXAMPLE.replace(
        "name = \"default\"",
        "name = \"default\"\npreset = \"missing\"",
    );
    let error = resolve_config(&bad).expect_err("unknown preset is an error");
    assert!(error.to_string().contains("unknown-preset"), "{error}");
}

#[test]
fn config_rejects_a_missing_preset_parent() {
    let bad = CONFIG_EXAMPLE.replace("extends = \"minimal\"", "extends = \"nope\"");
    let error = resolve_config(&bad).expect_err("missing parent is an error");
    assert!(
        error.to_string().contains("preset-parent-missing"),
        "{error}"
    );
}

#[test]
fn config_rejects_a_preset_cycle() {
    let bad = CONFIG_EXAMPLE.replace("extends = \"minimal\"", "extends = \"read-only\"");
    let error = resolve_config(&bad).expect_err("a cycle is an error");
    assert!(error.to_string().contains("preset-cycle"), "{error}");
}

#[test]
fn config_rejects_a_preset_chain_deeper_than_one_level() {
    let bad = format!("{CONFIG_EXAMPLE}\n[preset.deep]\nextends = \"read-only\"\n");
    let error = resolve_config(&bad).expect_err("depth two is an error");
    assert!(error.to_string().contains("preset-depth"), "{error}");
}

#[test]
fn config_rejects_a_set_target_outside_the_plugin_list() {
    let bad = CONFIG_EXAMPLE.replace(
        "\"com.example.brush.pencil-texture\" = \"com.fastform.viewer.brush\"",
        "\"com.example.missing\" = \"com.fastform.viewer.brush\"",
    );
    let error = resolve_config(&bad).expect_err("unknown set target is an error");
    assert!(error.to_string().contains("preset-set-target"), "{error}");
}

#[test]
fn config_rejects_a_duplicate_plugin_id() {
    let bad = CONFIG_EXAMPLE.replace(
        "id = \"com.example.brush.pencil-texture\"",
        "id = \"com.fastform.brush.pencil\"",
    );
    let error = resolve_config(&bad).expect_err("duplicate id is an error");
    assert!(error.to_string().contains("duplicate-plugin"), "{error}");
}

#[test]
fn lock_generation_is_byte_deterministic() {
    let lock = Lock::fixture();
    assert_eq!(lock.to_toml().unwrap(), lock.to_toml().unwrap());
    assert_eq!(lock.sorted_packages(), lock.sorted_packages());
    assert_eq!(lock.sorted_channels(), lock.sorted_channels());
    let encoded = lock.to_toml().expect("lock serializes");
    let reparsed: Lock = toml::from_str(&encoded).expect("lock round-trips");
    assert_eq!(lock.canonical(), reparsed);
    let parsed: Lock = toml::from_str(LOCK_EXAMPLE).expect("lock example parses");
    assert!(parsed.packages.len() >= 2);
}

#[test]
fn lock_canonical_orders_arrays_and_is_written_sorted() {
    let lock = Lock::fixture();
    let canonical = lock.canonical();
    let channels: Vec<&str> = canonical
        .channels
        .iter()
        .map(|channel| channel.url.as_str())
        .collect();
    assert_eq!(
        channels,
        [
            "https://mirror.example.com/index/v1",
            "https://plugins.fastform.app/index/v1"
        ]
    );
    let packages: Vec<&str> = canonical
        .packages
        .iter()
        .map(|package| package.id.as_str())
        .collect();
    assert_eq!(
        packages,
        [
            "com.example.brush.pencil-texture",
            "com.example.util.geometry"
        ]
    );

    let reparsed: Lock =
        toml::from_str(&lock.to_toml().expect("lock writes")).expect("canonical lock round-trips");
    assert_eq!(reparsed.packages, canonical.packages);
    assert_eq!(reparsed.channels, canonical.channels);
}

#[test]
fn lock_comparison_ignores_generated_by() {
    let lock = Lock::fixture();
    let mut same_build = lock.clone();
    same_build.generated_by = String::from("fastform 9.9.9");
    assert!(lock.reproducible_eq(&same_build));

    let mut different_build = same_build;
    different_build.host_api = 2;
    assert!(!lock.reproducible_eq(&different_build));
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

#[test]
fn schema_integer_maxima_follow_the_rust_type_width() {
    let plugin: serde_json::Value =
        serde_json::from_str(&plugin_schema()).expect("plugin schema is JSON");
    assert_eq!(
        plugin["$defs"]["Limits"]["properties"]["memory_mb"]["maximum"],
        serde_json::json!(4_294_967_295_u32)
    );

    let lock: serde_json::Value =
        serde_json::from_str(&lock_schema()).expect("lock schema is JSON");
    assert_eq!(
        lock["$defs"]["Package"]["properties"]["size_bytes"]["maximum"],
        serde_json::json!(i64::MAX)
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
