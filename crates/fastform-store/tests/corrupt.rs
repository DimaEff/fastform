//! Store-level corruption cases: hash and signature mismatches, and trees
//! that no longer match their content address (`design/47 §10.5`).
//!
//! Archive-internal rejections stay inline in `src/archive.rs`; this file only
//! uses the public `Store` API.

mod support;

use std::path::Path;

use fastform_api::{PluginId, PrefixVersion};
use fastform_store::{
    Activation, BootInput, BootOptions, BundleEntry, BundleInventory, GenerationId,
    GenerationManifest, GenerationPlugin, GenerationSpec, Hash, LockSnapshot, ManifestPlugin,
    Reason, RollbackTarget, SafeMode, SafeModeReason, SourceClass, Store, StoreError, TargetSet,
    bytes_hash, target_set_hash,
};
use support::{
    DESCRIPTOR_ARTIFACT_HASH, PLUGIN_TREE_HASH, fixture_hash, install_file, open_store,
    read_boot_marker_json, seed_dev_key,
};

fn empty_spec() -> GenerationSpec {
    GenerationSpec {
        host_api: 1,
        config_hash: Hash::from_bytes([1; 32]),
        lock_hash: Hash::from_bytes([2; 32]),
        reason: Reason::Boot,
        target: TargetSet::new(Vec::new()).expect("empty target set"),
        snapshot: LockSnapshot {
            config_toml: b"".to_vec(),
            lock_toml: b"".to_vec(),
        },
    }
}

fn boot_options() -> BootOptions {
    BootOptions {
        explicit_safe_mode: false,
    }
}

fn seed_empty_generation(root: &Path, value: u32) -> GenerationId {
    let generation = GenerationId::new(value).expect("generation");
    let dir = root
        .join("profiles/default/generations")
        .join(generation.to_string());
    std::fs::create_dir_all(&dir).expect("generation dir");
    let manifest = GenerationManifest {
        gen_version: 1,
        r#gen: generation,
        parent_gen: None,
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api: 1,
        config_hash: Hash::from_bytes([1; 32]),
        lock_hash: Hash::from_bytes([2; 32]),
        config_bytes_hash: bytes_hash(b""),
        lock_bytes_hash: bytes_hash(b""),
        quarantine_hash: Hash::from_bytes([3; 32]),
        target_set_hash: target_set_hash(&[]),
        reason: Reason::Boot,
        plugins: Vec::new(),
    };
    std::fs::write(
        dir.join("generation.toml"),
        manifest.to_toml().expect("generation toml"),
    )
    .expect("generation.toml");
    std::fs::write(dir.join("config.toml"), b"").expect("config");
    std::fs::write(dir.join("lock.toml"), b"").expect("lock");
    generation
}

fn other_hash() -> Hash {
    fixture_hash(&"22".repeat(32))
}

fn store_with_dev_key(root: &Path) -> fastform_store::Store {
    let store = open_store(root, BundleInventory::empty(), true);
    seed_dev_key(root).expect("seed dev key");
    store
}

fn bundle(entry: BundleEntry) -> BundleInventory {
    BundleInventory::new([(
        fastform_api::PluginId::new("com.fastform.descriptor").expect("plugin id"),
        entry,
    )])
}

fn demo_bundle(entry: BundleEntry) -> BundleInventory {
    BundleInventory::new([(
        fastform_api::PluginId::new("com.example.demo").expect("plugin id"),
        entry,
    )])
}

#[test]
fn artifact_hash_mismatch_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = demo_bundle(BundleEntry {
        version: fastform_api::PrefixVersion::new(1, 0, 0),
        api_level: 1,
        tree_hash: fixture_hash(PLUGIN_TREE_HASH),
        artifact_hash: other_hash(),
    });
    let mut store = open_store(root.path(), bundle, true);

    let error = install_file(&mut store, "plugin.tar.zst", SourceClass::Builtin)
        .expect_err("artifact pin mismatch");

    assert!(
        matches!(error, StoreError::ArtifactHashMismatch { .. }),
        "{error:?}"
    );
    assert!(
        !store
            .tree_path(fixture_hash(PLUGIN_TREE_HASH))
            .expect("tree path")
            .exists()
    );
}

#[test]
fn bundle_pin_mismatch_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = bundle(BundleEntry {
        version: fastform_api::PrefixVersion::new(0, 1, 0),
        api_level: 1,
        tree_hash: other_hash(),
        artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
    });
    let mut store = open_store(root.path(), bundle, true);

    let error = install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin)
        .expect_err("tree pin mismatch");

    assert!(
        matches!(
            error,
            StoreError::TreeHashMismatch { .. } | StoreError::TierMismatch { .. }
        ),
        "{error:?}"
    );
}

#[cfg(unix)]
#[test]
fn tree_symlink_rejected_after_install() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());
    let artifact = install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("install");

    std::os::unix::fs::symlink(
        "/etc/passwd",
        store
            .tree_path(artifact.tree_hash)
            .expect("tree path")
            .join("escape"),
    )
    .expect("symlink");

    assert!(
        matches!(
            store.verify_tree(artifact.tree_hash),
            Err(StoreError::TreeHashMismatch { .. } | StoreError::PathEscape { .. })
        ),
        "{:?}",
        store.verify_tree(artifact.tree_hash)
    );
}

#[test]
fn corrupt_plugin_toml_in_tree_is_not_activated() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());
    let artifact = install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("install");

    std::fs::write(
        store
            .tree_path(artifact.tree_hash)
            .expect("tree path")
            .join("plugin.toml"),
        b"schema = 1\n[plugin\n",
    )
    .expect("corrupt manifest");

    assert!(
        matches!(
            store.verify_tree(artifact.tree_hash),
            Err(StoreError::TreeHashMismatch { .. })
        ),
        "{:?}",
        store.verify_tree(artifact.tree_hash)
    );
}

#[test]
fn truncated_tree_file_is_hash_mismatch() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());
    let artifact = install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("install");

    let entry = store
        .tree_path(artifact.tree_hash)
        .expect("tree path")
        .join("plugin.wasm");
    std::fs::write(&entry, b"truncated").expect("truncate entry");

    assert!(
        matches!(
            store.verify_tree(artifact.tree_hash),
            Err(StoreError::TreeHashMismatch { .. })
        ),
        "{:?}",
        store.verify_tree(artifact.tree_hash)
    );
}

#[test]
fn verify_tree_rejects_a_missing_tree() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open_store(root.path(), BundleInventory::empty(), true);

    let error = store
        .verify_tree(fixture_hash(PLUGIN_TREE_HASH))
        .expect_err("missing tree");

    assert!(matches!(error, StoreError::Io { .. }), "{error:?}");
}

#[test]
fn corrupt_boot_json_enters_safe_mode_and_writes_marker() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);
    seed_empty_generation(root.path(), 1);
    let state = root.path().join("profiles/default/state");
    std::fs::write(state.join("boot.json"), b"not json").expect("corrupt marker");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&empty_spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            fastform_store::Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptBootMarker,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .safe_mode
            .is_some()
    );
    let moved: Vec<_> = std::fs::read_dir(&state)
        .expect("state")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("boot.json.corrupt-")
        })
        .collect();
    assert_eq!(moved.len(), 1);
}

#[test]
fn missing_boot_json_with_state_enters_safe_mode() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);
    let generation = seed_empty_generation(root.path(), 1);
    std::fs::write(
        root.path().join("profiles/default/last-good"),
        format!("{generation}\n"),
    )
    .expect("last-good pointer");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&empty_spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            fastform_store::Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptBootMarker,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
    assert!(
        read_boot_marker_json(&store)
            .expect("marker")
            .last_good
            .is_some()
    );
}

#[test]
fn commit_with_corrupt_quarantine_fails_closed() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);
    let spec = empty_spec();
    let trial = store
        .boot(&boot_options(), BootInput::Resolved(&spec))
        .expect("boot")
        .activation;
    assert!(
        matches!(trial, Activation::Trial { .. }),
        "first boot must start a trial: {trial:?}"
    );
    let last_good_before = store.last_good().expect("last good");

    std::fs::write(
        root.path().join("profiles/default/state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");

    let result = store.commit(&trial).expect("commit");

    assert!(
        matches!(
            result,
            Activation::SafeMode(SafeMode {
                reason: SafeModeReason::CorruptQuarantine,
                ..
            })
        ),
        "{result:?}"
    );
    assert_eq!(store.last_good().expect("last good"), last_good_before);
}

#[test]
fn rollback_plan_to_a_broken_generation_refuses() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open_store(root.path(), BundleInventory::empty(), true);
    let current = seed_empty_generation(root.path(), 1);
    let broken = seed_empty_generation(root.path(), 2);
    let profile = root.path().join("profiles/default");
    std::fs::write(profile.join("current"), format!("{current}\n")).expect("current pointer");
    std::fs::write(profile.join("last-good"), format!("{current}\n")).expect("last-good pointer");
    std::fs::write(
        profile
            .join("generations")
            .join(broken.to_string())
            .join("generation.toml"),
        b"not toml",
    )
    .expect("broken generation");

    assert!(matches!(
        store.rollback_plan(RollbackTarget::Generation(broken), None),
        Err(StoreError::BrokenGeneration(_) | StoreError::GenerationNotFound(_))
    ));
}

// ---------------------------------------------------------------------------
// Task 10: fail-closed release from a corrupt `quarantine.json`.
// ---------------------------------------------------------------------------

fn plugin_id(text: &str) -> PluginId {
    PluginId::new(text).expect("plugin id")
}

fn plugin(text: &str) -> GenerationPlugin {
    GenerationPlugin {
        id: plugin_id(text),
        version: PrefixVersion::new(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required: false,
        enabled: true,
        api_level: 1,
        artifact_hash: Hash::from_bytes([0xAA; 32]),
        tree_hash: Hash::from_bytes([0xBB; 32]),
        interfaces: Vec::new(),
        capabilities: Vec::new(),
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: Hash::from_bytes([0xCC; 32]),
    }
}

fn seed_plugin_generation(root: &Path, value: u32, plugins: &[GenerationPlugin]) -> GenerationId {
    let generation = GenerationId::new(value).expect("generation");
    let dir = root
        .join("profiles/default/generations")
        .join(generation.to_string());
    std::fs::create_dir_all(&dir).expect("generation dir");
    let manifest = GenerationManifest {
        gen_version: 1,
        r#gen: generation,
        parent_gen: None,
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api: 1,
        config_hash: Hash::from_bytes([1; 32]),
        lock_hash: Hash::from_bytes([2; 32]),
        config_bytes_hash: bytes_hash(b""),
        lock_bytes_hash: bytes_hash(b""),
        quarantine_hash: Hash::from_bytes([3; 32]),
        target_set_hash: target_set_hash(plugins),
        reason: Reason::Boot,
        plugins: plugins.iter().map(ManifestPlugin::from).collect(),
    };
    std::fs::write(
        dir.join("generation.toml"),
        manifest.to_toml().expect("generation toml"),
    )
    .expect("generation.toml");
    std::fs::write(dir.join("config.toml"), b"").expect("config");
    std::fs::write(dir.join("lock.toml"), b"").expect("lock");
    generation
}

fn corrupt_quarantine(root: &Path) {
    std::fs::write(
        root.join("profiles/default/state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");
}

fn store_with_corrupt_quarantine_and_generations(ids: &[&str]) -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open_store(root.path(), BundleInventory::empty(), true);
    let mut first = None;
    let mut current = None;
    for (index, id) in ids.iter().enumerate() {
        let value = u32::try_from(index + 1).expect("generation fits");
        let generation = seed_plugin_generation(root.path(), value, &[plugin(id)]);
        first.get_or_insert(generation);
        current = Some(generation);
    }
    let profile = root.path().join("profiles/default");
    if let Some(current) = current {
        std::fs::write(profile.join("current"), format!("{current}\n")).expect("current pointer");
    }
    if let Some(first) = first {
        std::fs::write(profile.join("last-good"), format!("{first}\n")).expect("last-good pointer");
    }
    corrupt_quarantine(root.path());
    (root, store)
}

fn store_with_corrupt_quarantine_and_no_generations() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open_store(root.path(), BundleInventory::empty(), true);
    corrupt_quarantine(root.path());
    (root, store)
}

fn break_generation(root: &Path, generation: GenerationId) {
    std::fs::write(
        root.join("profiles/default/generations")
            .join(generation.to_string())
            .join("generation.toml"),
        b"not toml",
    )
    .expect("broken generation");
}

fn assert_no_quarantine_write(root: &Path) {
    assert_eq!(
        std::fs::read(root.join("profiles/default/state/quarantine.json"))
            .expect("quarantine file"),
        b"not json",
        "a refused action must not touch quarantine.json"
    );
}

#[test]
fn corrupt_quarantine_release_one_keeps_others_quarantined() {
    let (_root, mut store) =
        store_with_corrupt_quarantine_and_generations(&["com.example.a", "com.example.b"]);

    store
        .release(
            Some(&empty_spec()),
            &plugin_id("com.example.a"),
            PrefixVersion::new(1, 0, 0),
        )
        .expect("release");

    let written = support::read_quarantine_json(&store).expect("quarantine");
    assert!(!written.iter().any(|entry| entry.id == "com.example.a"));
    assert!(written.iter().any(|entry| entry.id == "com.example.b"));
    assert!(!written.is_empty(), "an empty map must not be published");
}

#[test]
fn release_without_inventory_refuses() {
    let (root, mut store) = store_with_corrupt_quarantine_and_no_generations();

    let out = store
        .release(
            Some(&empty_spec()),
            &plugin_id("com.example.a"),
            PrefixVersion::new(1, 0, 0),
        )
        .expect("release");

    assert!(matches!(
        out.activation,
        Some(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::CorruptQuarantine,
            ..
        }))
    ));
    assert_no_quarantine_write(root.path());
}

#[test]
fn release_from_corrupt_refuses_on_partial_inventory() {
    let (root, mut store) =
        store_with_corrupt_quarantine_and_generations(&["com.example.a", "com.example.b"]);
    break_generation(root.path(), GenerationId::new(1).expect("generation"));

    let out = store
        .release(
            Some(&empty_spec()),
            &plugin_id("com.example.a"),
            PrefixVersion::new(1, 0, 0),
        )
        .expect("release");

    assert!(matches!(
        out.activation,
        Some(Activation::SafeMode(SafeMode {
            reason: SafeModeReason::CorruptQuarantine,
            ..
        }))
    ));
    assert_no_quarantine_write(root.path());
}

#[test]
fn oversized_boot_json_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);
    seed_empty_generation(root.path(), 1);
    let state = root.path().join("profiles/default/state");
    std::fs::write(state.join("boot.json"), vec![b'{'; 64 * 1024 + 1]).expect("oversized marker");

    let report = store
        .boot(&boot_options(), BootInput::Resolved(&empty_spec()))
        .expect("boot");

    assert!(
        matches!(
            report.activation,
            fastform_store::Activation::SafeMode(fastform_store::SafeMode {
                reason: SafeModeReason::CorruptBootMarker,
                ..
            })
        ),
        "{:?}",
        report.activation
    );
}
