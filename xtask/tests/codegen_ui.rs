//! Task 0 of the M4 contract house: UI schemas, token codegen, seeded drift,
//! and the schema-2 host requirements/capability contracts.
//!
//! The tests read the committed `contracts/ui/*` and `contracts/schema/*`
//! files; `codegen --check` is exercised against a throwaway copy so seeded
//! drift never edits the repository.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use fastform_compose::capabilities::{
    Arch, ArtifactMetadata, HostFeature, HostRequirements, validate_capabilities,
    validate_capability_requirements,
};
use fastform_compose::manifest::{Filesystem, ManifestV2};
use fastform_compose::ui::{
    UI_DIR, UI_TOKENS_PATH, normalize_panel, render_ui_tokens, validate_panel, validate_ui_node,
};
use fastform_compose::{Lock, config_hash, config_hash_string, parse_manifest_v2, resolve_config};
use serde_json::{Value, json};

/// Repository root derived from the `xtask` manifest.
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

fn read_json(root: &Path, relative: &str) -> Value {
    serde_json::from_str(&read_text(root, relative))
        .unwrap_or_else(|error| panic!("parse {relative}: {error}"))
}

fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).expect("create directory");
    for entry in fs::read_dir(source).expect("read directory") {
        let entry = entry.expect("read directory entry");
        let destination = target.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).expect("copy file");
        }
    }
}

/// Copies just the UI contract files and the generated Swift tokens into a
/// throwaway repository root.
fn ui_fixture_tree() -> tempfile::TempDir {
    let root = repository_root();
    let directory = tempfile::tempdir().expect("temporary directory");
    copy_tree(&root.join(UI_DIR), &directory.path().join(UI_DIR));
    let tokens_path = directory.path().join(UI_TOKENS_PATH);
    fs::create_dir_all(tokens_path.parent().expect("tokens parent")).expect("create tokens dir");
    let tokens = read_text(&root, "contracts/ui/tokens.json");
    let rendered = render_ui_tokens(&tokens).expect("tokens render");
    fs::write(tokens_path, rendered).expect("write generated tokens");
    directory
}

/// Runs the compiled `xtask codegen --check` binary against `root`.
fn run_codegen_check(root: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["codegen", "--check", "--root"])
        .arg(root)
        .output()
        .expect("xtask runs")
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

#[test]
fn tokens_codegen_is_byte_identical() {
    let root = repository_root();
    let tokens = read_text(&root, "contracts/ui/tokens.json");
    let first = render_ui_tokens(&tokens).expect("tokens render");
    let second = render_ui_tokens(&tokens).expect("tokens render");
    assert_eq!(first, second, "token rendering is deterministic");
    assert_eq!(
        read_text(&root, UI_TOKENS_PATH),
        first,
        "committed UiTokens.swift matches the generator"
    );

    let directory = ui_fixture_tree();
    let clean = run_codegen_check(directory.path());
    assert!(
        clean.status.success(),
        "clean fixture failed codegen --check:\n{}",
        String::from_utf8_lossy(&clean.stderr)
    );

    let tokens_path = directory.path().join(UI_TOKENS_PATH);
    let mut drifted = fs::read_to_string(&tokens_path).expect("generated tokens exist");
    drifted.push_str("// seeded drift\n");
    fs::write(&tokens_path, drifted).expect("drift is written");

    let dirty = run_codegen_check(directory.path());
    assert!(
        !dirty.status.success(),
        "hand-edited UiTokens.swift passed codegen --check"
    );
    let violations = xtask::codegen::check(directory.path()).expect("check runs");
    assert!(
        violations
            .iter()
            .any(|violation| violation.path == tokens_path),
        "stale tokens violation names UiTokens.swift: {violations:?}"
    );
}

#[test]
fn ui_node_schema_rejects_unknown_leaf_kind() {
    let root = repository_root();
    let node = json!({
        "id": "root",
        "slot": "canvas.surface",
        "content": {
            "type": "leaf",
            "leaf": {"kind": "chart", "fields": {}, "style": {}}
        }
    });
    assert!(
        validate_ui_node(&root, &node).is_err(),
        "unknown LeafKind must fail schema validation"
    );
}

#[test]
fn ui_node_schema_rejects_pixel_size_and_closure() {
    let root = repository_root();
    let pixel_size = json!({
        "id": "root",
        "slot": "canvas.surface",
        "height": 96,
        "content": {"type": "empty"}
    });
    assert!(
        validate_ui_node(&root, &pixel_size).is_err(),
        "pixel height must be rejected"
    );

    let closure = json!({
        "id": "root",
        "slot": "canvas.surface",
        "content": {
            "type": "leaf",
            "leaf": {
                "kind": "canvas-preview",
                "fields": {"preview_ref": "camera", "preview_size": "m"},
                "style": {},
                "closure": "() -> Void"
            }
        }
    });
    assert!(
        validate_ui_node(&root, &closure).is_err(),
        "closures and unknown fields must be rejected"
    );
}

#[test]
fn panel_schema_rejects_slot_outside_plugin_panel() {
    let root = repository_root();
    let panel = json!({
        "schema": "fastform.panel/1",
        "zone": "tool-options",
        "root": {"kind": "column", "children": []}
    });
    let spoofed = json!({
        "id": "root",
        "slot": "canvas",
        "content": {
            "type": "pluginPanel",
            "zone": "tool-options",
            "pluginInstance": "com.example.x",
            "panel": panel
        }
    });
    assert!(
        validate_ui_node(&root, &spoofed).is_err(),
        "pluginPanel under canvas must be rejected"
    );

    let valid_slot = json!({
        "id": "root",
        "slot": "plugin-panel.tool-options",
        "content": {
            "type": "pluginPanel",
            "zone": "tool-options",
            "pluginInstance": "com.example.x",
            "panel": panel.clone()
        }
    });
    validate_ui_node(&root, &valid_slot).expect("pluginPanel under plugin-panel is valid");

    let unknown_zone = json!({
        "schema": "fastform.panel/1",
        "zone": "bogus",
        "root": {"kind": "column", "children": []}
    });
    assert!(
        validate_panel(&root, &unknown_zone).is_err(),
        "unknown panel zone must fail"
    );
}

#[test]
fn panel_schema_copy_budget_enforced() {
    let root = repository_root();

    let mut children = Vec::new();
    for index in 0..200 {
        children.push(json!({"kind": "text", "text_key": format!("panel.item{index}")}));
    }
    let too_many_nodes = json!({
        "schema": "fastform.panel/1",
        "zone": "tool-options",
        "root": {"kind": "column", "children": children}
    });
    assert!(
        validate_panel(&root, &too_many_nodes).is_err(),
        "more than 200 nodes must be rejected"
    );

    let mut deep = json!({"kind": "text", "text_key": "panel.leaf"});
    for _ in 0..9 {
        deep = json!({"kind": "column", "children": [deep]});
    }
    let too_deep = json!({
        "schema": "fastform.panel/1",
        "zone": "tool-options",
        "root": deep
    });
    assert!(
        validate_panel(&root, &too_deep).is_err(),
        "depth above 8 must be rejected"
    );

    let huge = "x".repeat(40_000);
    let too_large = json!({
        "schema": "fastform.panel/1",
        "zone": "tool-options",
        "root": {"kind": "text", "label_text": huge}
    });
    assert!(
        validate_panel(&root, &too_large).is_err(),
        "panels over 32 KiB must be rejected"
    );
}

#[test]
fn ui_fixtures_validate_against_schema() {
    let root = repository_root();
    let fixtures = root.join("contracts/ui/fixtures");
    let mut files = fs::read_dir(&fixtures)
        .expect("fixtures directory exists")
        .map(|entry| entry.expect("fixture entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect::<Vec<_>>();
    files.sort();
    assert!(
        !files.is_empty(),
        "the UI fixture matrix has positive fixtures"
    );
    for path in files {
        let text = fs::read_to_string(&path).expect("fixture reads");
        let value: Value = serde_json::from_str(&text).expect("fixture is JSON");
        validate_ui_node(&root, &value)
            .unwrap_or_else(|error| panic!("{} failed: {error}", path.display()));
    }
}

#[test]
fn panel_normalization_fixtures_match() {
    let root = repository_root();
    let contract = read_json(&root, "contracts/ui/panel-normalization.json");
    assert_eq!(contract["rules"]["column"]["target"], "stack");
    assert_eq!(contract["rules"]["color-picker"]["kind"], "color-swatch");
    assert_eq!(
        contract["rules"]["canvas-preview"]["size_token"],
        "preview.size"
    );

    let cases = contract["cases"].as_array().expect("normalization cases");
    assert!(!cases.is_empty(), "normalization has fixture cases");
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let got = normalize_panel(&case["input"]).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(&got, &case["expected"], "{name}");
    }
}

#[test]
fn capability_schema_rejects_unknown_or_duplicate_capability() {
    assert!(validate_capabilities(&["pencil", "teleport"]).is_err());
    assert!(validate_capabilities(&["pencil", "pencil"]).is_err());
    assert!(validate_capabilities(&["pencil", "metal"]).is_ok());

    let root = repository_root();
    validate_capability_requirements(&root, &requirements_value())
        .expect("valid requirements validate");
    for features in [json!(["pencil", "teleport"]), json!(["pencil", "pencil"])] {
        let mut bad = requirements_value();
        bad["host_requirements"]["features"] = features;
        assert!(
            validate_capability_requirements(&root, &bad).is_err(),
            "schema must reject {bad}"
        );
    }
}

#[test]
fn capability_requires_parses_and_enforces_limits() {
    let mut names = vec!["pencil"; 17];
    assert!(validate_capabilities(&names).is_err());
    assert!(validate_capabilities(&["PENCIL"]).is_err());
    names = vec!["pencil", "surface:embedded"];
    assert_eq!(
        validate_capabilities(&names).expect("known features parse"),
        [HostFeature::Pencil, HostFeature::SurfaceEmbedded]
    );

    let manifest = manifest_v2(r#""pencil", "surface:embedded""#);
    parse_manifest_v2(&manifest).expect("valid schema-2 manifest parses");

    let malformed = manifest_v2(r#""pencil", "PENCIL""#);
    assert!(parse_manifest_v2(&malformed).is_err());

    let requirements = HostRequirements {
        features: vec![HostFeature::Pencil; 17],
    };
    assert!(requirements.validate().is_err());
}

#[test]
fn capability_schema_has_no_device_model_strings() {
    let root = repository_root();
    let banned = ["ipad", "iphone", "ipod", "macbook"];
    let mut checked = 0_usize;
    for directory in ["contracts/schema", "contracts/examples"] {
        for path in walk(&root.join(directory)) {
            let extension = path.extension().and_then(|value| value.to_str());
            if !matches!(extension, Some("json" | "toml")) {
                continue;
            }
            let text = fs::read_to_string(&path).expect("contract file reads");
            let lower = text.to_lowercase();
            // `ipados` is the closed `os.platform` enum token (design/50 §11.1,
            // crash schema), not a device-model string; strip that exact OS token
            // so the `ipad` rule still catches device-model references.
            let lower = lower.replace("ipados", "");
            for word in banned {
                assert!(
                    !lower.contains(word),
                    "{} contains banned device-model string `{word}`",
                    path.display()
                );
            }
            if extension == Some("toml") && text.contains("[host_requirements]") {
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "at least one host_requirements fixture exists");
}

/// Recursively lists files under `directory` in stable order.
fn walk(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(directory) else {
        return files;
    };
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn host_requirements_schema2_is_closed_and_rejects_duplicates() {
    let valid =
        parse_manifest_v2(&manifest_v2(r#""pencil", "metal""#)).expect("schema 2 manifest parses");
    assert_eq!(valid.schema, 2);
    assert_eq!(
        valid.host_requirements.features,
        [HostFeature::Pencil, HostFeature::Metal]
    );

    assert!(parse_manifest_v2(&manifest_v2(r#""pencil", "teleport""#)).is_err());
    assert!(parse_manifest_v2(&manifest_v2(r#""pencil", "pencil""#)).is_err());

    let root = repository_root();
    let schema_text = read_text(&root, "contracts/schema/v2/plugin.schema.json");
    assert!(schema_text.contains("surface:embedded"));
    assert!(!schema_text.to_lowercase().contains("ipad"));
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

    let config = read_text(
        &repository_root(),
        "contracts/examples/v1/config/minimal.toml",
    );
    let range_config = config.replace("host_api = 1", r#"host_api = ">=1""#);
    assert!(
        resolve_config(&range_config).is_err(),
        "range syntax in host_api must not parse"
    );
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
        format!("blake3:{}", hex(&hash_old))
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
    assert!(
        !locked.reproducible_eq(&regenerated),
        "a lock built for the old host requirements fails the --locked comparison"
    );
    assert!(
        regenerated.reproducible_eq(&regenerated),
        "regenerated lock matches"
    );
}

/// Lowercase hexadecimal encoding for the config-hash assertion.
fn hex(bytes: &[u8; 32]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(64);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("write to String");
    }
    out
}

#[test]
fn ui_node_schema_accepts_fixture_descriptor() {
    let root = repository_root();
    let node = read_json(&root, "contracts/ui/fixtures/minimal.json");
    validate_ui_node(&root, &node).expect("minimal descriptor is valid");
}

/// A schema-2 manifest can be rendered back into the same JSON shape.
#[test]
fn manifest_v2_serializes_with_host_requirements() {
    let manifest: ManifestV2 =
        parse_manifest_v2(&manifest_v2(r#""pencil""#)).expect("manifest parses");
    let value = serde_json::to_value(&manifest).expect("manifest serializes");
    assert_eq!(value["host_requirements"]["features"], json!(["pencil"]));
    assert_eq!(HostRequirements::default().features, []);
}
