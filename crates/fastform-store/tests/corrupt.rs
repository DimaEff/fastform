//! Store-level corruption cases: hash and signature mismatches, and trees
//! that no longer match their content address (`design/47 §10.5`).
//!
//! Archive-internal rejections stay inline in `src/archive.rs`; this file only
//! uses the public `Store` API.

mod support;

use std::path::Path;

use fastform_store::{BundleEntry, BundleInventory, Hash, SourceClass, StoreError};
use support::{
    DESCRIPTOR_ARTIFACT_HASH, PLUGIN_TREE_HASH, fixture_hash, install_file, open_store,
    seed_dev_key,
};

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
