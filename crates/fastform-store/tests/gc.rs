//! Garbage collection: fresh keep-set, reachability, fail-closed truth,
//! tombstones and trash (`design/47 §7.1–7.5`).
//!
//! The fixtures build real generation manifests and cache entries through the
//! public API, then drive GC with a `FixedClock` so grace boundaries are
//! deterministic.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fastform_api::{PluginId, PrefixVersion};
use fastform_store::{
    BundleInventory, Clock, FixedClock, GcKind, GcOptions, GenerationId, GenerationManifest,
    GenerationPlugin, Hash, KeepReason, ManifestPlugin, OpenOptions, ProfileName, Reason,
    SourceClass, Store, StoreError, bytes_hash, target_set_hash,
};

const DAY: u64 = 86_400;
const GRACE: u64 = 7 * DAY;
const NOW: u64 = 1_000_000_000;

struct Fixture {
    root: tempfile::TempDir,
    store: Store,
    clock: Arc<FixedClock>,
}

impl Fixture {
    fn root(&self) -> &Path {
        self.root.path()
    }

    fn store_dir(&self) -> PathBuf {
        self.root().join("store")
    }

    fn profile(&self) -> &Path {
        self.store.profile_dir()
    }

    fn now(&self) -> u64 {
        self.clock.now_unix()
    }

    fn generation_path(&self, id: GenerationId) -> PathBuf {
        self.profile().join("generations").join(id.to_string())
    }

    fn tree_path(&self, hash: Hash) -> PathBuf {
        self.store.tree_path(hash).expect("tree path")
    }

    fn artifact_path(&self, hash: Hash) -> PathBuf {
        self.store_dir().join("artifacts/blake3").join(hex(hash))
    }
}

fn open() -> Fixture {
    let root = tempfile::tempdir().expect("tempdir");
    let clock = Arc::new(FixedClock::new(NOW));
    let store = Store::open_with_clock(
        root.path(),
        ProfileName::new("default").expect("profile"),
        BundleInventory::empty(),
        &OpenOptions {
            allow_local_sources: true,
        },
        clock.clone(),
    )
    .expect("open store");
    Fixture { root, store, clock }
}

fn generation(value: u32) -> GenerationId {
    GenerationId::new(value).expect("generation")
}

fn hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}

fn hex(hash: Hash) -> String {
    hash.to_string()["blake3:".len()..].to_owned()
}

fn tree_of(id: GenerationId) -> Hash {
    hash(u8::try_from(id.get()).expect("small fixture"))
}

fn artifact_of(id: GenerationId) -> Hash {
    hash(100 + u8::try_from(id.get()).expect("small fixture"))
}

fn manifest_plugin(tree: Hash, artifact: Hash, enabled: bool) -> ManifestPlugin {
    ManifestPlugin {
        id: PluginId::new("com.example.a").expect("plugin id"),
        version: PrefixVersion::new(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required: false,
        enabled,
        api_level: 1,
        artifact_hash: artifact,
        tree_hash: tree,
        interfaces: Vec::new(),
        capabilities: Vec::new(),
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(99),
        signature_key_id: None,
        signature_hash: None,
    }
}

fn seed_generation(fixture: &Fixture, id: GenerationId, tree: Hash, artifact: Hash, enabled: bool) {
    let plugins = vec![manifest_plugin(tree, artifact, enabled)];
    let target: Vec<GenerationPlugin> = plugins.iter().map(GenerationPlugin::from).collect();
    let manifest = GenerationManifest {
        gen_version: 1,
        r#gen: id,
        parent_gen: None,
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api: 1,
        config_hash: hash(1),
        lock_hash: hash(2),
        config_bytes_hash: bytes_hash(b"config"),
        lock_bytes_hash: bytes_hash(b"lock"),
        quarantine_hash: hash(3),
        target_set_hash: target_set_hash(&target),
        reason: Reason::Boot,
        plugins,
    };
    let dir = fixture.generation_path(id);
    std::fs::create_dir_all(&dir).expect("generation dir");
    std::fs::write(
        dir.join("generation.toml"),
        manifest.to_toml().expect("generation toml"),
    )
    .expect("generation.toml");
    std::fs::write(dir.join("config.toml"), b"config").expect("config");
    std::fs::write(dir.join("lock.toml"), b"lock").expect("lock");
}

fn seed_tree(fixture: &Fixture, tree: Hash) {
    let dir = fixture.tree_path(tree);
    std::fs::create_dir_all(&dir).expect("tree dir");
    std::fs::write(dir.join("plugin.toml"), b"tree").expect("tree file");
}

fn seed_artifact(fixture: &Fixture, artifact: Hash, tree: Hash) {
    let dir = fixture.artifact_path(artifact);
    std::fs::create_dir_all(&dir).expect("artifact dir");
    std::fs::write(dir.join("plugin.tar.zst"), b"artifact").expect("artifact file");
    let meta = serde_json::json!({
        "tree_hash": tree.to_string(),
        "size_bytes": 8,
        "source": "file",
    });
    std::fs::write(
        dir.join("meta.json"),
        serde_json::to_vec(&meta).expect("meta json"),
    )
    .expect("meta.json");
}

fn write_pointer(fixture: &Fixture, name: &str, id: GenerationId) {
    std::fs::write(fixture.profile().join(name), format!("{id}\n")).expect("pointer");
}

fn make_current(fixture: &Fixture, id: GenerationId) {
    write_pointer(fixture, "current", id);
}

fn make_last_good(fixture: &Fixture, id: GenerationId) {
    write_pointer(fixture, "last-good", id);
}

fn store_with_generations(count: u32) -> Fixture {
    let fixture = open();
    for value in 1..=count {
        let id = generation(value);
        seed_generation(&fixture, id, tree_of(id), artifact_of(id), true);
        seed_tree(&fixture, tree_of(id));
        seed_artifact(&fixture, artifact_of(id), tree_of(id));
    }
    make_current(&fixture, generation(count));
    // The first generation is the baseline last-good; later ones are
    // uncommitted history.
    make_last_good(&fixture, generation(1));
    fixture
}

fn write_gc_file(fixture: &Fixture, entries: &[(&str, String, u64)]) {
    let pending: Vec<serde_json::Value> = entries
        .iter()
        .map(|(kind, key, marked_at_unix)| {
            serde_json::json!({
                "kind": kind,
                "key": key,
                "marked_at_unix": marked_at_unix,
            })
        })
        .collect();
    let value = serde_json::json!({
        "gc_version": 1,
        "pending": pending,
    });
    std::fs::write(
        fixture.store_dir().join("gc.json"),
        serde_json::to_vec(&value).expect("gc json"),
    )
    .expect("gc.json");
}

fn write_boot_marker(
    fixture: &Fixture,
    version: u32,
    last_good: Option<GenerationId>,
    trial: Option<GenerationId>,
) {
    let trial = trial.map(|target| {
        serde_json::json!({
            "target_gen": target.get(),
            "attempt": 0,
            "max_attempts": 2,
            "started_at_unix": NOW,
            "cause": "boot",
            "boot_nonce": 1,
        })
    });
    let marker = serde_json::json!({
        "boot_version": version,
        "trial": trial,
        "last_good": last_good.map(GenerationId::get),
        "safe_mode": null,
        "last_failure": null,
    });
    std::fs::write(
        fixture.profile().join("state/boot.json"),
        serde_json::to_vec(&marker).expect("marker json"),
    )
    .expect("boot.json");
}

fn gc_options() -> GcOptions {
    GcOptions {
        artifact_grace_secs: GRACE,
        keep_recent: 5,
    }
}

fn limited_options(keep_recent: usize) -> GcOptions {
    GcOptions {
        artifact_grace_secs: GRACE,
        keep_recent,
    }
}

fn names(dir: &Path) -> BTreeSet<String> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(error) => panic!("read {}: {error}", dir.display()),
    }
}

fn generation_names(fixture: &Fixture) -> BTreeSet<String> {
    names(&fixture.profile().join("generations"))
}

fn tree_names(fixture: &Fixture) -> BTreeSet<String> {
    names(&fixture.store_dir().join("trees/blake3"))
}

fn artifact_names(fixture: &Fixture) -> BTreeSet<String> {
    names(&fixture.store_dir().join("artifacts/blake3"))
}

fn assert_nothing_removed(report: &fastform_store::GcReport) {
    assert_eq!(report.removed_generations, Vec::new());
    assert_eq!(report.removed_trees, Vec::new());
    assert_eq!(report.removed_artifacts, Vec::new());
}

fn pending_has(report: &fastform_store::GcReport, kind: GcKind, key: &str) -> bool {
    report
        .pending
        .iter()
        .any(|entry| entry.kind == kind && entry.key == key)
}

fn corrupt(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("corrupt file");
}

#[test]
fn default_options_match_the_contract() {
    let options = GcOptions::default();
    assert_eq!(options.artifact_grace_secs, GRACE);
    assert_eq!(options.keep_recent, 5);
}

#[test]
fn gc_never_removes_last_good_or_its_tree() {
    let mut fixture = store_with_generations(6);
    let last_good = generation(2);
    make_last_good(&fixture, last_good);

    let report = fixture.store.gc(&gc_options()).expect("gc");

    assert!(fixture.generation_path(last_good).exists());
    assert!(fixture.tree_path(tree_of(last_good)).exists());
    assert!(
        report
            .kept
            .iter()
            .any(|entry| entry.kind == GcKind::Generation
                && entry.key == last_good.to_string()
                && entry.reason == KeepReason::LastGood)
    );
}

#[test]
fn last_good_survives_even_outside_recent() {
    let mut fixture = store_with_generations(6);
    let last_good = generation(1);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(fixture.generation_path(last_good).exists());
    assert!(fixture.tree_path(tree_of(last_good)).exists());
    assert!(!report.removed_generations.contains(&last_good));
    assert!(!pending_has(
        &report,
        GcKind::Tree,
        &hex(tree_of(last_good))
    ));
    assert!(report.removed_generations.contains(&generation(2)));
    assert!(pending_has(
        &report,
        GcKind::Tree,
        &hex(tree_of(generation(2)))
    ));
}

#[test]
fn gc_promoted_generation_survives_stale_tombstone() {
    let mut fixture = store_with_generations(3);
    make_current(&fixture, generation(3));
    make_last_good(&fixture, generation(1));
    // A tombstone written when generation 3 was outside the fresh keep-set.
    write_gc_file(
        &fixture,
        &[
            ("generation", generation(3).to_string(), NOW - 30 * DAY),
            ("tree", hex(tree_of(generation(3))), NOW - 30 * DAY),
            ("artifact", hex(artifact_of(generation(3))), NOW - 30 * DAY),
        ],
    );

    let report = fixture.store.gc(&limited_options(0)).expect("gc");

    assert!(fixture.generation_path(generation(3)).exists());
    assert!(!report.removed_generations.contains(&generation(3)));
    assert!(fixture.tree_path(tree_of(generation(3))).exists());
    assert!(fixture.artifact_path(artifact_of(generation(3))).exists());
    assert!(!report.removed_trees.contains(&tree_of(generation(3))));
    assert!(
        !report
            .removed_artifacts
            .contains(&artifact_of(generation(3)))
    );
}

#[test]
fn pinned_generation_is_kept() {
    let mut fixture = store_with_generations(4);
    std::fs::write(fixture.profile().join("state/pins.json"), b"[2]").expect("pins");

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(fixture.generation_path(generation(2)).exists());
    assert!(
        report
            .kept
            .iter()
            .any(|entry| entry.key == generation(2).to_string()
                && entry.reason == KeepReason::Pinned)
    );
    assert!(fixture.tree_path(tree_of(generation(2))).exists());
    assert!(report.removed_generations.contains(&generation(3)));
}

#[test]
fn corrupt_pins_aborts_gc() {
    let mut fixture = store_with_generations(4);
    corrupt(&fixture.profile().join("state/pins.json"), b"{not json");
    let generations = generation_names(&fixture);
    let trees = tree_names(&fixture);
    let artifacts = artifact_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert_ne!(report.errors, Vec::new());
    assert_eq!(report.removed_generations, Vec::new());
    assert_eq!(report.removed_trees, Vec::new());
    assert_eq!(report.removed_artifacts, Vec::new());
    assert_eq!(generation_names(&fixture), generations);
    assert_eq!(tree_names(&fixture), trees);
    assert_eq!(artifact_names(&fixture), artifacts);
}

#[test]
fn unreadable_keep_generation_preserves_trees() {
    let mut fixture = store_with_generations(6);
    corrupt(
        &fixture
            .generation_path(generation(1))
            .join("generation.toml"),
        b"not toml",
    );
    let trees = tree_names(&fixture);
    let artifacts = artifact_names(&fixture);

    let error = fixture.store.gc(&gc_options()).expect_err("gc incomplete");

    assert!(
        matches!(error, StoreError::GcIncomplete { .. }),
        "{error:?}"
    );
    assert_eq!(tree_names(&fixture), trees);
    assert_eq!(artifact_names(&fixture), artifacts);
}

#[test]
fn gc_grace_boundaries() {
    let mut fixture = store_with_generations(2);
    let unreachable_tree = hash(200);
    let unreachable_artifact = hash(201);
    seed_tree(&fixture, unreachable_tree);
    seed_artifact(&fixture, unreachable_artifact, unreachable_tree);
    // Exactly at the boundary: elapsed == grace is not yet enough.
    write_gc_file(
        &fixture,
        &[("artifact", hex(unreachable_artifact), fixture.now() - GRACE)],
    );

    let first = fixture.store.gc(&gc_options()).expect("first gc");
    assert_eq!(first.removed_artifacts, Vec::new());
    assert!(pending_has(
        &first,
        GcKind::Artifact,
        &hex(unreachable_artifact)
    ));

    fixture.clock.advance(GRACE);
    let second = fixture.store.gc(&gc_options()).expect("second gc");
    assert!(second.removed_artifacts.contains(&unreachable_artifact));
    assert!(!fixture.artifact_path(unreachable_artifact).exists());
}

#[test]
fn gc_clock_back_no_early_delete() {
    let mut fixture = store_with_generations(2);
    let unreachable_tree = hash(210);
    let unreachable_artifact = hash(211);
    seed_tree(&fixture, unreachable_tree);
    seed_artifact(&fixture, unreachable_artifact, unreachable_tree);
    write_gc_file(
        &fixture,
        &[("artifact", hex(unreachable_artifact), fixture.now() + DAY)],
    );

    let report = fixture.store.gc(&gc_options()).expect("gc");

    assert_eq!(report.removed_artifacts, Vec::new());
    assert!(pending_has(
        &report,
        GcKind::Artifact,
        &hex(unreachable_artifact)
    ));
    assert!(fixture.artifact_path(unreachable_artifact).exists());
}

#[test]
fn gc_never_touches_plugin_data() {
    let mut fixture = store_with_generations(2);
    let plugin = PluginId::new("com.example.a").expect("plugin id");
    let data = fixture.store.data_dir(&plugin).expect("data dir");
    std::fs::write(data.join("blob.bin"), b"data").expect("data file");

    fixture.store.gc(&gc_options()).expect("gc");

    assert!(data.join("blob.bin").exists());
    assert!(fixture.root().join("data").join(plugin.as_str()).exists());
}

#[test]
fn gc_while_open_does_not_self_block() {
    let mut fixture = store_with_generations(3);
    fixture
        .store
        .gc(&gc_options())
        .expect("gc on the same store");
}

#[test]
fn gc_removes_unreachable_generation_then_caches_after_grace() {
    let mut fixture = store_with_generations(4);

    let first = fixture.store.gc(&limited_options(1)).expect("first gc");
    assert_eq!(
        first.removed_generations,
        vec![generation(2), generation(3)]
    );
    assert!(!fixture.generation_path(generation(2)).exists());
    assert!(pending_has(
        &first,
        GcKind::Tree,
        &hex(tree_of(generation(2)))
    ));
    assert!(pending_has(
        &first,
        GcKind::Artifact,
        &hex(artifact_of(generation(2)))
    ));
    assert_eq!(first.removed_trees, Vec::new());
    assert_eq!(first.removed_artifacts, Vec::new());

    fixture.clock.advance(GRACE + 1);
    let second = fixture.store.gc(&limited_options(1)).expect("second gc");
    assert!(second.removed_trees.contains(&tree_of(generation(2))));
    assert!(second.removed_trees.contains(&tree_of(generation(3))));
    assert!(
        second
            .removed_artifacts
            .contains(&artifact_of(generation(2)))
    );
    assert!(second.freed_bytes > 0);
}

#[test]
fn corrupt_gc_file_aborts_gc() {
    let mut fixture = store_with_generations(4);
    corrupt(&fixture.store_dir().join("gc.json"), b"{not json");
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.gc_file_corrupt")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn gc_file_bad_version_aborts_gc() {
    let mut fixture = store_with_generations(4);
    corrupt(
        &fixture.store_dir().join("gc.json"),
        br#"{"gc_version":2,"pending":[]}"#,
    );
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.gc_file_corrupt")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn gc_file_unknown_key_aborts_gc() {
    for file in [
        &br#"{"gc_version":1,"pending":[{"kind":"bogus","key":"x","marked_at_unix":0}]}"#[..],
        &br#"{"gc_version":1,"pending":[{"kind":"tree","key":"not-hex","marked_at_unix":0}]}"#[..],
    ] {
        let mut fixture = store_with_generations(4);
        corrupt(&fixture.store_dir().join("gc.json"), file);
        let generations = generation_names(&fixture);

        let report = fixture.store.gc(&limited_options(1)).expect("gc");

        assert!(
            report
                .errors
                .iter()
                .any(|error| error.code == "gc.gc_file_corrupt")
        );
        assert_nothing_removed(&report);
        assert_eq!(generation_names(&fixture), generations);
    }
}

#[test]
fn corrupt_identities_aborts_gc() {
    let mut fixture = store_with_generations(4);
    corrupt(&fixture.store_dir().join("identities.json"), b"{not json");
    let generations = generation_names(&fixture);
    let trees = tree_names(&fixture);
    let artifacts = artifact_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.identities_corrupt")
    );
    assert_eq!(report.removed_generations, Vec::new());
    assert_eq!(report.removed_trees, Vec::new());
    assert_eq!(report.removed_artifacts, Vec::new());
    assert_eq!(generation_names(&fixture), generations);
    assert_eq!(tree_names(&fixture), trees);
    assert_eq!(artifact_names(&fixture), artifacts);
}

#[test]
fn corrupt_meta_marks_artifact_unreachable_but_keeps_grace() {
    let mut fixture = store_with_generations(2);
    let unreachable_tree = hash(220);
    let unreachable_artifact = hash(221);
    seed_tree(&fixture, unreachable_tree);
    seed_artifact(&fixture, unreachable_artifact, unreachable_tree);
    corrupt(
        &fixture
            .artifact_path(unreachable_artifact)
            .join("meta.json"),
        b"{not json",
    );

    let report = fixture.store.gc(&gc_options()).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.meta_corrupt")
    );
    assert_eq!(report.removed_artifacts, Vec::new());
    assert!(pending_has(
        &report,
        GcKind::Artifact,
        &hex(unreachable_artifact)
    ));
    assert!(fixture.artifact_path(unreachable_artifact).exists());
}

#[test]
fn corrupt_quarantine_is_reported_and_does_not_block_truth() {
    let mut fixture = store_with_generations(4);
    corrupt(
        &fixture.profile().join("state/quarantine.json"),
        b"{not json",
    );
    let quarantined =
        std::fs::read(fixture.profile().join("state/quarantine.json")).expect("quarantine");

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.quarantine_corrupt")
    );
    assert!(report.removed_generations.contains(&generation(2)));
    assert_eq!(
        std::fs::read(fixture.profile().join("state/quarantine.json")).expect("quarantine"),
        quarantined
    );
}

#[test]
fn corrupt_boot_marker_aborts_deletions() {
    let mut fixture = store_with_generations(4);
    corrupt(&fixture.profile().join("state/boot.json"), b"{not json");
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.marker_corrupt")
    );
    assert_eq!(report.removed_generations, Vec::new());
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn artifact_reachable_through_meta_tree_is_kept() {
    let mut fixture = store_with_generations(2);
    let reachable_tree = tree_of(generation(2));
    let shared_artifact = hash(230);
    seed_artifact(&fixture, shared_artifact, reachable_tree);
    write_gc_file(
        &fixture,
        &[("artifact", hex(shared_artifact), NOW - 30 * DAY)],
    );

    let report = fixture.store.gc(&gc_options()).expect("gc");

    assert!(!report.removed_artifacts.contains(&shared_artifact));
    assert!(!pending_has(
        &report,
        GcKind::Artifact,
        &hex(shared_artifact)
    ));
    assert!(fixture.artifact_path(shared_artifact).exists());
}

#[test]
fn disabled_plugin_tree_is_reachable() {
    let mut fixture = open();
    let id = generation(1);
    seed_generation(&fixture, id, tree_of(id), artifact_of(id), false);
    seed_tree(&fixture, tree_of(id));
    seed_artifact(&fixture, artifact_of(id), tree_of(id));
    make_current(&fixture, id);
    make_last_good(&fixture, id);
    write_gc_file(&fixture, &[("tree", hex(tree_of(id)), NOW - 30 * DAY)]);

    let report = fixture.store.gc(&gc_options()).expect("gc");

    assert!(!pending_has(&report, GcKind::Tree, &hex(tree_of(id))));
    assert!(fixture.tree_path(tree_of(id)).exists());
}

#[test]
fn unreadable_current_generation_aborts_gc() {
    for content in [&b"not toml"[..], &b"gen_version = 2\n"[..]] {
        let mut fixture = store_with_generations(4);
        corrupt(
            &fixture
                .generation_path(generation(4))
                .join("generation.toml"),
            content,
        );
        let generations = generation_names(&fixture);
        let trees = tree_names(&fixture);
        let artifacts = artifact_names(&fixture);

        let error = fixture
            .store
            .gc(&limited_options(1))
            .expect_err("gc incomplete");

        assert!(
            matches!(error, StoreError::GcIncomplete { .. }),
            "{error:?}"
        );
        assert_eq!(generation_names(&fixture), generations);
        assert_eq!(tree_names(&fixture), trees);
        assert_eq!(artifact_names(&fixture), artifacts);
    }
}

#[test]
fn corrupt_current_pointer_aborts_gc() {
    let mut fixture = store_with_generations(4);
    corrupt(&fixture.profile().join("current"), b"nope\n");
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.pointer_corrupt")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn corrupt_last_good_pointer_aborts_gc() {
    let mut fixture = store_with_generations(4);
    corrupt(&fixture.profile().join("last-good"), b"nope\n");
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.pointer_corrupt")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn boot_marker_too_new_aborts_gc() {
    let mut fixture = store_with_generations(4);
    write_boot_marker(&fixture, 2, Some(generation(1)), None);
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.marker_too_new")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn unreadable_trial_target_aborts_gc() {
    let mut fixture = store_with_generations(4);
    write_boot_marker(&fixture, 1, Some(generation(1)), Some(generation(3)));
    corrupt(
        &fixture
            .generation_path(generation(3))
            .join("generation.toml"),
        b"not toml",
    );
    let generations = generation_names(&fixture);

    let error = fixture
        .store
        .gc(&limited_options(1))
        .expect_err("gc incomplete");

    assert!(
        matches!(error, StoreError::GcIncomplete { .. }),
        "{error:?}"
    );
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn unreadable_pin_target_aborts_gc() {
    let mut fixture = store_with_generations(4);
    std::fs::write(fixture.profile().join("state/pins.json"), b"[2]").expect("pins");
    corrupt(
        &fixture
            .generation_path(generation(2))
            .join("generation.toml"),
        b"not toml",
    );
    let generations = generation_names(&fixture);

    let error = fixture
        .store
        .gc(&limited_options(1))
        .expect_err("gc incomplete");

    assert!(
        matches!(error, StoreError::GcIncomplete { .. }),
        "{error:?}"
    );
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn trash_failure_aborts_deletions() {
    let mut fixture = store_with_generations(4);
    let trash = fixture.store_dir().join("trash");
    std::fs::remove_dir(&trash).expect("remove trash");
    std::fs::write(&trash, b"not a directory").expect("trash file");
    let generations = generation_names(&fixture);
    let trees = tree_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.remove_failed")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
    assert_eq!(tree_names(&fixture), trees);
}

#[test]
fn publish_write_failure_aborts_deletions() {
    let mut fixture = store_with_generations(4);
    std::fs::remove_dir_all(fixture.store_dir()).expect("remove cache");
    let generations = generation_names(&fixture);

    let report = fixture.store.gc(&limited_options(1)).expect("gc");

    assert!(
        report
            .errors
            .iter()
            .any(|error| error.code == "gc.write_failed")
    );
    assert_nothing_removed(&report);
    assert_eq!(generation_names(&fixture), generations);
}

#[test]
fn read_only_store_refuses_gc() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let _store = Store::open(
            root.path(),
            ProfileName::new("default").expect("profile"),
            BundleInventory::empty(),
            &OpenOptions {
                allow_local_sources: true,
            },
        )
        .expect("open store");
    }
    let mut store =
        Store::open_for_report(root.path(), ProfileName::new("default").expect("profile"))
            .expect("report store");

    let error = store.gc(&gc_options()).expect_err("read-only");

    assert!(
        matches!(error, StoreError::Unsupported { what: "read_only" }),
        "{error:?}"
    );
}

#[test]
fn gc_corrupt_truth_files_fail_closed() {
    for case in 0..4 {
        let mut fixture = store_with_generations(4);
        match case {
            0 => corrupt(&fixture.store_dir().join("gc.json"), b"{not json"),
            1 => corrupt(&fixture.store_dir().join("identities.json"), b"{not json"),
            2 => {
                let tree = hash(240);
                let artifact = hash(241);
                seed_tree(&fixture, tree);
                seed_artifact(&fixture, artifact, tree);
                corrupt(
                    &fixture.artifact_path(artifact).join("meta.json"),
                    b"{not json",
                );
            }
            _ => corrupt(
                &fixture.profile().join("state/quarantine.json"),
                b"{not json",
            ),
        }
        let trees = tree_names(&fixture);
        let artifacts = artifact_names(&fixture);

        let report = fixture.store.gc(&limited_options(1)).expect("gc");

        assert_ne!(report.errors, Vec::new(), "case {case}");
        assert_eq!(report.removed_trees, Vec::new(), "case {case}");
        assert_eq!(report.removed_artifacts, Vec::new(), "case {case}");
        assert_eq!(tree_names(&fixture), trees, "case {case}");
        assert_eq!(artifact_names(&fixture), artifacts, "case {case}");
    }
}

#[test]
fn gc_keep_never_below_last_good() {
    let mut fixture = store_with_generations(6);
    make_last_good(&fixture, generation(1));

    let report = fixture.store.gc(&limited_options(0)).expect("gc");

    assert!(
        report
            .kept
            .iter()
            .any(|entry| entry.kind == GcKind::Generation
                && entry.key == generation(1).to_string()
                && entry.reason == KeepReason::LastGood)
    );
    assert!(fixture.generation_path(generation(1)).exists());
    assert!(fixture.tree_path(tree_of(generation(1))).exists());
}
