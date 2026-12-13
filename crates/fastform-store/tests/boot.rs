//! Boot: first run, identity reuse, new generations, cache miss, quarantine,
//! safe-mode reasons and broken-generation handling (`design/47 §4.1–4.9`,
//! §5.1–5.4, §9.6–9.8).

mod support;

use std::path::Path;

use fastform_api::{InterfaceName, InterfaceRef, PluginId, PluginRef, PrefixVersion};
use fastform_store::{
    Activation, ActivationFault, BootInput, BootOptions, BundleEntry, BundleInventory,
    GenerationId, GenerationIdentity, GenerationManifest, GenerationPlugin, GenerationSpec, Hash,
    LockSnapshot, ManifestPlugin, OpenOptions, ProfileName, QuarantineEntry, QuarantineReason,
    Reason, RecoveryKind, RollbackTarget, SafeAction, SafeMode, SafeModeReason, SourceClass, Store,
    StoreError, TargetSet, Unresolved, bytes_hash, quarantine_hash, target_set_hash, tree_hash,
};
use tempfile::TempDir;

use support::{
    DESCRIPTOR_ARTIFACT_HASH, DESCRIPTOR_TREE_HASH, PLUGIN_ARTIFACT_HASH, PLUGIN_TREE_HASH,
    fixture_hash, install_file, open_store, read_boot_marker_json, seed_dev_key,
};

fn hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}

fn gid(value: u32) -> GenerationId {
    GenerationId::new(value).expect("valid generation")
}

fn version(major: u16, minor: u16, patch: u16) -> PrefixVersion {
    PrefixVersion::new(major, minor, patch)
}

fn plugin_id(text: &str) -> PluginId {
    PluginId::new(text).expect("valid plugin id")
}

fn boot_options() -> BootOptions {
    BootOptions {
        explicit_safe_mode: false,
    }
}

fn plugin() -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id("com.example.demo"),
        version: version(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required: true,
        enabled: true,
        api_level: 1,
        artifact_hash: fixture_hash(PLUGIN_ARTIFACT_HASH),
        tree_hash: fixture_hash(PLUGIN_TREE_HASH),
        interfaces: Vec::new(),
        capabilities: vec![
            String::from("permissions.filesystem=none"),
            String::from("storage.own"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0x44),
    }
}

fn descriptor_plugin(tree: Hash) -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id("com.fastform.descriptor"),
        version: version(0, 1, 0),
        source: SourceClass::Builtin,
        tier_label: String::from("core"),
        required: true,
        enabled: true,
        api_level: 1,
        artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        tree_hash: tree,
        interfaces: Vec::new(),
        capabilities: vec![
            String::from("permissions.filesystem=none"),
            String::from("storage.own"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0x45),
    }
}

fn spec_with(
    plugins: Vec<GenerationPlugin>,
    config_hash: Hash,
    config_toml: &[u8],
) -> GenerationSpec {
    GenerationSpec {
        host_api: 1,
        config_hash,
        lock_hash: hash(0x12),
        reason: Reason::Boot,
        target: TargetSet::new(plugins).expect("valid target set"),
        snapshot: LockSnapshot {
            config_toml: config_toml.to_vec(),
            lock_toml: b"[lock]\n".to_vec(),
        },
    }
}

fn spec() -> GenerationSpec {
    spec_with(vec![plugin()], hash(0x11), b"[general]\n")
}

fn spec_changed() -> GenerationSpec {
    spec_with(vec![plugin()], hash(0x21), b"[general]\n")
}

/// A real config edit: both the semantic hash and the snapshot bytes move.
fn spec_edited() -> GenerationSpec {
    spec_with(vec![plugin()], hash(0x21), b"[general]\n# edited\n")
}

fn spec_same_semantics() -> GenerationSpec {
    spec_with(vec![plugin()], hash(0x11), b"[general]\n# reformatted\n")
}

fn mismatch_spec() -> GenerationSpec {
    let mut plugin = plugin();
    plugin.interfaces = vec![InterfaceRef {
        name: InterfaceName::new("fastform:brush").expect("interface name"),
        version: 1,
    }];
    spec_with(vec![plugin], hash(0x11), b"[general]\n")
}

fn open(root: &Path, bundle: BundleInventory) -> Store {
    Store::open(
        root,
        ProfileName::new("default").expect("valid profile"),
        bundle,
        &OpenOptions {
            allow_local_sources: true,
        },
    )
    .expect("open store")
}

fn fresh() -> (TempDir, Store) {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open_store(root.path(), BundleInventory::empty(), true);
    seed_dev_key(root.path()).expect("seed dev key");
    (root, store)
}

fn installed() -> (TempDir, Store) {
    let (root, mut store) = fresh();
    install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("install plugin");
    (root, store)
}

fn manifest_plugins(plugins: &[GenerationPlugin]) -> Vec<ManifestPlugin> {
    plugins
        .iter()
        .map(|plugin| {
            let mut persisted = ManifestPlugin::from(plugin);
            if !matches!(plugin.source, SourceClass::Builtin) {
                persisted.signature_key_id = Some(String::from(support::DEV_KEY_ID));
                persisted.signature_hash = Some(hash(0x99));
            }
            persisted
        })
        .collect()
}

fn seed_generation(
    store: &Store,
    id: GenerationId,
    spec: &GenerationSpec,
    plugins: &[GenerationPlugin],
    quarantine: &[QuarantineEntry],
) {
    let dir = store.profile_dir().join("generations").join(id.to_string());
    std::fs::create_dir_all(&dir).expect("generation dir");
    let manifest = GenerationManifest {
        gen_version: 1,
        r#gen: id,
        parent_gen: None,
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api: spec.host_api,
        config_hash: spec.config_hash,
        lock_hash: spec.lock_hash,
        config_bytes_hash: bytes_hash(&spec.snapshot.config_toml),
        lock_bytes_hash: bytes_hash(&spec.snapshot.lock_toml),
        quarantine_hash: quarantine_hash(quarantine),
        target_set_hash: target_set_hash(plugins),
        reason: Reason::Boot,
        plugins: manifest_plugins(plugins),
    };
    std::fs::write(
        dir.join("generation.toml"),
        manifest.to_toml().expect("generation toml"),
    )
    .expect("write generation.toml");
    std::fs::write(dir.join("config.toml"), &spec.snapshot.config_toml).expect("config");
    std::fs::write(dir.join("lock.toml"), &spec.snapshot.lock_toml).expect("lock");
}

fn write_current(store: &Store, id: GenerationId) {
    std::fs::write(store.profile_dir().join("current"), format!("{id}\n"))
        .expect("current pointer");
}

fn write_last_good(store: &Store, id: GenerationId) {
    std::fs::write(store.profile_dir().join("last-good"), format!("{id}\n"))
        .expect("last-good pointer");
}

fn write_boot_marker(store: &Store, last_good: Option<GenerationId>) {
    let marker = serde_json::json!({
        "boot_version": 1,
        "trial": null,
        "last_good": last_good.map(GenerationId::get),
        "safe_mode": null,
        "last_failure": null
    });
    std::fs::write(
        store.profile_dir().join("state/boot.json"),
        serde_json::to_vec(&marker).expect("marker json"),
    )
    .expect("boot marker");
}

fn write_boot_marker_with_trial(
    store: &Store,
    last_good: Option<GenerationId>,
    target: GenerationId,
    attempt: u8,
) {
    let marker = serde_json::json!({
        "boot_version": 1,
        "trial": {
            "target_gen": target.get(),
            "attempt": attempt,
            "max_attempts": 2,
            "started_at_unix": 1_790_000_000u64,
            "cause": "boot",
            "boot_nonce": 1
        },
        "last_good": last_good.map(GenerationId::get),
        "safe_mode": null,
        "last_failure": null
    });
    std::fs::write(
        store.profile_dir().join("state/boot.json"),
        serde_json::to_vec(&marker).expect("marker json"),
    )
    .expect("boot marker");
}

fn write_live_snapshot(store: &Store, spec: &GenerationSpec) {
    std::fs::write(
        store.profile_dir().join("config.toml"),
        &spec.snapshot.config_toml,
    )
    .expect("live config");
    std::fs::write(
        store.profile_dir().join("lock.toml"),
        &spec.snapshot.lock_toml,
    )
    .expect("live lock");
}

fn write_quarantine(store: &Store, entries: &[(&str, &str)]) {
    let records: Vec<serde_json::Value> = entries
        .iter()
        .map(|(id, version)| {
            serde_json::json!({
                "id": id,
                "version": version,
                "reason": "manual",
                "first_seen_at_unix": 0,
                "failures": 0
            })
        })
        .collect();
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        serde_json::to_vec(&records).expect("quarantine json"),
    )
    .expect("quarantine");
}

fn mark_broken(store: &Store, id: GenerationId) {
    let broken = store.profile_dir().join("state/broken");
    std::fs::create_dir_all(&broken).expect("broken dir");
    std::fs::write(broken.join(format!("{id}.json")), b"{}").expect("broken marker");
}

fn is_broken(store: &Store, id: GenerationId) -> bool {
    store
        .profile_dir()
        .join("state/broken")
        .join(format!("{id}.json"))
        .exists()
}

fn cache_dir(store: &Store) -> std::path::PathBuf {
    store
        .profile_dir()
        .parent()
        .and_then(Path::parent)
        .expect("store root above profiles")
        .join("store")
}

fn count_generations(store: &Store) -> usize {
    std::fs::read_dir(store.profile_dir().join("generations"))
        .expect("generations")
        .count()
}

fn recovered_contains(report: &fastform_store::BootReport, kind: RecoveryKind) -> bool {
    report
        .recovered
        .iter()
        .any(|recovery| recovery.kind == kind)
}

fn quarantine_entry(id: &str, version: &str) -> QuarantineEntry {
    QuarantineEntry {
        id: plugin_id(id),
        version: parse_version(version),
        reason: QuarantineReason::Manual,
        first_seen_at_unix: 0,
        failures: 0,
    }
}

fn parse_version(text: &str) -> PrefixVersion {
    let mut parts = text
        .split('.')
        .map(|part| part.parse::<u16>().expect("version part"));
    version(
        parts.next().expect("major"),
        parts.next().expect("minor"),
        parts.next().expect("patch"),
    )
}

#[test]
fn first_boot_with_resolved_spec_writes_generation_trial_and_current() {
    let (_root, mut store) = installed();

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Trial { generation, attempt: 0, .. } if generation.get() == 1),
        "{:?}",
        report.activation
    );
    assert_eq!(store.current().expect("current"), Some(gid(1)));
    assert!(store.load_generation(gid(1)).is_ok());
}

#[test]
fn identity_comment_only_edit_reuses_current() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    let before = count_generations(&store);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec_same_semantics()))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Normal { generation } if generation == gid(1)),
        "{:?}",
        report.activation
    );
    assert_eq!(count_generations(&store), before);
}

#[test]
fn corrupt_generation_toml_falls_back_to_last_good() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    seed_generation(&store, gid(2), &original, original.target.plugins(), &[]);
    write_current(&store, gid(2));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    std::fs::write(
        store
            .profile_dir()
            .join("generations/000002/generation.toml"),
        b"not toml",
    )
    .expect("corrupt generation");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Normal { generation } if generation == gid(1)),
        "{:?}",
        report.activation
    );
    assert!(recovered_contains(&report, RecoveryKind::BrokenGeneration));
}

#[test]
fn corrupt_current_with_new_spec_creates_new_generation() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    seed_generation(&store, gid(2), &original, original.target.plugins(), &[]);
    write_current(&store, gid(2));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    std::fs::write(
        store
            .profile_dir()
            .join("generations/000002/generation.toml"),
        b"not toml",
    )
    .expect("corrupt generation");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec_changed()))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Trial { generation, .. } if generation != gid(2)),
        "{:?}",
        report.activation
    );
    assert_eq!(store.last_good().expect("last good"), Some(gid(1)));
}

#[test]
fn broken_generation_is_not_reused() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(2), &original, original.target.plugins(), &[]);
    mark_broken(&store, gid(2));
    write_current(&store, gid(2));
    write_boot_marker(&store, None);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&original))
        .expect("boot");

    assert_ne!(report.generation, Some(gid(2)));
}

#[test]
fn generation_exhausted() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(
        &store,
        gid(999_999),
        &original,
        original.target.plugins(),
        &[],
    );
    write_current(&store, gid(999_999));
    write_boot_marker(&store, None);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec_changed()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::NoUsableGeneration,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.code == "store.generation_exhausted")
    );
    match &report.activation {
        Activation::SafeMode(safe_mode) => {
            assert_eq!(safe_mode.failed_generation, None);
            assert_eq!(report.generation, None);
        }
        other => panic!("unexpected activation: {other:?}"),
    }
}

#[test]
fn lock_manifest_mismatch_rejected() {
    let (_root, mut store) = installed();
    let mismatch = mismatch_spec();
    seed_generation(&store, gid(2), &mismatch, mismatch.target.plugins(), &[]);
    write_current(&store, gid(2));
    write_boot_marker(&store, None);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&mismatch))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::SafeMode(_)),
        "{:?}",
        report.activation
    );
    assert!(is_broken(&store, gid(2)));
}

#[test]
fn missing_tree_reextracts_from_artifact() {
    let (_root, mut store) = installed();
    let tree = store
        .tree_path(fixture_hash(PLUGIN_TREE_HASH))
        .expect("tree path");
    std::fs::remove_dir_all(&tree).expect("remove tree");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::Trial { .. } | Activation::Normal { .. }
        ),
        "{:?}",
        report.activation
    );
    assert!(tree.exists());
}

#[test]
fn partial_tree_with_valid_artifact_reextracts() {
    let (_root, mut store) = installed();
    let tree = store
        .tree_path(fixture_hash(PLUGIN_TREE_HASH))
        .expect("tree path");
    std::fs::write(tree.join("plugin.wasm"), b"truncated").expect("truncate");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(tree.exists());
    assert!(!recovered_contains(&report, RecoveryKind::BrokenGeneration));
}

#[test]
fn partial_tree_without_artifact_is_artifact_unavailable() {
    let (_root, mut store) = fresh();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::ArtifactUnavailable,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(!is_broken(&store, gid(1)));
}

#[test]
fn partial_tree_with_valid_artifact_reextracts_and_activates() {
    let (_root, mut store) = installed();
    let tree = store
        .tree_path(fixture_hash(PLUGIN_TREE_HASH))
        .expect("tree path");
    std::fs::write(tree.join("plugin.wasm"), b"truncated").expect("truncate");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Trial { .. }),
        "{:?}",
        report.activation
    );
}

#[test]
fn missing_store_reinstall_artifact_reactivates_same_generation() {
    let (_root, mut store) = installed();
    std::fs::remove_dir_all(cache_dir(&store)).expect("remove store");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");
    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::ArtifactUnavailable,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(!is_broken(&store, gid(1)));

    install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("reinstall");
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");
    assert_eq!(report.generation, Some(gid(1)));
}

#[test]
fn bundle_descriptor_tree_installs_and_activates() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = BundleInventory::new([(
        plugin_id("com.fastform.descriptor"),
        BundleEntry {
            version: version(0, 1, 0),
            api_level: 1,
            tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
            artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        },
    )]);
    let mut store = open(root.path(), bundle);
    install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin).expect("descriptor");

    let bundle_spec = spec_with(
        vec![descriptor_plugin(fixture_hash(DESCRIPTOR_TREE_HASH))],
        hash(0x31),
        b"[general]\n",
    );
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&bundle_spec))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Trial { .. }),
        "{:?}",
        report.activation
    );
    assert!(
        report
            .warnings
            .iter()
            .all(|warning| warning.code != "store.not_in_bundle")
    );
}

#[test]
fn fallback_last_good_applies_current_quarantine() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    seed_generation(&store, gid(2), &original, original.target.plugins(), &[]);
    write_current(&store, gid(2));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    std::fs::write(
        store
            .profile_dir()
            .join("generations/000002/generation.toml"),
        b"not toml",
    )
    .expect("corrupt generation");
    write_quarantine(&store, &[("com.example.demo", "1.0.0")]);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_ne!(
        store.current().expect("current"),
        store.last_good().expect("last good")
    );
}

#[test]
fn quarantine_json_duplicate_records_rejected() {
    let (_root, store) = fresh();
    write_quarantine(
        &store,
        &[("com.example.demo", "1.0.0"), ("com.example.demo", "1.0.0")],
    );

    assert!(matches!(
        support::read_quarantine_json(&store),
        Err(StoreError::CorruptState {
            file: "quarantine.json"
        })
    ));
}

#[test]
fn quarantine_corrupt_fails_closed() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptQuarantine,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(
        report
            .quarantined
            .iter()
            .any(|entry| entry.id.as_str() == "com.example.demo")
    );
}

#[test]
fn parseable_broken_returns_safe_mode_variants() {
    for (unresolved, reason) in [
        (
            Unresolved::ConfigInvalid {
                code: "config.invalid",
            },
            SafeModeReason::ConfigInvalid,
        ),
        (Unresolved::LockMissing, SafeModeReason::LockMissing),
        (Unresolved::ConfigUnreadable, SafeModeReason::CorruptConfig),
    ] {
        let (_root, mut store) = installed();
        let report = store
            .boot(&boot_options(), BootInput::Unresolved(unresolved))
            .expect("boot");

        assert!(
            matches!(report.activation, Activation::SafeMode(fastform_store::SafeMode { reason: got, .. }) if got == reason),
            "{:?}",
            report.activation
        );
    }
}

#[test]
fn manifest_schema_2_rejected_at_boot() {
    let root = tempfile::tempdir().expect("tempdir");
    let tree_source = root.path().join("schema-2-tree");
    std::fs::create_dir_all(&tree_source).expect("tree dir");
    let plugin_toml = concat!(
        "schema = 2\n\n",
        "[plugin]\n",
        "id = \"com.fastform.descriptor\"\n",
        "version = \"0.1.0\"\n",
        "api_level = 1\n",
        "tier = \"core\"\n\n",
        "[entry]\n",
        "kind = \"static-rust\"\n",
        "component_hash = \"blake3:",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "\"\n"
    );
    std::fs::write(tree_source.join("plugin.toml"), plugin_toml).expect("manifest");
    let tree = tree_hash(&tree_source, None).expect("tree hash");

    let mut store = open(root.path(), BundleInventory::empty());
    let destination = store.tree_path(tree).expect("tree path");
    std::fs::create_dir_all(&destination).expect("tree dir");
    std::fs::copy(
        tree_source.join("plugin.toml"),
        destination.join("plugin.toml"),
    )
    .expect("copy manifest");

    let schema_spec = spec_with(vec![descriptor_plugin(tree)], hash(0x51), b"[general]\n");
    seed_generation(
        &store,
        gid(2),
        &schema_spec,
        schema_spec.target.plugins(),
        &[],
    );
    write_current(&store, gid(2));
    write_boot_marker(&store, None);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&schema_spec))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::NoUsableGeneration,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(is_broken(&store, gid(2)));
}

#[test]
fn broken_last_good_is_demoted_before_fallback() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    seed_generation(&store, gid(2), &original, original.target.plugins(), &[]);
    seed_generation(&store, gid(3), &original, original.target.plugins(), &[]);
    mark_broken(&store, gid(1));
    write_current(&store, gid(2));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    std::fs::write(
        store
            .profile_dir()
            .join("generations/000002/generation.toml"),
        b"not toml",
    )
    .expect("corrupt current");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert_eq!(report.activation, Activation::Normal { generation: gid(3) });
    assert!(recovered_contains(&report, RecoveryKind::LastGoodDemoted));
    assert_eq!(store.last_good().expect("last good"), Some(gid(3)));
    assert!(is_broken(&store, gid(1)));
    assert_eq!(
        support::read_boot_marker_json(&store)
            .expect("marker")
            .last_good,
        Some(3),
        "the demotion must be durable in boot.json, not only in the pointer"
    );

    // A second boot must not reconcile the pointer back to the tombstone and
    // must not demote again.
    let second = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("second boot");
    assert_eq!(second.activation, Activation::Normal { generation: gid(3) });
    assert!(!recovered_contains(&second, RecoveryKind::LastGoodDemoted));
    let last_good = store.last_good().expect("last good").expect("some");
    assert_eq!(last_good, gid(3));
    assert!(!is_broken(&store, last_good));
}

#[test]
fn broken_new_target_keeps_healthy_current() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&mismatch_spec()))
        .expect("boot");

    assert_eq!(report.activation, Activation::Normal { generation: gid(1) });
    assert_eq!(store.current().expect("current"), Some(gid(1)));
    assert!(!is_broken(&store, gid(1)));
    assert_eq!(store.last_good().expect("last good"), Some(gid(1)));
}

#[test]
fn boot_version_too_new_is_not_moved_or_rewritten() {
    let (_root, mut store) = installed();
    let marker = serde_json::json!({
        "boot_version": 2,
        "future_field": {"unknown": true}
    });
    let path = store.profile_dir().join("state/boot.json");
    let bytes = serde_json::to_vec(&marker).expect("marker json");
    std::fs::write(&path, &bytes).expect("future marker");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::VersionTooNew,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_eq!(std::fs::read(&path).expect("marker survives"), bytes);
    let moved = std::fs::read_dir(store.profile_dir().join("state"))
        .expect("state")
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("boot.json.corrupt-")
        });
    assert!(!moved);
}

#[test]
fn safe_mode_report_generation_mirrors_failed_generation() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_live_snapshot(&store, &original);
    write_boot_marker_with_trial(&store, None, gid(1), 255);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&original))
        .expect("boot");

    match &report.activation {
        Activation::SafeMode(safe_mode) => {
            assert_eq!(safe_mode.reason, SafeModeReason::CrashLoop);
            assert_eq!(safe_mode.failed_generation, Some(gid(1)));
            assert_eq!(report.generation, safe_mode.failed_generation);
        }
        other => panic!("unexpected activation: {other:?}"),
    }
}

#[test]
fn corrupt_quarantine_during_trial_enters_safe_mode() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_boot_marker_with_trial(&store, None, gid(1), 0);
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&original))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptQuarantine,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}

#[test]
fn corrupt_quarantine_during_trial_builtin_only_fails_closed() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = BundleInventory::new([(
        plugin_id("com.fastform.descriptor"),
        BundleEntry {
            version: version(0, 1, 0),
            api_level: 1,
            tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
            artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        },
    )]);
    let mut store = open(root.path(), bundle);
    install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin).expect("descriptor");
    let bundle_spec = spec_with(
        vec![descriptor_plugin(fixture_hash(DESCRIPTOR_TREE_HASH))],
        hash(0x31),
        b"[general]\n",
    );
    seed_generation(
        &store,
        gid(1),
        &bundle_spec,
        bundle_spec.target.plugins(),
        &[],
    );
    write_current(&store, gid(1));
    write_boot_marker_with_trial(&store, None, gid(1), 0);
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&bundle_spec))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptQuarantine,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}

#[test]
fn crash_loop_latch_survives_same_identity_boot() {
    let (_root, mut store) = installed();
    let original = spec();
    seed_generation(&store, gid(1), &original, original.target.plugins(), &[]);
    write_current(&store, gid(1));
    write_live_snapshot(&store, &original);
    write_boot_marker_with_trial(&store, None, gid(1), 1);

    let first = store
        .boot(&boot_options(), BootInput::Resolved(&original))
        .expect("first boot");
    assert!(
        matches!(
            first.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 2,
                ..
            })
        ),
        "{:?}",
        first.activation
    );
    assert!(!recovered_contains(
        &first,
        RecoveryKind::SafeModeReconfigured
    ));

    let second = store
        .boot(&boot_options(), BootInput::Resolved(&original))
        .expect("second boot");
    assert!(
        matches!(
            second.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 2,
                ..
            })
        ),
        "{:?}",
        second.activation
    );
    assert!(!recovered_contains(
        &second,
        RecoveryKind::SafeModeReconfigured
    ));
}

#[test]
fn builtin_pin_artifact_hash_mismatch_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = BundleInventory::new([(
        plugin_id("com.fastform.descriptor"),
        BundleEntry {
            version: version(0, 1, 0),
            api_level: 1,
            tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
            artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        },
    )]);
    let mut store = open(root.path(), bundle);
    install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin).expect("descriptor");
    let mut plugin = descriptor_plugin(fixture_hash(DESCRIPTOR_TREE_HASH));
    plugin.artifact_hash = hash(0x77);
    let bundle_spec = spec_with(vec![plugin], hash(0x31), b"[general]\n");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&bundle_spec))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::SafeMode(_)),
        "{:?}",
        report.activation
    );
}

#[allow(
    dead_code,
    reason = "kept with the other fixture helpers for later boot cases"
)]
fn seed_quarantine_entry(store: &Store, entries: &[QuarantineEntry]) {
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        serde_json::to_vec(entries).expect("quarantine json"),
    )
    .expect("quarantine");
}

#[allow(
    dead_code,
    reason = "kept with the other fixture helpers for later boot cases"
)]
fn demo_quarantine() -> QuarantineEntry {
    quarantine_entry("com.example.demo", "1.0.0")
}

// ---------------------------------------------------------------------------
// Task 7: trial recovery, `commit`, `abort` and Retry tokens.
// ---------------------------------------------------------------------------

fn plugin_named(id: &str, required: bool, dependencies: &[&str]) -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id(id),
        version: version(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required,
        enabled: true,
        api_level: 1,
        artifact_hash: hash(0xAA),
        tree_hash: hash(0xBB),
        interfaces: Vec::new(),
        capabilities: Vec::new(),
        dependencies: dependencies
            .iter()
            .map(|dependency| PluginRef {
                id: plugin_id(dependency),
                version: version(1, 0, 0),
            })
            .collect(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0xCC),
    }
}

fn write_quarantine_raw(store: &Store, entries: &[QuarantineEntry]) {
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        serde_json::to_vec(entries).expect("quarantine json"),
    )
    .expect("quarantine");
}

fn entry(id: &str, version: &str) -> QuarantineEntry {
    quarantine_entry(id, version)
}

fn quarantined_contains(store: &Store, id: &str) -> bool {
    support::read_quarantine_json(store)
        .expect("quarantine")
        .iter()
        .any(|entry| entry.id == id)
}

fn activation_attempt(activation: &Activation) -> u8 {
    match activation {
        Activation::Trial { attempt, .. } | Activation::Retry { attempt, .. } => *attempt,
        Activation::SafeMode(safe_mode) => safe_mode.attempts,
        Activation::FirstRun | Activation::Normal { .. } => 0,
    }
}

fn fault_health() -> ActivationFault {
    ActivationFault::Health {
        plugin: None,
        detail: String::from("health check failed"),
    }
}

fn fault_health_plugin(id: &str) -> ActivationFault {
    fault_health_plugin_at(id, version(1, 0, 0))
}

fn fault_health_plugin_at(id: &str, version: PrefixVersion) -> ActivationFault {
    ActivationFault::Health {
        plugin: Some(PluginRef {
            id: plugin_id(id),
            version,
        }),
        detail: String::from("health check failed"),
    }
}

/// Seeds `generation` with `spec`, an optional trial, and the given pointers.
fn seed_state(
    store: &Store,
    generation: GenerationId,
    spec: &GenerationSpec,
    current: GenerationId,
    last_good: Option<GenerationId>,
    trial_attempt: Option<u8>,
) {
    seed_generation(store, generation, spec, spec.target.plugins(), &[]);
    write_live_snapshot(store, spec);
    write_current(store, current);
    if let Some(good) = last_good {
        write_last_good(store, good);
    }
    match trial_attempt {
        Some(attempt) => write_boot_marker_with_trial(store, last_good, generation, attempt),
        None => write_boot_marker(store, last_good),
    }
}

fn store_with_trial(
    generation: GenerationId,
    attempt: u8,
    current: GenerationId,
) -> (TempDir, Store) {
    let (root, store) = installed();
    seed_state(&store, generation, &spec(), current, None, Some(attempt));
    (root, store)
}

fn store_with_current(generation: GenerationId) -> (TempDir, Store) {
    let (root, store) = installed();
    seed_state(
        &store,
        generation,
        &spec(),
        generation,
        Some(generation),
        None,
    );
    (root, store)
}

fn bundle_spec() -> GenerationSpec {
    spec_with(
        vec![descriptor_plugin(fixture_hash(DESCRIPTOR_TREE_HASH))],
        hash(0x31),
        b"[general]\n",
    )
}

fn store_with_bundle_current() -> (TempDir, Store, GenerationId) {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = BundleInventory::new([(
        plugin_id("com.fastform.descriptor"),
        BundleEntry {
            version: version(0, 1, 0),
            api_level: 1,
            tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
            artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        },
    )]);
    let mut store = open(root.path(), bundle);
    install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin).expect("descriptor");
    let generation = gid(1);
    seed_state(
        &store,
        generation,
        &bundle_spec(),
        generation,
        Some(generation),
        None,
    );
    (root, store, generation)
}

fn store_with_trial_quarantined_required() -> (TempDir, Store, GenerationId) {
    let (root, store) = installed();
    let quaranined = plugin_named("com.example.thirdparty", true, &[]);
    let spec = spec_with(vec![plugin(), quaranined], hash(0x11), b"[general]\n");
    let generation = gid(2);
    seed_state(&store, generation, &spec, generation, None, Some(0));
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);
    (root, store, generation)
}

fn store_with_trial_required_dependent_conflict() -> (TempDir, Store) {
    let (root, store) = installed();
    let dependency = plugin_named("com.example.dep", false, &[]);
    let dependent = plugin_named("com.example.dependent", true, &["com.example.dep"]);
    let spec = spec_with(vec![dependency, dependent], hash(0x11), b"[general]\n");
    seed_state(&store, gid(2), &spec, gid(2), None, Some(0));
    write_quarantine_raw(&store, &[entry("com.example.dep", "1.0.0")]);
    (root, store)
}

fn store_with_trial_optional_quarantined_plugin() -> (TempDir, Store) {
    let (root, store) = installed();
    let optional = plugin_named("com.example.optional", false, &[]);
    let spec = spec_with(vec![plugin(), optional], hash(0x11), b"[general]\n");
    seed_state(&store, gid(2), &spec, gid(2), None, Some(0));
    write_quarantine_raw(&store, &[entry("com.example.optional", "1.0.0")]);
    (root, store)
}

/// A trial target that is structurally broken, plus a quarantine conflict on
/// the last-good fallback candidate.
fn store_with_broken_trial_and_quarantine_conflict() -> (TempDir, Store) {
    let (root, store) = installed();
    let spec = spec();
    seed_generation(&store, gid(1), &spec, spec.target.plugins(), &[]);
    seed_generation(&store, gid(2), &spec, spec.target.plugins(), &[]);
    std::fs::write(
        store
            .profile_dir()
            .join("generations/000002/generation.toml"),
        b"not toml",
    )
    .expect("corrupt trial target");
    write_live_snapshot(&store, &spec);
    write_current(&store, gid(2));
    write_last_good(&store, gid(1));
    write_boot_marker_with_trial(&store, Some(gid(1)), gid(2), 0);
    write_quarantine_raw(&store, &[entry("com.example.demo", "1.0.0")]);
    (root, store)
}

/// Seeds a generation whose required plugin depends on a non-required one.
fn store_with_required_dependent(generation: GenerationId) -> (TempDir, Store) {
    let (root, store) = installed();
    let dependency = plugin_named("com.example.dep", false, &[]);
    let dependent = plugin_named("com.example.dependent", true, &["com.example.dep"]);
    let spec = spec_with(vec![dependency, dependent], hash(0x11), b"[general]\n");
    seed_state(&store, generation, &spec, generation, None, None);
    (root, store)
}

fn write_boot_marker_with_latch(
    store: &Store,
    last_good: Option<GenerationId>,
    trial: Option<(GenerationId, u8)>,
    safe_mode: Option<(&str, GenerationIdentity)>,
) {
    let trial = trial.map(|(target, attempt)| {
        serde_json::json!({
            "target_gen": target.get(),
            "attempt": attempt,
            "max_attempts": 2,
            "started_at_unix": 1_790_000_000u64,
            "cause": "boot",
            "boot_nonce": 1
        })
    });
    let safe_mode = safe_mode.map(|(reason, identity)| {
        serde_json::json!({
            "reason": reason,
            "since_unix": 1_790_000_000u64,
            "source": "automatic",
            "failed_identity": serde_json::to_value(identity).expect("identity json"),
            "attempts": 0
        })
    });
    let marker = serde_json::json!({
        "boot_version": 1,
        "trial": trial,
        "last_good": last_good.map(GenerationId::get),
        "safe_mode": safe_mode,
        "last_failure": null
    });
    std::fs::write(
        store.profile_dir().join("state/boot.json"),
        serde_json::to_vec(&marker).expect("marker json"),
    )
    .expect("boot marker");
}

/// The identity of `spec()` under an empty quarantine.
fn spec_identity() -> GenerationIdentity {
    let spec = spec();
    GenerationIdentity {
        config_hash: spec.config_hash,
        lock_hash: spec.lock_hash,
        target_set_hash: target_set_hash(spec.target.plugins()),
        quarantine_hash: quarantine_hash(&[]),
    }
}

#[test]
fn trial_recovery_repairs_current_and_returns_attempt_plus_one() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(1));

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(report.activation, Activation::Trial { generation, attempt: 1, .. } if generation == gid(2)),
        "{:?}",
        report.activation
    );
    assert_eq!(store.current().expect("current"), Some(gid(2)));
}

#[test]
fn trial_recovery_applies_current_quarantine() {
    let (_root, mut store, target) = store_with_trial_quarantined_required();

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_eq!(store.current().expect("current"), Some(target));
}

#[test]
fn required_dependent_of_quarantined_conflicts() {
    let (_root, mut store) = store_with_trial_required_dependent_conflict();

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}

#[test]
fn commit_after_trial_is_idempotent_and_sets_last_good() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));
    let activation = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;

    assert_eq!(
        store.commit(&activation).expect("commit"),
        Activation::Normal { generation: gid(2) }
    );
    assert_eq!(
        store.commit(&activation).expect("idempotent commit"),
        Activation::Normal { generation: gid(2) }
    );
    assert_eq!(store.last_good().expect("last good"), Some(gid(2)));
}

#[test]
fn abort_builtin_failure_not_auto_quarantined() {
    let (_root, mut store, generation) = store_with_bundle_current();
    let normal = Activation::Normal { generation };
    let fault = fault_health_plugin_at("com.fastform.descriptor", version(0, 1, 0));

    let retry = store.abort(&normal, fault.clone()).expect("first abort");
    let _safe = store.abort(&retry, fault).expect("second abort");

    assert_eq!(
        support::read_quarantine_json(&store).expect("quarantine"),
        Vec::new()
    );
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&bundle_spec()))
        .expect("boot");
    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}

#[test]
fn abort_auto_quarantine_keeps_trial_evidence() {
    let (_root, mut store) = store_with_current(gid(2));
    let normal = Activation::Normal { generation: gid(2) };

    let retry = store
        .abort(&normal, fault_health_plugin("com.example.demo"))
        .expect("first abort");
    let safe = store
        .abort(&retry, fault_health_plugin("com.example.demo"))
        .expect("second abort");

    assert!(
        matches!(
            safe,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 2,
                ..
            })
        ),
        "{safe:?}"
    );
    assert_eq!(support::trial_attempt_json(&store).expect("trial"), 2);
    assert!(quarantined_contains(&store, "com.example.demo"));
    assert_eq!(store.current().expect("current"), Some(gid(2)));

    // The latch identity is computed under the quarantine that auto-quarantine
    // just applied, so the next boot with the same set stays in safe mode (F9).
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");
    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 2,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}

#[test]
fn auto_quarantine_unions_existing() {
    let (_root, mut store) = store_with_current(gid(2));
    write_quarantine_raw(&store, &[entry("com.example.other", "1.0.0")]);
    let normal = Activation::Normal { generation: gid(2) };

    let retry = store
        .abort(&normal, fault_health_plugin("com.example.demo"))
        .expect("first abort");
    store
        .abort(&retry, fault_health_plugin("com.example.demo"))
        .expect("second abort");

    let entries = support::read_quarantine_json(&store).expect("quarantine");
    assert!(entries.iter().any(|entry| entry.id == "com.example.other"));
    assert!(entries.iter().any(|entry| entry.id == "com.example.demo"));
    assert_eq!(entries.len(), 2);
}

#[test]
fn broken_trial_fallback_applies_current_quarantine() {
    let (_root, mut store) = store_with_broken_trial_and_quarantine_conflict();

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_ne!(
        store.current().expect("current"),
        store.last_good().expect("last good")
    );
}

#[test]
fn trial_conflict_only_required_plugins() {
    let (_root, mut store) = store_with_trial_optional_quarantined_plugin();

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::Trial { .. } | Activation::Normal { .. }
        ),
        "{:?}",
        report.activation
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|skipped| skipped.plugin.id.as_str() == "com.example.optional")
    );
}

#[test]
fn commit_rechecks_quarantine() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));
    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;
    write_quarantine_raw(&store, &[entry("com.example.demo", "1.0.0")]);

    let result = store.commit(&trial).expect("commit");

    assert!(
        matches!(
            result,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                ..
            })
        ),
        "{result:?}"
    );
    assert_ne!(store.last_good().expect("last good"), Some(gid(2)));
}

#[test]
fn commit_rechecks_required_dependents() {
    // The fixtures contain one verifiable third-party plugin, so boot cannot
    // prepare an arbitrary dependency edge. `abort(Normal)` yields a genuine
    // Retry activation for the dependent generation without running prepare.
    let (_root, mut store) = store_with_required_dependent(gid(2));
    let retry = store
        .abort(&Activation::Normal { generation: gid(2) }, fault_health())
        .expect("abort");
    assert_eq!(activation_attempt(&retry), 1);
    write_quarantine_raw(&store, &[entry("com.example.dep", "1.0.0")]);

    let result = store.commit(&retry).expect("commit");

    assert!(
        matches!(
            result,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                ..
            })
        ),
        "{result:?}"
    );
    assert_ne!(store.last_good().expect("last good"), Some(gid(2)));
}

#[test]
fn attempt_255_enters_safe_mode() {
    let (_root, mut store) = store_with_trial(gid(2), 255, gid(2));

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 255,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(support::trial_evidence_json(&store).is_some());
}

#[test]
fn abort_twice_same_attempt_is_noop() {
    let (_root, mut store) = store_with_current(gid(2));
    let normal = Activation::Normal { generation: gid(2) };

    let retry = store.abort(&normal, fault_health()).expect("first abort");
    let again = store
        .abort(&normal, fault_health())
        .expect("repeated abort");

    assert_eq!(activation_attempt(&retry), 1);
    assert_eq!(activation_attempt(&again), 1);
}

#[test]
fn two_in_process_failures_reach_safe_mode() {
    let (_root, mut store) = store_with_current(gid(2));
    let normal = Activation::Normal { generation: gid(2) };

    let retry = store.abort(&normal, fault_health()).expect("first abort");
    let safe = store.abort(&retry, fault_health()).expect("second abort");

    assert!(
        matches!(
            safe,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 2,
                ..
            })
        ),
        "{safe:?}"
    );
}

#[test]
fn kill_at_abort_counter_advances_exactly_once() {
    let (_root, mut store) = store_with_current(gid(2));
    let normal = Activation::Normal { generation: gid(2) };

    store.abort(&normal, fault_health()).expect("first abort");
    assert_eq!(support::trial_attempt_json(&store).expect("trial"), 1);
    store
        .abort(&normal, fault_health())
        .expect("replayed abort");
    assert_eq!(support::trial_attempt_json(&store).expect("trial"), 1);
}

#[test]
fn abort_normal_twice_does_not_reset_counter() {
    let (_root, mut store) = store_with_current(gid(2));
    let normal = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;
    assert_eq!(normal, Activation::Normal { generation: gid(2) });

    let first = store.abort(&normal, fault_health()).expect("first abort");
    let second = store.abort(&normal, fault_health()).expect("second abort");

    assert_eq!(activation_attempt(&first), 1);
    assert_eq!(activation_attempt(&second), 1);
}

#[test]
fn abort_normal_with_existing_trial_is_noop() {
    let (_root, mut store) = store_with_trial(gid(2), 1, gid(2));
    let normal = Activation::Normal { generation: gid(2) };

    let got = store.abort(&normal, fault_health()).expect("abort");

    assert_eq!(activation_attempt(&got), 1);
}

#[test]
fn commit_normal_is_noop_only_with_matching_last_good() {
    let (_root, mut store) = store_with_current(gid(2));
    let normal = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;

    assert_eq!(
        store.commit(&normal).expect("commit normal"),
        Activation::Normal { generation: gid(2) }
    );
    assert!(matches!(
        store.commit(&Activation::Normal { generation: gid(3) }),
        Err(StoreError::InvalidArgument { what: "activation" })
    ));
}

#[test]
fn commit_same_identity_latch_returns_safe_mode_required_and_writes_nothing() {
    let (_root, mut store) = store_with_current(gid(2));
    // Obtain a genuine retry token before the latch exists; `abort(Normal)`
    // under a latch is a no-op (tested below).
    let retry = store
        .abort(&Activation::Normal { generation: gid(2) }, fault_health())
        .expect("abort");
    assert_eq!(activation_attempt(&retry), 1);
    write_boot_marker_with_latch(
        &store,
        Some(gid(2)),
        Some((gid(2), 1)),
        Some(("crash_loop", spec_identity())),
    );
    let marker = store.profile_dir().join("state/boot.json");
    let before = std::fs::read(&marker).expect("marker before");

    let result = store.commit(&retry);

    assert!(
        matches!(
            result,
            Err(StoreError::SafeModeRequired {
                reason: SafeModeReason::CrashLoop
            })
        ),
        "{result:?}"
    );
    let after = std::fs::read(&marker).expect("marker after");
    assert_eq!(before, after, "a refused commit must not mutate boot.json");
    assert_eq!(store.last_good().expect("last good"), Some(gid(2)));
}

#[test]
fn abort_normal_under_sticky_latch_returns_safe_mode_without_writes() {
    let (_root, mut store) = store_with_current(gid(2));
    write_boot_marker_with_latch(
        &store,
        Some(gid(2)),
        None,
        Some(("crash_loop", spec_identity())),
    );
    let marker = store.profile_dir().join("state/boot.json");
    let before = std::fs::read(&marker).expect("marker before");

    let got = store
        .abort(&Activation::Normal { generation: gid(2) }, fault_health())
        .expect("abort");

    assert!(
        matches!(
            got,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                attempts: 0,
                ..
            })
        ),
        "{got:?}"
    );
    let after = std::fs::read(&marker).expect("marker after");
    assert_eq!(before, after, "abort under a latch must not write");
    assert!(support::trial_evidence_json(&store).is_none());
}

#[test]
fn abort_normal_after_non_sticky_latch_counts_the_failure() {
    // Boot step 5 ignores non-sticky records, so the Normal boot is real and
    // abort must start a trial instead of returning a saved safe mode.
    let (_root, mut store) = store_with_current(gid(2));
    write_boot_marker_with_latch(
        &store,
        Some(gid(2)),
        None,
        Some(("config_invalid", spec_identity())),
    );
    let normal = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;
    assert_eq!(normal, Activation::Normal { generation: gid(2) });

    let retry = store.abort(&normal, fault_health()).expect("abort");

    assert_eq!(activation_attempt(&retry), 1);
    let trial = support::trial_evidence_json(&store).expect("durable trial");
    assert_eq!(trial.attempt, 1);
}

#[test]
fn abort_normal_after_sticky_latch_for_another_identity_counts_the_failure() {
    // A sticky record written for another identity lets boot reach Normal; the
    // abort must not treat it as a blocking latch.
    let (_root, mut store) = store_with_current(gid(2));
    let mut other = spec_identity();
    other.config_hash = hash(0x55);
    write_boot_marker_with_latch(&store, Some(gid(2)), None, Some(("crash_loop", other)));
    let normal = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;
    assert_eq!(normal, Activation::Normal { generation: gid(2) });

    let retry = store.abort(&normal, fault_health()).expect("abort");

    assert_eq!(activation_attempt(&retry), 1);
    assert!(support::trial_evidence_json(&store).is_some());
}

#[test]
fn first_generation_abort_loop_offers_disable_third_party() {
    // No last_good exists, so the action must be derived from the target
    // manifest `abort` loads, not from `has_third_party(spec, last_good)`.
    let (_root, mut store) = installed();
    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;
    assert!(
        matches!(trial, Activation::Trial { generation, attempt: 0, .. } if generation == gid(1)),
        "{trial:?}"
    );

    let retry = store
        .abort(&trial, fault_health_plugin("com.example.demo"))
        .expect("first abort");
    let safe = store
        .abort(&retry, fault_health_plugin("com.example.demo"))
        .expect("second abort");

    let Activation::SafeMode(safe) = safe else {
        panic!("expected safe mode: {safe:?}");
    };
    assert_eq!(safe.reason, SafeModeReason::CrashLoop);
    assert_eq!(safe.last_good, None);
    assert!(
        safe.disabled
            .iter()
            .any(|plugin| plugin.id.as_str() == "com.example.demo"),
        "the auto-quarantined plugin must be listed: {safe:?}"
    );
    let action = safe
        .available_actions
        .iter()
        .find(|action| action.action == SafeAction::DisableThirdParty)
        .expect("DisableThirdParty is present");
    assert!(
        action.available,
        "DisableThirdParty must be available: {action:?}"
    );
    assert_eq!(action.unavailable_reason, None);
}

#[test]
fn abort_records_last_failure() {
    let (_root, mut store) = store_with_current(gid(2));
    let retry = store
        .abort(
            &Activation::Normal { generation: gid(2) },
            fault_health_plugin("com.example.demo"),
        )
        .expect("abort");
    assert_eq!(activation_attempt(&retry), 1);

    let marker = support::read_boot_marker_json(&store).expect("marker");
    let failure = marker.last_failure.expect("last failure");
    assert_eq!(failure["code"], "store.activation.health");
    assert_eq!(failure["attempts"], serde_json::json!(1));
    assert_eq!(failure["generation"], serde_json::json!(2));
    assert_eq!(failure["plugin"]["id"], "com.example.demo");
    assert_eq!(failure["plugin"]["version"], "1.0.0");
    assert_eq!(failure["detail"], "health check failed");
}

#[test]
fn committed_trial_next_boot_is_normal_without_new_generation() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));
    let activation = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;
    store.commit(&activation).expect("commit");
    let generations = count_generations(&store);
    let marker = store.profile_dir().join("state/boot.json");
    let before = std::fs::read(&marker).expect("marker before");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("second boot");

    assert_eq!(report.activation, Activation::Normal { generation: gid(2) });
    assert_eq!(count_generations(&store), generations);
    assert!(support::trial_evidence_json(&store).is_none());
    assert_eq!(store.last_good().expect("last good"), Some(gid(2)));
    let after = std::fs::read(&marker).expect("marker after");
    assert_eq!(before, after, "an unchanged normal boot must not write");
}

#[test]
fn abort_crash_loop_with_corrupt_quarantine_keeps_a_derivable_identity() {
    let (_root, mut store) = store_with_current(gid(2));
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");

    let retry = store
        .abort(
            &Activation::Normal { generation: gid(2) },
            fault_health_plugin("com.example.demo"),
        )
        .expect("first abort");
    let safe = store
        .abort(&retry, fault_health_plugin("com.example.demo"))
        .expect("second abort");
    assert!(
        matches!(
            safe,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                ..
            })
        ),
        "{safe:?}"
    );

    let bytes = std::fs::read(store.profile_dir().join("state/boot.json")).expect("marker");
    let marker: serde_json::Value = serde_json::from_slice(&bytes).expect("marker json");
    assert!(
        marker["safe_mode"]["failed_identity"].is_object(),
        "a derivable target identity must key the latch: {marker}"
    );

    // The stored CrashLoop latch is keyed to the fail-closed identity, so the
    // next boot with the same corrupt file keeps the recorded reason instead of
    // reclassifying it as `CorruptQuarantine`.
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("next boot");
    match report.activation {
        Activation::SafeMode(safe) => assert_eq!(safe.reason, SafeModeReason::CrashLoop),
        other => panic!("expected safe mode: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Task 8: durable safe mode, sticky classification and `--safe-mode`.
// ---------------------------------------------------------------------------

/// Every file below `profile_dir`, with its bytes, sorted by path.
///
/// Used to prove that a boot path that must not write really leaves the whole
/// profile untouched, including `boot.json` and both pointers.
fn snapshot_state_files(store: &Store) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("read profile directory")
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(std::fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).expect("profile metadata");
            if metadata.is_dir() {
                walk(root, &path, out);
            } else if metadata.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .expect("profile relative")
                    .to_path_buf();
                out.push((relative, std::fs::read(&path).expect("read profile file")));
            }
        }
    }

    let root = store.profile_dir();
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn safe_mode_explicit_boot_does_not_write() {
    let (_root, mut store) = installed();
    let before = snapshot_state_files(&store);

    let report = store
        .boot(
            &BootOptions {
                explicit_safe_mode: true,
            },
            BootInput::Resolved(&spec()),
        )
        .expect("explicit safe-mode boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::Explicit,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_eq!(snapshot_state_files(&store), before);
}

#[test]
fn enter_safe_mode_writes_and_clears_trial() {
    let (_root, mut store) = store_with_trial(gid(2), 1, gid(2));

    let safe = store.enter_safe_mode().expect("enter safe mode");

    assert_eq!(safe.reason, SafeModeReason::Explicit);
    let marker = support::read_boot_marker_json(&store).expect("marker");
    assert!(marker.trial.is_none(), "the trial must be cleared");
    let record = marker.safe_mode.expect("durable safe-mode record");
    assert_eq!(record.source, support::SafeModeSource::Explicit);
}

#[test]
fn enter_safe_mode_replaces_an_existing_record() {
    let (_root, mut store) = store_with_current(gid(2));
    write_boot_marker_with_latch(
        &store,
        Some(gid(2)),
        None,
        Some(("crash_loop", spec_identity())),
    );

    let safe = store.enter_safe_mode().expect("enter safe mode");
    assert_eq!(safe.reason, SafeModeReason::Explicit);

    let marker = support::read_boot_marker_json(&store).expect("marker");
    let record = marker.safe_mode.expect("durable record");
    assert_eq!(
        record.source,
        support::SafeModeSource::Explicit,
        "the last writer wins: the automatic record is replaced"
    );

    // `safe_mode` is one JSON object in the marker, so replacement cannot
    // leave a duplicate behind.
    let bytes = std::fs::read(store.profile_dir().join("state/boot.json")).expect("read boot.json");
    let raw: serde_json::Value = serde_json::from_slice(&bytes).expect("boot.json is valid json");
    assert!(
        raw["safe_mode"].is_object(),
        "safe_mode stays a single object"
    );
}

#[test]
fn enter_safe_mode_on_fresh_root_latches_resolved_boot() {
    let (_root, mut store) = fresh();
    let entered = store.enter_safe_mode().expect("enter safe mode");
    assert_eq!(entered.reason, SafeModeReason::Explicit);
    let before = snapshot_state_files(&store);

    // There is no current generation, so the durable record has no identity;
    // the record must still latch: `identity(spec) != None` is not a
    // reconfiguration when the record has nothing to compare against.
    for attempt in 1..=2 {
        let report = store
            .boot(&boot_options(), BootInput::Resolved(&spec()))
            .expect("resolved boot");
        assert!(
            matches!(
                report.activation,
                Activation::SafeMode(fastform_store::SafeMode {
                    reason: SafeModeReason::Explicit,
                    ..
                })
            ),
            "fresh-root boot {attempt} must stay in explicit safe mode, got {:?}",
            report.activation
        );
    }
    assert_eq!(
        snapshot_state_files(&store),
        before,
        "the unconditional latch must not write"
    );
}

#[test]
fn enter_safe_mode_latches_the_next_plain_boot() {
    let (_root, mut store) = store_with_current(gid(2));
    let entered = store.enter_safe_mode().expect("enter safe mode");
    assert_eq!(entered.reason, SafeModeReason::Explicit);

    for attempt in 1..=2 {
        let report = store
            .boot(&boot_options(), BootInput::Resolved(&spec()))
            .expect("plain boot");
        assert!(
            matches!(
                report.activation,
                Activation::SafeMode(fastform_store::SafeMode {
                    reason: SafeModeReason::Explicit,
                    ..
                })
            ),
            "boot {attempt} must stay in explicit safe mode, got {:?}",
            report.activation
        );
        assert!(
            !matches!(report.activation, Activation::Normal { .. }),
            "boot {attempt} must not return Normal and re-arm the plugins"
        );
        let marker = support::read_boot_marker_json(&store).expect("marker");
        let record = marker.safe_mode.expect("durable record");
        assert_eq!(record.source, support::SafeModeSource::Explicit);
    }

    // A config edit changes only the host spec, not `current`; boot must
    // release the latch instead of keeping safe mode forever.
    let edited = spec_edited();
    write_live_snapshot(&store, &edited);
    let changed = store
        .boot(&boot_options(), BootInput::Resolved(&edited))
        .expect("edited boot");
    assert!(
        !matches!(changed.activation, Activation::SafeMode(_)),
        "{:?}",
        changed.activation
    );
    assert!(recovered_contains(
        &changed,
        RecoveryKind::SafeModeReconfigured
    ));
    let activation = changed.activation.clone();
    store.commit(&activation).expect("commit the edited config");
    let marker = support::read_boot_marker_json(&store).expect("marker");
    assert!(
        marker.safe_mode.is_none(),
        "a config edit must release the explicit latch through commit"
    );
}

#[test]
fn crash_loop_latch_is_released_by_config_change() {
    let (_root, mut store) = store_with_trial(gid(2), 2, gid(2));
    let first = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("first boot");
    assert!(
        matches!(
            first.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                ..
            })
        ),
        "{:?}",
        first.activation
    );

    // Editing config.toml changes only the host spec; the old trial snapshot
    // no longer matches the live files, so recovery expires it and the new
    // generation commits over the latch.
    let edited = spec_edited();
    write_live_snapshot(&store, &edited);
    let changed = store
        .boot(&boot_options(), BootInput::Resolved(&edited))
        .expect("edited boot");
    assert!(
        !matches!(changed.activation, Activation::SafeMode(_)),
        "{:?}",
        changed.activation
    );
    assert!(recovered_contains(
        &changed,
        RecoveryKind::SafeModeReconfigured
    ));
    assert!(recovered_contains(&changed, RecoveryKind::TrialExpired));
    let activation = changed.activation.clone();
    assert_eq!(
        store.commit(&activation).expect("commit the edited config"),
        Activation::Normal { generation: gid(3) }
    );
    let marker = support::read_boot_marker_json(&store).expect("marker");
    assert!(
        marker.safe_mode.is_none(),
        "a config edit must release the crash-loop latch through commit"
    );
}

#[test]
fn commit_of_another_identity_clears_the_sticky_latch() {
    let (_root, mut store) = store_with_current(gid(2));
    // The latch names an identity the current generation does not have, so
    // boot releases it as `SafeModeReconfigured` and returns `Normal`.
    let mut other = spec_identity();
    other.config_hash = hash(0x55);
    write_boot_marker_with_latch(&store, Some(gid(2)), None, Some(("crash_loop", other)));

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("reconfigured boot");
    assert_eq!(report.activation, Activation::Normal { generation: gid(2) });
    assert!(recovered_contains(
        &report,
        RecoveryKind::SafeModeReconfigured
    ));

    store
        .commit(&report.activation)
        .expect("commit the other identity");

    let marker = support::read_boot_marker_json(&store).expect("marker");
    assert!(
        marker.safe_mode.is_none(),
        "a commit of a different identity must clear the sticky latch"
    );
}

/// A spec whose optional plugin has no artifact and no tree, so `prepare`
/// persists it with `enabled=false` in the generation manifest.
fn spec_with_optional_unavailable() -> GenerationSpec {
    spec_with(
        vec![plugin(), plugin_named("com.example.optional", false, &[])],
        hash(0x11),
        b"[general]\n",
    )
}

#[test]
fn optional_unavailable_plugin_does_not_release_explicit_latch() {
    let (_root, mut store) = installed();
    let spec = spec_with_optional_unavailable();

    // First boot prepares the generation: the optional plugin's artifact is
    // absent, so the persisted manifest records `enabled=false`.
    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec))
        .expect("first boot")
        .activation;
    store.commit(&trial).expect("commit generation");

    store.enter_safe_mode().expect("enter safe mode");

    // The host still lists the optional plugin as enabled. A spec-derived
    // identity would now differ from the manifest-derived one (enabled is part
    // of target_set_hash) and release the latch early.
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec))
        .expect("plain boot");
    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::Explicit,
                ..
            })
        ),
        "the optional-unavailable generation must keep the explicit latch: {:?}",
        report.activation
    );
}

#[test]
fn optional_unavailable_plugin_does_not_release_crash_loop_latch() {
    let (_root, mut store) = installed();
    let spec = spec_with_optional_unavailable();

    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec))
        .expect("first boot")
        .activation;
    let retry = store
        .abort(&trial, fault_health_plugin("com.example.demo"))
        .expect("first abort");
    let safe = store
        .abort(&retry, fault_health_plugin("com.example.demo"))
        .expect("second abort");
    assert!(
        matches!(
            safe,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                ..
            })
        ),
        "{safe:?}"
    );

    // The crash-loop latch is keyed to the manifest identity (optional plugin
    // disabled); the next boot with the same spec must not release it.
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec))
        .expect("plain boot");
    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                ..
            })
        ),
        "the optional-unavailable generation must keep the crash-loop latch: {:?}",
        report.activation
    );
}

#[test]
fn sticky_safe_mode_is_not_cleared_by_same_identity() {
    let (_root, mut store) = store_with_current(gid(2));
    write_boot_marker_with_latch(
        &store,
        Some(gid(2)),
        None,
        Some(("crash_loop", spec_identity())),
    );
    let before = snapshot_state_files(&store);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("sticky boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CrashLoop,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_eq!(
        snapshot_state_files(&store),
        before,
        "a same-identity sticky boot must not write trial, current or generations"
    );
}

#[test]
fn non_sticky_reason_is_recomputed_on_each_boot() {
    let (_root, mut store) = store_with_current(gid(2));
    write_boot_marker_with_latch(
        &store,
        Some(gid(2)),
        None,
        Some(("config_invalid", spec_identity())),
    );

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("non-sticky boot");

    assert!(
        matches!(
            report.activation,
            Activation::Trial { .. } | Activation::Normal { .. }
        ),
        "{:?}",
        report.activation
    );
}

#[test]
fn sticky_crash_loop_reports_the_trial_target() {
    let (_root, mut store) = store_with_trial(gid(2), 2, gid(2));

    let first = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("first boot");
    match &first.activation {
        Activation::SafeMode(safe) => assert_eq!(safe.failed_generation, Some(gid(2))),
        other => panic!("expected safe mode: {other:?}"),
    }

    // The latch survives the next boot with the same identity; the failed
    // generation is still derived from the durable trial, not dropped.
    let second = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("second boot");
    match &second.activation {
        Activation::SafeMode(safe) => {
            assert_eq!(safe.reason, SafeModeReason::CrashLoop);
            assert_eq!(safe.failed_generation, Some(gid(2)));
            assert_eq!(second.generation, Some(gid(2)));
        }
        other => panic!("expected safe mode: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Task 9: journaled rollback, `rollback_plan` and `re_enabled`.
// ---------------------------------------------------------------------------

fn generation_of(value: u32) -> GenerationId {
    gid(value)
}

fn plugin_ref(id: &str, version_text: &str) -> PluginRef {
    PluginRef {
        id: plugin_id(id),
        version: parse_version(version_text),
    }
}

fn generation_dir(store: &Store, generation: GenerationId) -> std::path::PathBuf {
    store
        .profile_dir()
        .join("generations")
        .join(generation.to_string())
}

fn thirdparty_plugin() -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id("com.example.thirdparty"),
        version: version(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required: false,
        enabled: true,
        api_level: 1,
        artifact_hash: hash(0xAA),
        tree_hash: hash(0xBB),
        interfaces: Vec::new(),
        capabilities: Vec::new(),
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0xCC),
    }
}

/// A profile with `count` structurally valid generations.
///
/// `current` is the newest generation, `last-good` is generation 1, and every
/// generation carries a distinct `config.toml` snapshot so a rollback changes
/// the live bytes. The real fixture artifact is installed, so recovery after a
/// journal replay can verify the tree.
fn store_with_generations(count: u32) -> (TempDir, Store) {
    assert!(count >= 2, "the fixture needs a previous generation");
    let (root, store) = installed();
    for value in 1..=count {
        let config = format!("[general]\n# generation {value}\n");
        let spec = spec_with(
            vec![plugin()],
            hash(0x10 + u8::try_from(value).expect("generation fits a byte")),
            config.as_bytes(),
        );
        seed_generation(&store, gid(value), &spec, spec.target.plugins(), &[]);
    }
    let live = format!("[general]\n# generation {count}\n");
    std::fs::write(store.profile_dir().join("config.toml"), live.as_bytes()).expect("live config");
    std::fs::write(store.profile_dir().join("lock.toml"), b"[lock]\n").expect("live lock");
    write_current(&store, gid(count));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    (root, store)
}

/// The `GenerationSpec` that `store_with_generations` seeded for a generation.
fn stored_spec(value: u32) -> GenerationSpec {
    let config = format!("[general]\n# generation {value}\n");
    spec_with(
        vec![plugin()],
        hash(0x10 + u8::try_from(value).expect("generation fits a byte")),
        config.as_bytes(),
    )
}

fn make_quarantine_corrupt(store: &Store) {
    std::fs::write(
        store.profile_dir().join("state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");
}

fn break_generation_toml(store: &Store, generation: GenerationId) {
    std::fs::write(
        generation_dir(store, generation).join("generation.toml"),
        b"not toml",
    )
    .expect("broken generation.toml");
}

fn journal_path(store: &Store) -> std::path::PathBuf {
    store.profile_dir().join("state/pending-change.json")
}

fn report_store(root: &Path) -> Store {
    Store::open_for_report(root, ProfileName::new("default").expect("valid profile"))
        .expect("report mode")
}

fn safe_reason(report: &fastform_store::BootReport) -> SafeModeReason {
    match &report.activation {
        Activation::SafeMode(safe_mode) => safe_mode.reason,
        other => panic!("expected safe mode, got {other:?}"),
    }
}

#[test]
fn report_matches_boot_for_corrupt_quarantine() {
    let (root, mut store) = store_with_generations(2);
    make_quarantine_corrupt(&store);

    let report = report_store(root.path()).read_report().expect("report");
    let reported = safe_reason(&report);
    assert_eq!(reported, SafeModeReason::CorruptQuarantine);
    assert!(
        !report.quarantined.is_empty(),
        "the fail-closed set is evidence"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.code == "store.quarantine_corrupt")
    );

    let booted = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(2)))
        .expect("boot");
    assert_eq!(safe_reason(&booted), reported);
}

#[test]
fn report_matches_boot_for_corrupt_journal() {
    let (root, mut store) = store_with_generations(2);
    std::fs::write(journal_path(&store), b"not json").expect("corrupt journal");

    let report = report_store(root.path()).read_report().expect("report");
    let reported = safe_reason(&report);
    assert_eq!(reported, SafeModeReason::CorruptJournal);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.code == "store.journal_corrupt")
    );

    let booted = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(2)))
        .expect("boot");
    assert_eq!(safe_reason(&booted), reported);
}

#[test]
fn report_never_activates_a_broken_generation() {
    let (root, mut store) = store_with_current(gid(1));
    break_generation_toml(&store, gid(1));

    let report = report_store(root.path()).read_report().expect("report");
    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(SafeMode {
                reason: SafeModeReason::NoUsableGeneration,
                ..
            })
        ),
        "a broken generation must not be reported as Normal: {:?}",
        report.activation
    );
    assert!(report.recovered.iter().any(|recovery| {
        recovery.kind == RecoveryKind::BrokenGeneration && recovery.generation == Some(gid(1))
    }));
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.code == "store.broken_generation")
    );

    let booted = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");
    assert!(
        !matches!(booted.activation, Activation::Normal { .. }),
        "boot must not report the broken generation as Normal"
    );
}

#[test]
fn report_falls_back_to_last_good_not_the_broken_current() {
    let (root, store) = store_with_generations(2);
    break_generation_toml(&store, gid(2));

    let report = report_store(root.path()).read_report().expect("report");
    assert!(
        matches!(
            report.activation,
            Activation::Normal { generation } if generation == gid(1)
        ),
        "the report must fall back to last-good, not the broken current: {:?}",
        report.activation
    );
    assert!(report.recovered.iter().any(|recovery| {
        recovery.kind == RecoveryKind::BrokenGeneration && recovery.generation == Some(gid(2))
    }));
}

fn assert_journal_absent(store: &Store) {
    assert!(
        !journal_path(store).exists(),
        "pending-change.json survived"
    );
}

fn version_key(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

/// The full quarantine set a rollback journal must carry: the live set with
/// exactly `re_enabled` released, expressed in the journal's key form.
fn quarantine_after_keys(
    store: &Store,
    re_enabled: &[PluginRef],
) -> Vec<support::QuarantineKeyJson> {
    support::read_quarantine_json(store)
        .expect("quarantine")
        .into_iter()
        .map(|entry| support::QuarantineKeyJson {
            id: entry.id,
            version: entry.version,
        })
        .filter(|key| {
            !re_enabled.iter().any(|plugin| {
                plugin.id.as_str() == key.id && version_key(plugin.version) == key.version
            })
        })
        .collect()
}

#[test]
fn rollback_restores_config_and_lock_byte_for_byte() {
    let (_root, mut store) = store_with_generations(2);
    let data = store
        .data_dir(&plugin_id("com.example.demo"))
        .expect("data dir");
    std::fs::write(data.join("user.dat"), b"keep").expect("user data");

    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    let report = store.rollback(&plan, true).expect("rollback");

    assert_eq!(
        std::fs::read(store.profile_dir().join("config.toml")).expect("live config"),
        std::fs::read(generation_dir(&store, generation_of(1)).join("config.toml"))
            .expect("snapshot config")
    );
    assert_eq!(
        std::fs::read(store.profile_dir().join("lock.toml")).expect("live lock"),
        std::fs::read(generation_dir(&store, generation_of(1)).join("lock.toml"))
            .expect("snapshot lock")
    );
    assert!(matches!(
        report.activation,
        Activation::Trial {
            generation,
            attempt: 0,
            ..
        } if generation == generation_of(1)
    ));
    assert_eq!(
        std::fs::read(data.join("user.dat")).expect("user data"),
        b"keep"
    );
}

#[test]
fn confirmation_required_blocks_rollback() {
    let (_root, mut store) = store_with_generations(2);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");

    assert!(plan.requires_confirmation);
    assert_eq!(
        store.rollback(&plan, false),
        Err(StoreError::ConfirmationRequired {
            message_key: "store.rollback.confirm"
        })
    );
    assert_eq!(store.current().expect("current"), Some(generation_of(2)));
}

#[test]
fn rollback_plan_rejects_stale_quarantine_hash() {
    let (_root, mut store) = store_with_generations(2);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);

    assert!(matches!(
        store.rollback(&plan, true),
        Err(StoreError::RollbackPlanStale)
    ));
}

#[test]
fn rollback_plan_incomplete_inventory_refuses() {
    let (_root, store) = store_with_generations(2);
    make_quarantine_corrupt(&store);
    break_generation_toml(&store, generation_of(2));

    assert!(matches!(
        store.rollback_plan(RollbackTarget::LastGood, None),
        Err(StoreError::IncompleteInventory)
    ));
    assert_journal_absent(&store);
}

#[test]
fn rollback_forward_writes_quarantine_after() {
    let (_root, mut store) = store_with_generations(2);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    store.rollback(&plan, true).expect("rollback");

    let journal = support::read_journal_json(&store).expect("journal");
    assert_eq!(journal.quarantine_after, Some(Vec::new()));
    assert!(journal.phase >= support::ChangePhase::QuarantineRestored);
}

#[test]
fn rollback_journal_done_requires_snapshots() {
    let (_root, mut store) = store_with_generations(2);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    store.rollback(&plan, true).expect("rollback");
    // Everything the committed shortcut needs holds (current == to, phase
    // done, no trial, quarantine applied) except the byte-equal snapshots.
    assert_eq!(store.current().expect("current"), Some(generation_of(1)));
    write_boot_marker(&store, Some(generation_of(1)));
    let stale = std::fs::read(generation_dir(&store, generation_of(2)).join("config.toml"))
        .expect("generation 2 config");
    std::fs::write(store.profile_dir().join("config.toml"), stale).expect("stale live config");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
        .expect("boot");

    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert_eq!(
        std::fs::read(store.profile_dir().join("config.toml")).expect("live config"),
        std::fs::read(generation_dir(&store, generation_of(1)).join("config.toml"))
            .expect("snapshot config")
    );
    assert_journal_absent(&store);
}

#[test]
fn open_replays_journal_before_host_resolution() {
    let (root, store) = store_with_generations(2);
    support::write_partial_journal(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::ConfigRestored,
        generation_of(2),
        generation_of(1),
    )
    .expect("journal");
    drop(store);

    let store = open(root.path(), BundleInventory::empty());

    assert_eq!(store.current().expect("current"), Some(generation_of(1)));
    assert_journal_absent(&store);
}

#[test]
fn rollback_recovers_from_kill_between_restores() {
    let (_root, mut store) = store_with_generations(2);
    support::write_partial_journal(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::ConfigRestored,
        generation_of(2),
        generation_of(1),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(matches!(
        report.activation,
        Activation::Trial { generation, .. } if generation == generation_of(1)
    ));
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert_journal_absent(&store);
}

#[test]
fn rollback_journal_payload_restores_quarantine_after() {
    let (_root, mut store) = store_with_generations(2);
    write_quarantine_raw(&store, &[entry("com.example.other", "2.0.0")]);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    assert_eq!(plan.re_enabled, Vec::<PluginRef>::new());
    let after = quarantine_after_keys(&store, &plan.re_enabled);
    support::write_partial_journal_with_quarantine(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::Prepared,
        generation_of(2),
        generation_of(1),
        after,
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert_eq!(report.quarantined.len(), 1);
    assert_eq!(report.quarantined[0].id.as_str(), "com.example.other");
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
}

#[test]
fn rollback_kill_at_lock_restored_with_re_enabled_applies_quarantine() {
    let (_root, mut store) = store_with_generations(2);
    write_quarantine_raw(
        &store,
        &[
            entry("com.example.demo", "1.0.0"),
            entry("com.example.other", "2.0.0"),
        ],
    );
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    assert_ne!(plan.re_enabled, Vec::<PluginRef>::new());
    let after = quarantine_after_keys(&store, &plan.re_enabled);
    support::write_partial_journal_with_quarantine(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::LockRestored,
        generation_of(2),
        generation_of(1),
        after,
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert!(report.quarantined.len() >= plan.re_enabled.len());
}

#[test]
fn rollback_requires_release_for_quarantined_plugin() {
    let (_root, mut store) = store_with_generations(2);
    let with_third = spec_with(
        vec![plugin(), thirdparty_plugin()],
        hash(0x11),
        b"[general]\n# generation 1\n",
    );
    seed_generation(
        &store,
        generation_of(1),
        &with_third,
        with_third.target.plugins(),
        &[],
    );
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);

    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    assert!(
        plan.re_enabled
            .contains(&plugin_ref("com.example.thirdparty", "1.0.0")),
        "{:?}",
        plan.re_enabled
    );
    assert!(plan.requires_confirmation);
    // Without explicit consent the quarantine is not released.
    assert!(matches!(
        store.rollback(&plan, false),
        Err(StoreError::ConfirmationRequired { .. })
    ));

    // `confirmed=true` consents exactly to the listed plan.
    let report = store.rollback(&plan, true).expect("rollback");
    assert!(
        report
            .quarantined
            .iter()
            .all(|record| record.id.as_str() != "com.example.thirdparty")
    );
}

#[test]
fn disable_then_rollback_keeps_third_party_disabled() {
    let (_root, mut store) = store_with_generations(2);
    let with_third = spec_with(
        vec![plugin(), thirdparty_plugin()],
        hash(0x11),
        b"[general]\n# generation 1\n",
    );
    seed_generation(
        &store,
        generation_of(1),
        &with_third,
        with_third.target.plugins(),
        &[],
    );
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);

    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    assert!(plan.requires_confirmation);
    assert!(matches!(
        store.rollback(&plan, false),
        Err(StoreError::ConfirmationRequired { .. })
    ));

    // A refused rollback leaves the user's decision and the pointer intact.
    assert!(quarantined_contains(&store, "com.example.thirdparty"));
    assert_eq!(store.current().expect("current"), Some(generation_of(2)));
}

#[test]
fn rollback_plan_reports_downgraded_versions() {
    let (_root, store) = store_with_generations(2);
    let older = spec_with(vec![plugin()], hash(0x11), b"[general]\n# generation 1\n");
    seed_generation(
        &store,
        generation_of(1),
        &older,
        older.target.plugins(),
        &[],
    );
    let mut newer_plugin = plugin();
    newer_plugin.version = version(2, 0, 0);
    let newer = spec_with(
        vec![newer_plugin],
        hash(0x12),
        b"[general]\n# generation 2\n",
    );
    seed_generation(
        &store,
        generation_of(2),
        &newer,
        newer.target.plugins(),
        &[],
    );

    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");

    assert_eq!(plan.downgraded.len(), 1);
    assert_eq!(plan.downgraded[0].id.as_str(), "com.example.demo");
    assert_eq!(plan.downgraded[0].from_version, "2.0.0");
    assert_eq!(plan.downgraded[0].to_version, "1.0.0");
}

#[test]
fn rollback_from_corrupt_quarantine_materializes_the_decision() {
    let (_root, mut store) = store_with_generations(2);
    make_quarantine_corrupt(&store);

    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    // The fail-closed set quarantines every non-builtin plugin; rolling back to
    // a generation that enables it is exactly the re-enable that needs consent.
    assert!(
        plan.re_enabled
            .iter()
            .any(|plugin| plugin.id.as_str() == "com.example.demo"),
        "{:?}",
        plan.re_enabled
    );
    assert!(plan.requires_confirmation);

    store.rollback(&plan, true).expect("rollback");

    // The corrupt file is replaced by a valid decision, not left corrupt.
    assert!(support::read_quarantine_json(&store).is_ok());
    assert!(!quarantined_contains(&store, "com.example.demo"));
}

#[test]
fn corrupt_quarantine_inventory_dedupes_a_plugin_shared_by_generations() {
    let (_root, mut store) = store_with_generations(2);
    // Both generations carry the same non-builtin (id, version); the rollback
    // target disables it, so the rollback does not re-enable it.
    let mut disabled = plugin();
    disabled.enabled = false;
    let target = spec_with(vec![disabled], hash(0x11), b"[general]\n# generation 1\n");
    seed_generation(
        &store,
        generation_of(1),
        &target,
        target.target.plugins(),
        &[],
    );
    let source = spec_with(vec![plugin()], hash(0x12), b"[general]\n# generation 2\n");
    seed_generation(
        &store,
        generation_of(2),
        &source,
        source.target.plugins(),
        &[],
    );
    make_quarantine_corrupt(&store);

    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    assert_eq!(plan.re_enabled, Vec::<PluginRef>::new());

    // The fail-closed inventory must dedupe by (id, version); otherwise the
    // read-back rejects the freshly written file as corrupt.
    store
        .rollback(&plan, true)
        .expect("rollback must write a readable quarantine");
    let quarantined = support::read_quarantine_json(&store).expect("valid quarantine");
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].id, "com.example.demo");

    assert!(
        store
            .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
            .is_ok()
    );
}

#[test]
fn duplicate_journal_payload_fails_closed() {
    let (_root, mut store) = store_with_generations(2);
    let live_config = std::fs::read(store.profile_dir().join("config.toml")).expect("config");
    let key = support::QuarantineKeyJson {
        id: String::from("com.example.demo"),
        version: String::from("1.0.0"),
    };
    support::write_partial_journal_with_quarantine(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::Prepared,
        generation_of(2),
        generation_of(1),
        vec![key.clone(), key],
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptJournal,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_eq!(
        std::fs::read(store.profile_dir().join("config.toml")).expect("config"),
        live_config
    );
}

#[test]
fn rollback_committed_shortcut_at_done_returns_normal() {
    let (_root, mut store) = store_with_generations(2);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    store.rollback(&plan, true).expect("rollback");
    // A kill after `commit` wrote the marker and pointer but before the
    // journal was removed leaves `phase == done` plus all postconditions.
    write_last_good(&store, generation_of(1));
    write_boot_marker(&store, Some(generation_of(1)));
    let generations = count_generations(&store);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::Normal { generation } if generation == generation_of(1)
        ),
        "{:?}",
        report.activation
    );
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert_journal_absent(&store);
    assert_eq!(count_generations(&store), generations);
}

#[test]
fn rollback_committed_shortcut_uses_last_good_without_done() {
    let (_root, mut store) = store_with_generations(2);
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    store.rollback(&plan, true).expect("rollback");
    // Same durable postconditions, but the journal stopped before `done`:
    // `last_good == to` plus the snapshot/quarantine checks are sufficient.
    support::write_partial_journal_with_quarantine(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::TrialWritten,
        generation_of(2),
        generation_of(1),
        Vec::new(),
    )
    .expect("journal");
    write_last_good(&store, generation_of(1));
    write_boot_marker(&store, Some(generation_of(1)));

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::Normal { generation } if generation == generation_of(1)
        ),
        "{:?}",
        report.activation
    );
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert_journal_absent(&store);
}

#[test]
fn rollback_replay_trial_commits_then_boots_normal_without_a_new_generation() {
    let (_root, mut store) = store_with_generations(2);
    support::write_partial_journal(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::ConfigRestored,
        generation_of(2),
        generation_of(1),
    )
    .expect("journal");
    let report = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
        .expect("boot");
    let trial = report.activation.clone();
    assert!(
        matches!(trial, Activation::Trial { generation, .. } if generation == generation_of(1)),
        "{trial:?}"
    );
    let generations = count_generations(&store);

    let committed = store.commit(&trial).expect("commit of a recovery trial");
    assert!(
        matches!(committed, Activation::Normal { generation } if generation == generation_of(1)),
        "{committed:?}"
    );
    let second = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
        .expect("second boot");
    assert!(
        matches!(second.activation, Activation::Normal { generation } if generation == generation_of(1)),
        "{:?}",
        second.activation
    );
    assert_eq!(count_generations(&store), generations);
}

#[test]
fn journal_replay_defers_a_too_new_boot_marker_to_boot() {
    let (root, store) = store_with_generations(2);
    support::write_partial_journal(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::ConfigRestored,
        generation_of(2),
        generation_of(1),
    )
    .expect("journal");
    let live_config = std::fs::read(store.profile_dir().join("config.toml")).expect("config");
    std::fs::write(
        store.profile_dir().join("state/boot.json"),
        br#"{"boot_version":2}"#,
    )
    .expect("too-new marker");
    drop(store);

    // `open` must not fail on a parseable environmental state; it leaves the
    // journal for `boot`, which reports the same `VersionTooNew` as step 1.
    let mut store = open(root.path(), BundleInventory::empty());
    assert!(journal_path(&store).exists());

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&stored_spec(1)))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::VersionTooNew,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(journal_path(&store).exists());
    assert_eq!(
        std::fs::read(store.profile_dir().join("config.toml")).expect("config"),
        live_config
    );
}

#[test]
fn corrupt_journal_boot_fails_closed_without_touching_files() {
    let (_root, mut store) = store_with_generations(2);
    let live_config = std::fs::read(store.profile_dir().join("config.toml")).expect("config");
    std::fs::write(
        store.profile_dir().join("state/pending-change.json"),
        b"not json",
    )
    .expect("corrupt journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptJournal,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert_eq!(
        std::fs::read(store.profile_dir().join("config.toml")).expect("config"),
        live_config
    );
}

// ---------------------------------------------------------------------------
// Task 10: `quarantine`, `release` and `disable_third_party` actions.
// ---------------------------------------------------------------------------

fn write_marker_json(
    store: &Store,
    last_good: Option<GenerationId>,
    trial: Option<(GenerationId, u8)>,
    safe_mode: Option<&str>,
) {
    let marker = serde_json::json!({
        "boot_version": 1,
        "trial": trial.map(|(target, attempt)| serde_json::json!({
            "target_gen": target.get(),
            "attempt": attempt,
            "max_attempts": 2,
            "started_at_unix": 1_790_000_000u64,
            "cause": "boot",
            "boot_nonce": 1
        })),
        "last_good": last_good.map(GenerationId::get),
        "safe_mode": safe_mode.map(|reason| serde_json::json!({
            "reason": reason,
            "since_unix": 1_790_000_000u64,
            "source": "explicit",
            "failed_identity": null,
            "attempts": 0
        })),
        "last_failure": null
    });
    std::fs::write(
        store.profile_dir().join("state/boot.json"),
        serde_json::to_vec(&marker).expect("marker json"),
    )
    .expect("boot marker");
}

fn conflict_latch_identity(spec: &GenerationSpec) -> GenerationIdentity {
    GenerationIdentity {
        config_hash: spec.config_hash,
        lock_hash: spec.lock_hash,
        target_set_hash: target_set_hash(spec.target.plugins()),
        quarantine_hash: quarantine_hash(&[]),
    }
}

fn write_boot_marker_with_conflict_latch(
    store: &Store,
    generation: GenerationId,
    failed: GenerationIdentity,
) {
    let marker = serde_json::json!({
        "boot_version": 1,
        "trial": null,
        "last_good": generation.get(),
        "safe_mode": {
            "reason": "quarantine_conflict",
            "since_unix": 1_790_000_000u64,
            "source": "automatic",
            "failed_identity": serde_json::to_value(failed).expect("identity json"),
            "attempts": 0
        },
        "last_failure": null
    });
    std::fs::write(
        store.profile_dir().join("state/boot.json"),
        serde_json::to_vec(&marker).expect("marker json"),
    )
    .expect("boot marker");
}

fn store_with_quarantine(entries: &[(&str, &str)]) -> (TempDir, Store) {
    let (root, store) = installed();
    write_quarantine(&store, entries);
    write_boot_marker(&store, None);
    (root, store)
}

fn store_in_safe_mode_with_quarantine(entries: &[(&str, &str)]) -> (TempDir, Store) {
    let (root, store) = store_with_quarantine(entries);
    write_marker_json(&store, None, None, Some("explicit"));
    (root, store)
}

fn store_with_safe_mode_trial_and_quarantined_plugin() -> (TempDir, Store) {
    let (root, store) = store_with_quarantine(&[("com.example.demo", "1.0.0")]);
    write_marker_json(&store, None, Some((gid(1), 0)), Some("explicit"));
    (root, store)
}

fn store_with_trial_and_third_party(generation: GenerationId) -> (TempDir, Store, GenerationSpec) {
    let (root, store) = installed();
    let third = plugin_named("com.example.thirdparty", true, &[]);
    let spec = spec_with(vec![plugin(), third], hash(0x11), b"[general]\n");
    seed_state(&store, generation, &spec, generation, None, Some(0));
    (root, store, spec)
}

fn store_with_trial_and_conflicting_last_good(trial_target: GenerationId) -> (TempDir, Store) {
    let (root, store) = installed();
    let third = plugin_named("com.example.thirdparty", true, &[]);
    let good = spec_with(vec![third.clone()], hash(0x11), b"[general]\n# good\n");
    seed_generation(&store, gid(1), &good, good.target.plugins(), &[]);
    let target = spec_with(vec![plugin(), third], hash(0x11), b"[general]\n");
    seed_state(
        &store,
        trial_target,
        &target,
        trial_target,
        Some(gid(1)),
        Some(0),
    );
    (root, store)
}

fn builtin_plugin(id: &str) -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id(id),
        version: version(1, 0, 0),
        source: SourceClass::Builtin,
        tier_label: String::from("core"),
        required: false,
        enabled: true,
        api_level: 1,
        artifact_hash: hash(0xAA),
        tree_hash: hash(0xBB),
        interfaces: Vec::new(),
        capabilities: Vec::new(),
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0xCC),
    }
}

fn store_with_manual_builtin_quarantine() -> (TempDir, Store) {
    let (root, store) = installed();
    let spec = spec_with(
        vec![
            builtin_plugin("com.android.builtin"),
            plugin_named("com.example.thirdparty", false, &[]),
        ],
        hash(0x11),
        b"[general]\n",
    );
    seed_state(&store, gid(1), &spec, gid(1), Some(gid(1)), None);
    write_quarantine_raw(&store, &[entry("com.android.builtin", "1.0.0")]);
    (root, store)
}

fn store_with_bundled_and_third_party_generations() -> (TempDir, Store) {
    let (root, store) = installed();
    let spec = spec_with(
        vec![
            builtin_plugin("com.android.builtin"),
            plugin_named("com.example.thirdparty", false, &[]),
        ],
        hash(0x11),
        b"[general]\n",
    );
    seed_state(&store, gid(1), &spec, gid(1), Some(gid(1)), None);
    (root, store)
}

fn store_with_unreadable_generation() -> (TempDir, Store) {
    let (root, store) = installed();
    let spec = spec();
    seed_state(&store, gid(1), &spec, gid(1), Some(gid(1)), None);
    break_generation_toml(&store, gid(1));
    (root, store)
}

fn store_with_third_party_generations(count: u32) -> (TempDir, Store) {
    assert!(count >= 2, "the fixture needs a previous generation");
    let (root, store) = installed();
    let mut live = None;
    for value in 1..=count {
        let config = format!("[general]\n# generation {value}\n");
        let spec = spec_with(
            vec![plugin_named("com.example.thirdparty", false, &[])],
            hash(0x10 + u8::try_from(value).expect("generation fits a byte")),
            config.as_bytes(),
        );
        seed_generation(&store, gid(value), &spec, spec.target.plugins(), &[]);
        if value == count {
            live = Some(spec);
        }
    }
    let live = live.expect("current generation seeded");
    write_live_snapshot(&store, &live);
    write_current(&store, gid(count));
    write_last_good(&store, gid(1));
    write_boot_marker(&store, Some(gid(1)));
    (root, store)
}

fn quarantined_ids(report: &fastform_store::BootReport) -> Vec<&str> {
    report
        .quarantined
        .iter()
        .map(|entry| entry.id.as_str())
        .collect()
}

fn quarantine_key_set(store: &Store) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = support::read_quarantine_json(store)
        .expect("quarantine")
        .into_iter()
        .map(|entry| (entry.id, entry.version))
        .collect();
    keys.sort();
    keys
}

fn broken_contains(store: &Store, generation: GenerationId) -> bool {
    store
        .profile_dir()
        .join("state/broken")
        .join(format!("{generation}.json"))
        .exists()
}

#[test]
fn release_journal_payload_recovers() {
    let (_root, mut store) = store_in_safe_mode_with_quarantine(&[
        ("com.example.a", "1.0.0"),
        ("com.example.b", "1.0.0"),
    ]);
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Release,
        support::ChangePhase::Prepared,
        None,
        None,
        Some(plugin_ref("com.example.a", "1.0.0")),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert!(quarantined_ids(&report).contains(&"com.example.b"));
    assert!(!quarantined_ids(&report).contains(&"com.example.a"));
}

#[test]
fn release_during_trial_returns_none() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));

    let out = store
        .release(
            Some(&spec()),
            &plugin_id("com.example.demo"),
            version(1, 0, 0),
        )
        .expect("release");

    assert!(out.activation.is_none());
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .trial
            .is_some()
    );
}

#[test]
fn release_during_trial_preserves_trial_across_kill() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Release,
        support::ChangePhase::DecisionWritten,
        None,
        None,
        Some(plugin_ref("com.example.demo", "1.0.0")),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .trial
            .is_some()
    );
    assert!(matches!(
        report.activation,
        Activation::Trial { attempt: 1, .. }
    ));
    assert_journal_absent(&store);
}

#[test]
fn release_clears_safe_mode_with_trial_returns_none() {
    let (_root, mut store) = store_with_safe_mode_trial_and_quarantined_plugin();

    let out = store
        .release(
            Some(&spec()),
            &plugin_id("com.example.demo"),
            version(1, 0, 0),
        )
        .expect("release");

    assert!(out.activation.is_none());
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .trial
            .is_some()
    );
}

#[test]
fn release_exact_version_only_keeps_other_version() {
    let (_root, mut store) =
        store_with_quarantine(&[("com.example.a", "1.0.0"), ("com.example.a", "2.0.0")]);

    store
        .release(Some(&spec()), &plugin_id("com.example.a"), version(1, 0, 0))
        .expect("release");

    let written = support::read_quarantine_json(&store).expect("quarantine");
    assert!(
        !written
            .iter()
            .any(|entry| entry.id == "com.example.a"
                && entry.version == version_key(version(1, 0, 0)))
    );
    assert!(
        written
            .iter()
            .any(|entry| entry.id == "com.example.a"
                && entry.version == version_key(version(2, 0, 0)))
    );
}

#[test]
fn quarantine_journal_clears_trial_before_activation() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));

    store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.thirdparty"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");

    assert_eq!(
        store.current().expect("current"),
        store.last_good().expect("last good")
    );
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .trial
            .is_none()
    );
}

#[test]
fn quarantine_during_trial_cancels_and_commit_refused() {
    let (_root, mut store) = store_with_trial(gid(2), 0, gid(2));
    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;

    store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.thirdparty"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");

    assert_eq!(
        store.current().expect("current"),
        store.last_good().expect("last good")
    );
    assert!(matches!(
        store.commit(&trial).expect("commit"),
        Activation::SafeMode(SafeMode {
            reason: SafeModeReason::QuarantineConflict,
            ..
        })
    ));
}

#[test]
fn action_return_is_quarantine_checked() {
    let (_root, mut store) = store_with_trial_and_conflicting_last_good(gid(2));

    let out = store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.thirdparty"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");

    assert!(matches!(
        out.activation,
        Some(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::QuarantineConflict,
            ..
        }))
    ));
    assert!(store.current().expect("current").is_none());
}

#[test]
fn quarantine_is_journaled() {
    let (_root, mut store) = store_with_current(gid(2));
    store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.demo"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Quarantine,
        support::ChangePhase::Prepared,
        None,
        None,
        Some(plugin_ref("com.example.demo", "1.0.0")),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(quarantined_ids(&report).contains(&"com.example.demo"));
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
}

#[test]
fn quarantine_decision_write_recovers() {
    let (_root, mut store) = store_with_current(gid(2));
    store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.demo"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Quarantine,
        support::ChangePhase::DecisionWritten,
        None,
        None,
        Some(plugin_ref("com.example.demo", "1.0.0")),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(quarantined_ids(&report).contains(&"com.example.demo"));
    assert_journal_absent(&store);
}

#[test]
fn disable_during_trial_kill_matches_completed() {
    // `demo` is a non-builtin File plugin in this fixture, so disabling every
    // third-party plugin quarantines both.
    let expected = vec![
        (String::from("com.example.demo"), String::from("1.0.0")),
        (
            String::from("com.example.thirdparty"),
            String::from("1.0.0"),
        ),
    ];

    let (_root, mut clean, seed_spec) = store_with_trial_and_third_party(gid(2));
    clean
        .disable_third_party(Some(&seed_spec))
        .expect("disable");
    let clean_marker = read_boot_marker_json(&clean).expect("marker");
    assert!(clean_marker.trial.is_none());
    assert!(clean.current().expect("current").is_none());
    assert_eq!(quarantine_key_set(&clean), expected);

    // The support `apply_plugin` cannot compute the disable union, so the kill
    // fixture writes the exact `quarantine_after` the completed action produced.
    let (_root, mut killed, seed_spec) = store_with_trial_and_third_party(gid(2));
    let decision = expected
        .iter()
        .map(|(id, version)| support::QuarantineKeyJson {
            id: id.clone(),
            version: version.clone(),
        })
        .collect();
    support::write_decision_journal(
        &killed,
        support::ChangeKind::DisableThirdParty,
        support::ChangePhase::Prepared,
        decision,
        true,
        None,
    )
    .expect("journal");

    let report = killed
        .boot(&boot_options(), BootInput::Resolved(&seed_spec))
        .expect("boot");

    let killed_marker = read_boot_marker_json(&killed).expect("marker");
    assert!(killed_marker.trial.is_none());
    assert!(killed.current().expect("current").is_none());
    assert_eq!(quarantine_key_set(&killed), expected);
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
}

#[test]
fn quarantine_conflict_blocks_idempotent_commit() {
    let (_root, mut store) = installed();
    seed_state(&store, gid(2), &spec(), gid(2), Some(gid(2)), Some(0));
    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot")
        .activation;

    let out = store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.demo"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");
    assert!(matches!(
        out.activation,
        Some(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::QuarantineConflict,
            ..
        }))
    ));
    assert!(store.current().expect("current").is_none());

    // last_good == target and the trial is gone, but a quarantine latch must
    // never let a stale activation report Normal (`design/47 §4.3`).
    assert!(matches!(
        store.commit(&trial),
        Ok(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::QuarantineConflict,
            ..
        }))
    ));
}

#[test]
fn released_conflict_latch_does_not_block_normal_commit() {
    let (_root, mut store) = store_with_current(gid(2));
    let mut failed = conflict_latch_identity(&spec());
    // A different activation: boot step 5 releases this latch as reconfigured.
    failed.config_hash = hash(0x99);
    write_boot_marker_with_conflict_latch(&store, gid(2), failed);

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");
    assert!(
        matches!(report.activation, Activation::Normal { generation } if generation == gid(2)),
        "{:?}",
        report.activation
    );

    assert_eq!(
        store
            .commit(&Activation::Normal { generation: gid(2) })
            .expect("commit"),
        Activation::Normal { generation: gid(2) }
    );
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .safe_mode
            .is_none(),
        "commit must release the reconfigured latch"
    );
}

#[test]
fn applicable_conflict_latch_still_refuses_normal_commit() {
    let (_root, mut store) = store_with_current(gid(2));
    write_boot_marker_with_conflict_latch(&store, gid(2), conflict_latch_identity(&spec()));

    assert!(matches!(
        store.commit(&Activation::Normal { generation: gid(2) }),
        Ok(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::QuarantineConflict,
            ..
        }))
    ));
}

#[test]
fn quarantine_during_trial_restores_last_good() {
    let (_root, mut store) = installed();
    let good = spec_with(vec![plugin()], hash(0x11), b"[general]\n# good\n");
    seed_generation(&store, gid(1), &good, good.target.plugins(), &[]);
    let target = spec_with(
        vec![plugin(), thirdparty_plugin()],
        hash(0x12),
        b"[general]\n",
    );
    seed_state(&store, gid(2), &target, gid(2), Some(gid(1)), Some(0));

    let out = store
        .quarantine(
            Some(&target),
            &plugin_id("com.example.thirdparty"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");

    assert_eq!(
        out.activation,
        Some(Activation::Normal { generation: gid(1) })
    );
    assert_eq!(out.skipped, Vec::new());
    assert_eq!(store.current().expect("current"), Some(gid(1)));
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .trial
            .is_none()
    );
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .safe_mode
            .is_none()
    );
    assert_eq!(
        quarantine_key_set(&store),
        vec![(
            String::from("com.example.thirdparty"),
            String::from("1.0.0")
        )]
    );
}

#[test]
fn decision_journal_without_payload_fails_closed() {
    let (root, store) = store_with_quarantine(&[("com.example.a", "1.0.0")]);
    support::write_journal_without_payload(
        &store,
        support::ChangeKind::Release,
        support::ChangePhase::Prepared,
        None,
        None,
    )
    .expect("journal");
    let before =
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes");
    drop(store);

    let mut store = open(root.path(), BundleInventory::empty());
    assert!(
        store.journal_corrupt(),
        "open must flag the corrupt journal"
    );
    assert_eq!(
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes"),
        before
    );

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(matches!(
        report.activation,
        Activation::SafeMode(SafeMode {
            reason: SafeModeReason::CorruptJournal,
            ..
        })
    ));
    assert!(journal_path(&store).exists(), "boot must not remove it");
    assert_eq!(
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes"),
        before
    );
}

#[test]
fn inconsistent_decision_journal_fails_closed() {
    let (_root, mut store) = store_with_quarantine(&[("com.example.a", "1.0.0")]);
    let quarantine_path = store.profile_dir().join("state/quarantine.json");
    let before = std::fs::read(&quarantine_path).expect("quarantine bytes");
    let journal = support::JournalJson {
        change_version: 1,
        kind: support::ChangeKind::Release,
        from: None,
        to: None,
        plugin: None,
        quarantine_before: None,
        quarantine_after: Some(vec![support::QuarantineKeyJson {
            id: String::from("com.example.a"),
            version: String::from("1.0.0"),
        }]),
        // `release` never touches the trial (`design/47 §6.2`).
        trial_cancelled: true,
        current_after: None,
        phase: support::ChangePhase::Prepared,
        created_at_unix: 1_790_000_000,
    };
    std::fs::write(
        journal_path(&store),
        serde_json::to_vec(&journal).expect("journal json"),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(matches!(
        report.activation,
        Activation::SafeMode(SafeMode {
            reason: SafeModeReason::CorruptJournal,
            ..
        })
    ));
    assert_eq!(
        std::fs::read(&quarantine_path).expect("quarantine bytes"),
        before
    );
    assert!(journal_path(&store).exists(), "boot must not remove it");
}

#[test]
fn open_replays_decision_journals_before_host_resolution() {
    // `release`: the exact `(id, version)` disappears.
    let (root, store) =
        store_with_quarantine(&[("com.example.a", "1.0.0"), ("com.example.b", "1.0.0")]);
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Release,
        support::ChangePhase::Prepared,
        None,
        None,
        Some(plugin_ref("com.example.a", "1.0.0")),
    )
    .expect("journal");
    drop(store);
    let store = open(root.path(), BundleInventory::empty());
    assert!(!journal_path(&store).exists());
    assert_eq!(
        quarantine_key_set(&store),
        vec![(String::from("com.example.b"), String::from("1.0.0"))]
    );

    // `quarantine`: the record is added.
    let (root, store) = store_with_quarantine(&[]);
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Quarantine,
        support::ChangePhase::Prepared,
        None,
        None,
        Some(plugin_ref("com.example.a", "1.0.0")),
    )
    .expect("journal");
    drop(store);
    let store = open(root.path(), BundleInventory::empty());
    assert!(!journal_path(&store).exists());
    assert_eq!(
        quarantine_key_set(&store),
        vec![(String::from("com.example.a"), String::from("1.0.0"))]
    );

    // `disable_third_party`: the union is applied, not a recomputation.
    let (root, store) = store_with_quarantine(&[("com.android.builtin", "1.0.0")]);
    let decision = vec![
        support::QuarantineKeyJson {
            id: String::from("com.android.builtin"),
            version: String::from("1.0.0"),
        },
        support::QuarantineKeyJson {
            id: String::from("com.example.thirdparty"),
            version: String::from("1.0.0"),
        },
    ];
    support::write_decision_journal(
        &store,
        support::ChangeKind::DisableThirdParty,
        support::ChangePhase::Prepared,
        decision,
        false,
        None,
    )
    .expect("journal");
    drop(store);
    let store = open(root.path(), BundleInventory::empty());
    assert!(!journal_path(&store).exists());
    assert_eq!(
        quarantine_key_set(&store),
        vec![
            (String::from("com.android.builtin"), String::from("1.0.0")),
            (
                String::from("com.example.thirdparty"),
                String::from("1.0.0")
            ),
        ]
    );

    // `release` during a trial preserves the trial and `current`.
    let (root, store) = store_with_trial(gid(2), 0, gid(2));
    support::write_partial_journal_with_plugin(
        &store,
        support::ChangeKind::Release,
        support::ChangePhase::Prepared,
        None,
        None,
        Some(plugin_ref("com.example.demo", "1.0.0")),
    )
    .expect("journal");
    drop(store);
    let store = open(root.path(), BundleInventory::empty());
    assert!(!journal_path(&store).exists());
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .trial
            .is_some()
    );
    assert_eq!(store.current().expect("current"), Some(gid(2)));
}

#[test]
fn actions_refuse_a_corrupt_journal() {
    let (_root, mut store) = store_with_quarantine(&[("com.example.a", "1.0.0")]);
    std::fs::write(journal_path(&store), b"not json").expect("corrupt journal");
    let before =
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes");

    for out in [
        store
            .release(Some(&spec()), &plugin_id("com.example.a"), version(1, 0, 0))
            .expect("release"),
        store
            .quarantine(
                Some(&spec()),
                &plugin_id("com.example.b"),
                version(1, 0, 0),
                QuarantineReason::Manual,
            )
            .expect("quarantine"),
    ] {
        assert!(matches!(
            out.activation,
            Some(Activation::SafeMode(SafeMode {
                reason: SafeModeReason::CorruptJournal,
                ..
            }))
        ));
    }
    let safe = store.disable_third_party(Some(&spec())).expect("disable");
    assert_eq!(safe.reason, SafeModeReason::CorruptJournal);

    assert_eq!(
        std::fs::read(journal_path(&store)).expect("journal"),
        b"not json"
    );
    assert_eq!(
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes"),
        before
    );
}

#[test]
fn disable_preserves_builtin_quarantine() {
    let (_root, mut store) = store_with_manual_builtin_quarantine();

    store.disable_third_party(Some(&spec())).expect("disable");

    let written = support::read_quarantine_json(&store).expect("quarantine");
    assert!(
        written
            .iter()
            .any(|entry| entry.id == "com.android.builtin")
    );
    assert!(
        written
            .iter()
            .any(|entry| entry.id == "com.example.thirdparty")
    );
}

#[test]
fn disable_third_party_quarantines_every_non_bundled() {
    let (_root, mut store) = store_with_bundled_and_third_party_generations();

    store.disable_third_party(Some(&spec())).expect("disable");

    let written = support::read_quarantine_json(&store).expect("quarantine");
    assert!(
        written
            .iter()
            .any(|entry| entry.id == "com.example.thirdparty")
    );
    assert!(
        !written
            .iter()
            .any(|entry| entry.id == "com.android.builtin")
    );
}

#[test]
fn disable_third_party_marks_unreadable_generation_broken() {
    let (_root, mut store) = store_with_unreadable_generation();

    let safe = store.disable_third_party(Some(&spec())).expect("disable");

    assert_eq!(safe.reason, SafeModeReason::CorruptQuarantine);
    assert!(broken_contains(&store, gid(1)));
}

#[test]
fn disable_then_rollback_plan_keeps_third_party_disabled() {
    let (_root, mut store) = store_with_third_party_generations(2);

    store.disable_third_party(Some(&spec())).expect("disable");
    let plan = store
        .rollback_plan(RollbackTarget::Generation(generation_of(1)), None)
        .expect("plan");
    assert!(plan.requires_confirmation);
    assert!(matches!(
        store.rollback(&plan, false),
        Err(StoreError::ConfirmationRequired { .. })
    ));
    assert!(quarantined_contains(&store, "com.example.thirdparty"));
}

#[test]
fn actions_refuse_a_journal_without_payload() {
    let (_root, mut store) = store_with_quarantine(&[("com.example.a", "1.0.0")]);
    support::write_journal_without_payload(
        &store,
        support::ChangeKind::Release,
        support::ChangePhase::Prepared,
        None,
        None,
    )
    .expect("journal");
    let before =
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes");

    let out = store
        .quarantine(
            Some(&spec()),
            &plugin_id("com.example.b"),
            version(1, 0, 0),
            QuarantineReason::Manual,
        )
        .expect("quarantine");

    assert!(matches!(
        out.activation,
        Some(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::CorruptJournal,
            ..
        }))
    ));
    assert_eq!(
        std::fs::read(store.profile_dir().join("state/quarantine.json")).expect("quarantine bytes"),
        before
    );
    assert!(
        journal_path(&store).exists(),
        "the unusable journal must not be overwritten"
    );
}

#[test]
fn safe_mode_active_set_is_bundle_only() {
    let (_root, mut store) = store_with_bundled_and_third_party_generations();
    let _ = store.disable_third_party(Some(&spec())).expect("disable");

    let safe = store.enter_safe_mode().expect("safe mode");

    assert!(
        safe.disabled
            .iter()
            .all(|disabled| disabled.id.as_str() != "com.android.builtin")
    );
    assert!(
        safe.disabled
            .iter()
            .any(|disabled| disabled.id.as_str() == "com.example.thirdparty")
    );
}

#[test]
fn rollback_journal_without_payload_fails_closed() {
    let (_root, mut store) = store_with_generations(2);
    support::write_journal_without_payload(
        &store,
        support::ChangeKind::Rollback,
        support::ChangePhase::Prepared,
        generation_of(2),
        generation_of(1),
    )
    .expect("journal");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptJournal,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}
