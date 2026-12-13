//! Shared integration-test helpers.
//!
//! Integration tests live in separate crates and cannot see `pub(crate)`
//! internals, so they read and write the documented JSON state files with the
//! local serde forms below (`design/47 §5.1`, §6.2, §9.8). The helpers take a
//! [`StoreRoot`] implementation; the store crate provides one when `Store`
//! exists (Task 6). `write_partial_journal*` build a journal that the strict
//! recovery path accepts, filling `quarantine_after` with a complete set.
#![allow(
    dead_code,
    reason = "helpers are consumed by the boot and journal integration tests (Tasks 6 and 9)"
)]

use std::path::{Path, PathBuf};

use fastform_api::{PluginRef, PrefixVersion};
use fastform_store::{GenerationId, StoreError};
use serde::{Deserialize, Serialize};

/// Access to the on-disk root a test opened with `Store::open`.
///
/// The `impl` for `Store` belongs in this file: Task 6 adds it once the store
/// type exists, so every integration test sees the same blanket access.
pub trait StoreRoot {
    /// The root path passed to `Store::open`.
    fn store_root(&self) -> &Path;
}

fn profile_dir(store: &impl StoreRoot) -> PathBuf {
    store.store_root().join("profiles").join("default")
}

fn state_path(store: &impl StoreRoot, file: &str) -> PathBuf {
    profile_dir(store).join("state").join(file)
}

fn read_json<T>(path: &Path, file: &'static str) -> Result<T, StoreError>
where
    T: for<'de> Deserialize<'de>,
{
    let bytes = std::fs::read(path).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_slice(&bytes).map_err(|_| StoreError::CorruptState { file })
}

/// Local form of `boot.json`.
#[derive(Debug, Deserialize)]
pub struct BootMarkerJson {
    /// Marker format version.
    pub boot_version: u32,
    /// The active trial, if any.
    #[serde(default)]
    pub trial: Option<TrialJson>,
    /// The last good generation, as the integer `boot.json` form.
    #[serde(default)]
    pub last_good: Option<u32>,
    /// The durable safe-mode latch, if any.
    #[serde(default)]
    pub safe_mode: Option<SafeModeRecordJson>,
    /// The last failure, left opaque.
    #[serde(default)]
    pub last_failure: Option<serde_json::Value>,
}

/// Local form of the `trial` object in `boot.json`.
#[derive(Debug, Deserialize)]
pub struct TrialJson {
    /// Failed activations so far.
    pub attempt: u8,
}

/// Local form of the `safe_mode` object in `boot.json`.
#[derive(Debug, Deserialize)]
pub struct SafeModeRecordJson {
    /// Who wrote the latch.
    pub source: SafeModeSource,
}

/// Local mirror of the durable safe-mode source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeModeSource {
    /// Automatic detection during boot.
    Automatic,
    /// An explicit user action.
    Explicit,
    /// Journal recovery.
    Journal,
}

/// Local form of one `quarantine.json` entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct QuarantineEntryJson {
    /// Plugin id.
    pub id: String,
    /// Exact version as `major.minor.patch`.
    pub version: String,
    /// Reason string.
    pub reason: String,
    /// Unix seconds when the entry was first seen.
    pub first_seen_at_unix: u64,
    /// Failed activations.
    pub failures: u32,
}

/// Local mirror of the journal change kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// Generation rollback.
    Rollback,
    /// Quarantine one plugin.
    Quarantine,
    /// Release one quarantined plugin.
    Release,
    /// Disable every non-bundled plugin.
    DisableThirdParty,
}

/// Local mirror of the journal phase, ordered as the recovery expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangePhase {
    /// Journal written, nothing restored yet.
    Prepared,
    /// Config snapshot restored.
    ConfigRestored,
    /// Lock snapshot restored.
    LockRestored,
    /// Quarantine snapshot restored.
    QuarantineRestored,
    /// Trial written.
    TrialWritten,
    /// Quarantine decision written.
    DecisionWritten,
    /// Journal can be removed.
    Done,
}

/// Local form of a quarantine key in the journal payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineKeyJson {
    /// Plugin id.
    pub id: String,
    /// Exact version as `major.minor.patch`.
    pub version: String,
}

/// Local form of a plugin reference in the journal payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginRefJson {
    /// Plugin id.
    pub id: String,
    /// Exact version as `major.minor.patch`.
    pub version: String,
}

impl From<&PluginRef> for PluginRefJson {
    fn from(plugin: &PluginRef) -> Self {
        Self {
            id: plugin.id.as_str().to_owned(),
            version: version_text(plugin.version),
        }
    }
}

fn version_text(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

/// Local form of `pending-change.json` (`design/47 §6.2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalJson {
    /// Journal format version.
    pub change_version: u32,
    /// The action.
    pub kind: ChangeKind,
    /// Source generation.
    pub from: Option<u32>,
    /// Target generation.
    pub to: Option<u32>,
    /// The plugin acted on.
    pub plugin: Option<PluginRefJson>,
    /// Quarantine before the action.
    pub quarantine_before: Option<Vec<QuarantineKeyJson>>,
    /// Complete quarantine after the action.
    pub quarantine_after: Option<Vec<QuarantineKeyJson>>,
    /// Whether the trial is cancelled.
    pub trial_cancelled: bool,
    /// The exact `current` pointer to apply.
    pub current_after: Option<u32>,
    /// Recovery phase.
    pub phase: ChangePhase,
    /// Unix seconds when the journal was written.
    pub created_at_unix: u64,
}

/// Reads `boot.json` through the local form.
///
/// # Errors
///
/// Returns [`StoreError::Io`] when the file cannot be read and
/// [`StoreError::CorruptState`] when it does not parse.
pub fn read_boot_marker_json(store: &impl StoreRoot) -> Result<BootMarkerJson, StoreError> {
    read_json(&state_path(store, "boot.json"), "boot.json")
}

/// Reads `quarantine.json` through the local form.
///
/// A missing file is an empty set. Duplicate `(id, version)` records are
/// corrupt, matching the store's fail-closed rule.
///
/// # Errors
///
/// Returns [`StoreError::Io`] for an unreadable file and
/// [`StoreError::CorruptState`] for malformed or duplicate records.
pub fn read_quarantine_json(
    store: &impl StoreRoot,
) -> Result<Vec<QuarantineEntryJson>, StoreError> {
    let path = state_path(store, "quarantine.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(StoreError::Io { path, source }),
    };
    let entries: Vec<QuarantineEntryJson> =
        serde_json::from_slice(&bytes).map_err(|_| StoreError::CorruptState {
            file: "quarantine.json",
        })?;
    let mut seen = std::collections::BTreeSet::new();
    for entry in &entries {
        if !seen.insert((entry.id.as_str(), entry.version.as_str())) {
            return Err(StoreError::CorruptState {
                file: "quarantine.json",
            });
        }
    }
    Ok(entries)
}

/// Reads `pending-change.json` through the local form.
///
/// # Errors
///
/// Returns [`StoreError::Io`] when the file cannot be read and
/// [`StoreError::CorruptState`] when it does not parse.
pub fn read_journal_json(store: &impl StoreRoot) -> Result<JournalJson, StoreError> {
    read_json(
        &state_path(store, "pending-change.json"),
        "pending-change.json",
    )
}

/// Returns the trial attempt stored in `boot.json`.
///
/// # Errors
///
/// Returns [`StoreError::CorruptState`] when there is no trial.
pub fn trial_attempt_json(store: &impl StoreRoot) -> Result<u8, StoreError> {
    read_boot_marker_json(store)?
        .trial
        .map(|trial| trial.attempt)
        .ok_or(StoreError::CorruptState { file: "boot.json" })
}

/// Returns the trial stored in `boot.json`, if any.
///
/// Read errors are treated as "no evidence"; callers use this to assert whether
/// a trial survived an action.
#[must_use]
pub fn trial_evidence_json(store: &impl StoreRoot) -> Option<TrialJson> {
    read_boot_marker_json(store)
        .ok()
        .and_then(|marker| marker.trial)
}

/// Writes a partial journal that strict recovery can complete.
///
/// `quarantine_after` is always a complete set; `plugin`, `trial_cancelled`
/// and `current_after` keep the neutral values.
///
/// # Errors
///
/// Returns [`StoreError::Io`] when the file cannot be written.
pub fn write_partial_journal(
    store: &impl StoreRoot,
    kind: ChangeKind,
    phase: ChangePhase,
    from: impl Into<Option<GenerationId>>,
    to: impl Into<Option<GenerationId>>,
) -> Result<(), StoreError> {
    write_partial_journal_with_plugin(store, kind, phase, from, to, None)
}

/// Writes a partial journal that names the plugin the action acts on.
///
/// The complete `quarantine_after` reflects the kind: `quarantine` adds the
/// plugin, `release` removes it, and the other kinds keep the current set.
/// `trial_cancelled` and `current_after` keep the neutral values.
///
/// # Errors
///
/// Returns [`StoreError::Io`] when the file cannot be written.
pub fn write_partial_journal_with_plugin(
    store: &impl StoreRoot,
    kind: ChangeKind,
    phase: ChangePhase,
    from: impl Into<Option<GenerationId>>,
    to: impl Into<Option<GenerationId>>,
    plugin: Option<PluginRef>,
) -> Result<(), StoreError> {
    let mut quarantine_after = current_quarantine_keys(store)?;
    let plugin_json = plugin.map(|plugin| PluginRefJson::from(&plugin));
    apply_plugin(&mut quarantine_after, kind, plugin_json.as_ref());

    let journal = JournalJson {
        change_version: 1,
        kind,
        from: from.into().map(GenerationId::get),
        to: to.into().map(GenerationId::get),
        plugin: plugin_json,
        quarantine_before: None,
        quarantine_after: Some(quarantine_after),
        trial_cancelled: false,
        current_after: None,
        phase,
        created_at_unix: 1_790_000_000,
    };
    write_journal(store, &journal)
}

/// Writes a partial journal with an explicit plugin and `current_after`.
///
/// `trial_cancelled` is always true; `quarantine_after` follows the same
/// kind-specific rule as [`write_partial_journal_with_plugin`].
///
/// # Errors
///
/// Returns [`StoreError::Io`] when the file cannot be written.
pub fn write_partial_journal_with_current(
    store: &impl StoreRoot,
    kind: ChangeKind,
    phase: ChangePhase,
    plugin: Option<PluginRef>,
    current_after: Option<GenerationId>,
) -> Result<(), StoreError> {
    let mut quarantine_after = current_quarantine_keys(store)?;
    let plugin_json = plugin.map(|plugin| PluginRefJson::from(&plugin));
    apply_plugin(&mut quarantine_after, kind, plugin_json.as_ref());

    let journal = JournalJson {
        change_version: 1,
        kind,
        from: None,
        to: None,
        plugin: plugin_json,
        quarantine_before: None,
        quarantine_after: Some(quarantine_after),
        trial_cancelled: true,
        current_after: current_after.map(GenerationId::get),
        phase,
        created_at_unix: 1_790_000_000,
    };
    write_journal(store, &journal)
}

/// Applies the plugin to the quarantine set according to the journal kind.
fn apply_plugin(
    quarantine_after: &mut Vec<QuarantineKeyJson>,
    kind: ChangeKind,
    plugin: Option<&PluginRefJson>,
) {
    let Some(plugin) = plugin else {
        return;
    };
    let key = QuarantineKeyJson {
        id: plugin.id.clone(),
        version: plugin.version.clone(),
    };
    match kind {
        ChangeKind::Quarantine => {
            if !quarantine_after.contains(&key) {
                quarantine_after.push(key);
            }
        }
        ChangeKind::Release => quarantine_after.retain(|entry| entry != &key),
        ChangeKind::Rollback | ChangeKind::DisableThirdParty => {}
    }
}

fn current_quarantine_keys(store: &impl StoreRoot) -> Result<Vec<QuarantineKeyJson>, StoreError> {
    Ok(read_quarantine_json(store)?
        .into_iter()
        .map(|entry| QuarantineKeyJson {
            id: entry.id,
            version: entry.version,
        })
        .collect())
}

fn write_journal(store: &impl StoreRoot, journal: &JournalJson) -> Result<(), StoreError> {
    let path = state_path(store, "pending-change.json");
    let bytes = serde_json::to_vec(journal).map_err(|_| StoreError::Invariant {
        check: "support.journal",
    })?;
    std::fs::write(&path, bytes).map_err(|source| StoreError::Io { path, source })
}
