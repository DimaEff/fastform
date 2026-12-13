//! The store root, its layout, the single-writer lock and report mode
//! (`design/47 §1.3`, §2.4–2.5).
//!
//! `open` creates only the directories of §2.5, takes the exclusive
//! `store.lock`, and then removes crash litter. `open_for_report` takes no
//! lock and writes nothing.

use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fastform_api::PluginId;

use crate::bundle::BundleInventory;
use crate::clock::{Clock, SystemClock};
use crate::data::{self, create_dir_mode, read_bounded};
use crate::error::{StoreError, StoreWarning};
use crate::id::{GenerationId, ProfileName};
use crate::journal;
use crate::limits::{MAX_CONFIG_TOML_BYTES, MAX_GENERATION_TOML_BYTES, MAX_LOCK_TOML_BYTES};
use crate::manifest::{GenerationManifest, parse_generation_toml, validate_snapshot};
use crate::pointer;
use crate::report::ActivationToken;

/// M3 opens exactly this profile (`design/47 §2.1`).
const DEFAULT_PROFILE: &str = "default";

/// Options accepted by [`Store::open`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenOptions {
    /// Whether local-file artifact sources are allowed on this platform.
    pub allow_local_sources: bool,
}

/// An open store root.
pub struct Store {
    root: PathBuf,
    profile: ProfileName,
    profile_dir: PathBuf,
    #[allow(dead_code, reason = "Task 6 uses the store clock")]
    clock: Arc<dyn Clock>,
    bundle: BundleInventory,
    options: OpenOptions,
    #[allow(dead_code, reason = "the lock guard lives until Drop")]
    lock: Option<File>,
    read_only: bool,
    journal_corrupt: bool,
    /// The token of the activation the store returned last (`design/47 §4.4`).
    expected_activation: Option<ActivationToken>,
    warnings: Mutex<Vec<StoreWarning>>,
    /// Harness-only: permit fabricated crash fixtures to skip signature math.
    /// Only [`Store::open_harness`] sets it; ordinary opens keep verification.
    #[cfg(feature = "crash-harness")]
    harness_signatures: bool,
}

impl fmt::Debug for Store {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Store")
            .field("root", &self.root)
            .field("profile", &self.profile)
            .field("read_only", &self.read_only)
            .field("journal_corrupt", &self.journal_corrupt)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Opens the store for writing, taking the exclusive lock.
    ///
    /// # Errors
    ///
    /// [`StoreError::AlreadyOpen`] when another writer holds `store.lock`,
    /// [`StoreError::Unsupported`] for a profile other than `default`, and
    /// [`StoreError::Io`] when the layout or lock cannot be created.
    pub fn open(
        root: impl Into<PathBuf>,
        profile: ProfileName,
        bundle: BundleInventory,
        options: &OpenOptions,
    ) -> Result<Self, StoreError> {
        Self::open_with_clock(root, profile, bundle, options, Arc::new(SystemClock))
    }

    /// Opens the store for writing with an explicit clock.
    ///
    /// # Errors
    ///
    /// The same conditions as [`Self::open`].
    pub fn open_with_clock(
        root: impl Into<PathBuf>,
        profile: ProfileName,
        bundle: BundleInventory,
        options: &OpenOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StoreError> {
        Self::open_inner(root, profile, bundle, options, clock, false)
    }

    /// Opens the store for the crash harness (`design/47 §10.2`).
    ///
    /// The only behavioural difference is that install and boot accept
    /// fabricated fixture signatures via [`crate::SignaturePolicy::AcceptAll`].
    /// The seed fabricates per-plugin archives with distinct ids and the
    /// repository holds no private key, so re-signing is impossible. Ordinary
    /// [`Store::open`] and all normal tests keep full verification.
    ///
    /// # Errors
    ///
    /// The same conditions as [`Self::open`].
    #[cfg(any(test, feature = "crash-harness"))]
    pub fn open_harness(
        root: impl Into<PathBuf>,
        profile: ProfileName,
        bundle: BundleInventory,
        options: &OpenOptions,
    ) -> Result<Self, StoreError> {
        #[cfg(feature = "crash-harness")]
        {
            Self::open_inner(root, profile, bundle, options, Arc::new(SystemClock), true)
        }
        #[cfg(not(feature = "crash-harness"))]
        {
            // A unit-test build has no `AcceptAll`; the fixtures are only used
            // by the crash harness, so this branch exists to keep the module
            // compiling under `cfg(test)`.
            Self::open_inner(root, profile, bundle, options, Arc::new(SystemClock), false)
        }
    }

    #[allow(
        unused_variables,
        reason = "`harness` only reaches the store in a crash-harness build"
    )]
    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "the private form mirrors the public `&OpenOptions` signature"
    )]
    fn open_inner(
        root: impl Into<PathBuf>,
        profile: ProfileName,
        bundle: BundleInventory,
        options: &OpenOptions,
        clock: Arc<dyn Clock>,
        harness: bool,
    ) -> Result<Self, StoreError> {
        require_default_profile(&profile)?;
        let root = root.into();
        let profile_dir = root.join("profiles").join(profile.as_str());
        let mut store = Self {
            root,
            profile,
            profile_dir,
            clock,
            bundle,
            options: *options,
            lock: None,
            read_only: false,
            journal_corrupt: false,
            expected_activation: None,
            warnings: Mutex::new(Vec::new()),
            #[cfg(feature = "crash-harness")]
            harness_signatures: harness,
        };
        store.create_layout()?;
        let lock = store.acquire_lock()?;
        store.journal_corrupt = store.read_journal_flag()?;
        store.lock = Some(lock);
        store.clean_litter()?;
        // F8: replay a durable rollback journal before the host resolves the
        // profile, so it never reads a mixed config/lock pair.
        if journal::replay_on_open(&mut store)? {
            store.journal_corrupt = true;
        }
        Ok(store)
    }

    /// Opens the store read-only, without the lock and without writing.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unsupported`] for a profile other than `default` and
    /// [`StoreError::Io`] when the journal cannot be inspected.
    pub fn open_for_report(
        root: impl Into<PathBuf>,
        profile: ProfileName,
    ) -> Result<Self, StoreError> {
        require_default_profile(&profile)?;
        let root = root.into();
        let profile_dir = root.join("profiles").join(profile.as_str());
        let mut store = Self {
            root,
            profile,
            profile_dir,
            clock: Arc::new(SystemClock),
            bundle: BundleInventory::empty(),
            options: OpenOptions::default(),
            lock: None,
            read_only: true,
            journal_corrupt: false,
            expected_activation: None,
            warnings: Mutex::new(Vec::new()),
            #[cfg(feature = "crash-harness")]
            harness_signatures: false,
        };
        store.journal_corrupt = store.read_journal_flag()?;
        Ok(store)
    }

    /// Returns the resolved `profiles/<name>` directory.
    ///
    /// This is a read-only accessor for diagnostics and integration tests. The
    /// caller can already write this path directly, so it gains no new
    /// capability (`design/47 §1.3`).
    #[must_use]
    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    /// Returns the active generation pointer.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the pointer file cannot be read.
    pub fn current(&self) -> Result<Option<GenerationId>, StoreError> {
        pointer::read_pointer(&self.profile_dir().join(pointer::CURRENT))
    }

    /// Returns the last-good generation pointer.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the pointer file cannot be read.
    pub fn last_good(&self) -> Result<Option<GenerationId>, StoreError> {
        pointer::read_pointer(&self.profile_dir().join(pointer::LAST_GOOD))
    }

    /// Loads and structurally validates a generation.
    ///
    /// The checks are `design/47 §4.6` without comparing against the live
    /// profile: the directory exists, `generation.toml` parses and describes
    /// this id, both snapshots exist and match their byte hashes, and the
    /// target set hash is recomputed.
    ///
    /// # Errors
    ///
    /// [`StoreError::GenerationNotFound`] when the directory or manifest is
    /// absent, [`StoreError::BrokenGeneration`] for a structural failure, and
    /// [`StoreError::Io`] for an unreadable entry.
    pub fn load_generation(&self, id: GenerationId) -> Result<GenerationManifest, StoreError> {
        let dir = self.profile_dir().join("generations").join(id.to_string());
        match fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(StoreError::BrokenGeneration(id)),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::GenerationNotFound(id));
            }
            Err(source) => return Err(io_error(&dir, source)),
        }

        let manifest = read_manifest(&dir, id)?;
        let config = read_bounded(
            &dir.join("config.toml"),
            MAX_CONFIG_TOML_BYTES,
            "config.toml",
        )
        .map_err(|error| structural_error(error, id))?;
        let lock = read_bounded(&dir.join("lock.toml"), MAX_LOCK_TOML_BYTES, "lock.toml")
            .map_err(|error| structural_error(error, id))?;
        validate_snapshot(&manifest, &config, &lock)
            .map_err(|_| StoreError::BrokenGeneration(id))?;
        Ok(manifest)
    }

    /// Returns the data directory of a plugin, creating it in write mode.
    ///
    /// # Errors
    ///
    /// [`StoreError::PathEscape`] when the path is a symlink,
    /// [`StoreError::Invariant`] when a non-directory occupies the path, and
    /// [`StoreError::Io`] when it cannot be created.
    pub fn data_dir(&self, id: &PluginId) -> Result<PathBuf, StoreError> {
        data::data_dir(&self.root, id, self.read_only)
    }

    /// Whether a corrupt `pending-change.json` was found at open time.
    #[must_use]
    pub fn journal_corrupt(&self) -> bool {
        self.journal_corrupt
    }

    /// Rejects a mutating call on a report-mode store.
    #[allow(dead_code, reason = "mutators in Tasks 6–11 call this guard")]
    pub(crate) fn require_writable(&self) -> Result<(), StoreError> {
        if self.read_only {
            return Err(StoreError::Unsupported { what: "read_only" });
        }
        Ok(())
    }

    /// Records the activation token that `commit`/`abort` will expect next.
    pub(crate) fn expect_activation(&mut self, token: ActivationToken) {
        self.expected_activation = Some(token);
    }

    /// The token `commit`/`abort` currently expect, if any.
    pub(crate) fn expected_activation(&self) -> Option<ActivationToken> {
        self.expected_activation
    }

    /// Forgets the expected token; the returned activation is consumed.
    pub(crate) fn clear_activation_expectation(&mut self) {
        self.expected_activation = None;
    }

    /// Records warnings for the next boot report.
    #[allow(dead_code, reason = "Tasks 6–11 collect write warnings")]
    pub(crate) fn record_warnings(&self, warnings: Vec<StoreWarning>) {
        self.warnings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(warnings);
    }

    /// Removes and returns the pending warnings.
    #[allow(dead_code, reason = "Task 6 drains warnings into BootReport")]
    pub(crate) fn take_warnings(&mut self) -> Vec<StoreWarning> {
        std::mem::take(
            self.warnings
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// The `store/` cache root.
    pub(crate) fn store_cache_dir(&self) -> PathBuf {
        self.store_dir()
    }

    /// The `$APP_DATA` root above `profiles/`, `store/` and `data/`.
    pub(crate) fn root_dir(&self) -> &Path {
        &self.root
    }

    /// `state/trust/keys`, the TOFU trust store (`design/47 §9.2`).
    pub(crate) fn trust_keys_dir(&self) -> PathBuf {
        self.state_dir().join("trust").join("keys")
    }

    /// Whether local-file artifact sources are allowed.
    pub(crate) fn allow_local_sources(&self) -> bool {
        self.options.allow_local_sources
    }

    /// Whether this store was opened in crash-harness signature mode.
    #[cfg(feature = "crash-harness")]
    pub(crate) fn accepts_all_signatures(&self) -> bool {
        self.harness_signatures
    }

    /// The host-provided bundle inventory.
    pub(crate) fn bundle_inventory(&self) -> &BundleInventory {
        &self.bundle
    }

    /// `profiles/<profile>/state` — durable boot, quarantine and journal files.
    pub(crate) fn state_dir(&self) -> PathBuf {
        self.profile_dir.join("state")
    }

    /// Current time from the store clock, in Unix seconds.
    pub(crate) fn now_unix(&self) -> u64 {
        self.clock.now_unix()
    }

    /// Current time from the store clock, as RFC 3339.
    pub(crate) fn now_rfc3339(&self) -> String {
        self.clock.now_rfc3339()
    }

    fn store_dir(&self) -> PathBuf {
        self.root.join("store")
    }

    /// Creates the directories of `design/47 §2.5` and nothing else.
    ///
    /// Every created directory is re-checked with `symlink_metadata`: a
    /// symlink in the store layout is rejected, never traversed
    /// (`design/47 §2.1` invariant 8).
    fn create_layout(&self) -> Result<(), StoreError> {
        fs::create_dir_all(&self.root).map_err(|source| io_error(&self.root, source))?;
        let store = self.store_dir();
        fs::create_dir_all(&store).map_err(|source| io_error(&store, source))?;
        ensure_layout_dir(&store)?;
        for name in ["artifacts", "trees", "staging", "trash"] {
            let dir = store.join(name);
            fs::create_dir_all(&dir).map_err(|source| io_error(&dir, source))?;
            ensure_layout_dir(&dir)?;
        }

        let profiles = self.root.join("profiles");
        fs::create_dir_all(&profiles).map_err(|source| io_error(&profiles, source))?;
        let profile = self.profile_dir();
        fs::create_dir_all(profile).map_err(|source| io_error(profile, source))?;
        let generations = profile.join("generations");
        fs::create_dir_all(&generations).map_err(|source| io_error(&generations, source))?;
        let state = profile.join("state");
        create_dir_mode(&state, 0o700)?;
        let trust = state.join("trust");
        create_dir_mode(&trust, 0o700)?;
        let keys = trust.join("keys");
        create_dir_mode(&keys, 0o700)?;
        let broken = state.join("broken");
        create_dir_mode(&broken, 0o700)?;
        let data = self.root.join("data");
        create_dir_mode(&data, 0o700)?;

        for dir in [&profiles, &generations] {
            ensure_layout_dir(dir)?;
        }
        ensure_layout_dir(profile)?;
        for dir in [&state, &trust, &keys, &broken, &data] {
            ensure_private_dir(dir)?;
        }
        Ok(())
    }

    /// Takes the exclusive `store.lock` and keeps the guard until `Drop`.
    ///
    /// A symlink or a non-file at the lock path is rejected before opening, so
    /// the lock can never be created outside the root; on Unix the open also
    /// carries `O_NOFOLLOW` to close the check/open race.
    fn acquire_lock(&self) -> Result<File, StoreError> {
        let path = self.root.join("store.lock");
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(StoreError::PathEscape { path: "store.lock" });
            }
            Ok(_) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&path, source)),
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        set_no_follow(&mut options);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&path)
            .map_err(|source| io_error(&path, source))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(StoreError::AlreadyOpen),
            Err(TryLockError::Error(source)) => Err(io_error(&path, source)),
        }
    }

    /// Removes crash litter left by earlier writers (`design/47 §2.5`).
    ///
    /// Matches both `.tmp-*` staging names and the atomic writer's own
    /// `.<file>.tmp-<nanos>-<pid>-<counter>` names. Scanned locations: the
    /// profile root, `generations/` and every generation directory, `state/`
    /// (including `trust/keys` and `broken`), and the `store/` root; staging
    /// and trash lose all their children.
    fn clean_litter(&self) -> Result<(), StoreError> {
        let generations = self.profile_dir().join("generations");
        remove_matching(&generations, is_temp_name)?;
        remove_in_child_dirs(&generations, is_temp_name)?;
        let state = self.state_dir();
        remove_matching(&state, is_temp_name)?;
        remove_matching(&state.join("trust"), is_temp_name)?;
        remove_matching(&state.join("trust").join("keys"), is_temp_name)?;
        remove_matching(&state.join("broken"), is_temp_name)?;
        remove_matching(self.profile_dir(), is_temp_name)?;
        let store = self.store_dir();
        remove_matching(&store, is_temp_name)?;
        remove_children(&store.join("staging"))?;
        remove_children(&store.join("trash"))?;
        Ok(())
    }

    /// Detects a corrupt `pending-change.json` without touching it.
    ///
    /// The check is the strict journal schema, not merely valid JSON: a file
    /// with an unknown field, a future `change_version` or an oversized payload
    /// is unknown intent and fails closed (`design/47 §6.2`).
    fn read_journal_flag(&self) -> Result<bool, StoreError> {
        let state = self.state_dir();
        match fs::symlink_metadata(&state) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Ok(true);
            }
            Ok(_) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(io_error(&state, source)),
        }
        Ok(matches!(
            journal::read(&state)?,
            journal::JournalRead::Corrupt
        ))
    }
}

/// Rejects a symlink or non-directory in the store layout.
fn ensure_layout_dir(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(StoreError::PathEscape { path: "layout" }),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Enforces a private directory, including a pre-existing one.
fn ensure_private_dir(path: &Path) -> Result<(), StoreError> {
    ensure_layout_dir(path)?;
    set_dir_mode(path, 0o700)
}

#[cfg(unix)]
fn set_dir_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|source| io_error(path, source))
}

#[cfg(not(unix))]
fn set_dir_mode(_path: &Path, _mode: u32) -> Result<(), StoreError> {
    Ok(())
}

/// `O_NOFOLLOW` on the Unix families this build ships for.
#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(all(unix, target_os = "linux"))]
const O_NOFOLLOW: i32 = 0o400000;

/// Adds `O_NOFOLLOW` where the constant is known; the `symlink_metadata`
/// check in [`Store::acquire_lock`] is the portable guard.
#[cfg(all(unix, any(target_os = "macos", target_os = "ios", target_os = "linux")))]
fn set_no_follow(options: &mut fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(O_NOFOLLOW);
}

#[cfg(not(all(unix, any(target_os = "macos", target_os = "ios", target_os = "linux"))))]
fn set_no_follow(_options: &mut fs::OpenOptions) {}

/// M3 supports exactly one profile.
fn require_default_profile(profile: &ProfileName) -> Result<(), StoreError> {
    if profile.as_str() == DEFAULT_PROFILE {
        Ok(())
    } else {
        Err(StoreError::Unsupported { what: "profile" })
    }
}

/// Reads and structurally validates `generation.toml`.
fn read_manifest(dir: &Path, id: GenerationId) -> Result<GenerationManifest, StoreError> {
    let bytes = read_bounded(
        &dir.join("generation.toml"),
        MAX_GENERATION_TOML_BYTES,
        "generation.toml",
    )
    .map_err(|error| structural_error(error, id))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| StoreError::BrokenGeneration(id))?;
    let manifest = parse_generation_toml(text, id).map_err(|error| structural_error(error, id))?;
    manifest
        .validate_structure()
        .map_err(|error| structural_error(error, id))?;
    Ok(manifest)
}

/// Maps parse/structure errors to `BrokenGeneration`, keeping real I/O
/// failures visible.
fn structural_error(error: StoreError, id: GenerationId) -> StoreError {
    match error {
        StoreError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound => {
            StoreError::BrokenGeneration(id)
        }
        error @ StoreError::Io { .. } => error,
        _ => StoreError::BrokenGeneration(id),
    }
}

/// True for crash-litter names: `.tmp-*` and `.<file>.tmp-<nonce>`.
fn is_temp_name(name: &str) -> bool {
    name.contains(".tmp-")
}

/// True for every name; used to empty staging and trash.
fn every_name(_name: &str) -> bool {
    true
}

/// Removes entries whose UTF-8 name satisfies `predicate`.
fn remove_matching(dir: &Path, predicate: fn(&str) -> bool) -> Result<(), StoreError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error(dir, source)),
    };
    for entry in entries {
        let entry = entry.map_err(|source| io_error(dir, source))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if predicate(name) {
            remove_entry(&entry.path())?;
        }
    }
    Ok(())
}

/// Applies `predicate` inside every non-symlink child directory of `parent`.
fn remove_in_child_dirs(parent: &Path, predicate: fn(&str) -> bool) -> Result<(), StoreError> {
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error(parent, source)),
    };
    for entry in entries {
        let entry = entry.map_err(|source| io_error(parent, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&entry.path(), source))?;
        if file_type.is_dir() && !file_type.is_symlink() {
            remove_matching(&entry.path(), predicate)?;
        }
    }
    Ok(())
}

/// Removes every entry inside `dir`, keeping `dir` itself.
fn remove_children(dir: &Path) -> Result<(), StoreError> {
    remove_matching(dir, every_name)
}

/// Removes a file, symlink or directory tree without following symlinks.
fn remove_entry(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir_all(path).map_err(|source| io_error(path, source))
        }
        Ok(_) => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(path, source)),
        },
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{BundleInventory, OpenOptions, Store};
    use crate::{Activation, ProfileName, SafeMode, SafeModeReason, StoreError, render_report};

    fn profile(name: &str) -> ProfileName {
        ProfileName::new(name).expect("valid profile")
    }

    #[test]
    fn report_mode_rejects_mutations() {
        let root = tempfile::tempdir().expect("tempdir");
        let store = Store::open_for_report(root.path(), profile("default")).expect("report mode");

        assert_eq!(
            store.require_writable(),
            Err(StoreError::Unsupported { what: "read_only" })
        );
    }

    #[test]
    fn write_mode_allows_mutations() {
        let root = tempfile::tempdir().expect("tempdir");
        let store = Store::open(
            root.path(),
            profile("default"),
            BundleInventory::empty(),
            &OpenOptions::default(),
        )
        .expect("write mode");

        assert_eq!(store.require_writable(), Ok(()));
    }

    #[test]
    fn report_reads_durable_safe_mode_without_booting() {
        let root = tempfile::tempdir().expect("tempdir");
        {
            let mut store = Store::open(
                root.path(),
                profile("default"),
                BundleInventory::empty(),
                &OpenOptions::default(),
            )
            .expect("write mode");
            store.enter_safe_mode().expect("enter safe mode");
        }
        let marker_path = root.path().join("profiles/default/state/boot.json");
        let before = std::fs::read(&marker_path).expect("marker before report");

        let store = Store::open_for_report(root.path(), profile("default")).expect("report mode");
        let report = store.read_report().expect("report");
        assert!(matches!(
            report.activation,
            Activation::SafeMode(SafeMode {
                reason: SafeModeReason::Explicit,
                ..
            })
        ));
        let text = render_report(&report);
        assert!(text.contains("Безопасный режим"), "{text}");

        let after = std::fs::read(&marker_path).expect("marker after report");
        assert_eq!(before, after, "reading a report must not touch state");
    }

    #[test]
    fn only_the_default_profile_is_supported() {
        let root = tempfile::tempdir().expect("tempdir");
        let options = OpenOptions::default();

        assert_eq!(
            Store::open(
                root.path(),
                profile("other"),
                BundleInventory::empty(),
                &options
            )
            .err(),
            Some(StoreError::Unsupported { what: "profile" })
        );
        assert_eq!(
            Store::open_for_report(root.path(), profile("other")).err(),
            Some(StoreError::Unsupported { what: "profile" })
        );
    }
}
