//! Fresh-root layout, litter cleanup, pointer scanning and report mode
//! (`design/47 §2.1`, §2.4–2.5, §4.5, §4.9).

use std::path::Path;

use fastform_api::PluginId;
use fastform_store::{
    BundleInventory, GenerationId, GenerationManifest, Hash, OpenOptions, ProfileName, Reason,
    Store, StoreError, bytes_hash, target_set_hash,
};

fn profile(name: &str) -> ProfileName {
    ProfileName::new(name).expect("valid profile")
}

fn opts() -> OpenOptions {
    OpenOptions {
        allow_local_sources: true,
    }
}

fn open(root: &Path) -> Store {
    Store::open(root, profile("default"), BundleInventory::empty(), &opts()).expect("open store")
}

#[test]
fn open_creates_only_directories_and_cleans_litter() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(root.path().join("profiles/default/generations/.tmp-1-2-3"))
        .expect("litter generation");
    std::fs::create_dir_all(root.path().join("store/staging/old")).expect("litter staging");
    std::fs::create_dir_all(root.path().join("store/trash/old")).expect("litter trash");
    std::fs::write(
        root.path().join("profiles/default/current.tmp-9-1-1"),
        b"junk",
    )
    .expect("litter pointer");

    let store = open(root.path());

    assert!(root.path().join("store/trees").is_dir());
    assert!(root.path().join("store/artifacts").is_dir());
    assert!(root.path().join("store/staging").is_dir());
    assert!(root.path().join("store/trash").is_dir());
    assert!(
        !root
            .path()
            .join("profiles/default/generations/.tmp-1-2-3")
            .exists()
    );
    assert!(!root.path().join("store/staging/old").exists());
    assert!(!root.path().join("store/trash/old").exists());
    assert!(
        !root
            .path()
            .join("profiles/default/current.tmp-9-1-1")
            .exists()
    );
    assert!(!root.path().join("profiles/default/current").exists());
    assert!(!root.path().join("profiles/default/last-good").exists());
    assert!(
        !root
            .path()
            .join("profiles/default/state/boot.json")
            .exists()
    );
    assert!(root.path().join("data").is_dir());
    drop(store);
}

#[cfg(unix)]
#[test]
fn state_dirs_mode_0700() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().expect("tempdir");
    let store = open(root.path());

    for path in [
        root.path().join("profiles/default/state"),
        root.path().join("profiles/default/state/trust/keys"),
        root.path().join("profiles/default/state/broken"),
        root.path().join("data"),
    ] {
        let mode = std::fs::metadata(&path)
            .expect("dir metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "{}", path.display());
    }
    drop(store);
}

#[test]
fn historical_generation_loads() {
    let root = tempfile::tempdir().expect("tempdir");
    seed_generation(root.path(), 1);
    let store = open(root.path());

    let manifest = store
        .load_generation(GenerationId::new(1).expect("generation"))
        .expect("load generation");

    assert_eq!(manifest.r#gen.get(), 1);
    drop(store);
}

#[test]
fn data_dir_creates_plugin_directory() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open(root.path());
    let id = PluginId::new("com.example.a").expect("plugin id");

    let dir = store.data_dir(&id).expect("data dir");

    assert_eq!(dir, root.path().join("data").join("com.example.a"));
    assert!(dir.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir)
            .expect("data metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    drop(store);
}

#[cfg(unix)]
#[test]
fn symlinked_state_dir_is_rejected() {
    let root = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(root.path().join("profiles/default")).expect("profile dir");
    std::os::unix::fs::symlink(outside.path(), root.path().join("profiles/default/state"))
        .expect("symlink state");

    let result = Store::open(
        root.path(),
        profile("default"),
        BundleInventory::empty(),
        &opts(),
    );

    assert!(matches!(
        result,
        Err(StoreError::PathEscape { path: "layout" })
    ));
}

#[test]
fn open_cleans_writer_temp_names_everywhere() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = root.path().join("profiles/default/state");
    let generation = root.path().join("profiles/default/generations/000001");
    let store = root.path().join("store");
    std::fs::create_dir_all(&state).expect("state dir");
    std::fs::create_dir_all(&generation).expect("generation dir");
    std::fs::create_dir_all(store.join(".tmp-1-2-3")).expect("store litter");

    for path in [
        state.join(".boot.json.tmp-1-2-3"),
        state.join(".pending-change.json.tmp-1-2-3"),
        store.join(".gc.json.tmp-1-2-3"),
        generation.join(".generation.toml.tmp-1-2-3"),
    ] {
        std::fs::write(&path, b"partial").expect("temp file");
    }
    std::fs::write(state.join("boot.json"), b"{}").expect("real boot marker");
    std::fs::write(state.join("pending-change.json"), b"{}").expect("real journal");
    std::fs::write(store.join("gc.json"), b"{}").expect("real gc");

    let opened = open(root.path());

    for path in [
        state.join(".boot.json.tmp-1-2-3"),
        state.join(".pending-change.json.tmp-1-2-3"),
        store.join(".gc.json.tmp-1-2-3"),
        generation.join(".generation.toml.tmp-1-2-3"),
        store.join(".tmp-1-2-3"),
    ] {
        assert!(!path.exists(), "litter survived: {}", path.display());
    }
    assert!(state.join("boot.json").is_file());
    assert!(state.join("pending-change.json").is_file());
    assert!(store.join("gc.json").is_file());
    assert!(generation.is_dir());
    drop(opened);
}

#[cfg(unix)]
#[test]
fn preexisting_state_dirs_become_private() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().expect("tempdir");
    for path in [
        root.path().join("profiles/default/state"),
        root.path().join("data"),
    ] {
        std::fs::create_dir_all(&path).expect("dir");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("loosen mode");
    }

    let store = open(root.path());

    for path in [
        root.path().join("profiles/default/state"),
        root.path().join("data"),
    ] {
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "{}", path.display());
    }
    drop(store);
}

#[cfg(unix)]
#[test]
fn symlinked_lock_is_rejected_without_touching_outside() {
    let root = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("tempdir");
    let target = outside.path().join("lock-target");
    std::fs::write(&target, b"outside").expect("outside target");
    std::os::unix::fs::symlink(&target, root.path().join("store.lock")).expect("symlink lock");

    let result = Store::open(
        root.path(),
        profile("default"),
        BundleInventory::empty(),
        &opts(),
    );

    assert!(matches!(
        result,
        Err(StoreError::PathEscape { path: "store.lock" })
    ));
    assert_eq!(
        std::fs::read(&target).expect("outside survives"),
        b"outside"
    );

    let dangling_root = tempfile::tempdir().expect("tempdir");
    let missing = outside.path().join("never-created");
    std::os::unix::fs::symlink(&missing, dangling_root.path().join("store.lock"))
        .expect("dangling symlink");

    let result = Store::open(
        dangling_root.path(),
        profile("default"),
        BundleInventory::empty(),
        &opts(),
    );

    assert!(matches!(
        result,
        Err(StoreError::PathEscape { path: "store.lock" })
    ));
    assert!(!missing.exists(), "dangling target was created");
}

#[test]
fn open_for_report_writes_nothing() {
    let root = tempfile::tempdir().expect("tempdir");

    let store = Store::open_for_report(root.path(), profile("default")).expect("report mode");

    assert!(!root.path().join("profiles").exists());
    assert!(!root.path().join("store").exists());
    assert!(!root.path().join("store.lock").exists());
    assert!(!root.path().join("data").exists());
    assert!(!store.journal_corrupt());
    drop(store);
}

#[test]
fn open_for_report_does_not_create_data_dirs() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = Store::open_for_report(root.path(), profile("default")).expect("report mode");
    let id = PluginId::new("com.example.a").expect("plugin id");

    let dir = store.data_dir(&id).expect("path");

    assert!(!dir.exists());
    drop(store);
}

#[test]
fn corrupt_journal_is_flagged_and_left_untouched() {
    let root = tempfile::tempdir().expect("tempdir");
    let state = root.path().join("profiles/default/state");
    std::fs::create_dir_all(&state).expect("state dir");
    let journal = state.join("pending-change.json");
    std::fs::write(&journal, b"not json").expect("corrupt journal");

    let store = open(root.path());

    assert!(store.journal_corrupt());
    assert_eq!(
        std::fs::read(&journal).expect("journal survives"),
        b"not json"
    );
    drop(store);

    let report = Store::open_for_report(root.path(), profile("default")).expect("report mode");
    assert!(report.journal_corrupt());
}

#[test]
fn missing_journal_is_not_corrupt() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = open(root.path());
    assert!(!store.journal_corrupt());
}

fn seed_generation(root: &Path, value: u32) {
    let generation = GenerationId::new(value).expect("generation");
    let dir = root
        .join("profiles/default/generations")
        .join(generation.to_string());
    std::fs::create_dir_all(&dir).expect("generation dir");
    let config = b"[general]\n".to_vec();
    let lock = b"[lock]\n".to_vec();
    let manifest = GenerationManifest {
        gen_version: 1,
        r#gen: generation,
        parent_gen: None,
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api: 1,
        config_hash: Hash::from_bytes([1; 32]),
        lock_hash: Hash::from_bytes([2; 32]),
        config_bytes_hash: bytes_hash(&config),
        lock_bytes_hash: bytes_hash(&lock),
        quarantine_hash: Hash::from_bytes([3; 32]),
        target_set_hash: target_set_hash(&[]),
        reason: Reason::Boot,
        plugins: Vec::new(),
    };
    std::fs::write(
        dir.join("generation.toml"),
        manifest.to_toml().expect("generation toml"),
    )
    .expect("write generation.toml");
    std::fs::write(dir.join("config.toml"), config).expect("config");
    std::fs::write(dir.join("lock.toml"), lock).expect("lock");
}
