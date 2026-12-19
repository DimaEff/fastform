//! Task 12 host requirements and capability-filtering gates: schema 2 closed
//! feature names, exact `api_level` equality, permissions vs host features,
//! artifact `arch`, `surface:embedded` mapping, lock/config hash impact and
//! the Task 12 arch-check mutation/decorate/ObjectView seed rules.

use std::fs;
use std::path::{Path, PathBuf};

use fastform_compose::capabilities::{
    Arch, ArtifactMetadata, HostFeature, validate_capabilities, validate_capability_requirements,
};
use fastform_compose::manifest::Filesystem;
use fastform_compose::{Lock, config_hash, config_hash_string, parse_manifest_v2, resolve_config};
use serde_json::{Value, json};

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repository root resolves")
}

fn read_text(root: &Path, relative: &str) -> String {
    fs::read_to_string(root.join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

/// A valid schema-2 plugin manifest with the given host feature list.
fn manifest_v2(features: &str) -> String {
    format!(
        r#"schema = 2

[plugin]
id = "com.example.viewer.pdf"
name = "PDF Viewer"
version = "1.0.0"
api_level = 1
min_host = "0.4.0"
license = "MIT"
authors = ["Jane Doe <jane@example.com>"]
description = "Reads documents as embedded media."
tier = "community"

[entry]
kind = "wasm-component"
path = "plugin.wasm"
component_hash = "blake3:9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c"
wit_hash = "blake3:7a107a107a107a107a107a107a107a107a107a107a107a107a107a107a107a10"
api_section = "fastform:api-level"

[interfaces]
provides = ["fastform:viewer@1"]
requires = ["fastform:doc-read@1"]

[services]
provides = []
requires = []

[activation]
on_tool = []
on_selection_kind = []
on_uri = []
on_media_type = ["application/pdf"]

[capabilities]
document.read = "selection"
document.write = "none"
document.history = false
document.resources = "read"
storage.own = true
ui.panel = "none"
ai.invoke = false
interop.other_plugin = []
embedded = ["application/pdf"]

[host_requirements]
features = [{features}]

[permissions]
network = []
filesystem = "data-dir"
clipboard = "none"

[limits]
memory_mb = 64
frame_budget_us = 1000
cpu_ms_per_sec = 50
wall_ms_per_op = 5000
storage_mb = 16

[dependencies]

[optional_dependencies]

[signature]
scheme = "minisign"
public_key = "RWQf1x3rB9k2mN7pQ4sT6vW8yZ0aC5dE1gH3jL6nR2uX4bV7cF9hK"
file = "plugin.minisig"
"#
    )
}

/// A minimal valid requirements document for the capability schema.
fn requirements_value() -> Value {
    json!({
        "schema": 2,
        "api_level": 1,
        "host_requirements": {"features": ["pencil", "metal"]},
        "permissions": {"filesystem": "data-dir"},
        "artifact": {"arch": "arm64"}
    })
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture directory is created");
    }
    fs::write(path, contents).expect("fixture file is written");
}

fn write_source(root: &Path, relative: &str, contents: &str) {
    write(root, &format!("apps/ios/Sources/{relative}"), contents);
}

#[test]
fn host_requirements_schema2_rejects_unknown_or_duplicate_feature() {
    let valid =
        parse_manifest_v2(&manifest_v2(r#""pencil", "metal""#)).expect("schema 2 manifest parses");
    assert_eq!(valid.schema, 2);
    assert_eq!(
        valid.host_requirements.features,
        [HostFeature::Pencil, HostFeature::Metal]
    );
    assert!(parse_manifest_v2(&manifest_v2(r#""pencil", "teleport""#)).is_err());
    assert!(parse_manifest_v2(&manifest_v2(r#""pencil", "pencil""#)).is_err());
    assert!(validate_capabilities(&["pencil", "teleport"]).is_err());
    assert!(validate_capabilities(&["pencil", "pencil"]).is_err());
    assert!(validate_capabilities(&["pencil", "metal"]).is_ok());

    let root = repository_root();
    for features in [json!(["pencil", "teleport"]), json!(["pencil", "pencil"])] {
        let mut bad = requirements_value();
        bad["host_requirements"]["features"] = features;
        assert!(validate_capability_requirements(&root, &bad).is_err());
    }
    let schema = read_text(&root, "contracts/schema/v2/plugin.schema.json");
    assert!(schema.contains("surface:embedded"));
}

#[test]
fn api_level_is_exact_equality_no_range() {
    let manifest = parse_manifest_v2(&manifest_v2(r#""pencil""#)).expect("manifest parses");
    assert!(manifest.accepts_host_api(1));
    assert!(!manifest.accepts_host_api(2));
    let range_manifest =
        manifest_v2(r#""pencil""#).replace("api_level = 1", r#"api_level = ">=1""#);
    assert!(
        parse_manifest_v2(&range_manifest).is_err(),
        "range syntax in api_level must not parse"
    );

    let root = repository_root();
    let mut bad = requirements_value();
    bad["api_level"] = json!(">=1");
    assert!(validate_capability_requirements(&root, &bad).is_err());
    let good = requirements_value();
    validate_capability_requirements(&root, &good).expect("exact integer api_level validates");
}

#[test]
fn filesystem_is_permission_not_host_feature() {
    let manifest = parse_manifest_v2(&manifest_v2(r#""pencil""#)).expect("manifest parses");
    assert_eq!(manifest.permissions.filesystem, Filesystem::DataDir);

    let feature = manifest_v2(r#""filesystem""#);
    assert!(
        parse_manifest_v2(&feature).is_err(),
        "filesystem must not be accepted as a host feature"
    );

    let root = repository_root();
    let mut bad = requirements_value();
    bad["host_requirements"]["features"] = json!(["filesystem"]);
    assert!(validate_capability_requirements(&root, &bad).is_err());
    let good = requirements_value();
    validate_capability_requirements(&root, &good).expect("filesystem permission is valid");
}

#[test]
fn arch_is_artifact_constraint_not_capability() {
    let artifact = ArtifactMetadata { arch: Arch::Arm64 };
    let value = serde_json::to_value(&artifact).expect("artifact serializes");
    assert_eq!(value, json!({"arch": "arm64"}));

    let root = repository_root();
    let mut with_artifact = requirements_value();
    with_artifact["artifact"] = value;
    validate_capability_requirements(&root, &with_artifact)
        .expect("arch is valid in artifact metadata");

    let feature = manifest_v2(r#""arch""#);
    assert!(
        parse_manifest_v2(&feature).is_err(),
        "arch must not be accepted as a host feature"
    );
    let mut bad = requirements_value();
    bad["host_requirements"]["features"] = json!(["arch"]);
    assert!(validate_capability_requirements(&root, &bad).is_err());
}

#[test]
fn surface_embedded_maps_to_capability_and_permission() {
    let mapping = HostFeature::SurfaceEmbedded
        .capability_mapping()
        .expect("surface:embedded maps to existing fields");
    assert_eq!(mapping.capability_field, "capabilities.embedded");
    assert_eq!(mapping.permission_field, Some("document.resources"));
    assert_eq!(mapping.permission_value, Some("read"));
    assert!(HostFeature::Pencil.capability_mapping().is_none());
    assert!(HostFeature::Metal.capability_mapping().is_none());

    let root = repository_root();
    let valid = manifest_v2(r#""surface:embedded""#);
    let manifest = parse_manifest_v2(&valid).expect("surface:embedded manifest parses");
    assert_eq!(
        manifest.host_requirements.features,
        [HostFeature::SurfaceEmbedded]
    );
    assert_eq!(
        manifest.capabilities.embedded,
        vec![String::from("application/pdf")]
    );
    assert_eq!(
        manifest.capabilities.document.resources,
        fastform_compose::manifest::DocumentResources::Read
    );
    let mut requirements = requirements_value();
    requirements["host_requirements"]["features"] = json!(["surface:embedded"]);
    requirements["permissions"]["filesystem"] = json!("data-dir");
    validate_capability_requirements(&root, &requirements)
        .expect("surface:embedded requirements stay on the closed schema");
    assert_eq!(
        manifest.interfaces.requires,
        vec![String::from("fastform:doc-read@1")]
    );
}

#[test]
fn host_requirements_bump_updates_lock_and_config_hash() {
    let old = parse_manifest_v2(&manifest_v2(r#""pencil""#)).expect("old manifest parses");
    let new = parse_manifest_v2(&manifest_v2(r#""pencil", "metal""#)).expect("new manifest parses");

    let config = read_text(
        &repository_root(),
        "contracts/examples/v1/config/minimal.toml",
    );
    let mut resolved_old = resolve_config(&config).expect("config resolves");
    resolved_old.plugins[0].host_requirements = old.host_requirements.features.clone();
    let hash_old = config_hash(&resolved_old);
    assert_eq!(
        config_hash_string(&resolved_old),
        format!("blake3:{}", old_hash_hex(&hash_old))
    );

    let mut resolved_new = resolved_old.clone();
    resolved_new.plugins[0].host_requirements = new.host_requirements.features.clone();
    let hash_new = config_hash(&resolved_new);
    assert_ne!(
        hash_old, hash_new,
        "config_hash depends on host requirements"
    );

    let mut locked = Lock::fixture();
    locked.config_hash = config_hash_string(&resolved_old);
    locked.packages[1].host_requirements = old.host_requirements.clone();
    let locked_toml = locked.to_toml().expect("lock serializes");

    let mut regenerated = Lock::fixture();
    regenerated.config_hash = config_hash_string(&resolved_new);
    regenerated.packages[1].host_requirements = new.host_requirements.clone();
    let regenerated_toml = regenerated.to_toml().expect("lock serializes");
    assert_ne!(
        locked_toml, regenerated_toml,
        "lock bytes include host requirements"
    );
    assert!(!locked.reproducible_eq(&regenerated));
    assert!(regenerated.reproducible_eq(&regenerated));
}

fn old_hash_hex(bytes: &[u8; 32]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(64);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("write to String");
    }
    out
}

#[test]
fn arch_check_rejects_global_decorate() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Shared/State/Decorator.swift",
        "struct Decorator {\n    func decorate(_ name: String) {}\n}\n",
    );
    let violations = xtask::ios::arch_check(root);
    assert!(
        violations
            .iter()
            .any(|violation| violation.path.to_string_lossy().contains("Decorator.swift")),
        "global decorate API must be flagged: {violations:?}"
    );
}

#[test]
fn arch_check_rejects_handler_direct_mutation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Shared/FFI/FastForm.swift",
        "final class FastForm {}\n",
    );
    write_source(
        root,
        "Shared/Contracts/DocumentEditing.swift",
        "protocol DocumentEditing {\n    func apply() throws\n}\n",
    );
    write_source(
        root,
        "Features/Tools/BrushHandler.swift",
        "import Shared.FFI\n\nstruct BrushHandler {\n    let editing: DocumentEditing\n    let bridge: FastForm\n    let raw: ChangeSet\n}\n",
    );
    let violations = xtask::ios::arch_check(root);
    let handler = violations
        .iter()
        .find(|violation| {
            violation
                .path
                .to_string_lossy()
                .contains("BrushHandler.swift")
        })
        .expect("handler mutation path must be flagged");
    assert_eq!(handler.rule, "ios-arch");
}

#[test]
fn arch_check_rejects_object_view_slot_and_chrome() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Features/Tools/FakePlugin.swift",
        "struct FakePlugin {\n    func render() -> ObjectViewOutput {\n        ObjectViewOutput(content: .slot(.canvas))\n    }\n}\n",
    );
    write_source(
        root,
        "Features/Tools/ChromePlugin.swift",
        "struct ChromePlugin {\n    func render() -> ObjectViewOutput {\n        ObjectViewOutput(content: .canvasSurface(.canvas))\n    }\n}\n",
    );
    let violations = xtask::ios::arch_check(root);
    assert!(
        violations.iter().any(|violation| violation
            .path
            .to_string_lossy()
            .contains("FakePlugin.swift")),
        "object-content slot must be flagged: {violations:?}"
    );
    assert!(
        violations.iter().any(|violation| violation
            .path
            .to_string_lossy()
            .contains("ChromePlugin.swift")),
        "object-content canvas-surface must be flagged: {violations:?}"
    );
}

#[test]
fn arch_check_accepts_effect_sink_request_path() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Shared/Contracts/EffectSink.swift",
        "struct EffectSink {}\nstruct PluginContext { let effectSink: EffectSink }\n",
    );
    write_source(
        root,
        "Features/Tools/GoodHandler.swift",
        "struct GoodHandler {\n    let sink: EffectSink\n    func request(_ ctx: PluginContext) {\n        _ = ctx.effectSink\n    }\n}\n",
    );
    let violations = xtask::ios::arch_check(root);
    assert!(
        violations.is_empty(),
        "EffectSink request path is the allowed mutation boundary: {violations:?}"
    );
}
