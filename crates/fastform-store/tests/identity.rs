//! Generation identity, canonical target set hashing, capability projection
//! and `generation.toml` structure (`design/47 §1.2`, `§3.4`, `§9.6`).

mod support;

use std::path::Path;

use fastform_api::{InterfaceName, InterfaceRef, PluginId, PluginRef, PrefixVersion};
use fastform_store::{
    GenerationId, GenerationManifest, GenerationPlugin, GenerationSpec, Hash, LockSnapshot,
    ManifestPlugin, QuarantineEntry, QuarantineReason, Reason, SafeRelPath, SourceClass,
    StoreError, TargetSet, bytes_hash, parse_manifest, project_capabilities, quarantine_hash,
    target_set_hash, validate_lock_against_manifest, validate_snapshot,
};
use proptest::prelude::*;

fn plugin_id(text: &str) -> PluginId {
    PluginId::new(text).expect("valid plugin id")
}

fn version(major: u16, minor: u16, patch: u16) -> PrefixVersion {
    PrefixVersion::new(major, minor, patch)
}

fn hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}

fn interface(name: &str, version: u16) -> InterfaceRef {
    InterfaceRef {
        name: InterfaceName::new(name).expect("valid interface name"),
        version,
    }
}

fn plugin_ref(text: &str, version: PrefixVersion) -> PluginRef {
    PluginRef {
        id: plugin_id(text),
        version,
    }
}

fn generation(value: u32) -> GenerationId {
    GenerationId::new(value).expect("valid generation id")
}

fn plugin_a() -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id("com.example.a"),
        version: version(1, 0, 0),
        source: SourceClass::Builtin,
        tier_label: String::from("core"),
        required: true,
        enabled: true,
        api_level: 1,
        artifact_hash: hash(10),
        tree_hash: hash(11),
        interfaces: vec![
            interface("fastform:brush", 1),
            interface("fastform:selection", 1),
        ],
        capabilities: vec![
            String::from("document.read=all"),
            String::from("storage.own"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(12),
    }
}

fn plugin_b() -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id("com.example.b"),
        version: version(2, 0, 0),
        source: SourceClass::Local,
        tier_label: String::from("local"),
        required: false,
        enabled: true,
        api_level: 1,
        artifact_hash: hash(20),
        tree_hash: hash(21),
        interfaces: vec![
            interface("fastform:export", 1),
            interface("fastform:import", 1),
        ],
        capabilities: vec![
            String::from("document.write=own-layer"),
            String::from("interop.other_plugin=[com.example.a]"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(22),
    }
}

fn spec_with(host_api: u32, plugins: Vec<GenerationPlugin>) -> GenerationSpec {
    GenerationSpec {
        host_api,
        config_hash: hash(1),
        lock_hash: hash(2),
        reason: Reason::Boot,
        target: TargetSet::new(plugins).expect("valid target set"),
        snapshot: LockSnapshot {
            config_toml: b"config".to_vec(),
            lock_toml: b"lock".to_vec(),
        },
    }
}

fn plugin_manifest(text: &str) -> fastform_store::PluginManifest {
    parse_manifest(text).expect("valid plugin manifest")
}

fn entry(id: &str, version: PrefixVersion) -> QuarantineEntry {
    QuarantineEntry {
        id: plugin_id(id),
        version,
        reason: QuarantineReason::Manual,
        first_seen_at_unix: 0,
        failures: 0,
    }
}

fn generation_manifest(config: &[u8], lock: &[u8]) -> GenerationManifest {
    generation_manifest_with(&[plugin_a()], 1, config, lock)
}

fn generation_manifest_with(
    plugins: &[GenerationPlugin],
    host_api: u32,
    config: &[u8],
    lock: &[u8],
) -> GenerationManifest {
    GenerationManifest {
        gen_version: 1,
        r#gen: generation(1),
        parent_gen: None,
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api,
        config_hash: hash(1),
        lock_hash: hash(2),
        config_bytes_hash: bytes_hash(config),
        lock_bytes_hash: bytes_hash(lock),
        quarantine_hash: quarantine_hash(&[]),
        target_set_hash: target_set_hash(plugins),
        reason: Reason::Boot,
        plugins: plugins.iter().map(ManifestPlugin::from).collect(),
    }
}

#[test]
fn target_set_hash_is_invariant_to_plugin_and_set_like_order() {
    let a = vec![plugin_a(), plugin_b()];
    let mut b = a.clone();
    b.reverse();
    b[0].interfaces.reverse();
    b[1].capabilities.reverse();

    assert_eq!(target_set_hash(&a), target_set_hash(&b));
}

#[test]
fn target_set_hash_changes_with_interface_version_and_quarantine() {
    let base = vec![plugin_a()];
    let mut changed = base.clone();
    changed[0].interfaces[0].version = 2;

    assert_ne!(target_set_hash(&base), target_set_hash(&changed));
    assert_ne!(
        quarantine_hash(&[]),
        quarantine_hash(&[entry("com.example.a", version(1, 0, 0))])
    );
}

#[test]
fn target_set_hash_covers_every_identity_field() {
    let base = plugin_a();
    let original = target_set_hash(std::slice::from_ref(&base));

    let mut changed = base.clone();
    changed.enabled = false;
    assert_ne!(original, target_set_hash(&[changed]));

    let mut changed = base.clone();
    changed.required = false;
    assert_ne!(original, target_set_hash(&[changed]));

    let mut changed = base.clone();
    changed.tree_hash = hash(99);
    assert_ne!(original, target_set_hash(&[changed]));

    let mut changed = base.clone();
    changed.settings_hash = hash(99);
    assert_ne!(original, target_set_hash(&[changed]));

    let mut changed = base.clone();
    changed.source = SourceClass::File;
    assert_ne!(original, target_set_hash(&[changed]));

    // Diagnostic-only fields never enter the identity.
    let mut changed = base.clone();
    changed.artifact_hash = hash(99);
    changed.tier_label = String::from("verified");
    assert_eq!(original, target_set_hash(&[changed]));
}

#[test]
fn quarantine_hash_is_order_invariant_and_version_sensitive() {
    let one = entry("com.example.a", version(1, 0, 0));
    let two = entry("com.example.b", version(2, 3, 4));

    assert_eq!(
        quarantine_hash(&[one.clone(), two.clone()]),
        quarantine_hash(&[two.clone(), one.clone()])
    );
    assert_ne!(
        quarantine_hash(std::slice::from_ref(&one)),
        quarantine_hash(&[entry("com.example.a", version(1, 0, 1))])
    );
}

struct ProjectionRow {
    name: String,
    toml: String,
    expected: Vec<String>,
    error: Option<String>,
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('\\') | None => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

fn projection_fixture() -> Vec<ProjectionRow> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/fixtures/store/capability_projection.tsv");
    let text = std::fs::read_to_string(&path).expect("capability projection fixture");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.split('\t');
            let name = columns.next().expect("name column").to_owned();
            let toml = unescape(columns.next().expect("toml column"));
            let expected_text = columns.next().expect("expected column");
            let error_text = columns.next().unwrap_or("");
            assert!(columns.next().is_none(), "{name}: extra column");

            let expected = if expected_text.is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(expected_text).expect("expected column is a JSON string array")
            };
            let error = if error_text.is_empty() {
                None
            } else {
                Some(error_text.to_owned())
            };
            ProjectionRow {
                name,
                toml,
                expected,
                error,
            }
        })
        .collect()
}

#[test]
fn capability_projection_vectors() {
    for row in projection_fixture() {
        match &row.error {
            None => assert_eq!(
                project_capabilities(&row.toml).expect("projection"),
                row.expected,
                "{}",
                row.name
            ),
            Some(error) => {
                assert_eq!(error, "manifest_mismatch:capabilities", "{}", row.name);
                assert_eq!(
                    project_capabilities(&row.toml),
                    Err(StoreError::ManifestMismatch {
                        field: "capabilities"
                    }),
                    "{}",
                    row.name
                );
            }
        }
    }
}

#[test]
fn capability_false_omitted() {
    let projected =
        project_capabilities("[capabilities.document]\nhistory = false").expect("projection");
    assert!(
        !projected
            .iter()
            .any(|line| line.contains("document.history"))
    );
}

#[test]
fn capability_empty_array_omitted() {
    let projected =
        project_capabilities("[capabilities.interop]\nother_plugin = []").expect("projection");
    assert!(!projected.iter().any(|line| line.starts_with("interop")));
}

#[test]
fn capability_projection_rejects_duplicate_array_values() {
    assert!(matches!(
        project_capabilities("[permissions]\nnetwork = [\"a\", \"a\"]"),
        Err(StoreError::ManifestMismatch {
            field: "capabilities"
        })
    ));
}

#[test]
fn permission_escalation_detected() {
    let manifest = plugin_manifest(
        "schema = 1\n\
         [plugin]\n\
         id = \"com.example.a\"\n\
         version = \"1.0.0\"\n\
         api_level = 1\n\
         tier = \"core\"\n\
         [interfaces]\n\
         provides = [\"fastform:brush@1\", \"fastform:selection@1\"]\n\
         [dependencies]\n\
         [optional_dependencies]\n\
         [capabilities]\n\
         [permissions]\n\
         network = [\"a\"]\n",
    );
    let mut plugin = plugin_a();
    plugin.capabilities = Vec::new();

    assert_eq!(
        validate_lock_against_manifest(&plugin, &manifest),
        Err(StoreError::ManifestMismatch {
            field: "capabilities"
        })
    );
}

#[test]
fn lock_manifest_matches_when_every_field_agrees() {
    let manifest = plugin_manifest(
        "schema = 1\n\
         [plugin]\n\
         id = \"com.example.a\"\n\
         version = \"1.0.0\"\n\
         api_level = 1\n\
         tier = \"core\"\n\
         [interfaces]\n\
         provides = [\"fastform:brush@1\", \"fastform:selection@1\"]\n\
         [dependencies]\n\
         [optional_dependencies]\n\
         [capabilities]\n\
         [capabilities.document]\n\
         read = \"all\"\n\
         [capabilities.storage]\n\
         own = true\n",
    );

    assert_eq!(
        validate_lock_against_manifest(&plugin_a(), &manifest),
        Ok(())
    );
}

#[test]
fn manifest_schema_2_rejected() {
    assert!(matches!(
        parse_manifest("schema = 2").unwrap_err(),
        StoreError::FormatTooNew { .. }
    ));
}

#[test]
fn manifest_schema_unknown_fields_within_schema_1() {
    assert!(parse_manifest("schema = 1\nfuture = true").is_ok());
}

#[test]
fn manifest_schema_zero_rejected() {
    assert!(matches!(
        parse_manifest("schema = 0").unwrap_err(),
        StoreError::Parse { .. }
    ));
}

#[test]
fn api_level_mismatch_rejected_by_store() {
    let mut plugin = plugin_a();
    plugin.api_level = 2;
    let spec = spec_with(1, vec![plugin]);

    assert!(matches!(
        spec.validate(),
        Err(StoreError::InvalidArgument { .. })
    ));
}

#[test]
fn unsupported_host_api_rejected_by_store() {
    let spec = spec_with(2, vec![plugin_a()]);

    assert!(matches!(
        spec.validate(),
        Err(StoreError::Unsupported { .. })
    ));
}

#[test]
fn oversized_snapshot_rejected_by_store() {
    let mut spec = spec_with(1, vec![plugin_a()]);
    spec.snapshot.config_toml = vec![0; 1024 * 1024 + 1];

    assert!(matches!(
        spec.validate(),
        Err(StoreError::LimitExceeded { .. })
    ));
}

#[test]
fn dependency_version_mismatch_rejected_by_store() {
    let mut dependent = plugin_a();
    dependent.dependencies = vec![plugin_ref("com.example.b", version(2, 0, 0))];
    let mut dependency = plugin_b();
    dependency.version = version(1, 0, 0);

    assert!(TargetSet::new(vec![dependency, dependent]).is_err());
}

#[test]
fn dependency_must_precede_its_dependent() {
    let mut dependent = plugin_a();
    dependent.dependencies = vec![plugin_ref("com.example.b", version(2, 0, 0))];
    let dependency = plugin_b();

    assert!(TargetSet::new(vec![dependent, dependency]).is_err());
}

#[test]
fn duplicate_plugin_id_rejected() {
    assert!(TargetSet::new(vec![plugin_a(), plugin_a()]).is_err());
}

#[test]
fn duplicate_capability_rejected() {
    let mut plugin = plugin_a();
    plugin.capabilities = vec![String::from("storage.own"), String::from("storage.own")];

    assert!(TargetSet::new(vec![plugin]).is_err());
}

#[test]
fn target_set_normalizes_set_like_arrays() {
    let mut plugin = plugin_a();
    plugin.interfaces.reverse();
    plugin.capabilities.reverse();
    plugin.dependencies = vec![
        plugin_ref("com.example.c", version(1, 0, 0)),
        plugin_ref("com.example.b", version(2, 0, 0)),
    ];
    let dependency_b = {
        let mut dependency = plugin_b();
        dependency.dependencies = Vec::new();
        dependency
    };
    let dependency_c = GenerationPlugin {
        id: plugin_id("com.example.c"),
        version: version(1, 0, 0),
        ..plugin_b()
    };

    let set = TargetSet::new(vec![dependency_b, dependency_c, plugin]).expect("valid set");
    let normalized = &set.plugins()[2];
    assert!(normalized.interfaces.windows(2).all(|pair| {
        (pair[0].name.as_str(), pair[0].version) <= (pair[1].name.as_str(), pair[1].version)
    }));
    assert!(
        normalized
            .capabilities
            .windows(2)
            .all(|pair| pair[0] <= pair[1])
    );
    assert!(normalized.dependencies.windows(2).all(|pair| {
        (pair[0].id.as_str(), pair[0].version) <= (pair[1].id.as_str(), pair[1].version)
    }));
}

#[test]
fn target_set_rejects_more_than_max_plugins() {
    let plugins = (0..=fastform_store::MAX_PLUGINS)
        .map(|index| GenerationPlugin {
            id: plugin_id(&format!("com.example.p{index}")),
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            ..plugin_a()
        })
        .collect();

    assert!(matches!(
        TargetSet::new(plugins),
        Err(StoreError::LimitExceeded { .. })
    ));
}

#[test]
fn tampered_snapshot_bytes_are_rejected() {
    let manifest = generation_manifest(b"config", b"lock");

    assert_eq!(
        validate_snapshot(&manifest, b"config!", b"lock"),
        Err(StoreError::ManifestMismatch {
            field: "config_bytes_hash"
        })
    );
    assert_eq!(
        validate_snapshot(&manifest, b"config", b"lock!"),
        Err(StoreError::ManifestMismatch {
            field: "lock_bytes_hash"
        })
    );
    assert_eq!(validate_snapshot(&manifest, b"config", b"lock"), Ok(()));
}

#[test]
fn identity_ignores_config_byte_hashes() {
    let first = generation_manifest(b"config", b"lock");
    let second = generation_manifest(b"# a comment\nconfig", b"# a comment\nlock");

    assert_ne!(first.config_bytes_hash, second.config_bytes_hash);
    assert_eq!(first.identity(), second.identity());
    assert_eq!(first.identity().target_set_hash, first.target_set_hash);
}

#[test]
fn generation_structure_recomputes_target_set_hash() {
    let mut manifest = generation_manifest(b"config", b"lock");
    manifest.validate_structure().expect("structurally valid");

    manifest.plugins[0]
        .capabilities
        .push(String::from("network.all"));
    assert_eq!(
        manifest.validate_structure(),
        Err(StoreError::ManifestMismatch {
            field: "target_set_hash"
        })
    );
}

#[test]
fn generation_toml_roundtrip_and_identity_check() {
    let manifest = generation_manifest(b"config", b"lock");
    let text = manifest.to_toml().expect("serialize generation.toml");

    let parsed = fastform_store::parse_generation_toml(&text, manifest.r#gen)
        .expect("parse generation.toml");
    assert_eq!(parsed, manifest);
    parsed.validate_structure().expect("structurally valid");

    assert_eq!(
        fastform_store::parse_generation_toml(&text, generation(2)),
        Err(StoreError::ManifestMismatch { field: "gen" })
    );
}

#[test]
fn generation_toml_rejects_unknown_fields() {
    let manifest = generation_manifest(b"config", b"lock");
    let text = manifest.to_toml().expect("serialize generation.toml");
    let tampered = format!("{text}\nfuture = true\n");

    assert!(fastform_store::parse_generation_toml(&tampered, manifest.r#gen).is_err());
}

#[test]
fn generation_toml_rejects_a_newer_gen_version() {
    let manifest = generation_manifest(b"config", b"lock");
    let text = manifest
        .to_toml()
        .expect("serialize generation.toml")
        .replace("gen_version = 1", "gen_version = 2");

    assert!(matches!(
        fastform_store::parse_generation_toml(&text, manifest.r#gen),
        Err(StoreError::FormatTooNew { .. })
    ));
}

#[test]
fn newer_gen_version_wins_over_unknown_fields() {
    // A future file may contain fields this build does not know. It must
    // report "too new", not "cannot parse".
    assert_eq!(
        fastform_store::parse_generation_toml("gen_version = 2\nfuture = true\n", generation(1)),
        Err(StoreError::FormatTooNew {
            file: "generation.toml",
            version: 2,
        })
    );
    assert_eq!(
        fastform_store::parse_generation_toml("gen_version = 4294967296\n", generation(1)),
        Err(StoreError::FormatTooNew {
            file: "generation.toml",
            version: u32::MAX,
        })
    );
}

#[test]
fn generation_structure_rejects_duplicate_set_like_entries() {
    let mut plugins = vec![plugin_a()];
    plugins[0].capabilities.push(String::from("storage.own"));
    let manifest = generation_manifest_with(&plugins, 1, b"config", b"lock");

    assert_eq!(
        manifest.validate_structure(),
        Err(StoreError::ManifestMismatch {
            field: "duplicate_capability"
        })
    );
}

#[test]
fn generation_structure_rejects_a_missing_dependency() {
    let mut plugin = plugin_a();
    plugin.dependencies = vec![plugin_ref("com.example.missing", version(1, 0, 0))];
    let manifest = generation_manifest_with(&[plugin], 1, b"config", b"lock");

    assert_eq!(
        manifest.validate_structure(),
        Err(StoreError::ManifestMismatch {
            field: "dependency_missing"
        })
    );
}

#[test]
fn generation_structure_rejects_an_inexact_dependency_version() {
    let mut dependent = plugin_a();
    dependent.dependencies = vec![plugin_ref("com.example.b", version(1, 0, 0))];
    let manifest = generation_manifest_with(&[dependent, plugin_b()], 1, b"config", b"lock");

    assert_eq!(
        manifest.validate_structure(),
        Err(StoreError::ManifestMismatch {
            field: "dependency_version"
        })
    );
}

#[test]
fn generation_structure_rejects_an_api_level_mismatch() {
    let mut plugin = plugin_a();
    plugin.api_level = 2;
    let manifest = generation_manifest_with(&[plugin], 1, b"config", b"lock");

    assert_eq!(
        manifest.validate_structure(),
        Err(StoreError::ManifestMismatch { field: "api_level" })
    );
}

#[test]
fn signature_file_must_be_a_safe_relative_path() {
    for file in ["../plugin.minisig", "/plugin.minisig", "a//b", "a/../b"] {
        let text = format!("schema = 1\n[signature]\nfile = \"{file}\"\n");
        assert_eq!(
            parse_manifest(&text),
            Err(StoreError::PathEscape { path: "path" }),
            "{file}"
        );
    }
}

#[test]
fn signature_file_cannot_exclude_signed_content() {
    for (extra, file) in [
        ("", "plugin.toml"),
        (
            "[entry]\nkind = \"wasm-component\"\npath = \"bin/plugin.wasm\"\n\
             component_hash = \"blake3:0000000000000000000000000000000000000000000000000000000000000000\"\n",
            "bin/plugin.wasm",
        ),
        (
            "[entry]\nkind = \"wasm-component\"\npath = \"./bin/plugin.wasm\"\n\
             component_hash = \"blake3:0000000000000000000000000000000000000000000000000000000000000000\"\n",
            "bin/plugin.wasm",
        ),
        (
            "[assets]\nicons = \"icons/icon.png\"\nparams = \"params.json\"\n",
            "params.json",
        ),
        (
            "[assets]\nicons = \"icons/icon.png\"\nparams = \"params.json\"\n",
            "icons/icon.png",
        ),
    ] {
        let text = format!("schema = 1\n{extra}[signature]\nfile = \"{file}\"\n");
        assert_eq!(
            parse_manifest(&text),
            Err(StoreError::ManifestMismatch {
                field: "signature.file"
            }),
            "{file}"
        );
    }
}

#[test]
fn signature_conflicts_use_the_canonical_collision_key() {
    let component = "blake3:0000000000000000000000000000000000000000000000000000000000000000";
    let case_entry = format!(
        "[entry]\nkind = \"wasm-component\"\npath = \"bin/Plugin.wasm\"\n\
         component_hash = \"{component}\"\n"
    );
    // NFC and NFD spellings of the same accented name.
    let nfc_entry = format!(
        "[entry]\nkind = \"wasm-component\"\npath = \"\u{e9}.wasm\"\n\
         component_hash = \"{component}\"\n"
    );

    for (extra, file) in [
        ("", "PLUGIN.TOML"),
        (case_entry.as_str(), "bin/plugin.wasm"),
        (nfc_entry.as_str(), "e\u{301}.wasm"),
    ] {
        let text = format!("schema = 1\n{extra}[signature]\nfile = \"{file}\"\n");
        assert_eq!(
            parse_manifest(&text),
            Err(StoreError::ManifestMismatch {
                field: "signature.file"
            }),
            "{file}"
        );
    }
}

#[test]
fn a_distinct_signature_file_is_accepted() {
    let manifest = plugin_manifest("schema = 1\n[signature]\nfile = \"plugin.minisig\"\n");
    assert_eq!(
        manifest.signature_file.as_ref().map(SafeRelPath::as_str),
        Some("plugin.minisig")
    );
}

fn permute<T>(items: &mut [T], seed: u64) {
    let mut state = seed | 1;
    for index in (1..items.len()).rev() {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let bound = u64::try_from(index + 1).unwrap_or(u64::MAX);
        let swap = usize::try_from((state >> 33) % bound).unwrap_or(0);
        items.swap(index, swap);
    }
}

fn plugin_with_sets() -> GenerationPlugin {
    let mut plugin = plugin_a();
    plugin.id = plugin_id("com.example.permuted");
    plugin.dependencies = vec![
        plugin_ref("com.example.b", version(2, 0, 0)),
        plugin_ref("com.example.c", version(1, 0, 0)),
    ];
    plugin.optional_dependencies = vec![
        plugin_ref("com.example.d", version(3, 0, 0)),
        plugin_ref("com.example.e", version(4, 0, 0)),
    ];
    plugin
}

#[test]
fn install_registers_tree_identity_in_the_cache() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store =
        support::open_store(root.path(), fastform_store::BundleInventory::empty(), true);
    support::seed_dev_key(root.path()).expect("seed dev key");

    let artifact = support::install_file(&mut store, "plugin.tar.zst", SourceClass::File)
        .expect("install signed fixture");

    let cache = std::fs::read_to_string(root.path().join("store/identities.json"))
        .expect("identities cache");
    assert!(cache.contains("com.example.demo"), "{cache}");
    assert!(cache.contains("1.0.0"), "{cache}");
    assert!(cache.contains(&artifact.tree_hash.to_string()), "{cache}");
    assert_eq!(
        artifact.tree_hash,
        support::fixture_hash(support::PLUGIN_TREE_HASH)
    );
}

proptest! {
    #[test]
    fn identity_is_permutation_invariant_but_value_sensitive(seed in any::<u64>()) {
        let base = vec![plugin_with_sets(), plugin_b(), plugin_a()];
        let mut permuted = base.clone();
        permute(&mut permuted, seed);
        for plugin in &mut permuted {
            permute(&mut plugin.interfaces, seed ^ 0x11);
            permute(&mut plugin.capabilities, seed ^ 0x22);
            permute(&mut plugin.dependencies, seed ^ 0x33);
            permute(&mut plugin.optional_dependencies, seed ^ 0x44);
        }
        prop_assert_eq!(target_set_hash(&base), target_set_hash(&permuted));

        let mut version_changed = base.clone();
        version_changed[0].interfaces[0].version =
            version_changed[0].interfaces[0].version.wrapping_add(1);
        prop_assert_ne!(target_set_hash(&base), target_set_hash(&version_changed));

        let mut source_changed = base.clone();
        source_changed[0].source = match source_changed[0].source {
            SourceClass::Builtin => SourceClass::File,
            _ => SourceClass::Builtin,
        };
        prop_assert_ne!(target_set_hash(&base), target_set_hash(&source_changed));

        let quarantined = [entry("com.example.a", version(1, 0, 0))];
        prop_assert_ne!(quarantine_hash(&[]), quarantine_hash(&quarantined));
    }
}
