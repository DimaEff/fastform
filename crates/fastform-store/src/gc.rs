//! Garbage collection: fresh keep-set, reachability, fail-closed truth,
//! tombstones and trash (`design/47 §7.1–7.5`).
//!
//! GC runs on an already-open [`Store`], so it owns the single-writer lock and
//! never blocks itself. Every keep decision is made from fresh files;
//! `gc.json` is a tombstone cache, not a second source of keep. Generation
//! directories are truth and are deleted only when they are outside the fresh
//! keep-set. `data/` is never visited (`design/47 §7.4`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::Hash;
use crate::atomic::write_atomic_collecting;
use crate::boot::{self, BOOT_FILE, MarkerRead};
use crate::data::{self, create_dir_mode, read_bounded};
use crate::error::StoreError;
use crate::failpoint::{self, FailPoint};
use crate::id::GenerationId;
use crate::install::ArtifactMeta;
use crate::limits::{MAX_DETAIL_BYTES, MAX_STATE_FILE_BYTES};
use crate::manifest::GenerationManifest;
use crate::pointer;
use crate::quarantine;
use crate::store::Store;

/// Tombstone cache inside `store/`.
const GC_FILE: &str = "gc.json";
/// Version of `gc.json` written by this build.
const GC_VERSION: u32 = 1;
/// Default grace for unreachable trees and artifacts: seven days.
const DEFAULT_GRACE_SECS: u64 = 7 * 86_400;
/// Default number of newest structurally valid generations to keep.
const DEFAULT_KEEP_RECENT: usize = 5;

/// Distinguishes trash names within one process.
static NEXT_TRASH: AtomicU64 = AtomicU64::new(0);

/// Options accepted by [`Store::gc`] (`design/47 §1.3`, §7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GcOptions {
    /// Grace for an unreachable tree or artifact, in Unix seconds.
    pub artifact_grace_secs: u64,
    /// How many newest structurally valid generations to keep.
    pub keep_recent: usize,
}

impl Default for GcOptions {
    fn default() -> Self {
        Self {
            artifact_grace_secs: DEFAULT_GRACE_SECS,
            keep_recent: DEFAULT_KEEP_RECENT,
        }
    }
}

/// The three kinds of GC-managed object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GcKind {
    /// A generation directory under `profiles/<p>/generations/`.
    Generation,
    /// A compressed artifact under `store/artifacts/blake3/`.
    Artifact,
    /// A canonical tree under `store/trees/blake3/`.
    Tree,
}

impl GcKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Generation => "generation",
            Self::Artifact => "artifact",
            Self::Tree => "tree",
        }
    }
}

/// Why a generation was kept (`design/47 §7.5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepReason {
    /// The `current` pointer names it and it is structurally valid.
    Current,
    /// The durable last-good generation; never deleted.
    LastGood,
    /// The target of an active trial.
    Trial,
    /// Among the newest structurally valid generations.
    Recent,
    /// Named by `pins.json`.
    Pinned,
}

impl KeepReason {
    const fn precedence(self) -> u8 {
        match self {
            Self::LastGood => 4,
            Self::Current => 3,
            Self::Trial => 2,
            Self::Pinned => 1,
            Self::Recent => 0,
        }
    }
}

/// One object that GC kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeepEntry {
    /// Object kind.
    pub kind: GcKind,
    /// Generation number or content address, without the `blake3:` prefix.
    pub key: String,
    /// Why it was kept.
    pub reason: KeepReason,
}

/// One object whose deletion is deferred by the grace period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDeletion {
    /// Object kind.
    pub kind: GcKind,
    /// Generation number or content address, without the `blake3:` prefix.
    pub key: String,
    /// When the object was first marked, in Unix seconds.
    pub marked_at_unix: u64,
}

/// A recoverable GC problem (`design/47 §7.2`).
///
/// Errors never abort the whole pass unless the design says so: they are
/// reported so the caller can show them, and the corresponding object is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GcError {
    /// The file or directory involved.
    pub path: PathBuf,
    /// Stable code, for example `gc.pins_corrupt`.
    pub code: &'static str,
    /// Bounded human-readable detail.
    pub detail: String,
}

impl GcError {
    fn new(path: PathBuf, code: &'static str, detail: &str) -> Self {
        Self {
            path,
            code,
            detail: detail.chars().take(MAX_DETAIL_BYTES).collect(),
        }
    }
}

/// The outcome of one GC pass (`design/47 §7.5`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Generation directories removed in this pass.
    pub removed_generations: Vec<GenerationId>,
    /// Artifacts removed in this pass.
    pub removed_artifacts: Vec<Hash>,
    /// Trees removed in this pass.
    pub removed_trees: Vec<Hash>,
    /// Objects still waiting for their grace period.
    pub pending: Vec<PendingDeletion>,
    /// Generations kept, with the reason.
    pub kept: Vec<KeepEntry>,
    /// Bytes removed from the cache in this pass.
    pub freed_bytes: u64,
    /// Recoverable problems; a non-empty list means something was kept that
    /// a clean pass might have removed.
    pub errors: Vec<GcError>,
}

/// `store/gc.json` (`design/47 §7.3`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GcFile {
    gc_version: u32,
    pending: Vec<PersistedDeletion>,
}

/// One tombstone as stored in `gc.json`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedDeletion {
    kind: String,
    key: String,
    marked_at_unix: u64,
}

/// A state file read result that distinguishes absence from corruption.
enum Read<T> {
    Missing,
    Corrupt,
    Present(T),
}

/// The keep-set and the manifests it resolved to.
#[derive(Default)]
struct KeepResult {
    reasons: BTreeMap<GenerationId, KeepReason>,
    manifests: BTreeMap<GenerationId, GenerationManifest>,
    unreadable: BTreeSet<GenerationId>,
    all: Vec<GenerationId>,
}

impl KeepResult {
    /// Records a keep reason, preserving the strongest existing reason.
    fn insert(&mut self, id: GenerationId, reason: KeepReason, manifest: &GenerationManifest) {
        let replace = match self.reasons.get(&id) {
            Some(existing) => reason.precedence() > existing.precedence(),
            None => true,
        };
        if replace {
            self.reasons.insert(id, reason);
            self.manifests.insert(id, manifest.clone());
        }
    }

    fn entries(&self) -> Vec<KeepEntry> {
        self.reasons
            .iter()
            .map(|(id, reason)| KeepEntry {
                kind: GcKind::Generation,
                key: id.to_string(),
                reason: *reason,
            })
            .collect()
    }
}

/// What reading one generation for the keep-set produced.
enum KeepLoad {
    Missing,
    Unreadable,
    Present(Box<GenerationManifest>),
}

/// How a keep source treats a missing or unreadable generation.
///
/// An existing generation that cannot be read is fatal for every source: GC
/// must never destroy a generation the store still points at. An *absent*
/// generation is fatal only where its cached trees must still be protected
/// (`last_good`, trial), because then reachability is unknown. A stale
/// `current` pointer or a pin to a deleted generation has no directory left to
/// preserve, so it is ignored.
#[derive(Clone, Copy)]
enum Fatality {
    /// Ignore both a missing directory and a broken manifest.
    Ignore,
    /// A missing directory is as fatal as a broken manifest.
    MissingAndUnreadable,
    /// Ignore a missing directory, but a broken manifest is fatal.
    UnreadableOnly,
}

/// The reachable cache objects of this pass.
#[derive(Default)]
struct Reachable {
    trees: BTreeSet<Hash>,
    artifacts: BTreeSet<Hash>,
}

/// What one deletion phase removed and which tombstones it settled.
#[derive(Default)]
struct Executed {
    report: GcReport,
    settled: BTreeSet<(PendingKind, String)>,
}

/// The tombstones of this pass and the cache entries eligible to go now.
#[derive(Default)]
struct DeletionPlan {
    pending: Vec<PendingDeletion>,
    trees: Vec<Hash>,
    artifacts: Vec<Hash>,
}

/// What removing one cache entry produced.
enum Removal {
    Removed(u64),
    Absent,
    Failed,
}

/// Tombstone kind as stored in `gc.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PendingKind {
    Generation,
    Artifact,
    Tree,
}

/// Tombstones keyed by kind and canonical key, with their first-mark time.
type PendingMap = BTreeMap<(PendingKind, String), u64>;

impl PendingKind {
    fn from_kind(kind: GcKind) -> Self {
        match kind {
            GcKind::Generation => Self::Generation,
            GcKind::Artifact => Self::Artifact,
            GcKind::Tree => Self::Tree,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "generation" => Some(Self::Generation),
            "artifact" => Some(Self::Artifact),
            "tree" => Some(Self::Tree),
            _ => None,
        }
    }
}

impl Store {
    /// Removes unreachable generations, trees and artifacts (`design/47 §7`).
    ///
    /// The keep-set is computed from fresh files, not from the previous
    /// `gc.json`. `last_good` and its tree are never removed. Unreachable
    /// trees and artifacts get `options.artifact_grace_secs` after their first
    /// tombstone; generations outside the keep-set go at once.
    ///
    /// # Errors
    ///
    /// [`StoreError::GcIncomplete`] when a generation named by the keep-set
    /// exists but cannot be read: unknown reachability must never lead to
    /// deletion. [`StoreError::Unsupported`] on a read-only store and
    /// [`StoreError::Io`] when the profile cannot be scanned.
    pub fn gc(&mut self, options: &GcOptions) -> Result<GcReport, StoreError> {
        self.require_writable()?;
        let now = self.now_unix();
        let mut errors = Vec::new();
        let mut abort = false;

        let keep = self.compute_keep(options.keep_recent, &mut errors, &mut abort)?;
        let kept = keep.entries();
        if !keep.unreadable.is_empty() {
            return Err(StoreError::GcIncomplete {
                kept: keep.reasons.len(),
            });
        }

        self.check_truth_files(&mut errors, &mut abort)?;
        let gc_path = self.store_cache_dir().join(GC_FILE);
        let (old_pending, gc_corrupt) = read_pending(&gc_path, &mut errors)?;
        if gc_corrupt {
            abort = true;
        }
        if abort {
            return Ok(GcReport {
                pending: pending_entries(&old_pending),
                kept,
                errors,
                ..GcReport::default()
            });
        }

        let reachable = self.reachable(&keep.manifests, &mut errors)?;
        let plan =
            self.plan_deletions(&reachable, &old_pending, now, options.artifact_grace_secs)?;
        let mut pending = plan.pending;
        let delete_generations: Vec<GenerationId> = keep
            .all
            .iter()
            .filter(|id| !keep.reasons.contains_key(id))
            .copied()
            .collect();

        failpoint::hit(FailPoint::BeforeGcTombstoneWrite);
        if let Err(error) = self.write_pending(&pending) {
            errors.push(GcError::new(
                gc_path,
                "gc.write_failed",
                &format!("cannot write tombstones: {error}"),
            ));
            return Ok(GcReport {
                pending,
                kept,
                errors,
                ..GcReport::default()
            });
        }

        let trash = self.store_cache_dir().join("trash");
        if let Err(error) = ensure_trash(&trash) {
            errors.push(GcError::new(
                trash,
                "gc.remove_failed",
                &format!("trash is unavailable: {error}"),
            ));
            return Ok(GcReport {
                pending,
                kept,
                errors,
                ..GcReport::default()
            });
        }

        let executed = self.execute_deletions(
            &trash,
            &plan.trees,
            &plan.artifacts,
            &delete_generations,
            now,
            &mut errors,
        )?;
        failpoint::hit(FailPoint::AfterGcDelete);
        pending.retain(|entry| {
            !executed
                .settled
                .contains(&(PendingKind::from_kind(entry.kind), entry.key.clone()))
        });
        if let Err(error) = self.write_pending(&pending) {
            errors.push(GcError::new(
                self.store_cache_dir().join(GC_FILE),
                "gc.write_failed",
                &format!("cannot rewrite tombstones: {error}"),
            ));
        }

        Ok(GcReport {
            pending,
            kept,
            errors,
            ..executed.report
        })
    }

    /// Checks the truth files that make deletion unsafe when unreadable.
    fn check_truth_files(
        &self,
        errors: &mut Vec<GcError>,
        abort: &mut bool,
    ) -> Result<(), StoreError> {
        let identities = self.store_cache_dir().join(data::IDENTITIES_FILE);
        if data::identities_cache_corrupt(&self.store_cache_dir())? {
            errors.push(GcError::new(
                identities,
                "gc.identities_corrupt",
                "identities.json is not a readable cache; deletion is deferred",
            ));
            *abort = true;
        }
        match quarantine::read(&self.state_dir()) {
            Ok(_) => Ok(()),
            Err(StoreError::CorruptState { .. }) => {
                errors.push(GcError::new(
                    self.state_dir().join(quarantine::QUARANTINE_FILE),
                    "gc.quarantine_corrupt",
                    "quarantine.json is corrupt; the decision is kept untouched",
                ));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Builds the fresh tombstone set and the trees/artifacts eligible now.
    fn plan_deletions(
        &self,
        reachable: &Reachable,
        old_pending: &PendingMap,
        now: u64,
        grace: u64,
    ) -> Result<DeletionPlan, StoreError> {
        let tree_dir = self.store_cache_dir().join("trees").join("blake3");
        let (mut pending, trees) = plan_kind(
            &tree_dir,
            GcKind::Tree,
            &reachable.trees,
            old_pending,
            now,
            grace,
        )?;
        let artifact_dir = self.store_cache_dir().join("artifacts").join("blake3");
        let (artifact_pending, artifacts) = plan_kind(
            &artifact_dir,
            GcKind::Artifact,
            &reachable.artifacts,
            old_pending,
            now,
            grace,
        )?;
        pending.extend(artifact_pending);
        Ok(DeletionPlan {
            pending,
            trees,
            artifacts,
        })
    }

    /// Removes the planned entries and records what disappeared.
    fn execute_deletions(
        &self,
        trash: &Path,
        trees: &[Hash],
        artifacts: &[Hash],
        generations: &[GenerationId],
        now: u64,
        errors: &mut Vec<GcError>,
    ) -> Result<Executed, StoreError> {
        let root = self.root_dir();
        let artifact_dir = self.store_cache_dir().join("artifacts").join("blake3");
        let mut executed = Executed::default();
        for hash in trees {
            let path = self.tree_path(*hash)?;
            if let Removal::Removed(size) = remove_cache_entry(root, trash, &path, now, errors) {
                executed.report.removed_trees.push(*hash);
                executed.report.freed_bytes += size;
            }
            if !path_exists(&path) {
                executed.settled.insert((PendingKind::Tree, hex(*hash)));
            }
        }
        for hash in artifacts {
            let path = artifact_dir.join(hex(*hash));
            if let Removal::Removed(size) = remove_cache_entry(root, trash, &path, now, errors) {
                executed.report.removed_artifacts.push(*hash);
                executed.report.freed_bytes += size;
            }
            if !path_exists(&path) {
                executed.settled.insert((PendingKind::Artifact, hex(*hash)));
            }
        }
        for id in generations {
            let path = self.profile_dir().join("generations").join(id.to_string());
            if let Removal::Removed(size) = remove_cache_entry(root, trash, &path, now, errors) {
                executed.report.removed_generations.push(*id);
                executed.report.freed_bytes += size;
            }
        }
        Ok(executed)
    }

    /// Computes the fresh keep-set from pointers, the boot marker and pins.
    fn compute_keep(
        &self,
        keep_recent: usize,
        errors: &mut Vec<GcError>,
        abort: &mut bool,
    ) -> Result<KeepResult, StoreError> {
        let generations = self.profile_dir().join("generations");
        let ids = pointer::scan_generation_ids(&generations)?;
        let mut loaded = BTreeMap::new();
        for id in &ids {
            loaded.insert(*id, self.load_keep(*id)?);
        }
        let mut keep = KeepResult {
            all: ids.clone(),
            ..KeepResult::default()
        };

        self.apply_current(&mut keep, &loaded, errors, abort)?;
        let marker_last_good = self.apply_marker(&mut keep, &loaded, errors, abort)?;
        self.apply_last_good(&mut keep, &loaded, marker_last_good, errors, abort)?;
        self.apply_pins(&mut keep, &loaded, errors, abort)?;
        apply_recent(&mut keep, &ids, &loaded, keep_recent);
        Ok(keep)
    }

    /// Keeps a structurally valid `current` generation.
    fn apply_current(
        &self,
        keep: &mut KeepResult,
        loaded: &BTreeMap<GenerationId, KeepLoad>,
        errors: &mut Vec<GcError>,
        abort: &mut bool,
    ) -> Result<(), StoreError> {
        let path = self.profile_dir().join(pointer::CURRENT);
        match pointer::read_pointer_reported(&path, "current")? {
            (Some(id), _warning) => {
                apply_keep(
                    keep,
                    id,
                    KeepReason::Current,
                    loaded,
                    Fatality::UnreadableOnly,
                );
            }
            (None, Some(_warning)) => {
                errors.push(GcError::new(
                    path,
                    "gc.pointer_corrupt",
                    "the current pointer is unreadable; deletion is deferred",
                ));
                *abort = true;
            }
            (None, None) => {}
        }
        Ok(())
    }

    /// Keeps the trial target and returns the marker's `last_good`.
    fn apply_marker(
        &self,
        keep: &mut KeepResult,
        loaded: &BTreeMap<GenerationId, KeepLoad>,
        errors: &mut Vec<GcError>,
        abort: &mut bool,
    ) -> Result<Option<GenerationId>, StoreError> {
        let path = self.state_dir().join(BOOT_FILE);
        match boot::read_marker(&path)? {
            MarkerRead::Missing => Ok(None),
            MarkerRead::Present(marker) => {
                if let Some(trial) = marker.trial {
                    apply_keep(
                        keep,
                        trial.target_gen,
                        KeepReason::Trial,
                        loaded,
                        Fatality::MissingAndUnreadable,
                    );
                }
                Ok(marker.last_good)
            }
            MarkerRead::Corrupt => {
                errors.push(GcError::new(
                    path,
                    "gc.marker_corrupt",
                    "boot.json is corrupt; last_good is unknown and deletion is deferred",
                ));
                *abort = true;
                Ok(None)
            }
            MarkerRead::TooNew(version) => {
                errors.push(GcError::new(
                    path,
                    "gc.marker_too_new",
                    &format!("boot.json version {version} is newer; deletion is deferred"),
                ));
                *abort = true;
                Ok(None)
            }
        }
    }

    /// Keeps `last_good` from the authoritative marker and the cached pointer.
    fn apply_last_good(
        &self,
        keep: &mut KeepResult,
        loaded: &BTreeMap<GenerationId, KeepLoad>,
        marker_last_good: Option<GenerationId>,
        errors: &mut Vec<GcError>,
        abort: &mut bool,
    ) -> Result<(), StoreError> {
        let path = self.profile_dir().join(pointer::LAST_GOOD);
        match pointer::read_pointer_reported(&path, "last-good")? {
            (Some(id), _warning) => apply_keep(
                keep,
                id,
                KeepReason::LastGood,
                loaded,
                Fatality::MissingAndUnreadable,
            ),
            (None, Some(_warning)) => {
                if marker_last_good.is_none() {
                    errors.push(GcError::new(
                        path,
                        "gc.pointer_corrupt",
                        "the last-good pointer is unreadable; deletion is deferred",
                    ));
                    *abort = true;
                }
            }
            (None, None) => {}
        }
        if let Some(id) = marker_last_good {
            apply_keep(
                keep,
                id,
                KeepReason::LastGood,
                loaded,
                Fatality::MissingAndUnreadable,
            );
        }
        Ok(())
    }

    /// Keeps the generations named by `pins.json`.
    fn apply_pins(
        &self,
        keep: &mut KeepResult,
        loaded: &BTreeMap<GenerationId, KeepLoad>,
        errors: &mut Vec<GcError>,
        abort: &mut bool,
    ) -> Result<(), StoreError> {
        let path = self.state_dir().join("pins.json");
        match read_json::<Vec<GenerationId>>(&path)? {
            Read::Missing => {}
            Read::Corrupt => {
                errors.push(GcError::new(
                    path,
                    "gc.pins_corrupt",
                    "pins.json is corrupt; deletion is deferred",
                ));
                *abort = true;
            }
            Read::Present(pins) => {
                for id in pins {
                    apply_keep(
                        keep,
                        id,
                        KeepReason::Pinned,
                        loaded,
                        Fatality::UnreadableOnly,
                    );
                }
            }
        }
        Ok(())
    }

    /// Reads one generation for the keep-set.
    fn load_keep(&self, id: GenerationId) -> Result<KeepLoad, StoreError> {
        let dir = self.profile_dir().join("generations").join(id.to_string());
        match fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Ok(KeepLoad::Unreadable),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(KeepLoad::Missing);
            }
            Err(source) => return Err(io_error(&dir, source)),
        }
        match self.load_generation(id) {
            Ok(manifest) => Ok(KeepLoad::Present(Box::new(manifest))),
            Err(
                StoreError::BrokenGeneration(_)
                | StoreError::Parse { .. }
                | StoreError::FormatTooNew { .. }
                | StoreError::ManifestMismatch { .. }
                | StoreError::LimitExceeded { .. },
            ) => Ok(KeepLoad::Unreadable),
            Err(StoreError::GenerationNotFound(_)) => Ok(KeepLoad::Missing),
            Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                Ok(KeepLoad::Missing)
            }
            Err(error) => Err(error),
        }
    }

    /// Collects the trees and artifacts reachable from the keep manifests.
    fn reachable(
        &self,
        manifests: &BTreeMap<GenerationId, GenerationManifest>,
        errors: &mut Vec<GcError>,
    ) -> Result<Reachable, StoreError> {
        let mut reachable = Reachable::default();
        for manifest in manifests.values() {
            for plugin in &manifest.plugins {
                reachable.trees.insert(plugin.tree_hash);
                reachable.artifacts.insert(plugin.artifact_hash);
            }
        }

        let artifact_dir = self.store_cache_dir().join("artifacts").join("blake3");
        for hash in list_hashes(&artifact_dir)? {
            if reachable.artifacts.contains(&hash) {
                continue;
            }
            let meta_path = artifact_dir.join(hex(hash)).join("meta.json");
            match read_json::<ArtifactMeta>(&meta_path)? {
                Read::Present(meta) => {
                    if reachable.trees.contains(&meta.tree_hash) {
                        reachable.artifacts.insert(hash);
                    }
                }
                Read::Missing => errors.push(GcError::new(
                    meta_path,
                    "gc.meta_missing",
                    "artifact metadata is missing; the artifact is treated as unreachable",
                )),
                Read::Corrupt => errors.push(GcError::new(
                    meta_path,
                    "gc.meta_corrupt",
                    "artifact metadata is unreadable; the artifact is treated as unreachable",
                )),
            }
        }
        Ok(reachable)
    }

    /// Writes `gc.json` durably and records directory-fsync warnings.
    fn write_pending(&self, pending: &[PendingDeletion]) -> Result<(), StoreError> {
        let file = GcFile {
            gc_version: GC_VERSION,
            pending: pending
                .iter()
                .map(|entry| PersistedDeletion {
                    kind: entry.kind.as_str().to_owned(),
                    key: entry.key.clone(),
                    marked_at_unix: entry.marked_at_unix,
                })
                .collect(),
        };
        let bytes = serde_json::to_vec(&file).map_err(|_| StoreError::Invariant {
            check: "gc_serialize",
        })?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_STATE_FILE_BYTES {
            return Err(StoreError::LimitExceeded { limit: "gc" });
        }
        let warnings = write_atomic_collecting(&self.store_cache_dir().join(GC_FILE), &bytes)?;
        self.record_warnings(warnings);
        Ok(())
    }
}

/// Applies one keep source to the accumulated keep-set.
fn apply_keep(
    keep: &mut KeepResult,
    id: GenerationId,
    reason: KeepReason,
    loaded: &BTreeMap<GenerationId, KeepLoad>,
    fatality: Fatality,
) {
    match loaded.get(&id) {
        Some(KeepLoad::Present(manifest)) => keep.insert(id, reason, manifest),
        Some(KeepLoad::Unreadable) => {
            if matches!(
                fatality,
                Fatality::MissingAndUnreadable | Fatality::UnreadableOnly
            ) {
                keep.unreadable.insert(id);
            }
        }
        Some(KeepLoad::Missing) | None => {
            if matches!(fatality, Fatality::MissingAndUnreadable) {
                keep.unreadable.insert(id);
            }
        }
    }
}

/// Keeps the newest structurally valid generations.
fn apply_recent(
    keep: &mut KeepResult,
    ids: &[GenerationId],
    loaded: &BTreeMap<GenerationId, KeepLoad>,
    keep_recent: usize,
) {
    let mut recent: Vec<GenerationId> = ids
        .iter()
        .filter(|id| matches!(loaded.get(id), Some(KeepLoad::Present(_))))
        .copied()
        .collect();
    if recent.len() > keep_recent {
        recent = recent.split_off(recent.len() - keep_recent);
    }
    for id in recent {
        apply_keep(keep, id, KeepReason::Recent, loaded, Fatality::Ignore);
    }
}

/// Builds tombstones for one content-addressed class.
fn plan_kind(
    dir: &Path,
    kind: GcKind,
    reachable: &BTreeSet<Hash>,
    old_pending: &PendingMap,
    now: u64,
    grace: u64,
) -> Result<(Vec<PendingDeletion>, Vec<Hash>), StoreError> {
    let lookup = PendingKind::from_kind(kind);
    let mut pending = Vec::new();
    let mut delete = Vec::new();
    for hash in list_hashes(dir)? {
        if reachable.contains(&hash) {
            continue;
        }
        let key = hex(hash);
        let marked = old_pending
            .get(&(lookup, key.clone()))
            .copied()
            .unwrap_or(now);
        if now.saturating_sub(marked) > grace {
            delete.push(hash);
        }
        pending.push(PendingDeletion {
            kind,
            key,
            marked_at_unix: marked,
        });
    }
    Ok((pending, delete))
}

/// Converts the persisted tombstones back into report entries.
fn pending_entries(pending: &PendingMap) -> Vec<PendingDeletion> {
    pending
        .iter()
        .map(|((kind, key), marked_at_unix)| PendingDeletion {
            kind: kind_for(*kind),
            key: key.clone(),
            marked_at_unix: *marked_at_unix,
        })
        .collect()
}

/// Reads a bounded JSON state file.
fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Read<T>, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            match read_bounded(path, MAX_STATE_FILE_BYTES, "state") {
                Ok(bytes) => match serde_json::from_slice(&bytes) {
                    Ok(value) => Ok(Read::Present(value)),
                    Err(_) => Ok(Read::Corrupt),
                },
                Err(StoreError::LimitExceeded { .. } | StoreError::Parse { .. }) => {
                    Ok(Read::Corrupt)
                }
                Err(error) => Err(error),
            }
        }
        Ok(_) => Ok(Read::Corrupt),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(Read::Missing),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Reads the previous tombstones.
///
/// The returned flag is `true` when the file exists but is not a readable
/// tombstone set (bad JSON, unknown version, unknown kind or malformed key).
/// GC then fails closed: tombstones are truth-adjacent, so losing them must
/// not authorize deletion; the next clean pass recomputes them.
fn read_pending(path: &Path, errors: &mut Vec<GcError>) -> Result<(PendingMap, bool), StoreError> {
    match read_json::<GcFile>(path)? {
        Read::Missing => Ok((BTreeMap::new(), false)),
        Read::Corrupt => {
            errors.push(GcError::new(
                path.to_path_buf(),
                "gc.gc_file_corrupt",
                "gc.json is corrupt; deletion is deferred",
            ));
            Ok((BTreeMap::new(), true))
        }
        Read::Present(file) => {
            if let Some(pending) = validate_gc_file(file) {
                Ok((pending, false))
            } else {
                errors.push(GcError::new(
                    path.to_path_buf(),
                    "gc.gc_file_corrupt",
                    "gc.json has an unknown version or key; deletion is deferred",
                ));
                Ok((BTreeMap::new(), true))
            }
        }
    }
}

/// Validates `gc.json` and turns it into a lookup table.
fn validate_gc_file(file: GcFile) -> Option<PendingMap> {
    if file.gc_version != GC_VERSION {
        return None;
    }
    let mut pending = BTreeMap::new();
    for entry in file.pending {
        let kind = PendingKind::parse(&entry.kind)?;
        if !valid_key(kind, &entry.key) {
            return None;
        }
        if pending
            .insert((kind, entry.key), entry.marked_at_unix)
            .is_some()
        {
            return None;
        }
    }
    Some(pending)
}

/// True when `key` is the canonical text form of its kind.
fn valid_key(kind: PendingKind, key: &str) -> bool {
    match kind {
        PendingKind::Generation => key.parse::<GenerationId>().is_ok(),
        PendingKind::Artifact | PendingKind::Tree => {
            format!("blake3:{key}").parse::<Hash>().is_ok()
        }
    }
}

/// Lists content-addressed directory names that parse as canonical hashes.
fn list_hashes(dir: &Path) -> Result<BTreeSet<Hash>, StoreError> {
    let mut hashes = BTreeSet::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(hashes),
        Err(source) => return Err(io_error(dir, source)),
    };
    for entry in entries {
        let entry = entry.map_err(|source| io_error(dir, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&entry.path(), source))?;
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Ok(hash) = format!("blake3:{name}").parse::<Hash>() {
            hashes.insert(hash);
        }
    }
    Ok(hashes)
}

/// Creates the trash directory when it is missing.
fn ensure_trash(trash: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(trash) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(StoreError::PathEscape { path: "trash" }),
        Err(source) if source.kind() == io::ErrorKind::NotFound => create_dir_mode(trash, 0o700),
        Err(source) => Err(io_error(trash, source)),
    }
}

/// Renames a cache entry into `trash/<nonce>` and unlinks it.
///
/// `NotFound` is success: a crash between unlink and the tombstone rewrite
/// must not leave a permanent pending entry.
fn remove_cache_entry(
    root: &Path,
    trash: &Path,
    path: &Path,
    now: u64,
    errors: &mut Vec<GcError>,
) -> Removal {
    if !contained(root, path) || !contained(root, trash) {
        errors.push(GcError::new(
            path.to_path_buf(),
            "gc.unsafe_path",
            "a path outside the store root is not removed",
        ));
        return Removal::Failed;
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Removal::Absent,
        Err(source) => {
            errors.push(remove_error(path, &source));
            return Removal::Failed;
        }
    };
    if metadata.file_type().is_symlink() {
        errors.push(GcError::new(
            path.to_path_buf(),
            "gc.unsafe_path",
            "a symlink is not followed or removed",
        ));
        return Removal::Failed;
    }
    if !metadata.is_dir() && !metadata.is_file() {
        errors.push(GcError::new(
            path.to_path_buf(),
            "gc.unsafe_path",
            "a special file is not removed",
        ));
        return Removal::Failed;
    }

    let size = path_size(path).unwrap_or(0);
    let destination = trash.join(trash_nonce(now));
    if let Err(source) = fs::rename(path, &destination) {
        errors.push(remove_error(path, &source));
        return Removal::Failed;
    }
    let unlink = if metadata.is_dir() {
        fs::remove_dir_all(&destination)
    } else {
        fs::remove_file(&destination)
    };
    if let Err(source) = unlink {
        errors.push(remove_error(&destination, &source));
    }
    Removal::Removed(size)
}

/// True when `path` is lexically inside `root` with no `..` component.
fn contained(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
        && path
            .components()
            .all(|component| !matches!(component, Component::ParentDir))
}

/// Sums regular-file sizes without following symlinks.
fn path_size(path: &Path) -> io::Result<u64> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Ok(0);
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if !metadata.is_dir() {
        return Ok(0);
    }
    let mut total = 0_u64;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        total = total.saturating_add(path_size(&entry.path())?);
    }
    Ok(total)
}

/// True when `path` exists in any form.
fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// A process-unique trash name.
fn trash_nonce(now: u64) -> String {
    let counter = NEXT_TRASH.fetch_add(1, Ordering::Relaxed);
    format!("{now}-{}-{counter}", std::process::id())
}

fn remove_error(path: &Path, source: &io::Error) -> GcError {
    GcError::new(
        path.to_path_buf(),
        "gc.remove_failed",
        &format!("removal failed: {source}"),
    )
}

/// The 64 lowercase hex digits of a hash, without the `blake3:` prefix.
fn hex(hash: Hash) -> String {
    hash.to_string()["blake3:".len()..].to_owned()
}

fn kind_for(kind: PendingKind) -> GcKind {
    match kind {
        PendingKind::Generation => GcKind::Generation,
        PendingKind::Artifact => GcKind::Artifact,
        PendingKind::Tree => GcKind::Tree,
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
    use std::fs;

    use super::{Removal, remove_cache_entry};

    #[cfg(unix)]
    #[test]
    fn gc_refuses_symlink_entries() {
        let root = tempfile::tempdir().expect("tempdir");
        let trash = root.path().join("trash");
        fs::create_dir(&trash).expect("trash");
        let link = root.path().join("link");
        std::os::unix::fs::symlink("/etc/passwd", &link).expect("symlink");
        let mut errors = Vec::new();

        let removal = remove_cache_entry(root.path(), &trash, &link, 0, &mut errors);

        assert!(matches!(removal, Removal::Failed));
        assert!(fs::symlink_metadata(&link).is_ok(), "the symlink is kept");
        assert!(errors.iter().any(|error| error.code == "gc.unsafe_path"));
    }

    #[cfg(unix)]
    #[test]
    fn gc_refuses_special_entries() {
        use std::os::unix::net::UnixListener;

        let root = tempfile::tempdir().expect("tempdir");
        let trash = root.path().join("trash");
        fs::create_dir(&trash).expect("trash");
        let socket = root.path().join("socket");
        let listener = UnixListener::bind(&socket).expect("socket");
        let mut errors = Vec::new();

        let removal = remove_cache_entry(root.path(), &trash, &socket, 0, &mut errors);

        assert!(matches!(removal, Removal::Failed));
        assert!(fs::symlink_metadata(&socket).is_ok(), "the socket is kept");
        assert!(errors.iter().any(|error| error.code == "gc.unsafe_path"));
        drop(listener);
    }
}
