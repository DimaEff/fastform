//! The single durable `pending-change.json` journal, `rollback_plan` and the
//! journaled rollback (`design/47 §6.1–6.3`).
//!
//! A changing action writes the journal **before** its first mutation. The
//! journal is bounded and strictly parsed: a corrupt or future file is never
//! guessed at, it fails closed into `SafeMode(CorruptJournal)`.
//!
//! `Store::open` replays a durable rollback journal before it returns, so the
//! host always reads `config.toml`/`lock.toml` from the same generation. `boot`
//! repeats the replay as an assertion before the safe-mode latch and trial.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use fastform_api::{PluginId, PluginRef, PrefixVersion};
use serde::{Deserialize, Serialize};

use crate::StoreError;
use crate::atomic::{fsync_dir, write_atomic_collecting};
use crate::boot::{
    BOOT_FILE, BootMarker, BootReport, MarkerRead, Trial, next_nonce, read_marker,
    reconstruct_last_good, write_marker,
};
use crate::data::read_bounded;
use crate::error::SafeModeReason;
use crate::failpoint::{self, FailPoint};
use crate::hash::{Hash, bytes_hash, quarantine_hash};
use crate::id::GenerationId;
use crate::limits::{
    MAX_CONFIG_TOML_BYTES, MAX_LOCK_TOML_BYTES, MAX_PLUGINS, MAX_STATE_FILE_BYTES,
};
use crate::manifest::{GenerationManifest, GenerationPlugin, GenerationSpec, TrialCause};
use crate::pointer;
use crate::quarantine;
use crate::report::{
    ActionOutcome, Activation, ActivationToken, DisabledPlugin, DowngradedPlugin,
    GenerationIdentity, QuarantineEntry, QuarantineReason, Recovery, RecoveryKind, RollbackReport,
    SafeMode, SafeModeRecord, SafeModeSource, SkippedPlugin, TrialToken,
};
use crate::safe_mode;
use crate::store::Store;
use crate::{MAX_ATTEMPTS, STORE_BOOT_VERSION};

/// File name of the durable change journal.
pub(crate) const JOURNAL_FILE: &str = "pending-change.json";

/// Confirmation message key for a rollback plan that needs consent.
const ROLLBACK_CONFIRM: &str = "store.rollback.confirm";

/// What generation a rollback should restore (`design/47 §6.1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackTarget {
    /// The current generation's parent, else `last_good`.
    Previous,
    /// A specific structurally valid generation.
    Generation(GenerationId),
    /// The structurally valid last-good generation.
    LastGood,
}

/// A resolved rollback decision, presented to the user for confirmation
/// (`design/47 §6.1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollbackPlan {
    /// The generation the profile is on now.
    pub from: GenerationId,
    /// The generation the rollback restores.
    pub to: GenerationId,
    /// Plugins whose version goes down.
    pub downgraded: Vec<DowngradedPlugin>,
    /// Whether the target snapshot differs from the live `config.toml`.
    pub config_changed: bool,
    /// Quarantined plugins the rollback would bring back into service.
    pub re_enabled: Vec<PluginRef>,
    /// `H(Q)` of the quarantine decision the plan was computed under.
    pub quarantine_hash: Hash,
    /// Whether `rollback` requires `confirmed = true`.
    pub requires_confirmation: bool,
    /// i18n key of the confirmation message.
    pub message_key: &'static str,
}

/// The journaled action (`design/47 §6.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChangeKind {
    /// A generation rollback.
    Rollback,
    /// Quarantine one plugin.
    Quarantine,
    /// Release one quarantined plugin.
    Release,
    /// Disable every non-bundled plugin.
    DisableThirdParty,
}

/// The durable phase of a journaled action (`design/47 §6.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChangePhase {
    /// Journal written, nothing restored yet.
    Prepared,
    /// The config snapshot was restored.
    ConfigRestored,
    /// The lock snapshot was restored.
    LockRestored,
    /// The quarantine decision was applied.
    QuarantineRestored,
    /// The rollback trial was written.
    TrialWritten,
    /// A quarantine decision was written.
    DecisionWritten,
    /// The action is complete.
    Done,
}

/// One `(id, version)` record of the journal quarantine payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuarantineKey {
    /// Plugin id.
    #[serde(with = "crate::report::plugin_id_serde")]
    pub(crate) id: PluginId,
    /// Exact version.
    #[serde(with = "crate::report::prefix_version_serde")]
    pub(crate) version: PrefixVersion,
}

/// The one durable journal (`design/47 §6.2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingChange {
    /// Journal schema version.
    pub(crate) change_version: u32,
    /// The action.
    pub(crate) kind: ChangeKind,
    /// Source generation.
    pub(crate) from: Option<GenerationId>,
    /// Target generation.
    pub(crate) to: Option<GenerationId>,
    /// The plugin the action acts on.
    #[serde(with = "crate::report::optional_plugin_ref_serde")]
    pub(crate) plugin: Option<PluginRef>,
    /// Quarantine before the action, for diagnostics.
    pub(crate) quarantine_before: Option<Vec<QuarantineKey>>,
    /// Complete quarantine after the action; recovery truth.
    pub(crate) quarantine_after: Option<Vec<QuarantineKey>>,
    /// Whether the action cancels the trial.
    pub(crate) trial_cancelled: bool,
    /// The exact `current` pointer to apply, when the action moves it.
    pub(crate) current_after: Option<GenerationId>,
    /// Durable phase.
    pub(crate) phase: ChangePhase,
    /// Unix seconds when the journal was written.
    pub(crate) created_at_unix: u64,
}

/// How `pending-change.json` was read.
pub(crate) enum JournalRead {
    /// No journal is pending.
    Missing,
    /// A strictly valid journal.
    Present(PendingChange),
    /// A symlink, non-file, oversized, malformed or future journal.
    Corrupt,
}

/// Whether a replay finished the recorded action or rejected its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Replay {
    /// The action was applied and the journal removed.
    Completed,
    /// The journal is readable but lacks a mandatory payload.
    Corrupt,
}

impl Store {
    /// Resolves a rollback decision without changing anything (`design/47 §6.1`).
    ///
    /// The effective target is computed under the **current** quarantine. A
    /// quarantined plugin the rollback would re-enable is listed in
    /// [`RollbackPlan::re_enabled`] and forces confirmation; a corrupt
    /// `quarantine.json` plus an unreadable generation is
    /// [`StoreError::IncompleteInventory`].
    ///
    /// # Errors
    ///
    /// [`StoreError::NoUsableGeneration`] when `current` or the target cannot be
    /// resolved, [`StoreError::IncompleteInventory`] when a corrupt quarantine
    /// cannot be completed from a readable inventory, and [`StoreError::Io`]
    /// for unreadable state.
    pub fn rollback_plan(
        &self,
        target: RollbackTarget,
        spec: Option<&GenerationSpec>,
    ) -> Result<RollbackPlan, StoreError> {
        self.require_writable()?;
        plan(self, target, spec)
    }

    /// Performs a journaled rollback (`design/47 §6.3`).
    ///
    /// The journal, the config and lock snapshots and the quarantine are
    /// written durably before `current` moves. The returned activation is a
    /// `Trial` of the restored generation and must be committed by the host.
    ///
    /// # Errors
    ///
    /// [`StoreError::RollbackPlanStale`] when the quarantine changed since
    /// [`Self::rollback_plan`], [`StoreError::ConfirmationRequired`] when the
    /// plan needs explicit consent, [`StoreError::IncompleteInventory`] for a
    /// corrupt quarantine over an unreadable inventory, and [`StoreError::Io`]
    /// when state cannot be written.
    pub fn rollback(
        &mut self,
        plan: &RollbackPlan,
        confirmed: bool,
    ) -> Result<BootReport, StoreError> {
        self.require_writable()?;
        rollback(self, plan, confirmed)
    }

    /// Quarantines exactly one `(id, version)` through the journal
    /// (`design/47 §5.3`, §6.2).
    ///
    /// When a trial is active the trial is cancelled and `current` moves to the
    /// safe `last_good` (or is removed and the store latches
    /// `QuarantineConflict`). The returned activation, if any, already passed
    /// the effective-set check.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unsupported`] on a read-only store, [`StoreError::Invariant`]
    /// when `boot.json` has a newer format, and [`StoreError::Io`] when state
    /// cannot be read or written.
    pub fn quarantine(
        &mut self,
        spec: Option<&GenerationSpec>,
        id: &PluginId,
        version: PrefixVersion,
        reason: QuarantineReason,
    ) -> Result<ActionOutcome, StoreError> {
        self.require_writable()?;
        quarantine(self, spec, id, version, reason)
    }

    /// Releases exactly one `(id, version)` through the journal
    /// (`design/47 §5.3`, §6.2).
    ///
    /// A trial and `current` are never touched; a corrupt `quarantine.json` is
    /// first materialized from the complete readable inventory, never from an
    /// empty map.
    ///
    /// # Errors
    ///
    /// The same conditions as [`Self::quarantine`].
    pub fn release(
        &mut self,
        spec: Option<&GenerationSpec>,
        id: &PluginId,
        version: PrefixVersion,
    ) -> Result<ActionOutcome, StoreError> {
        self.require_writable()?;
        release(self, spec, id, version)
    }
}

/// Whether a corrupt journal is already pending.
///
/// An explicit action must never overwrite an unreadable journal: it would
/// destroy the only record of an interrupted change. `journal_corrupt` catches
/// a corrupt file seen at open time; the re-read catches one written since.
pub(crate) fn journal_is_corrupt(store: &Store) -> Result<bool, StoreError> {
    if store.journal_corrupt() {
        return Ok(true);
    }
    Ok(match read(&store.state_dir())? {
        JournalRead::Missing => false,
        JournalRead::Corrupt => true,
        // A parseable journal that recovery would reject (missing or
        // inconsistent payload) is just as unusable: overwriting it would hide
        // an interrupted decision.
        JournalRead::Present(journal) => !payload_usable(&journal),
    })
}

/// Whether recovery can safely apply this journal.
fn payload_usable(journal: &PendingChange) -> bool {
    if journal.quarantine_after.is_none() {
        return false;
    }
    match journal.kind {
        ChangeKind::Rollback => journal.to.is_some(),
        ChangeKind::Quarantine | ChangeKind::Release | ChangeKind::DisableThirdParty => {
            decision_consistent(journal)
        }
    }
}

/// The one legal payload shape per decision kind (`design/47 §6.2`).
fn decision_consistent(journal: &PendingChange) -> bool {
    match journal.kind {
        ChangeKind::Release => !journal.trial_cancelled && journal.current_after.is_none(),
        ChangeKind::DisableThirdParty => journal.current_after.is_none(),
        ChangeKind::Quarantine => journal.trial_cancelled || journal.current_after.is_none(),
        ChangeKind::Rollback => true,
    }
}

/// The complete generation inventory of an explicit action.
///
/// `None` means at least one generation is unreadable: the action must refuse
/// rather than publish a partial set (`design/47 §5.3`, §9.8).
pub(crate) fn inventory(
    store: &Store,
    spec: Option<&GenerationSpec>,
) -> Result<Option<Vec<GenerationPlugin>>, StoreError> {
    let ids = pointer::scan_generation_ids(&store.profile_dir().join("generations"))?;
    let mut plugins = Vec::new();
    let mut complete = true;
    for id in ids {
        if let Ok(manifest) = store.load_generation(id) {
            plugins.extend(manifest.plugins.iter().map(GenerationPlugin::from));
        } else {
            crate::boot::mark_broken(
                store,
                id,
                "store.broken_generation",
                "an explicit action needs the complete generation inventory",
            )?;
            complete = false;
        }
    }
    if let Some(spec) = spec {
        plugins.extend(spec.target.plugins().iter().cloned());
    }
    if !complete {
        return Ok(None);
    }
    Ok(Some(dedupe_plugins(plugins)))
}

/// Merges duplicate `(id, version)` records, preferring a non-builtin source.
fn dedupe_plugins(plugins: Vec<GenerationPlugin>) -> Vec<GenerationPlugin> {
    let mut merged: BTreeMap<(String, PrefixVersion), GenerationPlugin> = BTreeMap::new();
    for plugin in plugins {
        let key = (plugin.id.as_str().to_owned(), plugin.version);
        match merged.get(&key) {
            Some(existing) if !existing.bundled() => {}
            _ => {
                merged.insert(key, plugin);
            }
        }
    }
    merged.into_values().collect()
}

/// The quarantine decision in force: the user's file or the fail-closed set.
pub(crate) fn base_entries(
    store: &Store,
    inventory: &[GenerationPlugin],
    now: u64,
) -> Result<(Vec<QuarantineEntry>, bool), StoreError> {
    match quarantine::read(&store.state_dir()) {
        Ok(entries) => Ok((entries, false)),
        Err(StoreError::CorruptState { .. }) => Ok((quarantine::fail_closed(inventory, now), true)),
        Err(error) => Err(error),
    }
}

/// The quarantine decision as journal keys.
pub(crate) fn keys(entries: &[QuarantineEntry]) -> Vec<QuarantineKey> {
    entries.iter().map(QuarantineKey::from).collect()
}

/// The effective activation of `generation` under `after`.
pub(crate) struct EffectiveView {
    /// Identity used to key a conflict latch.
    pub(crate) identity: GenerationIdentity,
    /// Plugins the decision disables.
    pub(crate) disabled: Vec<DisabledPlugin>,
    /// Plugins excluded from this activation.
    pub(crate) skipped: Vec<SkippedPlugin>,
    /// True when a required plugin is disabled by the decision.
    pub(crate) conflict: bool,
}

/// Computes [`EffectiveView`] for a readable generation.
pub(crate) fn effective_view(
    store: &Store,
    generation: GenerationId,
    after: &[QuarantineEntry],
) -> Option<EffectiveView> {
    let manifest = store.load_generation(generation).ok()?;
    let plugins: Vec<GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(GenerationPlugin::from)
        .collect();
    let effective = quarantine::apply(&plugins, after);
    Some(EffectiveView {
        identity: safe_mode::activation_identity(&manifest, &effective.plugins, after),
        disabled: effective.disabled,
        skipped: effective.skipped,
        conflict: effective.conflict,
    })
}

/// A `QuarantineConflict` latch written by an explicit action.
fn conflict_record(now: u64, identity: Option<GenerationIdentity>) -> SafeModeRecord {
    SafeModeRecord {
        reason: SafeModeReason::QuarantineConflict,
        since_unix: now,
        source: SafeModeSource::Explicit,
        failed_identity: identity,
        attempts: 0,
    }
}

/// The outcome of an action that refuses an incomplete inventory.
fn incomplete_outcome(store: &mut Store) -> ActionOutcome {
    refusal_outcome(store, SafeModeReason::CorruptQuarantine)
}

/// The outcome of an action that refuses to touch a corrupt journal.
fn corrupt_journal_outcome(store: &mut Store) -> ActionOutcome {
    refusal_outcome(store, SafeModeReason::CorruptJournal)
}

/// A `SafeMode` refusal without any durable write.
fn refusal_outcome(store: &mut Store, reason: SafeModeReason) -> ActionOutcome {
    let last_good = store.last_good().unwrap_or(None);
    let available_actions = safe_mode::actions(store, None, last_good);
    let warnings = store.take_warnings();
    ActionOutcome {
        activation: Some(Activation::SafeMode(SafeMode {
            reason,
            failed_generation: None,
            last_good,
            disabled: Vec::new(),
            attempts: 0,
            available_actions,
        })),
        skipped: Vec::new(),
        warnings,
    }
}

/// Journals and applies a quarantine decision (`design/47 §6.2–6.3`).
#[allow(
    clippy::too_many_lines,
    reason = "one ordered journaled action from design/47 §6.2–6.3"
)]
fn quarantine(
    store: &mut Store,
    spec: Option<&GenerationSpec>,
    id: &PluginId,
    version: PrefixVersion,
    reason: QuarantineReason,
) -> Result<ActionOutcome, StoreError> {
    let now = store.now_unix();
    if journal_is_corrupt(store)? {
        return Ok(corrupt_journal_outcome(store));
    }
    let Some(inventory) = inventory(store, spec)? else {
        return Ok(incomplete_outcome(store));
    };
    let (base, corrupt) = base_entries(store, &inventory, now)?;
    if corrupt && base.is_empty() {
        return Ok(incomplete_outcome(store));
    }
    let after = quarantine::with_entry(
        base.clone(),
        QuarantineEntry {
            id: id.clone(),
            version,
            reason,
            first_seen_at_unix: now,
            failures: 0,
        },
    );

    let mut marker = read_or_reconstruct_marker(store)?;
    let current_before = store.current()?;
    let trial_present = marker.trial.is_some();
    let last_good = match marker.last_good {
        Some(generation) => Some(generation),
        None => store.last_good()?,
    };

    let mut current_after = None;
    let mut conflict = false;
    let mut conflict_identity = None;
    let mut conflict_disabled = Vec::new();
    if trial_present {
        match last_good.and_then(|generation| effective_view(store, generation, &after)) {
            Some(view) if !view.conflict => current_after = last_good,
            Some(view) => {
                conflict = true;
                conflict_identity = Some(view.identity);
                conflict_disabled = view.disabled;
            }
            None => {
                conflict = true;
                if let Some(view) =
                    current_before.and_then(|generation| effective_view(store, generation, &after))
                {
                    conflict_identity = Some(view.identity);
                    conflict_disabled = view.disabled;
                }
            }
        }
        // Key the sticky latch to the abandoned trial target, which is the
        // activation the same `config.toml`/`lock.toml` would boot again; a
        // conflicting `last_good` may have different snapshot hashes.
        if conflict
            && let Some(view) =
                current_before.and_then(|generation| effective_view(store, generation, &after))
        {
            conflict_identity = Some(view.identity);
        }
    }

    let mut journal = PendingChange {
        change_version: 1,
        kind: ChangeKind::Quarantine,
        from: current_before,
        to: None,
        plugin: Some(PluginRef {
            id: id.clone(),
            version,
        }),
        quarantine_before: Some(keys(&base)),
        quarantine_after: Some(keys(&after)),
        trial_cancelled: trial_present,
        current_after,
        phase: ChangePhase::Prepared,
        created_at_unix: now,
    };
    write(store, &journal)?;
    failpoint::hit(FailPoint::AfterQuarantineJournalWrite);
    write_quarantine(store, &after)?;
    journal.phase = ChangePhase::DecisionWritten;
    write(store, &journal)?;
    failpoint::hit(FailPoint::AfterQuarantineDecisionWrite);

    if trial_present {
        marker.trial = None;
        if let Some(generation) = current_after {
            swap_current(store, generation)?;
        } else {
            let warnings = pointer::clear(&store.profile_dir().join(pointer::CURRENT))?;
            store.record_warnings(warnings);
        }
    }
    marker.safe_mode = if conflict {
        Some(conflict_record(now, conflict_identity))
    } else {
        None
    };
    write_marker(store, &marker)?;
    journal.phase = ChangePhase::Done;
    write(store, &journal)?;
    remove(store)?;

    let mut skipped = Vec::new();
    let activation = if trial_present {
        if conflict {
            let available_actions = safe_mode::actions(store, spec, marker.last_good);
            Some(Activation::SafeMode(SafeMode {
                reason: SafeModeReason::QuarantineConflict,
                failed_generation: current_before,
                last_good: marker.last_good,
                disabled: conflict_disabled,
                attempts: 0,
                available_actions,
            }))
        } else if let Some(generation) = current_after {
            skipped = effective_view(store, generation, &after).map_or_default(|view| view.skipped);
            Some(Activation::Normal { generation })
        } else {
            None
        }
    } else {
        None
    };
    let warnings = store.take_warnings();
    Ok(ActionOutcome {
        activation,
        skipped,
        warnings,
    })
}

/// Journals and applies a release decision (`design/47 §6.2–6.3`).
fn release(
    store: &mut Store,
    spec: Option<&GenerationSpec>,
    id: &PluginId,
    version: PrefixVersion,
) -> Result<ActionOutcome, StoreError> {
    let now = store.now_unix();
    if journal_is_corrupt(store)? {
        return Ok(corrupt_journal_outcome(store));
    }
    let Some(inventory) = inventory(store, spec)? else {
        return Ok(incomplete_outcome(store));
    };
    let (base, corrupt) = base_entries(store, &inventory, now)?;
    if corrupt && base.is_empty() {
        return Ok(incomplete_outcome(store));
    }
    let after = quarantine::without(base.clone(), id, version);

    let mut marker = read_or_reconstruct_marker(store)?;
    let current = store.current()?;
    let trial_present = marker.trial.is_some();
    let had_safe_mode = marker.safe_mode.is_some();

    let mut journal = PendingChange {
        change_version: 1,
        kind: ChangeKind::Release,
        from: None,
        to: None,
        plugin: Some(PluginRef {
            id: id.clone(),
            version,
        }),
        quarantine_before: Some(keys(&base)),
        quarantine_after: Some(keys(&after)),
        trial_cancelled: false,
        current_after: None,
        phase: ChangePhase::Prepared,
        created_at_unix: now,
    };
    write(store, &journal)?;
    failpoint::hit(FailPoint::AfterReleaseJournalWrite);
    write_quarantine(store, &after)?;
    journal.phase = ChangePhase::DecisionWritten;
    write(store, &journal)?;
    failpoint::hit(FailPoint::AfterReleaseDecisionWrite);

    // An explicit action always releases the durable latch, even when the
    // decision enumerates nothing (`design/47 §5.3`).
    marker.safe_mode = None;
    safe_mode::clear_latch(store)?;
    journal.phase = ChangePhase::Done;
    write(store, &journal)?;
    remove(store)?;

    let mut activation = None;
    let mut skipped = Vec::new();
    // A trial has priority: release never touches the trial or `current`.
    //
    // The post-journal conflict latch below is written after the journal is
    // removed. A kill in that window loses only the latch, not the decision:
    // `quarantine.json` already contains the conflicting plugin, so the next
    // boot re-detects `QuarantineConflict` through the normal/trial paths.
    if !trial_present
        && had_safe_mode
        && let Some(generation) = current
    {
        match effective_view(store, generation, &after) {
            Some(view) if view.conflict => {
                marker.safe_mode = Some(conflict_record(now, Some(view.identity)));
                write_marker(store, &marker)?;
                let available_actions = safe_mode::actions(store, spec, marker.last_good);
                activation = Some(Activation::SafeMode(SafeMode {
                    reason: SafeModeReason::QuarantineConflict,
                    failed_generation: Some(generation),
                    last_good: marker.last_good,
                    disabled: view.disabled,
                    attempts: 0,
                    available_actions,
                }));
            }
            Some(view) => {
                skipped = view.skipped;
                activation = Some(Activation::Normal { generation });
            }
            None => {}
        }
    }
    let warnings = store.take_warnings();
    Ok(ActionOutcome {
        activation,
        skipped,
        warnings,
    })
}

/// Resolves the plan without mutating the store.
fn plan(
    store: &Store,
    target: RollbackTarget,
    spec: Option<&GenerationSpec>,
) -> Result<RollbackPlan, StoreError> {
    // A corrupt quarantine must be completed from the full readable inventory
    // before any target is considered: a partial `quarantine_after` is never
    // published (`design/47 §6.1`, §9.8). Only generation plugins participate:
    // a plugin that exists solely in the live `spec` is not in any historical
    // generation, so rolling back to one cannot activate it (§6.2, U3).
    let (entries, _corrupt) = quarantine_base(store)?;

    let from = store.current()?.ok_or(StoreError::NoUsableGeneration)?;
    let from_manifest = store
        .load_generation(from)
        .map_err(|_| StoreError::NoUsableGeneration)?;

    let to = match target {
        RollbackTarget::Previous => match from_manifest.parent_gen {
            Some(parent) if store.load_generation(parent).is_ok() => parent,
            _ => match store.last_good()? {
                Some(good) if good != from && store.load_generation(good).is_ok() => good,
                _ => return Err(StoreError::NoUsableGeneration),
            },
        },
        RollbackTarget::Generation(id) => id,
        RollbackTarget::LastGood => match store.last_good()? {
            Some(good) if store.load_generation(good).is_ok() => good,
            _ => return Err(StoreError::NoUsableGeneration),
        },
    };
    let to_manifest = store.load_generation(to)?;

    let re_enabled = re_enabled(&to_manifest, &entries);
    let downgraded = downgraded(&from_manifest, &to_manifest);
    let config_changed = live_config_differs(store, &to_manifest, spec)?;
    let requires_confirmation = !downgraded.is_empty() || config_changed || !re_enabled.is_empty();

    Ok(RollbackPlan {
        from,
        to,
        downgraded,
        config_changed,
        re_enabled,
        quarantine_hash: quarantine_hash(&entries),
        requires_confirmation,
        message_key: ROLLBACK_CONFIRM,
    })
}

/// The quarantine decision in force, with the fail-closed base when corrupt.
fn quarantine_base(store: &Store) -> Result<(Vec<QuarantineEntry>, bool), StoreError> {
    match quarantine::read(&store.state_dir()) {
        Ok(entries) => Ok((entries, false)),
        Err(StoreError::CorruptState { .. }) => Ok((fail_closed_inventory(store)?, true)),
        Err(error) => Err(error),
    }
}

/// The fail-closed set from the complete readable generation inventory
/// (`design/47 §9.8`).
///
/// Every generation must be readable; a corrupt quarantine that cannot be
/// completed is not a partial decision. The live `spec` deliberately does not
/// participate: a plugin that exists only there is not in any historical
/// generation and a rollback to one cannot activate it (§6.2, U3). This keeps
/// `rollback_plan` and `rollback` (which takes no `spec`) on the same hash.
fn fail_closed_inventory(store: &Store) -> Result<Vec<QuarantineEntry>, StoreError> {
    let ids = pointer::scan_generation_ids(&store.profile_dir().join("generations"))?;
    let mut plugins: Vec<GenerationPlugin> = Vec::new();
    for id in ids {
        let manifest = store
            .load_generation(id)
            .map_err(|_| StoreError::IncompleteInventory)?;
        plugins.extend(manifest.plugins.iter().map(GenerationPlugin::from));
    }
    // A plugin shared by several generations appears once per generation. The
    // decision is a set of `(id, version)`: duplicates would change the hash,
    // make `re_enabled` repeat, and the duplicate-rejecting read-back would
    // treat the just-written file as corrupt (`design/47 §9.8`).
    let mut entries = quarantine::fail_closed(&plugins, store.now_unix());
    entries.sort_by(|left, right| {
        (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
    });
    entries.dedup_by(|left, right| left.id == right.id && left.version == right.version);
    Ok(entries)
}

/// Quarantined plugins the target generation enables.
fn re_enabled(manifest: &GenerationManifest, entries: &[QuarantineEntry]) -> Vec<PluginRef> {
    let mut plugins: Vec<PluginRef> = entries
        .iter()
        .filter_map(|entry| {
            manifest
                .plugins
                .iter()
                .find(|plugin| {
                    plugin.id == entry.id && plugin.version == entry.version && plugin.enabled
                })
                .map(|plugin| PluginRef {
                    id: plugin.id.clone(),
                    version: plugin.version,
                })
        })
        .collect();
    plugins.sort_by(|left, right| {
        (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
    });
    plugins.dedup();
    plugins
}

/// Plugins whose target version is lower than the current one.
fn downgraded(from: &GenerationManifest, to: &GenerationManifest) -> Vec<DowngradedPlugin> {
    let mut downgraded = Vec::new();
    for from_plugin in &from.plugins {
        let Some(to_plugin) = to
            .plugins
            .iter()
            .find(|candidate| candidate.id == from_plugin.id)
        else {
            continue;
        };
        if version_tuple(to_plugin.version) >= version_tuple(from_plugin.version) {
            continue;
        }
        downgraded.push(DowngradedPlugin {
            id: from_plugin.id.clone(),
            from_version: version_text(from_plugin.version),
            to_version: version_text(to_plugin.version),
        });
    }
    downgraded.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
    downgraded
}

fn version_tuple(version: PrefixVersion) -> (u16, u16, u16) {
    (version.major, version.minor, version.patch)
}

fn version_text(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

/// Whether the live `config.toml` differs from the target snapshot.
///
/// An unreadable live file falls back to the host's snapshot (`spec`), which is
/// the documented role of `spec` for a broken config; an unknown live config
/// without a spec counts as changed, the safe direction for confirmation.
fn live_config_differs(
    store: &Store,
    manifest: &GenerationManifest,
    spec: Option<&GenerationSpec>,
) -> Result<bool, StoreError> {
    let live = match read_optional(
        &store.profile_dir().join("config.toml"),
        MAX_CONFIG_TOML_BYTES,
    ) {
        Ok(bytes) => bytes,
        Err(_) => spec.map(|spec| spec.snapshot.config_toml.clone()),
    };
    let snapshot = read_bounded(
        &generation_dir(store, manifest.r#gen).join("config.toml"),
        MAX_CONFIG_TOML_BYTES,
        "config.toml",
    )
    .map_err(|_| StoreError::BrokenGeneration(manifest.r#gen))?;
    Ok(live.is_none_or(|live| live != snapshot))
}

/// Performs the ordered rollback checklist (`design/47 §6.3`).
fn rollback(
    store: &mut Store,
    plan: &RollbackPlan,
    confirmed: bool,
) -> Result<BootReport, StoreError> {
    // Step 1: structural and freshness checks.
    let current = store.current()?.ok_or(StoreError::NoUsableGeneration)?;
    if current != plan.from {
        return Err(StoreError::RollbackPlanStale);
    }
    let (entries, corrupt) = quarantine_base(store)?;
    let to_manifest = store.load_generation(plan.to)?;
    if quarantine_hash(&entries) != plan.quarantine_hash {
        return Err(StoreError::RollbackPlanStale);
    }
    if plan.requires_confirmation && !confirmed {
        return Err(StoreError::ConfirmationRequired {
            message_key: plan.message_key,
        });
    }
    let after = release_entries(&entries, &plan.re_enabled);

    // Step 2: durable journal before the first change.
    let now = store.now_unix();
    let mut journal = PendingChange {
        change_version: 1,
        kind: ChangeKind::Rollback,
        from: Some(plan.from),
        to: Some(plan.to),
        plugin: None,
        quarantine_before: Some(entries.iter().map(QuarantineKey::from).collect()),
        quarantine_after: Some(after.iter().map(QuarantineKey::from).collect()),
        trial_cancelled: false,
        current_after: None,
        phase: ChangePhase::Prepared,
        created_at_unix: now,
    };
    write(store, &journal)?;

    // Steps 3–4: byte-for-byte snapshots from the target generation.
    restore_snapshot(store, &to_manifest, Snapshot::Config)?;
    failpoint::hit(FailPoint::AfterRollbackConfigRestore);
    journal.phase = ChangePhase::ConfigRestored;
    write(store, &journal)?;
    restore_snapshot(store, &to_manifest, Snapshot::Lock)?;
    journal.phase = ChangePhase::LockRestored;
    write(store, &journal)?;
    failpoint::hit(FailPoint::AfterRollbackLockRestore);

    // Step 5: the quarantine decision is durable before trial/current. A
    // corrupt file is materialized from the fail-closed set even when the
    // confirmed plan releases nothing, so the rollback does not leave it
    // corrupt on disk.
    if corrupt || quarantine_hash(&after) != quarantine_hash(&entries) {
        write_quarantine(store, &after)?;
        failpoint::hit(FailPoint::AfterRollbackQuarantineWrite);
    }
    journal.phase = ChangePhase::QuarantineRestored;
    write(store, &journal)?;

    // Step 6: replace the trial; a completed explicit rollback releases the
    // durable safe-mode latch (`design/47 §6.3`).
    let mut marker = read_or_reconstruct_marker(store)?;
    marker.trial = Some(Trial {
        target_gen: plan.to,
        attempt: 0,
        max_attempts: MAX_ATTEMPTS,
        started_at_unix: now,
        cause: TrialCause::Rollback { to: plan.to },
        boot_nonce: next_nonce(store),
    });
    marker.safe_mode = None;
    write_marker(store, &marker)?;
    failpoint::hit(FailPoint::AfterRollbackTrialWrite);
    journal.phase = ChangePhase::TrialWritten;
    write(store, &journal)?;

    // Step 7: durable `current` swap.
    swap_current(store, plan.to)?;
    journal.phase = ChangePhase::Done;
    write(store, &journal)?;

    // Step 8: a trial activation the host must commit.
    let token = TrialToken::mint();
    store.expect_activation(ActivationToken::Trial(token));
    let last_good = marker.last_good;
    Ok(BootReport {
        boot_version: STORE_BOOT_VERSION,
        activation: Activation::Trial {
            generation: plan.to,
            attempt: 0,
            max_attempts: MAX_ATTEMPTS,
            token,
        },
        generation: Some(plan.to),
        last_good,
        recovered: Vec::new(),
        quarantined: after,
        skipped: Vec::new(),
        warnings: store.take_warnings(),
        last_failure: marker.last_failure,
        available_actions: safe_mode::actions(store, None, last_good),
        rollback: Some(RollbackReport {
            from: plan.from,
            to: plan.to,
            config_changed: plan.config_changed,
            downgraded: plan.downgraded.clone(),
            restored: true,
        }),
    })
}

/// Removes exactly `re_enabled` from the current decision.
fn release_entries(entries: &[QuarantineEntry], re_enabled: &[PluginRef]) -> Vec<QuarantineEntry> {
    entries
        .iter()
        .filter(|entry| {
            !re_enabled
                .iter()
                .any(|plugin| plugin.id == entry.id && plugin.version == entry.version)
        })
        .cloned()
        .collect()
}

/// Which live snapshot a restore replaces.
#[derive(Clone, Copy)]
enum Snapshot {
    Config,
    Lock,
}

/// Restores one live snapshot from the immutable generation directory.
fn restore_snapshot(
    store: &Store,
    manifest: &GenerationManifest,
    snapshot: Snapshot,
) -> Result<(), StoreError> {
    let (name, limit, expected) = match snapshot {
        Snapshot::Config => (
            "config.toml",
            MAX_CONFIG_TOML_BYTES,
            manifest.config_bytes_hash,
        ),
        Snapshot::Lock => ("lock.toml", MAX_LOCK_TOML_BYTES, manifest.lock_bytes_hash),
    };
    let bytes = read_bounded(
        &generation_dir(store, manifest.r#gen).join(name),
        limit,
        name,
    )
    .map_err(|_| StoreError::BrokenGeneration(manifest.r#gen))?;
    if bytes_hash(&bytes) != expected {
        return Err(StoreError::BrokenGeneration(manifest.r#gen));
    }
    let warnings = write_atomic_collecting(&store.profile_dir().join(name), &bytes)?;
    store.record_warnings(warnings);
    Ok(())
}

/// Writes the quarantine decision and verifies the resulting hash.
pub(crate) fn write_quarantine(
    store: &Store,
    entries: &[QuarantineEntry],
) -> Result<(), StoreError> {
    let expected = quarantine_hash(entries);
    let warnings = quarantine::write(&store.state_dir(), entries)?;
    store.record_warnings(warnings);
    let written = quarantine::read(&store.state_dir()).map_err(|_| StoreError::Invariant {
        check: "quarantine_after",
    })?;
    if quarantine_hash(&written) != expected {
        return Err(StoreError::Invariant {
            check: "quarantine_after",
        });
    }
    Ok(())
}

/// Writes `current` durably and surfaces directory-fsync warnings.
fn swap_current(store: &Store, generation: GenerationId) -> Result<(), StoreError> {
    let warnings = pointer::write_pointer(&store.profile_dir().join(pointer::CURRENT), generation)?;
    store.record_warnings(warnings);
    Ok(())
}

/// Reads the marker, reconstructing `last_good` when it was lost.
pub(crate) fn read_or_reconstruct_marker(store: &Store) -> Result<BootMarker, StoreError> {
    match read_marker(&store.state_dir().join(BOOT_FILE))? {
        MarkerRead::Present(marker) => Ok(marker),
        MarkerRead::Missing | MarkerRead::Corrupt => {
            let mut marker = BootMarker::empty();
            marker.last_good = reconstruct_last_good(store)?;
            Ok(marker)
        }
        MarkerRead::TooNew(_) => Err(StoreError::Invariant {
            check: "boot_marker",
        }),
    }
}

fn generation_dir(store: &Store, generation: GenerationId) -> PathBuf {
    store
        .profile_dir()
        .join("generations")
        .join(generation.to_string())
}

/// Reads a bounded file, mapping absence to `None`.
fn read_optional(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, StoreError> {
    match read_bounded(path, limit, "snapshot") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Reads and strictly parses the journal (`design/47 §6.2`).
pub(crate) fn read(state: &Path) -> Result<JournalRead, StoreError> {
    let path = state.join(JOURNAL_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            if metadata.len() > MAX_STATE_FILE_BYTES {
                return Ok(JournalRead::Corrupt);
            }
            let bytes = fs::read(&path).map_err(|source| io_error(&path, source))?;
            Ok(parse(&bytes))
        }
        Ok(_) => Ok(JournalRead::Corrupt),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(JournalRead::Missing),
        Err(source) => Err(io_error(&path, source)),
    }
}

/// Strictly parses journal bytes; anything unknown or future is corrupt.
fn parse(bytes: &[u8]) -> JournalRead {
    let Ok(journal) = serde_json::from_slice::<PendingChange>(bytes) else {
        return JournalRead::Corrupt;
    };
    if journal.change_version != 1 {
        return JournalRead::Corrupt;
    }
    if journal
        .quarantine_before
        .as_ref()
        .is_some_and(|keys| !valid_keys(keys))
        || journal
            .quarantine_after
            .as_ref()
            .is_some_and(|keys| !valid_keys(keys))
    {
        return JournalRead::Corrupt;
    }
    JournalRead::Present(journal)
}

/// Bounded, duplicate-free `(id, version)` keys.
///
/// Recovery writes this list verbatim into `quarantine.json`, whose reader
/// rejects duplicates as corrupt. Rejecting them here keeps the journal from
/// reaching a write that would leave an unreadable decision (`design/47 §6.2`,
/// §9.8).
fn valid_keys(keys: &[QuarantineKey]) -> bool {
    if keys.len() > MAX_PLUGINS {
        return false;
    }
    let mut seen = BTreeSet::new();
    keys.iter()
        .all(|key| seen.insert((key.id.as_str(), key.version)))
}

/// Writes the journal atomically, bounded by the state-file limit.
pub(crate) fn write(store: &Store, journal: &PendingChange) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(journal).map_err(|_| StoreError::Invariant {
        check: "pending_change_serialize",
    })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_STATE_FILE_BYTES {
        return Err(StoreError::LimitExceeded {
            limit: "pending_change",
        });
    }
    let warnings = write_atomic_collecting(&store.state_dir().join(JOURNAL_FILE), &bytes)?;
    store.record_warnings(warnings);
    Ok(())
}

/// Removes a completed journal durably.
pub(crate) fn remove(store: &Store) -> Result<(), StoreError> {
    let path = store.state_dir().join(JOURNAL_FILE);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error(&path, source)),
    }
    fsync_dir(&store.state_dir())
}

/// Replays a durable journal from `Store::open` (`design/47 §6.3`, F8).
///
/// Returns whether a readable journal whose payload is incomplete was found;
/// the caller keeps it and marks the store corrupt so `boot` fails closed.
pub(crate) fn replay_on_open(store: &mut Store) -> Result<bool, StoreError> {
    let JournalRead::Present(journal) = read(&store.state_dir())? else {
        return Ok(false);
    };
    // A newer `boot.json` is an environmental state, not an error: leave the
    // journal untouched and let `boot` report `SafeMode(VersionTooNew)`
    // (`design/47 §4.1`). `open` never fails or guesses on it.
    let mut marker = match read_marker(&store.state_dir().join(BOOT_FILE))? {
        MarkerRead::Present(marker) => marker,
        MarkerRead::Missing | MarkerRead::Corrupt => {
            let mut marker = BootMarker::empty();
            marker.last_good = reconstruct_last_good(store)?;
            marker
        }
        MarkerRead::TooNew(_) => return Ok(false),
    };
    if journal.kind != ChangeKind::Rollback {
        // The decision kinds replay before the host resolves the profile, so a
        // kill between `prepared` and `done` never leaves a mixed decision.
        return match apply_decision(
            store,
            &journal,
            &mut marker,
            &mut Vec::new(),
            store.now_unix(),
        )? {
            Replay::Completed => Ok(false),
            Replay::Corrupt => Ok(true),
        };
    }
    if committed(store, &journal, &marker)? {
        remove(store)?;
        return Ok(false);
    }
    match apply(
        store,
        &journal,
        &mut marker,
        &mut Vec::new(),
        store.now_unix(),
    )? {
        Replay::Completed => Ok(false),
        Replay::Corrupt => Ok(true),
    }
}

/// True when the recorded rollback already reached its durable postconditions.
///
/// Evaluated before any replay: `current == to`, no trial, byte-equal live
/// snapshots and the quarantine applied. `phase == done` alone is not enough —
/// a journal written before the snapshots were restored must still be replayed.
pub(crate) fn committed(
    store: &Store,
    journal: &PendingChange,
    marker: &BootMarker,
) -> Result<bool, StoreError> {
    let (Some(to), Some(keys)) = (journal.to, journal.quarantine_after.as_ref()) else {
        return Ok(false);
    };
    let Ok(manifest) = store.load_generation(to) else {
        return Ok(false);
    };
    if store.current()? != Some(to) || marker.trial.is_some() {
        return Ok(false);
    }
    if !snapshots_match(store, &manifest)? {
        return Ok(false);
    }
    let quarantine_applied = if journal.phase >= ChangePhase::QuarantineRestored {
        true
    } else {
        quarantine::read(&store.state_dir())
            .is_ok_and(|entries| quarantine_hash(&entries) == keys_hash(keys))
    };
    if !quarantine_applied {
        return Ok(false);
    }
    Ok(journal.phase == ChangePhase::Done || marker.last_good == Some(to))
}

/// True when the live config and lock equal the target snapshots byte-for-byte.
fn snapshots_match(store: &Store, manifest: &GenerationManifest) -> Result<bool, StoreError> {
    let dir = generation_dir(store, manifest.r#gen);
    let live_config = read_optional(
        &store.profile_dir().join("config.toml"),
        MAX_CONFIG_TOML_BYTES,
    )?;
    let live_lock = read_optional(&store.profile_dir().join("lock.toml"), MAX_LOCK_TOML_BYTES)?;
    let snapshot_config = read_optional(&dir.join("config.toml"), MAX_CONFIG_TOML_BYTES)?;
    let snapshot_lock = read_optional(&dir.join("lock.toml"), MAX_LOCK_TOML_BYTES)?;
    Ok(live_config == snapshot_config && live_lock == snapshot_lock)
}

/// Applies a rollback journal idempotently and removes it (`design/47 §6.3`).
pub(crate) fn apply(
    store: &mut Store,
    journal: &PendingChange,
    marker: &mut BootMarker,
    recovered: &mut Vec<Recovery>,
    now: u64,
) -> Result<Replay, StoreError> {
    let Some(to) = journal.to else {
        return Ok(Replay::Corrupt);
    };
    let Some(keys) = journal.quarantine_after.as_ref() else {
        return Ok(Replay::Corrupt);
    };
    let Ok(manifest) = store.load_generation(to) else {
        return Ok(Replay::Corrupt);
    };

    restore_snapshot(store, &manifest, Snapshot::Config)?;
    restore_snapshot(store, &manifest, Snapshot::Lock)?;

    let after = keys_to_entries(keys);
    let after_hash = quarantine_hash(&after);
    let already = match quarantine::read(&store.state_dir()) {
        Ok(entries) => quarantine_hash(&entries) == after_hash,
        Err(StoreError::CorruptState { .. }) => false,
        Err(error) => return Err(error),
    };
    if !already {
        write_quarantine(store, &after)?;
    }

    if marker
        .trial
        .as_ref()
        .is_none_or(|trial| trial.target_gen != to)
    {
        marker.trial = Some(Trial {
            target_gen: to,
            attempt: 0,
            max_attempts: MAX_ATTEMPTS,
            started_at_unix: now,
            cause: TrialCause::Rollback { to },
            boot_nonce: next_nonce(store),
        });
    }
    // A completed explicit rollback releases the durable latch, but only after
    // its action is durable (`design/47 §6.3`).
    marker.safe_mode = None;
    write_marker(store, marker)?;

    swap_current(store, to)?;
    remove(store)?;
    recovered.push(Recovery {
        kind: RecoveryKind::JournalCompleted,
        generation: Some(to),
        plugin: None,
        detail: String::from("pending rollback journal completed"),
    });
    Ok(Replay::Completed)
}

/// Applies a `quarantine`/`release`/`disable_third_party` journal idempotently
/// and removes it (`design/47 §6.3`).
///
/// Recovery writes `quarantine_after` verbatim, then applies `trial_cancelled`
/// exactly as recorded: `true` cancels the trial and sets `current` to
/// `current_after` (including `null`), `false` leaves both untouched. A
/// quarantine that recorded no safe current latches `QuarantineConflict`, so a
/// kill produces the same durable outcome as a clean run.
pub(crate) fn apply_decision(
    store: &mut Store,
    journal: &PendingChange,
    marker: &mut BootMarker,
    recovered: &mut Vec<Recovery>,
    now: u64,
) -> Result<Replay, StoreError> {
    let Some(keys) = journal.quarantine_after.as_ref() else {
        return Ok(Replay::Corrupt);
    };
    // A parseable but inconsistent journal is unknown intent: fail closed
    // before touching any file (`design/47 §6.2`).
    if !decision_consistent(journal) {
        return Ok(Replay::Corrupt);
    }
    let after = keys_to_entries(keys);

    let already = match quarantine::read(&store.state_dir()) {
        Ok(entries) => quarantine_hash(&entries) == quarantine_hash(&after),
        Err(StoreError::CorruptState { .. }) => false,
        Err(error) => return Err(error),
    };
    if !already {
        write_quarantine(store, &after)?;
    }

    let current_before = store.current()?;
    let conflict = journal.kind == ChangeKind::Quarantine
        && journal.trial_cancelled
        && journal.current_after.is_none();
    let conflict_identity = if conflict {
        journal
            .from
            .or(current_before)
            .and_then(|generation| effective_view(store, generation, &after))
            .map(|view| view.identity)
    } else {
        None
    };

    if journal.trial_cancelled {
        marker.trial = None;
        if let Some(generation) = journal.current_after {
            swap_current(store, generation)?;
        } else {
            let warnings = pointer::clear(&store.profile_dir().join(pointer::CURRENT))?;
            store.record_warnings(warnings);
        }
    }
    marker.safe_mode = if conflict {
        Some(conflict_record(now, conflict_identity))
    } else {
        None
    };
    write_marker(store, marker)?;
    remove(store)?;
    recovered.push(Recovery {
        kind: RecoveryKind::JournalCompleted,
        generation: journal.current_after.or(journal.to),
        plugin: journal.plugin.clone(),
        detail: String::from("pending change journal completed"),
    });
    Ok(Replay::Completed)
}

impl From<&QuarantineEntry> for QuarantineKey {
    fn from(entry: &QuarantineEntry) -> Self {
        Self {
            id: entry.id.clone(),
            version: entry.version,
        }
    }
}

/// Journal keys as quarantine entries; only `(id, version)` participates in
/// the hash, so the diagnostic fields are neutral.
fn keys_to_entries(keys: &[QuarantineKey]) -> Vec<QuarantineEntry> {
    keys.iter()
        .map(|key| QuarantineEntry {
            id: key.id.clone(),
            version: key.version,
            reason: QuarantineReason::Manual,
            first_seen_at_unix: 0,
            failures: 0,
        })
        .collect()
}

/// The quarantine hash of a journal key set.
fn keys_hash(keys: &[QuarantineKey]) -> Hash {
    quarantine_hash(&keys_to_entries(keys))
}

fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{ChangeKind, ChangePhase, JournalRead, PendingChange, QuarantineKey, parse};
    use crate::GenerationId;
    use fastform_api::{PluginId, PrefixVersion};

    fn journal_json() -> serde_json::Value {
        serde_json::json!({
            "change_version": 1,
            "kind": "rollback",
            "from": 7,
            "to": 5,
            "plugin": null,
            "quarantine_before": null,
            "quarantine_after": [{"id": "com.example.a", "version": "1.0.0"}],
            "trial_cancelled": false,
            "current_after": null,
            "phase": "prepared",
            "created_at_unix": 1_790_000_000u64
        })
    }

    #[test]
    fn journal_roundtrips_through_the_strict_schema() {
        let bytes = serde_json::to_vec(&journal_json()).expect("json");
        let JournalRead::Present(journal) = parse(&bytes) else {
            panic!("journal must parse");
        };
        assert_eq!(journal.kind, ChangeKind::Rollback);
        assert_eq!(journal.phase, ChangePhase::Prepared);
        assert_eq!(
            journal.quarantine_after,
            Some(vec![QuarantineKey {
                id: PluginId::new("com.example.a").expect("id"),
                version: PrefixVersion::new(1, 0, 0),
            }])
        );
        let text = serde_json::to_value(&journal).expect("serialize");
        assert_eq!(text["from"], serde_json::json!(7));
        assert_eq!(text["to"], serde_json::json!(5));
    }

    #[test]
    fn unknown_fields_and_future_versions_are_corrupt() {
        let mut value = journal_json();
        value["extra"] = serde_json::json!(true);
        assert!(matches!(
            parse(&serde_json::to_vec(&value).expect("json")),
            JournalRead::Corrupt
        ));

        let mut future = journal_json();
        future["change_version"] = serde_json::json!(2);
        assert!(matches!(
            parse(&serde_json::to_vec(&future).expect("json")),
            JournalRead::Corrupt
        ));
    }

    #[test]
    fn missing_payload_is_a_corrupt_journal_not_a_guess() {
        let mut value = journal_json();
        value["quarantine_after"] = serde_json::Value::Null;
        let JournalRead::Present(journal) = parse(&serde_json::to_vec(&value).expect("json"))
        else {
            panic!("the schema parses; recovery rejects the missing payload");
        };
        assert_eq!(journal.quarantine_after, None);
        assert_eq!(journal.to, Some(GenerationId::new(5).expect("generation")));
    }

    #[test]
    fn duplicate_payload_keys_are_corrupt() {
        let key = serde_json::json!({"id": "com.example.a", "version": "1.0.0"});
        let mut value = journal_json();
        value["quarantine_after"] = serde_json::Value::Array(vec![key.clone(), key]);
        assert!(matches!(
            parse(&serde_json::to_vec(&value).expect("json")),
            JournalRead::Corrupt
        ));

        let mut before = journal_json();
        before["quarantine_before"] = serde_json::Value::Array(vec![
            serde_json::json!({"id": "com.example.b", "version": "2.0.0"}),
            serde_json::json!({"id": "com.example.b", "version": "2.0.0"}),
        ]);
        assert!(matches!(
            parse(&serde_json::to_vec(&before).expect("json")),
            JournalRead::Corrupt
        ));
    }

    #[test]
    fn oversized_payload_is_corrupt() {
        let mut value = journal_json();
        let key = serde_json::json!({"id": "com.example.a", "version": "1.0.0"});
        value["quarantine_after"] =
            serde_json::Value::Array(vec![key; crate::limits::MAX_PLUGINS + 1]);
        assert!(matches!(
            parse(&serde_json::to_vec(&value).expect("json")),
            JournalRead::Corrupt
        ));
    }

    #[test]
    fn pending_change_serializes_all_strict_fields() {
        let journal = PendingChange {
            change_version: 1,
            kind: ChangeKind::Release,
            from: None,
            to: None,
            plugin: None,
            quarantine_before: None,
            quarantine_after: Some(Vec::new()),
            trial_cancelled: false,
            current_after: None,
            phase: ChangePhase::Done,
            created_at_unix: 0,
        };
        let text = serde_json::to_value(&journal).expect("serialize");
        for field in [
            "change_version",
            "kind",
            "from",
            "to",
            "plugin",
            "quarantine_before",
            "quarantine_after",
            "trial_cancelled",
            "current_after",
            "phase",
            "created_at_unix",
        ] {
            assert!(text.get(field).is_some(), "missing {field}");
        }
    }
}
