//! Durable safe mode, sticky classification and the safe-mode action list
//! (`design/47 §5.1`, §5.3–5.4).
//!
//! Safe mode is a durable record in `boot.json`, not a computed mood. This
//! module owns the two entry points that differ subtly: `--safe-mode`
//! (`BootOptions::explicit_safe_mode`, handled by `boot`, writes nothing) and
//! [`Store::enter_safe_mode`], which durably writes `source = Explicit` and
//! clears the trial.

use crate::GenerationId;
use crate::boot::{
    BOOT_FILE, BootMarker, MarkerRead, read_marker, reconstruct_last_good, write_marker,
};
use crate::error::{SafeModeReason, StoreError};
use crate::manifest::GenerationSpec;
use crate::pointer;
use crate::quarantine;
use crate::report::{
    ActionUnavailable, AvailableAction, DisabledPlugin, SafeAction, SafeMode, SafeModeRecord,
    SafeModeSource,
};
use crate::store::Store;

impl Store {
    /// Durably enters safe mode for an explicit user action (`design/47 §5.1`).
    ///
    /// The durable record has `source = Explicit` and `reason = Explicit`, and
    /// the trial is cleared: the counter must not keep accumulating while the
    /// user decides. Unlike `--safe-mode`, which applies to one boot and writes
    /// nothing, this action is the durable state.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unsupported`] on a read-only store,
    /// [`StoreError::Invariant`] when `boot.json` has a newer format (it must
    /// never be rewritten), and [`StoreError::Io`] when the marker cannot be
    /// read or written.
    pub fn enter_safe_mode(&mut self) -> Result<SafeMode, StoreError> {
        self.require_writable()?;
        enter_safe_mode(self)
    }
}

/// Writes the explicit latch and returns its report view.
fn enter_safe_mode(store: &mut Store) -> Result<SafeMode, StoreError> {
    let path = store.state_dir().join(BOOT_FILE);
    let mut marker = match read_marker(&path)? {
        MarkerRead::Present(marker) => marker,
        MarkerRead::Missing | MarkerRead::Corrupt => {
            // A lost or corrupt marker is fail-safe: the explicit action writes
            // a fresh one, reconstructing `last_good` exactly like boot does.
            let mut fresh = BootMarker::empty();
            fresh.last_good = reconstruct_last_good(store)?;
            fresh
        }
        MarkerRead::TooNew(_) => {
            // A newer format must never be rewritten (`design/47 §4.2` step 1).
            return Err(StoreError::Invariant {
                check: "boot_marker",
            });
        }
    };

    marker.trial = None;
    marker.safe_mode = Some(SafeModeRecord {
        reason: SafeModeReason::Explicit,
        since_unix: store.now_unix(),
        source: SafeModeSource::Explicit,
        failed_identity: None,
        attempts: 0,
    });
    write_marker(store, &marker)?;

    let last_good = marker.last_good;
    let current = store.current()?;
    Ok(SafeMode {
        reason: SafeModeReason::Explicit,
        failed_generation: failed_generation(SafeModeReason::Explicit, None, current, last_good),
        last_good,
        disabled: disabled_for(store, current),
        attempts: 0,
        available_actions: actions(store, None, last_good),
    })
}

/// True for the safe-mode reasons that latch across boots (`design/47 §5.1`).
///
/// A sticky latch is only released by an action or by a commit of a different
/// identity; a repeat boot with the same identity must not fall back into the
/// same crash loop.
pub(crate) fn is_sticky(reason: SafeModeReason) -> bool {
    matches!(
        reason,
        SafeModeReason::CrashLoop
            | SafeModeReason::CorruptBootMarker
            | SafeModeReason::CorruptJournal
            | SafeModeReason::CorruptQuarantine
            | SafeModeReason::QuarantineConflict
    )
}

/// The generation a safe-mode view names as failed (`design/47 §5.4`).
///
/// `CrashLoop` names the trial target; `Explicit`, `CorruptConfig` and
/// `ConfigInvalid` name the generation that would have been activated
/// (`current`); `NoUsableGeneration` names none; `CorruptBootMarker` names the
/// reconstructed `last_good`.
pub(crate) fn failed_generation(
    reason: SafeModeReason,
    target: Option<GenerationId>,
    current: Option<GenerationId>,
    last_good: Option<GenerationId>,
) -> Option<GenerationId> {
    match reason {
        SafeModeReason::CrashLoop => target,
        SafeModeReason::Explicit
        | SafeModeReason::CorruptConfig
        | SafeModeReason::ConfigInvalid => current,
        SafeModeReason::NoUsableGeneration => None,
        SafeModeReason::CorruptBootMarker => last_good,
        _ => target.or(current),
    }
}

/// The recovery actions and their real enumerability (`design/47 §5.3–5.4`).
pub(crate) fn actions(
    store: &Store,
    spec: Option<&GenerationSpec>,
    last_good: Option<GenerationId>,
) -> Vec<AvailableAction> {
    actions_for(has_third_party(store, spec), last_good)
}

/// Builds the action list from an already-decided third-party flag.
pub(crate) fn actions_for(
    third_party: bool,
    last_good: Option<GenerationId>,
) -> Vec<AvailableAction> {
    vec![
        AvailableAction {
            action: SafeAction::DisableThirdParty,
            available: third_party,
            unavailable_reason: (!third_party).then_some(ActionUnavailable::NoThirdParty),
        },
        AvailableAction {
            action: SafeAction::RollbackLastGood,
            available: last_good.is_some(),
            unavailable_reason: last_good.is_none().then_some(ActionUnavailable::NoLastGood),
        },
        AvailableAction {
            action: SafeAction::ExportDiagnostics,
            available: true,
            unavailable_reason: None,
        },
    ]
}

/// Whether disabling the third-party set would enumerate at least one plugin.
///
/// `disable_third_party` enumerates every generation directory, not only the
/// target or last-good (`design/47 §5.3`), so the report must use the same
/// inventory: a plugin that exists only in an older or disabled generation is
/// still a real reason to offer the action.
fn has_third_party(store: &Store, spec: Option<&GenerationSpec>) -> bool {
    if spec.is_some_and(|spec| spec.target.plugins().iter().any(|plugin| !plugin.bundled())) {
        return true;
    }
    let generations = store.profile_dir().join("generations");
    let Ok(ids) = pointer::scan_generation_ids(&generations) else {
        return false;
    };
    ids.into_iter().any(|id| {
        store.load_generation(id).is_ok_and(|manifest| {
            manifest
                .plugins
                .iter()
                .any(|plugin| !matches!(plugin.source, crate::SourceClass::Builtin))
        })
    })
}

/// Whether a persisted generation contains a non-builtin plugin.
pub(crate) fn third_party_in(store: &Store, generation: GenerationId) -> bool {
    store.load_generation(generation).is_ok_and(|manifest| {
        manifest
            .plugins
            .iter()
            .any(|plugin| !matches!(plugin.source, crate::SourceClass::Builtin))
    })
}

/// The plugins the current quarantine disables for `generation`.
///
/// A corrupt quarantine uses the same fail-closed set boot applies, so the
/// report does not silently claim that nothing is disabled.
fn disabled_for(store: &Store, generation: Option<GenerationId>) -> Vec<DisabledPlugin> {
    let Some(id) = generation else {
        return Vec::new();
    };
    let Ok(manifest) = store.load_generation(id) else {
        return Vec::new();
    };
    let plugins: Vec<crate::GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(crate::GenerationPlugin::from)
        .collect();
    let entries = match quarantine::read(&store.state_dir()) {
        Ok(entries) => entries,
        Err(StoreError::CorruptState { .. }) => quarantine::fail_closed(&plugins, store.now_unix()),
        Err(_) => return Vec::new(),
    };
    quarantine::apply(&plugins, &entries).disabled
}
