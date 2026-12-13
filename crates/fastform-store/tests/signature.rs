//! Artifact installation, minisign verification and the TOFU trust store
//! (`design/47 §3.3`, §3.5, §9.1–9.2, §9.6).

mod support;

use std::path::Path;

use fastform_store::{
    BundleEntry, BundleInventory, SafeRelPath, SignatureFault, SourceClass, StoreError,
    artifact_hash, tree_hash,
};
use support::{
    DESCRIPTOR_ARTIFACT_HASH, DESCRIPTOR_TREE_HASH, DEV_KEY_ID, PLUGIN_TREE_HASH,
    REBUILT_ARTIFACT_HASH, REBUILT_TREE_HASH, fixture, fixture_hash, install_file, open_store,
    seed_dev_key,
};

fn trust_key_path(root: &Path) -> std::path::PathBuf {
    root.join("profiles/default/state/trust/keys")
        .join(format!("{DEV_KEY_ID}.pub"))
}

fn store_with_dev_key(root: &Path) -> fastform_store::Store {
    let store = open_store(root, BundleInventory::empty(), true);
    seed_dev_key(root).expect("seed dev key");
    store
}

#[test]
fn signed_fixture_verifies_end_to_end() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let artifact =
        install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("signed install");

    assert_eq!(artifact.id.as_str(), "com.example.demo");
    assert_eq!(artifact.version.major, 1);
    assert_eq!(artifact.tree_hash, fixture_hash(PLUGIN_TREE_HASH));
    assert_eq!(
        artifact.artifact_hash,
        fixture_hash(support::PLUGIN_ARTIFACT_HASH)
    );
    assert_eq!(
        artifact.size_bytes,
        std::fs::metadata(fixture("plugin.tar.zst"))
            .expect("fixture metadata")
            .len()
    );
    assert_eq!(artifact.source, SourceClass::File);

    store
        .verify_tree(artifact.tree_hash)
        .expect("installed tree re-hashes");
    assert!(
        store
            .tree_path(artifact.tree_hash)
            .expect("tree path")
            .is_dir()
    );

    let artifact_dir = root
        .path()
        .join("store/artifacts/blake3")
        .join(support::PLUGIN_ARTIFACT_HASH);
    assert!(artifact_dir.join("plugin.tar.zst").is_file());
    assert!(artifact_dir.join("meta.json").is_file());
}

#[test]
fn signature_is_rejected_before_tree_install() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "bad_signature.tar.zst", SourceClass::File)
        .expect_err("bad signature");

    assert!(
        matches!(
            error,
            StoreError::SignatureInvalid {
                fault: SignatureFault::BadSignature
            }
        ),
        "{error:?}"
    );
    assert!(
        !store
            .tree_path(fixture_hash(PLUGIN_TREE_HASH))
            .expect("tree path")
            .exists()
    );
    // Nothing under `store/artifacts` may be published for a rejected
    // signature; the old per-hash check was vacuous because the corrupt
    // archive has a different artifact hash.
    assert_eq!(
        std::fs::read_dir(root.path().join("store/artifacts"))
            .expect("artifacts")
            .count(),
        0
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("store/trees"))
            .expect("trees")
            .count(),
        0
    );
}

#[test]
fn unknown_signing_key_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);

    let error =
        install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect_err("no trust key");

    assert_eq!(error, StoreError::UnknownSigningKey);
}

#[test]
fn corrupted_plugin_toml_fails_signature() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "corrupt_plugin_toml.tar.zst", SourceClass::File)
        .expect_err("tampered manifest");

    assert!(
        matches!(
            error,
            StoreError::SignatureInvalid {
                fault: SignatureFault::BadSignature
            }
        ),
        "{error:?}"
    );
}

#[test]
fn local_core_claim_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error =
        install_file(&mut store, "local_core_claim.tar.zst", SourceClass::Local).expect_err("core");

    assert_eq!(
        error,
        StoreError::TierMismatch {
            id: String::from("com.example.core"),
            claimed: String::from("core"),
            source: "local",
        }
    );
}

#[test]
fn channel_source_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);

    let error =
        install_file(&mut store, "plugin.tar.zst", SourceClass::Channel).expect_err("channel");

    assert_eq!(error, StoreError::SourceNotAllowed { source: "channel" });
}

#[test]
fn allow_local_sources_false_rejects_before_generation_write() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), false);

    let error = install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect_err("denied");

    assert!(
        matches!(error, StoreError::SourceNotAllowed { source: "file" }),
        "{error:?}"
    );
    assert_eq!(store.current().expect("current"), None);
    assert_eq!(
        std::fs::read_dir(root.path().join("profiles/default/generations"))
            .expect("generations")
            .count(),
        0
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("store/trees"))
            .expect("trees")
            .count(),
        0
    );
}

#[test]
fn declarative_install_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "declarative.tar.zst", SourceClass::File)
        .expect_err("declarative");

    assert_eq!(
        error,
        StoreError::Unsupported {
            what: "entry.kind=declarative"
        }
    );
}

#[test]
fn static_rust_non_bundled_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "static_rust.tar.zst", SourceClass::Local)
        .expect_err("static-rust");

    assert_eq!(
        error,
        StoreError::Unsupported {
            what: "entry.kind=static-rust"
        }
    );
}

#[test]
fn duplicate_id_version_different_tree_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("first install");
    let error = install_file(
        &mut store,
        "plugin_rebuilt_different_tree.tar.zst",
        SourceClass::File,
    )
    .expect_err("different tree, same identity");

    assert_eq!(
        error,
        StoreError::DuplicateTreeIdentity {
            id: String::from("com.example.demo"),
            version: String::from("1.0.0"),
        }
    );
}

#[test]
fn identical_reinstall_is_idempotent() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let first = install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("first");
    let second = install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("second");

    assert_eq!(first, second);
    store
        .verify_tree(first.tree_hash)
        .expect("tree re-hashes after a repeated install");
}

#[test]
fn local_source_needs_allow_local_sources() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    install_file(&mut store, "plugin.tar.zst", SourceClass::Local)
        .expect("local source is allowed with the option");
}

#[test]
fn builtin_source_outside_inventory_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open_store(root.path(), BundleInventory::empty(), true);

    let error = install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin)
        .expect_err("not in bundle");

    assert_eq!(
        error,
        StoreError::TierMismatch {
            id: String::from("com.fastform.descriptor"),
            claimed: String::from("core"),
            source: "builtin",
        }
    );
}

#[test]
fn non_builtin_source_for_bundled_id_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = BundleInventory::new([(
        fastform_api::PluginId::new("com.example.demo").expect("plugin id"),
        BundleEntry {
            version: fastform_api::PrefixVersion::new(1, 0, 0),
            api_level: 1,
            tree_hash: fixture_hash(PLUGIN_TREE_HASH),
            artifact_hash: fixture_hash(support::PLUGIN_ARTIFACT_HASH),
        },
    )]);
    let mut store = store_with_dev_key_for(root.path(), bundle);

    let error = install_file(&mut store, "plugin.tar.zst", SourceClass::File)
        .expect_err("file source for a bundled id");

    assert_eq!(
        error,
        StoreError::TierMismatch {
            id: String::from("com.example.demo"),
            claimed: String::from("local"),
            source: "file",
        }
    );
}

fn store_with_dev_key_for(root: &Path, bundle: BundleInventory) -> fastform_store::Store {
    let store = open_store(root, bundle, true);
    seed_dev_key(root).expect("seed dev key");
    store
}

#[test]
fn descriptor_tree_is_installed_as_builtin() {
    let root = tempfile::tempdir().expect("tempdir");
    let bundle = BundleInventory::new([(
        fastform_api::PluginId::new("com.fastform.descriptor").expect("plugin id"),
        BundleEntry {
            version: fastform_api::PrefixVersion::new(0, 1, 0),
            api_level: 1,
            tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
            artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        },
    )]);
    let mut store = open_store(root.path(), bundle, true);

    let artifact = install_file(&mut store, "descriptor.tar.zst", SourceClass::Builtin)
        .expect("descriptor install");

    assert_eq!(artifact.tree_hash, fixture_hash(DESCRIPTOR_TREE_HASH));
    assert_eq!(artifact.source, SourceClass::Builtin);
    store
        .verify_tree(artifact.tree_hash)
        .expect("descriptor tree re-hashes");
}

#[test]
fn tree_hash_ignores_signature_file_bytes() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("plugin.toml"), b"schema = 1\n").expect("manifest");
    let exclude = SafeRelPath::parse("plugin.minisig").expect("safe path");

    std::fs::write(root.path().join("plugin.minisig"), b"first signature").expect("signature");
    let first = tree_hash(root.path(), Some(&exclude)).expect("first tree hash");

    std::fs::write(root.path().join("plugin.minisig"), b"a different signature")
        .expect("signature");
    let second = tree_hash(root.path(), Some(&exclude)).expect("second tree hash");

    assert_eq!(first, second);
    assert_ne!(
        first,
        tree_hash(root.path(), None).expect("tree hash with the signature included")
    );
}

#[test]
fn artifact_hash_is_raw_blake3_of_the_compressed_file() {
    let bytes = std::fs::read(fixture("plugin.tar.zst")).expect("fixture");
    assert_eq!(
        artifact_hash(&bytes),
        fixture_hash(support::PLUGIN_ARTIFACT_HASH)
    );
}

#[test]
fn missing_signature_file_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "missing_signature.tar.zst", SourceClass::File)
        .expect_err("signature file absent");

    assert_eq!(
        error,
        StoreError::SignatureInvalid {
            fault: SignatureFault::MissingSignature
        }
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("store/trees"))
            .expect("trees")
            .count(),
        0
    );
}

#[test]
fn missing_signature_declaration_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(
        &mut store,
        "missing_signature_declaration.tar.zst",
        SourceClass::File,
    )
    .expect_err("signature table absent");

    assert_eq!(
        error,
        StoreError::SignatureInvalid {
            fault: SignatureFault::MissingSignature
        }
    );
}

#[test]
fn malformed_signature_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "malformed_signature.tar.zst", SourceClass::File)
        .expect_err("garbage signature");

    assert_eq!(
        error,
        StoreError::SignatureInvalid {
            fault: SignatureFault::Malformed
        }
    );
}

#[test]
fn signing_key_mismatch_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "key_mismatch.tar.zst", SourceClass::File)
        .expect_err("signature key id does not match");

    assert_eq!(
        error,
        StoreError::SignatureInvalid {
            fault: SignatureFault::KeyMismatch
        }
    );
}

#[test]
fn corrupt_trust_key_is_ignored() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());
    std::fs::write(trust_key_path(root.path()), b"not a public key").expect("corrupt key");

    let error = install_file(&mut store, "plugin.tar.zst", SourceClass::File)
        .expect_err("corrupt trust key");

    assert_eq!(error, StoreError::UnknownSigningKey);
}

#[test]
fn trust_key_name_content_mismatch_is_ignored() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());
    std::fs::copy(fixture("other.pub"), trust_key_path(root.path())).expect("replace key");

    let error = install_file(&mut store, "plugin.tar.zst", SourceClass::File)
        .expect_err("file name does not match its content");

    assert_eq!(error, StoreError::UnknownSigningKey);
}

#[cfg(unix)]
#[test]
fn symlinked_trust_key_is_ignored() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());
    let key = trust_key_path(root.path());
    std::fs::remove_file(&key).expect("remove key");
    std::os::unix::fs::symlink(fixture("dev.pub"), &key).expect("symlink key");

    let error = install_file(&mut store, "plugin.tar.zst", SourceClass::File)
        .expect_err("symlinked trust key");

    assert_eq!(error, StoreError::UnknownSigningKey);
}

#[test]
fn non_bundled_core_kind_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(
        &mut store,
        "core_kind_non_bundled.tar.zst",
        SourceClass::File,
    )
    .expect_err("core kind outside the bundle");

    assert_eq!(
        error,
        StoreError::Unsupported {
            what: "entry.kind=core"
        }
    );
}

#[test]
fn unknown_entry_kind_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "unknown_kind.tar.zst", SourceClass::File)
        .expect_err("unknown kind");

    assert_eq!(error, StoreError::Unsupported { what: "entry.kind" });
}

#[test]
fn wasm_entry_without_path_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let error = install_file(&mut store, "wasm_without_path.tar.zst", SourceClass::File)
        .expect_err("wasm without a path");

    assert_eq!(
        error,
        StoreError::ManifestMismatch {
            field: "entry.path"
        }
    );
}

#[test]
fn reinstall_repairs_a_hash_valid_tree_with_a_garbage_signature() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    let artifact =
        install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("first install");
    let signature = store
        .tree_path(artifact.tree_hash)
        .expect("tree path")
        .join("plugin.minisig");
    std::fs::write(&signature, b"garbage signature").expect("corrupt signature");

    let reinstalled =
        install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("reinstall");

    assert_eq!(reinstalled, artifact);
    assert_eq!(
        std::fs::read(&signature).expect("signature"),
        std::fs::read(fixture("plugin.minisig")).expect("fixture signature"),
        "the hash-valid tree with a garbage signature must be replaced, not reused"
    );
    assert!(
        std::fs::read_dir(root.path().join("store/trash"))
            .expect("trash")
            .count()
            > 0,
        "the broken tree must be moved to trash"
    );
    store
        .verify_tree(artifact.tree_hash)
        .expect("tree still hashes to its address");
}

#[test]
fn duplicate_identity_conflict_publishes_nothing() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = store_with_dev_key(root.path());

    install_file(&mut store, "plugin.tar.zst", SourceClass::File).expect("first install");
    let error = install_file(
        &mut store,
        "plugin_rebuilt_different_tree.tar.zst",
        SourceClass::File,
    )
    .expect_err("conflicting identity");

    assert_eq!(
        error,
        StoreError::DuplicateTreeIdentity {
            id: String::from("com.example.demo"),
            version: String::from("1.0.0"),
        }
    );
    assert!(
        !store
            .tree_path(fixture_hash(REBUILT_TREE_HASH))
            .expect("tree path")
            .exists()
    );
    assert!(
        !root
            .path()
            .join("store/artifacts/blake3")
            .join(REBUILT_ARTIFACT_HASH)
            .exists()
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("store/trees/blake3"))
            .expect("trees")
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("store/artifacts/blake3"))
            .expect("artifacts")
            .count(),
        1
    );
    let cache = std::fs::read_to_string(root.path().join("store/identities.json"))
        .expect("identities cache");
    assert!(!cache.contains(REBUILT_TREE_HASH), "{cache}");
}
