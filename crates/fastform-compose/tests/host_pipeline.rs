//! Host modes `design/47 §8.2–8.4`: `--frozen`, the safe preset slice and the
//! lock-only boundary.
//!
//! M3 ships no host application (that lands in M4), so this file is the
//! executable host contract the future host must satisfy. It exercises the
//! real `fastform-compose` config and lock types; the store never sees a preset
//! and never writes `lock.toml` (the store-side proof is
//! `fastform-conformance/tests/host_adapter.rs::boot_never_writes_lock`).

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;

use fastform_compose::{Lock, ResolvedConfig, config_hash_string, resolve_config};

/// The positive config example; its profile uses the implicit `full` preset.
const CONFIG: &str = include_str!("../../../contracts/examples/v1/config/minimal.toml");

/// A different but canonical `blake3:` digest used to build a stale lock.
const OTHER_HASH: &str = "blake3:0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Default,
    Frozen,
}

const fn frozen() -> Mode {
    Mode::Frozen
}

/// The host-side failure vocabulary of `design/47 §8.1–8.4`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum HostError {
    /// `lock.toml` is absent.
    LockMissing,
    /// The lock was built for a different config; `fastform lock` is the fix.
    LockStale { expected: String, actual: String },
    /// `--frozen`: the set that would be activated differs from the lock.
    FrozenMismatch { expected: String, actual: String },
    /// The mode is not implemented in M3.
    Unsupported { what: &'static str },
}

/// The minimal spec the host would hand to the store.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HostSpec {
    config_hash: String,
    /// Opaque lock identity of the stand-in host, not the §8.4 semantic hash
    /// (there is no lock writer in M3, `design/47 §8.5`).
    lock_token: String,
    plugins: usize,
}

fn lock_token(lock: &Lock) -> String {
    let text = lock.to_toml().expect("lock serializes");
    format!("blake3:{}", blake3::hash(text.as_bytes()).to_hex())
}

/// A fixture host: real config/lock types, a real lock file, and a recorded
/// hand-off to the store.
#[derive(Debug)]
struct Pipeline {
    root: tempfile::TempDir,
    resolved: ResolvedConfig,
    lock: Lock,
    spec_built: Cell<bool>,
    store_boots: Cell<u32>,
}

impl Pipeline {
    fn new(config_text: &str, lock: Lock) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let resolved = resolve_config(config_text).expect("config example resolves");
        fs::write(root.path().join("config.toml"), config_text).expect("config file");
        write_lock(&root, &lock);
        Self {
            root,
            resolved,
            lock,
            spec_built: Cell::new(false),
            store_boots: Cell::new(0),
        }
    }

    fn lock_path(&self) -> PathBuf {
        self.root.path().join("lock.toml")
    }

    /// Expands the preset and builds the spec (§8.1, §8.2).
    fn resolve(&self) -> Result<HostSpec, HostError> {
        if self.resolved.profile.preset != "full" {
            return Err(HostError::Unsupported { what: "preset" });
        }
        if !self.lock_path().is_file() {
            return Err(HostError::LockMissing);
        }
        self.spec_built.set(true);
        Ok(HostSpec {
            config_hash: config_hash_string(&self.resolved),
            lock_token: lock_token(&self.lock),
            plugins: self.resolved.plugins.len(),
        })
    }

    /// Checks the mode, then hands the spec to the store.
    fn boot(&self, mode: Mode) -> Result<HostSpec, HostError> {
        if !self.lock_path().is_file() {
            return Err(HostError::LockMissing);
        }
        let expected = config_hash_string(&self.resolved);
        if self.lock.config_hash != expected {
            let actual = self.lock.config_hash.clone();
            return Err(match mode {
                Mode::Frozen => HostError::FrozenMismatch { expected, actual },
                Mode::Default => HostError::LockStale { expected, actual },
            });
        }
        let spec = self.resolve()?;
        self.store_boots.set(self.store_boots.get() + 1);
        // The store writes its own state and generation snapshots; the host
        // never writes `lock.toml` during boot.
        fs::write(self.root.path().join("store-boot.marker"), b"booted").expect("boot marker");
        Ok(spec)
    }

    fn boot_reached_store(&self) -> bool {
        self.store_boots.get() > 0
    }

    fn spec_built(&self) -> Option<HostSpec> {
        self.spec_built.get().then(|| HostSpec {
            config_hash: config_hash_string(&self.resolved),
            lock_token: lock_token(&self.lock),
            plugins: self.resolved.plugins.len(),
        })
    }
}

fn write_lock(root: &tempfile::TempDir, lock: &Lock) {
    let text = lock.to_toml().expect("lock serializes");
    fs::write(root.path().join("lock.toml"), text).expect("lock file");
}

fn fixture_pipeline() -> Pipeline {
    let resolved = resolve_config(CONFIG).expect("config example resolves");
    let mut lock = Lock::fixture();
    lock.config_hash = config_hash_string(&resolved);
    Pipeline::new(CONFIG, lock)
}

fn fixture_pipeline_with_stale_lock() -> Pipeline {
    let mut pipeline = fixture_pipeline();
    OTHER_HASH.clone_into(&mut pipeline.lock.config_hash);
    write_lock(&pipeline.root, &pipeline.lock);
    pipeline
}

fn fixture_with_preset(preset: &str) -> Pipeline {
    let needle = "[profile]\nname = \"default\"";
    let replacement = format!("[profile]\nname = \"default\"\npreset = \"{preset}\"");
    let config = CONFIG.replace(needle, &replacement);
    assert_ne!(config, CONFIG, "fixture profile anchor");
    let resolved = resolve_config(&config).expect("config with preset resolves");
    let mut lock = Lock::fixture();
    lock.config_hash = config_hash_string(&resolved);
    Pipeline::new(&config, lock)
}

#[test]
fn frozen_mismatch_fails_before_boot() {
    let pipeline = fixture_pipeline_with_stale_lock();
    assert!(matches!(
        pipeline.boot(frozen()),
        Err(HostError::FrozenMismatch { .. })
    ));
    assert!(!pipeline.boot_reached_store());
    assert!(pipeline.spec_built().is_none());
}

#[test]
fn stale_lock_without_frozen_reports_lock_stale() {
    let pipeline = fixture_pipeline_with_stale_lock();
    assert!(matches!(
        pipeline.boot(Mode::Default),
        Err(HostError::LockStale { .. })
    ));
    assert!(!pipeline.boot_reached_store());
    assert!(pipeline.spec_built().is_none());
}

#[test]
fn frozen_with_matching_lock_boots() {
    let pipeline = fixture_pipeline();
    let spec = pipeline.boot(frozen()).expect("frozen boot");
    assert!(pipeline.boot_reached_store());
    assert_eq!(pipeline.spec_built(), Some(spec.clone()));
    assert_eq!(spec.config_hash, config_hash_string(&pipeline.resolved));
    assert_ne!(spec.lock_token, "");
}

#[test]
fn boot_never_writes_lock() {
    let pipeline = fixture_pipeline();
    let before = fs::read(pipeline.lock_path()).expect("lock exists");
    pipeline.boot(Mode::Default).expect("boot");
    assert!(pipeline.boot_reached_store());
    assert_eq!(fs::read(pipeline.lock_path()).expect("lock exists"), before);
}

#[test]
fn boot_without_lock_is_lock_missing() {
    let pipeline = fixture_pipeline();
    fs::remove_file(pipeline.lock_path()).expect("remove lock");
    assert_eq!(pipeline.boot(frozen()), Err(HostError::LockMissing));
    assert!(!pipeline.boot_reached_store());
}

#[test]
fn non_full_preset_rejected() {
    let pipeline = fixture_with_preset("minimal");
    assert_eq!(
        pipeline.resolve(),
        Err(HostError::Unsupported { what: "preset" })
    );
    assert!(pipeline.spec_built().is_none());
    assert_eq!(
        pipeline.boot(Mode::Default),
        Err(HostError::Unsupported { what: "preset" })
    );
    assert!(!pipeline.boot_reached_store());
}
