//! Task 22 D6 capability/manifest acceptance (`plan/59` Task 22,
//! `design/48 §4.9`, `§7.3`): bundled manifests stay on the closed capability
//! vocabulary, carry no device-model strings, produce no per-device plugin
//! artifacts, and an unsupported simulated capability set skips instead of
//! mounting.

#![allow(
    clippy::too_many_lines,
    reason = "each acceptance test keeps its closed capability checks and fixture scans in one readable flow"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use fastform_compose::manifest::Filesystem;
use fastform_compose::{
    Arch, ArtifactMetadata, CapabilityPermissions, CapabilityRequirements, CapabilitySet,
    HostFeature, HostRequirements, Manifest, ManifestV2, parse_manifest_v2, project_capabilities,
    validate_capability_requirements,
};
use serde_json::{Value, json};
use walkdir::WalkDir;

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

/// Bundled plugin manifests shipped with the app (`plugins/*/plugin.toml`).
fn bundled_plugin_manifests(root: &Path) -> Vec<PathBuf> {
    let plugins = root.join("plugins");
    let mut paths = Vec::new();
    let entries = fs::read_dir(&plugins).expect("plugins directory reads");
    for entry in entries {
        let entry = entry.expect("plugin directory entry reads");
        let path = entry.path().join("plugin.toml");
        if path.is_file() {
            paths.push(path);
        }
    }
    paths.sort();
    assert!(
        !paths.is_empty(),
        "at least one bundled plugin manifest exists"
    );
    paths
}

/// Manifest/schema files scanned for device-model strings.
fn manifest_and_schema_files(root: &Path) -> Vec<PathBuf> {
    let mut paths = bundled_plugin_manifests(root);
    for directory in ["contracts/examples", "contracts/schema"] {
        for entry in WalkDir::new(root.join(directory)) {
            let entry = entry.expect("manifest tree walks");
            if !entry.file_type().is_file() {
                continue;
            }
            let extension = entry.path().extension().and_then(std::ffi::OsStr::to_str);
            if matches!(extension, Some("toml" | "json")) {
                paths.push(entry.into_path());
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

/// Extracts the closed `const` strings of a generated JSON Schema definition.
fn schema_constants(definition: &Value) -> BTreeSet<String> {
    definition
        .get("oneOf")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("schema definition has oneOf: {definition}"))
        .iter()
        .map(|branch| {
            branch
                .get("const")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("schema branch has const: {branch}"))
                .to_owned()
        })
        .collect()
}

/// Asserts one `project_capabilities` line uses a closed key and value.
fn assert_closed_capability_line(line: &str, path: &Path) {
    let (key, value) = match line.split_once('=') {
        Some((key, value)) => (key, Some(value)),
        None => (line, None),
    };
    let allowed: Option<&[&str]> = match key {
        "document.read" => Some(&["none", "selection", "page", "all"]),
        "document.write" => Some(&["none", "own-layer", "scene"]),
        "document.resources" => Some(&["none", "read"]),
        "ui.panel" => Some(&["none", "declarative", "sandboxed-iframe"]),
        "permissions.filesystem" => Some(&["none", "data-dir", "scoped"]),
        "permissions.clipboard" => Some(&["none", "write", "read"]),
        "storage.own" | "ai.invoke" => {
            assert!(
                value.is_none(),
                "{}: `{line}` is a boolean capability and must be true only",
                path.display()
            );
            return;
        }
        "interop.other_plugin" | "embedded" | "permissions.network" => {
            let value = value.unwrap_or_else(|| {
                panic!("{}: `{line}` must carry a list", path.display());
            });
            assert!(
                value.starts_with('[') && value.ends_with(']'),
                "{}: `{line}` is not a list",
                path.display()
            );
            return;
        }
        _ => None,
    };
    let allowed = allowed.unwrap_or_else(|| {
        panic!(
            "{}: capability line `{line}` is outside the closed vocabulary",
            path.display()
        )
    });
    let value =
        value.unwrap_or_else(|| panic!("{}: `{line}` is missing its closed value", path.display()));
    assert!(
        allowed.contains(&value),
        "{}: value `{value}` of `{key}` is outside the closed set {allowed:?}",
        path.display()
    );
}

/// The schema-2 capability requirements derived from a parsed v2 manifest.
fn requirements_from_v2(manifest: &ManifestV2) -> Value {
    json!({
        "schema": 2,
        "api_level": manifest.plugin.api_level,
        "host_requirements": {
            "features": manifest
                .host_requirements
                .features
                .iter()
                .map(|feature| feature.as_str())
                .collect::<Vec<_>>()
        },
        "permissions": {
            "filesystem": serde_json::to_value(manifest.permissions.filesystem)
                .expect("filesystem permission serializes")
        },
        "artifact": {
            "arch": match manifest.entry.kind {
                fastform_compose::manifest::EntryKind::WasmComponent
                | fastform_compose::manifest::EntryKind::Declarative => "wasm32",
                fastform_compose::manifest::EntryKind::StaticRust => "arm64",
            }
        }
    })
}

#[test]
fn bundled_manifests_use_only_closed_capabilities() {
    let root = repository_root();
    let mut checked = 0_usize;
    for path in bundled_plugin_manifests(&root) {
        let relative = path
            .strip_prefix(&root)
            .expect("manifest lives under root")
            .to_string_lossy()
            .replace('\\', "/");
        let text = read_text(&root, &relative);
        let manifest: Manifest =
            toml::from_str(&text).unwrap_or_else(|error| panic!("{relative}: {error}"));
        manifest
            .validate()
            .unwrap_or_else(|error| panic!("{relative}: {error}"));

        let projected = project_capabilities(&text).expect("bundled manifest projects");
        assert!(
            !projected.is_empty(),
            "{relative}: capabilities are not empty"
        );
        for line in &projected {
            assert_closed_capability_line(line, &path);
        }
        for forbidden in [
            "document.history",
            "permissions.filesystem=everywhere",
            "permissions.clipboard=all",
        ] {
            assert!(
                !projected.iter().any(|line| line == forbidden),
                "{relative}: `{forbidden}` is outside the closed capability set"
            );
        }

        // The same closed feature/permission declaration fits schema 2.
        let requirements = json!({
            "schema": 2,
            "api_level": manifest.plugin.api_level,
            "host_requirements": {"features": []},
            "permissions": {
                "filesystem": serde_json::to_value(manifest.permissions.filesystem)
                    .expect("filesystem permission serializes")
            },
            "artifact": {"arch": "arm64"}
        });
        validate_capability_requirements(&root, &requirements)
            .unwrap_or_else(|error| panic!("{relative}: {error}"));
        checked += 1;
    }

    let v1_text = read_text(&root, "contracts/examples/v1/plugin/minimal.toml");
    let v1: Manifest = toml::from_str(&v1_text).expect("v1 example parses");
    v1.validate().expect("v1 example validates");
    for line in project_capabilities(&v1_text).expect("v1 example projects") {
        assert_closed_capability_line(
            &line,
            &root.join("contracts/examples/v1/plugin/minimal.toml"),
        );
    }
    checked += 1;

    let v2_text = read_text(&root, "contracts/examples/v2/plugin/minimal.toml");
    let v2 = parse_manifest_v2(&v2_text).expect("v2 example parses");
    assert_eq!(
        v2.host_requirements.features,
        vec![HostFeature::Pencil, HostFeature::Metal]
    );
    assert_eq!(v2.permissions.filesystem, Filesystem::DataDir);
    let requirements = requirements_from_v2(&v2);
    validate_capability_requirements(&root, &requirements)
        .expect("v2 example capability requirements validate against the schema");
    checked += 1;
    assert!(checked >= 4, "bundled manifests and examples were checked");

    // The schema itself carries only the closed vocabularies.
    let schema: Value = serde_json::from_str(&read_text(
        &root,
        "contracts/schema/capabilities.schema.json",
    ))
    .expect("capabilities schema parses");
    let host: BTreeSet<String> = ["pencil", "metal", "surface:embedded"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(schema_constants(&schema["$defs"]["HostFeature"]), host);
    let filesystem: BTreeSet<String> = ["none", "data-dir", "scoped"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(schema_constants(&schema["$defs"]["Filesystem"]), filesystem);
    let arch: BTreeSet<String> = ["arm64", "x86_64", "wasm32"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(schema_constants(&schema["$defs"]["Arch"]), arch);

    // Unknown or duplicate features still fail schema validation.
    let mut bad = requirements.clone();
    bad["host_requirements"]["features"] = json!(["pencil", "teleport"]);
    assert!(validate_capability_requirements(&root, &bad).is_err());
    let mut duplicate = requirements;
    duplicate["host_requirements"]["features"] = json!(["pencil", "pencil"]);
    assert!(validate_capability_requirements(&root, &duplicate).is_err());

    // Typed requirements agree with the closed vocabulary.
    let typed = CapabilityRequirements {
        schema: 2,
        api_level: 1,
        host_requirements: HostRequirements {
            features: vec![HostFeature::Pencil, HostFeature::Metal],
        },
        permissions: CapabilityPermissions {
            filesystem: Filesystem::DataDir,
        },
        artifact: ArtifactMetadata { arch: Arch::Wasm32 },
    };
    typed.validate().expect("typed requirements validate");
    assert!(typed.accepts_host_api(1));
    assert!(!typed.accepts_host_api(2));
}

#[test]
fn no_device_model_strings_in_manifests() {
    let root = repository_root();
    let banned = [
        "ipad",
        "iphone",
        "ipod",
        "macbook",
        "device_model",
        "device-model",
        "device model",
        "device_family",
        "device-family",
        "device list",
        "device-list",
        "device_list",
        "air 11",
        "air-11",
        "air11",
    ];
    let files = manifest_and_schema_files(&root);
    assert!(
        files.len() >= 4,
        "manifest scan covers plugins/examples/schemas"
    );
    let mut checked = 0_usize;
    for path in files {
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
            .to_lowercase();
        // `ipados` is the closed `os.platform` enum token (design/50 §11.1,
        // crash schema), not a device-model string; strip that exact OS token
        // so the `ipad` rule still catches device-model references.
        let text = text.replace("ipados", "");
        for word in banned {
            assert!(
                !text.contains(word),
                "{} contains device-model string `{word}`",
                path.display()
            );
        }
        checked += 1;
    }
    assert!(checked >= 4);
}

#[test]
fn no_per_device_plugin_build_artifacts() {
    let root = repository_root();
    let banned = [
        "ipad air",
        "ipadair",
        "ipad-air",
        "ipad_air",
        "ipad pro",
        "ipadpro",
        "ipad-pro",
        "ipad_pro",
        "air 11",
        "air-11",
        "air11",
        "air_11",
        "iphone 1",
        "iphone1",
        "iphone-1",
        "iphone_1",
        "ipod",
        "macbook",
        "device-model",
        "device_model",
    ];

    // Each bundled plugin declares one generic artifact path, never a
    // per-device artifact.
    let mut artifact_paths = BTreeSet::new();
    for path in bundled_plugin_manifests(&root) {
        let text = fs::read_to_string(&path).expect("plugin manifest reads");
        let manifest: Manifest = toml::from_str(&text).expect("plugin manifest parses");
        let entry_path = manifest.entry.path.to_lowercase();
        assert!(
            !entry_path.is_empty(),
            "{}: artifact path is declared",
            path.display()
        );
        for token in banned {
            assert!(
                !entry_path.contains(token),
                "{}: artifact path `{}` is per-device (`{token}`)",
                path.display(),
                manifest.entry.path
            );
        }
        let identity = format!("{}:{}", manifest.plugin.id, manifest.entry.path);
        assert!(
            artifact_paths.insert(identity),
            "{}: duplicate artifact declaration",
            path.display()
        );
    }
    let v2_text = read_text(&root, "contracts/examples/v2/plugin/minimal.toml");
    let v2 = parse_manifest_v2(&v2_text).expect("v2 example parses");
    let v2_entry = v2.entry.path.to_lowercase();
    assert_ne!(v2_entry, "");
    for token in banned {
        assert!(
            !v2_entry.contains(token),
            "v2 example artifact path is per-device (`{token}`)"
        );
    }

    // If build output exists, no artifact path segment names a device model.
    // SDK slice directories (`Debug-iphoneos`, `Debug-iphonesimulator`) are
    // arch/platform slices, not per-device artifacts, so plain `iphone` is
    // deliberately not a banned token here.
    for output in ["target", "apps/ios/build", "apps/ios/Vendor"] {
        let directory = root.join(output);
        if !directory.is_dir() {
            continue;
        }
        let walker = WalkDir::new(&directory)
            .max_depth(4)
            .into_iter()
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy();
                !matches!(
                    name.as_ref(),
                    "Intermediates.noindex"
                        | "Index.noindex"
                        | "ModuleCache.noindex"
                        | "CompilationCache.noindex"
                        | "Logs"
                        | "incremental"
                )
            });
        for entry in walker {
            let entry = entry.expect("build output walks");
            let name = entry.file_name().to_string_lossy().to_lowercase();
            for token in banned {
                assert!(
                    !name.contains(token),
                    "per-device artifact path exists: {} (`{token}`)",
                    entry.path().display()
                );
            }
        }
    }

    // `arch` stays an artifact constraint: no per-device arch value exists.
    let schema: Value = serde_json::from_str(&read_text(
        &root,
        "contracts/schema/capabilities.schema.json",
    ))
    .expect("capabilities schema parses");
    let arches = schema_constants(&schema["$defs"]["Arch"]);
    assert_eq!(
        arches,
        ["arm64", "x86_64", "wasm32"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
    );
    assert!(!schema.to_string().to_lowercase().contains("devicelist"));
    assert!(
        !schema.to_string().to_lowercase().contains("device_list"),
        "the capability schema has no device list"
    );
}

#[test]
fn capability_acceptance_covers_unsupported_skip() {
    let root = repository_root();
    let v2_text = read_text(&root, "contracts/examples/v2/plugin/minimal.toml");
    let manifest = parse_manifest_v2(&v2_text).expect("v2 example parses");

    // A simulated host without `pencil` publishes only the remaining closed
    // features; the plugin requirement is unsatisfied, so the host skips it
    // instead of mounting or crashing.
    let simulated = CapabilitySet::from_names(&["metal", "surface:embedded"])
        .expect("simulated set uses only closed features");
    assert!(!simulated.contains(HostFeature::Pencil));
    assert!(simulated.contains(HostFeature::Metal));
    assert!(simulated.contains(HostFeature::SurfaceEmbedded));
    assert!(
        !simulated.satisfies(&manifest.host_requirements),
        "a host without pencil must skip the pencil-requiring plugin"
    );
    let metal_only = CapabilitySet::from_names(&["metal"]).expect("metal-only set is closed");
    assert!(!metal_only.satisfies(&manifest.host_requirements));
    let without_surface =
        CapabilitySet::from_names(&["pencil", "metal"]).expect("pencil+metal set is closed");
    let surface_requirements = HostRequirements {
        features: vec![HostFeature::SurfaceEmbedded],
    };
    assert!(
        !without_surface.satisfies(&surface_requirements),
        "a host without surface:embedded skips the surface plugin"
    );
    let full = CapabilitySet::new(HostFeature::ALL);
    assert!(full.satisfies(&manifest.host_requirements));
    assert!(full.satisfies(&surface_requirements));
    // Unknown/duplicate features are rejected at the closed boundary rather
    // than silently acting as a skip.
    assert!(CapabilitySet::from_names(&["teleport"]).is_err());
    assert!(HostRequirements::from_names(&["pencil", "pencil"]).is_err());

    // The Swift acceptance registry maps the unsatisfied requirement to a
    // skipped/placeholder state with `Unavailable` object content and keeps
    // the host alive; these are the exact Task 12 states exercised by the
    // existing Swift acceptance tests on the simulator/device run.
    let resolver = read_text(
        &root,
        "apps/ios/Sources/Shared/State/CapabilityResolver.swift",
    );
    assert!(
        resolver.contains(".skipped(.unsupportedHostFeature(feature))"),
        "unsupported host feature maps to skipped"
    );
    let dag = read_text(&root, "apps/ios/Sources/Shared/State/PluginDag.swift");
    assert!(dag.contains("case skipped(PluginSkipReason)"));
    assert!(dag.contains("case placeholder(PluginSkipReason)"));
    let registry = read_text(
        &root,
        "apps/ios/Sources/Shared/State/PluginContextRegistry.swift",
    );
    assert!(registry.contains("var isAlive: Bool { true }"));
    assert!(registry.contains("reason: .unavailable"));
    let output = read_text(
        &root,
        "apps/ios/Sources/Shared/Contracts/ObjectViewOutput.swift",
    );
    assert!(output.contains("case placeholder"));
    assert!(output.contains("case unavailable"));
}
