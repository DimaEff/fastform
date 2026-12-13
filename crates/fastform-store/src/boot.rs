//! The boot state machine: marker, pointers, trial recovery, the normal
//! activation path and cache-miss recovery (`design/47 §4.1–4.2`, §4.6–4.9,
//! §5.1–5.2, §9.6–9.8).
//!
//! `boot` returns `Ok(BootReport)` for every environmental state. `Err` is
//! reserved for a caller-contract violation (`GenerationSpec::validate`) and
//! for input/output failures that make it impossible to read or write state.
//!
//! Normal boot without changes writes nothing (`design/47 §4.5`). Cache
//! misses are not structural failures: a missing or mismatched tree is
//! re-extracted from its compressed artifact and only an absent artifact
//! yields `ArtifactUnavailable` (`design/47 §4.6`).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use fastform_api::{PluginId, PluginRef};
use serde::{Deserialize, Serialize};

use crate::StoreError;
use crate::atomic::{self, write_atomic_collecting};
use crate::data::{self, create_dir_mode, read_bounded, register_identity};
use crate::error::{SafeModeReason, StoreWarning};
use crate::failpoint::{self, FailPoint};
use crate::hash::{bytes_hash, quarantine_hash, target_set_hash};
use crate::id::GenerationId;
use crate::install::{ArtifactInput, check_component};
use crate::journal::{self, ChangeKind, JournalRead, Replay};
use crate::limits::{MAX_BOOT_JSON_BYTES, MAX_CONFIG_TOML_BYTES, MAX_LOCK_TOML_BYTES};
use crate::manifest::{
    GenerationManifest, GenerationPlugin, GenerationSpec, ManifestPlugin, SourceClass, TrialCause,
    parse_manifest, validate_lock_against_manifest,
};
use crate::pointer;
use crate::quarantine;
use crate::report::{
    Activation, ActivationToken, AvailableAction, DisabledPlugin, FailureRecord,
    GenerationIdentity, QuarantineEntry, QuarantineReason, Recovery, RecoveryKind, RetryToken,
    SafeMode, SafeModeRecord, SafeModeSource, SkipReason, SkippedPlugin, TrialToken,
};
use crate::signature::TrustStore;
use crate::store::Store;
use crate::{MAX_ATTEMPTS, STORE_BOOT_VERSION};

/// File name of the durable boot marker.
pub(crate) const BOOT_FILE: &str = "boot.json";
/// Largest `plugin.toml` read from a tree during boot.
const MAX_TREE_MANIFEST_BYTES: u64 = 1024 * 1024;
/// Largest signature file read from a tree during boot.
const MAX_SIGNATURE_BYTES: u64 = 16 * 1024;

/// One source of uniqueness within a process.
static NEXT_NONCE: AtomicU64 = AtomicU64::new(0);

/// The host's answer passed to [`Store::boot`] (`design/47 §4.1`).
#[derive(Clone, Copy, Debug)]
pub enum BootInput<'a> {
    /// The host resolved `config.toml`/`lock.toml` into a generation.
    Resolved(&'a GenerationSpec),
    /// The host could not resolve the profile.
    Unresolved(Unresolved),
}

/// Why the host could not resolve a profile (`design/47 §4.1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unresolved {
    /// No profile state exists; the store decides between first run and safe mode.
    NoProfile,
    /// `config.toml` could not be read.
    ConfigUnreadable,
    /// `config.toml` parsed but violates the contract.
    ConfigInvalid {
        /// Stable `store.*` detail code.
        code: &'static str,
    },
    /// `lock.toml` is missing.
    LockMissing,
    /// Dependency resolution failed.
    ResolveFailed {
        /// Stable `store.*` detail code.
        code: &'static str,
    },
}

/// Options accepted by [`Store::boot`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootOptions {
    /// Activate safe mode for this boot only (`--safe-mode`).
    pub explicit_safe_mode: bool,
}

/// The human-readable result of one boot (`design/47 §5.4`).
///
/// The report serializes for the report binary and the diagnostics export;
/// deserializing it is the roundtrip that [`render_report`] consumes. Tokens
/// inside [`Activation`] are in-memory capabilities and never serialize.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootReport {
    /// `boot.json` format version.
    pub boot_version: u32,
    /// What the state machine decided.
    pub activation: Activation,
    /// The activated generation, when the activation names one.
    pub generation: Option<GenerationId>,
    /// The durable last-good generation after reconciliation.
    pub last_good: Option<GenerationId>,
    /// Recoveries performed during this boot.
    pub recovered: Vec<Recovery>,
    /// The quarantine records that were in force.
    pub quarantined: Vec<QuarantineEntry>,
    /// Plugins excluded from this activation.
    pub skipped: Vec<SkippedPlugin>,
    /// Non-fatal conditions, including directory-fsync gaps.
    pub warnings: Vec<StoreWarning>,
    /// The last recorded activation failure.
    pub last_failure: Option<FailureRecord>,
    /// Recovery actions and their availability.
    pub available_actions: Vec<AvailableAction>,
    /// A rollback report, when boot completed one.
    pub rollback: Option<crate::RollbackReport>,
}

/// Why the host aborted an activation (`design/47 §4.4`).
///
/// The fault is recorded as `last_failure` and, once the trial is exhausted,
/// drives the automatic quarantine of a non-builtin plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivationFault {
    /// A plugin failed to load.
    Load {
        /// The plugin that failed.
        plugin: PluginRef,
        /// Bounded human-readable detail.
        detail: String,
    },
    /// A health check failed.
    Health {
        /// The plugin the failure is attributed to, if any.
        plugin: Option<PluginRef>,
        /// Bounded human-readable detail.
        detail: String,
    },
    /// Activation timed out.
    Timeout {
        /// The plugin the timeout is attributed to, if any.
        plugin: Option<PluginRef>,
    },
    /// A host-side failure with no plugin attribution.
    Host {
        /// Bounded human-readable detail.
        detail: String,
    },
}

/// The persisted crash counter and current trial (`design/47 §5.2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Trial {
    /// The generation under trial.
    pub(crate) target_gen: GenerationId,
    /// Failed activations so far.
    pub(crate) attempt: u8,
    /// The threshold recorded with the trial.
    pub(crate) max_attempts: u8,
    /// Unix seconds when the trial started.
    pub(crate) started_at_unix: u64,
    /// Why the trial exists.
    pub(crate) cause: TrialCause,
    /// Distinguishes boots of the same trial.
    pub(crate) boot_nonce: u64,
}

/// The durable boot marker (`design/47 §5.2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BootMarker {
    /// Marker format version.
    pub(crate) boot_version: u32,
    /// The active trial.
    pub(crate) trial: Option<Trial>,
    /// The authoritative last-good generation.
    pub(crate) last_good: Option<GenerationId>,
    /// The durable safe-mode latch.
    pub(crate) safe_mode: Option<SafeModeRecord>,
    /// The last activation failure.
    pub(crate) last_failure: Option<FailureRecord>,
}

impl BootMarker {
    /// The marker of a profile with no history.
    pub(crate) fn empty() -> Self {
        Self {
            boot_version: STORE_BOOT_VERSION,
            trial: None,
            last_good: None,
            safe_mode: None,
            last_failure: None,
        }
    }
}

/// The persisted diagnostic of a structurally broken generation.
#[derive(Debug, Serialize)]
struct BrokenRecord {
    generation: u32,
    code: String,
    detail: String,
}

/// How `state/boot.json` was read.
#[allow(
    clippy::large_enum_variant,
    reason = "the marker is moved out immediately; boxing would only add an allocation"
)]
pub(crate) enum MarkerRead {
    Missing,
    Present(BootMarker),
    Corrupt,
    TooNew(u32),
}

/// Why preparation of an effective target failed.
enum PrepareFailure {
    /// A manifest, signature, component or identity check failed.
    Structural(StoreError),
    /// A required tree is absent and its artifact did not restore it.
    ArtifactUnavailable,
    /// The quarantine disables a required plugin.
    QuarantineConflict,
}

/// One plugin's verification outcome.
enum PluginCheck {
    /// The tree and manifest verified; the signature metadata is filled for
    /// non-bundled plugins.
    Ok {
        key_id: Option<String>,
        signature: Option<crate::Hash>,
    },
    /// The tree is a cache miss and no valid artifact restored it.
    Unavailable(String),
    /// The persisted manifest, signature component or identity is invalid.
    Structural(StoreError),
}

/// A target set prepared for activation.
struct Prepared {
    plugins: Vec<GenerationPlugin>,
    skipped: Vec<SkippedPlugin>,
    disabled: Vec<DisabledPlugin>,
    signatures: BTreeMap<PluginId, (Option<String>, Option<crate::Hash>)>,
}

impl Store {
    /// Runs the boot state machine.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unsupported`] or [`StoreError::InvalidArgument`] for a
    /// `GenerationSpec` that violates the caller contract, and
    /// [`StoreError::Io`] when the store state cannot be read or written.
    #[allow(
        clippy::too_many_lines,
        reason = "the boot state machine is one ordered checklist from design/47 §4.2"
    )]
    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "design/47 §1.3 fixes the signature as `&BootOptions`"
    )]
    pub fn boot(
        &mut self,
        options: &BootOptions,
        input: BootInput<'_>,
    ) -> Result<BootReport, StoreError> {
        self.require_writable()?;
        let mut report = boot_state(self, *options, input)?;
        report.warnings.extend(self.take_warnings());
        Ok(report)
    }

    /// Commits the activation the store returned last (`design/47 §4.3`).
    ///
    /// On success the trial is cleared, `last_good` is durably pointed at the
    /// target and the safe-mode latch is released unless it was written for the
    /// same identity. A repeated commit of a consumed activation is idempotent.
    /// A quarantine recorded after activation is rechecked first; if it breaks
    /// the required target set, the store durably enters safe mode with
    /// [`SafeModeReason::QuarantineConflict`] instead of committing.
    ///
    /// # Errors
    ///
    /// [`StoreError::InvalidArgument`] for an activation `commit` cannot take,
    /// [`StoreError::Invariant`] for a token or trial that does not match the
    /// durable state, [`StoreError::SafeModeRequired`] when the latch names the
    /// same identity, and [`StoreError::Io`] when state cannot be read or
    /// written.
    pub fn commit(&mut self, activation: &Activation) -> Result<Activation, StoreError> {
        self.require_writable()?;
        commit(self, activation)
    }

    /// Records an activation failure and applies the crash counter
    /// (`design/47 §4.4`).
    ///
    /// A `Normal` activation first materializes a durable trial at attempt `0`;
    /// a repeated `Normal` with an existing trial is a no-op that returns the
    /// saved activation. A `Trial`/`Retry` activation must carry the token the
    /// store minted; a stale token is a no-op. Below [`MAX_ATTEMPTS`] the
    /// counter advances by exactly one and the store returns
    /// [`Activation::Retry`]; at the threshold it durably enters
    /// [`SafeModeReason::CrashLoop`], keeping the trial as evidence and
    /// auto-quarantining a named non-builtin plugin.
    ///
    /// # Errors
    ///
    /// [`StoreError::InvalidArgument`] for an activation `abort` cannot take,
    /// [`StoreError::Invariant`] when the durable trial does not match the
    /// activation's generation, and [`StoreError::Io`] when state cannot be
    /// read or written.
    pub fn abort(
        &mut self,
        activation: &Activation,
        fault: ActivationFault,
    ) -> Result<Activation, StoreError> {
        self.require_writable()?;
        abort(self, activation, fault)
    }

    /// Builds the durable [`BootReport`] without running a boot (`--report`).
    ///
    /// Reads `boot.json`, the pointers, `quarantine.json` and the inventory; it
    /// never writes, so it works on a store opened with
    /// [`Store::open_for_report`] (`design/47 §5.4`, §13).
    ///
    /// A missing or corrupt marker on a profile with history is a durable
    /// `SafeMode(CorruptBootMarker)` state, not an error. `Err` is reserved for
    /// unreadable state, which the caller must treat as a failed report.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when durable state cannot be read, and the pointer
    /// errors of [`Self::current`]/[`Self::last_good`].
    /// The classification follows boot's order: corrupt journal, durable
    /// latch, trial target, corrupt quarantine, then `current`. A broken
    /// generation is reported through `recovered`/`warnings` and never as
    /// `Normal`; a usable last-good is the fallback. The report never invents
    /// an activation that needs host input, so a profile with no usable
    /// generation reports `SafeMode(NoUsableGeneration)`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when durable state cannot be read, and the pointer
    /// errors of [`Self::current`]/[`Self::last_good`].
    #[allow(
        clippy::too_many_lines,
        reason = "one ordered classification checklist mirroring boot §4.2"
    )]
    pub fn read_report(&self) -> Result<BootReport, StoreError> {
        let last_good_pointer = self.last_good()?;
        let marker = match read_marker(&self.state_dir().join(BOOT_FILE))? {
            MarkerRead::Present(marker) => marker,
            MarkerRead::TooNew(_version) => {
                return self.read_safe_report(
                    SafeModeReason::VersionTooNew,
                    None,
                    last_good_pointer,
                    0,
                    Vec::new(),
                    vec![StoreWarning::new(
                        "store.version_too_new",
                        "boot.json was written by a newer build",
                    )],
                    Vec::new(),
                    None,
                );
            }
            MarkerRead::Missing | MarkerRead::Corrupt => {
                if !has_history(self)? {
                    return Ok(report(
                        self,
                        BootInput::Unresolved(Unresolved::NoProfile),
                        Activation::FirstRun,
                        None,
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        None,
                    ));
                }
                let recovered = vec![recovery(
                    RecoveryKind::CorruptBootMarker,
                    last_good_pointer,
                    "boot marker is missing or unreadable",
                )];
                let warnings = vec![StoreWarning::new(
                    "store.corrupt_boot_marker",
                    "boot marker is missing or unreadable; safe mode is reported",
                )];
                return self.read_safe_report(
                    SafeModeReason::CorruptBootMarker,
                    None,
                    last_good_pointer,
                    0,
                    recovered,
                    warnings,
                    Vec::new(),
                    None,
                );
            }
        };
        let mut recovered = Vec::new();
        let mut warnings = Vec::new();
        let last_good = marker.last_good.or(last_good_pointer);
        if last_good_pointer != marker.last_good {
            recovered.push(recovery(
                RecoveryKind::PointerReconciled,
                last_good,
                "last-good pointer follows the durable marker",
            ));
        }

        // Step 3: a corrupt journal is unknown intent; boot fails closed here.
        let journal_read = journal::read(&self.state_dir())?;
        if self.journal_corrupt() || matches!(journal_read, JournalRead::Corrupt) {
            warnings.push(StoreWarning::new(
                "store.journal_corrupt",
                "pending-change.json is corrupt; safe mode is reported",
            ));
            return self.read_safe_report(
                SafeModeReason::CorruptJournal,
                None,
                last_good,
                0,
                recovered,
                warnings,
                Vec::new(),
                marker.last_failure,
            );
        }

        // Step 5: a durable latch wins over trial and normal classification.
        if let Some(record) = marker.safe_mode {
            let current = self.current()?;
            let trial_target = marker.trial.as_ref().map(|trial| trial.target_gen);
            let failed = crate::safe_mode::failed_generation(
                record.reason,
                trial_target,
                current,
                last_good,
            );
            let disabled = crate::safe_mode::effective_activation(self, current).disabled;
            let activation = Activation::SafeMode(safe_mode(
                self,
                None,
                record.reason,
                failed,
                last_good,
                disabled,
                record.attempts,
            ));
            let (quarantined, corrupt) = self.read_quarantine_view()?;
            if corrupt {
                warnings.push(quarantine_warning());
            }
            let mut built = report(
                self,
                BootInput::Unresolved(Unresolved::NoProfile),
                activation,
                last_good,
                recovered,
                quarantined,
                Vec::new(),
                marker.last_failure,
            );
            built.warnings = warnings;
            return Ok(built);
        }

        // Step 6: the trial target must be a readable generation.
        if let Some(trial) = marker.trial {
            if self.load_generation(trial.target_gen).is_err() {
                return self.read_broken_report(
                    trial.target_gen,
                    last_good,
                    recovered,
                    warnings,
                    marker.last_failure,
                );
            }
            if self.current()? != Some(trial.target_gen) {
                recovered.push(recovery(
                    RecoveryKind::UncommittedCurrent,
                    Some(trial.target_gen),
                    "the trial's current pointer is not swapped yet",
                ));
            }
            let (quarantined, corrupt) = self.read_quarantine_view()?;
            if corrupt {
                warnings.push(quarantine_warning());
            }
            let mut built = report(
                self,
                BootInput::Unresolved(Unresolved::NoProfile),
                Activation::Trial {
                    generation: trial.target_gen,
                    attempt: trial.attempt,
                    max_attempts: trial.max_attempts,
                    token: TrialToken::mint(),
                },
                last_good,
                recovered,
                quarantined,
                Vec::new(),
                marker.last_failure,
            );
            built.warnings = warnings;
            return Ok(built);
        }

        // Step 7.1: the quarantine decision is read before the target set.
        let (quarantined, corrupt) = self.read_quarantine_view()?;
        if corrupt {
            warnings.push(quarantine_warning());
            return self.read_safe_report(
                SafeModeReason::CorruptQuarantine,
                last_good,
                last_good,
                0,
                recovered,
                warnings,
                quarantined,
                marker.last_failure,
            );
        }

        // Step 7.4: the current generation must load.
        if let Some(current) = self.current()? {
            if self.load_generation(current).is_err() {
                return self.read_broken_report(
                    current,
                    last_good,
                    recovered,
                    warnings,
                    marker.last_failure,
                );
            }
            Ok(report(
                self,
                BootInput::Unresolved(Unresolved::NoProfile),
                Activation::Normal {
                    generation: current,
                },
                last_good,
                recovered,
                quarantined,
                Vec::new(),
                marker.last_failure,
            ))
        } else {
            if let Some(good) = last_good
                && self.load_generation(good).is_ok()
            {
                recovered.push(recovery(
                    RecoveryKind::FellBackToLastGood,
                    Some(good),
                    "current is absent; the report uses last-good",
                ));
                return Ok(report(
                    self,
                    BootInput::Unresolved(Unresolved::NoProfile),
                    Activation::Normal { generation: good },
                    last_good,
                    recovered,
                    quarantined,
                    Vec::new(),
                    marker.last_failure,
                ));
            }
            self.read_safe_report(
                SafeModeReason::NoUsableGeneration,
                None,
                last_good,
                0,
                recovered,
                warnings,
                quarantined,
                marker.last_failure,
            )
        }
    }

    /// Renders a durable safe-mode state for `read_report`.
    #[allow(
        clippy::too_many_arguments,
        reason = "one report row: reason, evidence and the already-read state"
    )]
    fn read_safe_report(
        &self,
        reason: SafeModeReason,
        failed: Option<GenerationId>,
        last_good: Option<GenerationId>,
        attempts: u8,
        recovered: Vec<Recovery>,
        warnings: Vec<StoreWarning>,
        quarantined: Vec<QuarantineEntry>,
        last_failure: Option<FailureRecord>,
    ) -> Result<BootReport, StoreError> {
        let current = self.current()?;
        let disabled = crate::safe_mode::effective_activation(self, failed.or(current)).disabled;
        let activation = Activation::SafeMode(safe_mode(
            self, None, reason, failed, last_good, disabled, attempts,
        ));
        let mut report = report(
            self,
            BootInput::Unresolved(Unresolved::NoProfile),
            activation,
            last_good,
            recovered,
            quarantined,
            Vec::new(),
            last_failure,
        );
        report.warnings = warnings;
        Ok(report)
    }

    /// Reports a structurally broken generation without writing a tombstone.
    fn read_broken_report(
        &self,
        broken: GenerationId,
        last_good: Option<GenerationId>,
        mut recovered: Vec<Recovery>,
        mut warnings: Vec<StoreWarning>,
        last_failure: Option<FailureRecord>,
    ) -> Result<BootReport, StoreError> {
        recovered.push(recovery(
            RecoveryKind::BrokenGeneration,
            Some(broken),
            "generation does not parse; the report does not activate it",
        ));
        warnings.push(StoreWarning::new(
            "store.broken_generation",
            format!(
                "generation {} does not parse; the report does not activate it",
                broken.get()
            ),
        ));
        let (quarantined, corrupt) = self.read_quarantine_view()?;
        if corrupt {
            warnings.push(quarantine_warning());
        }
        if let Some(good) = last_good
            && good != broken
            && self.load_generation(good).is_ok()
        {
            recovered.push(recovery(
                RecoveryKind::FellBackToLastGood,
                Some(good),
                "broken generation; the report uses last-good",
            ));
            return Ok(report(
                self,
                BootInput::Unresolved(Unresolved::NoProfile),
                Activation::Normal { generation: good },
                last_good,
                recovered,
                quarantined,
                Vec::new(),
                last_failure,
            ));
        }
        self.read_safe_report(
            SafeModeReason::NoUsableGeneration,
            None,
            last_good,
            0,
            recovered,
            warnings,
            quarantined,
            last_failure,
        )
    }

    /// The quarantine decision and whether it is corrupt.
    ///
    /// A corrupt file yields the same fail-closed set boot applies; the caller
    /// classifies it as `SafeMode(CorruptQuarantine)` and keeps the set as
    /// evidence.
    fn read_quarantine_view(&self) -> Result<(Vec<QuarantineEntry>, bool), StoreError> {
        match quarantine::read(&self.state_dir()) {
            Ok(entries) => Ok((entries, false)),
            Err(StoreError::CorruptState { .. }) => {
                let plugins = self.report_plugins()?;
                Ok((quarantine::fail_closed(&plugins, self.now_unix()), true))
            }
            Err(error) => Err(error),
        }
    }

    /// The plugins of the readable durable inventory, for the fail-closed set.
    fn report_plugins(&self) -> Result<Vec<GenerationPlugin>, StoreError> {
        let mut selected: Vec<GenerationPlugin> = Vec::new();
        if let Some(current) = self.current()?
            && let Ok(manifest) = self.load_generation(current)
        {
            selected.extend(manifest.plugins.iter().map(GenerationPlugin::from));
        }
        if selected.is_empty()
            && let Some(good) = self.last_good()?
            && let Ok(manifest) = self.load_generation(good)
        {
            selected.extend(manifest.plugins.iter().map(GenerationPlugin::from));
        }
        if selected.is_empty() {
            for id in pointer::scan_generation_ids(&self.profile_dir().join("generations"))? {
                if let Ok(manifest) = self.load_generation(id) {
                    selected.extend(manifest.plugins.iter().map(GenerationPlugin::from));
                }
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        selected.retain(|plugin| seen.insert((plugin.id.clone(), plugin.version)));
        Ok(selected)
    }
}

/// The warning attached to a corrupt quarantine in `--report`.
fn quarantine_warning() -> StoreWarning {
    StoreWarning::new(
        "store.quarantine_corrupt",
        "quarantine.json is corrupt; the report uses the fail-closed set",
    )
}

/// Validates and performs a commit (`design/47 §4.3`).
#[allow(
    clippy::too_many_lines,
    reason = "one ordered commit checklist from design/47 §4.3"
)]
fn commit(store: &mut Store, activation: &Activation) -> Result<Activation, StoreError> {
    let target = match activation {
        Activation::Trial {
            generation, token, ..
        } => {
            if !expects_trial(store, *token) {
                return commit_stale(store, *generation);
            }
            *generation
        }
        Activation::Retry {
            generation, token, ..
        } => {
            if !expects_retry(store, *token) {
                return commit_stale(store, *generation);
            }
            *generation
        }
        Activation::Normal { generation } => {
            let mut marker = require_marker(store)?;
            if let Some(record) = marker.safe_mode
                && quarantine_refusal(record.reason)
                && latch_applies(store, record, *generation)
            {
                return Ok(quarantine_refusal_activation(
                    store,
                    record,
                    *generation,
                    marker.last_good,
                ));
            }
            if marker.last_good == Some(*generation) && marker.trial.is_none() {
                // A released sticky latch (a different current activation)
                // must not survive the commit that made the boot successful.
                crate::safe_mode::clear_reconfigured_latch(store, &mut marker, *generation)?;
                return Ok(Activation::Normal {
                    generation: *generation,
                });
            }
            return Err(StoreError::InvalidArgument { what: "activation" });
        }
        Activation::FirstRun | Activation::SafeMode(_) => {
            return Err(StoreError::InvalidArgument { what: "activation" });
        }
    };

    // Step 2: the durable trial must describe this target.
    let mut marker = require_marker(store)?;
    // A quarantine refusal always wins over the idempotent shortcut: an
    // explicit action already cancelled the trial and removed `current`, so a
    // stale activation must never report `Normal` (`design/47 §4.3`, §5.3).
    if marker.trial.is_none() {
        if let Some(record) = marker.safe_mode
            && quarantine_refusal(record.reason)
        {
            return Ok(quarantine_refusal_activation(
                store,
                record,
                target,
                marker.last_good,
            ));
        }
        // A consumed activation whose trial is already gone is idempotent only
        // when the target is both the durable last-good and the live current.
        if marker.last_good == Some(target) {
            if store.current()? != Some(target) {
                return Err(StoreError::Invariant {
                    check: "commit_current",
                });
            }
            crate::safe_mode::clear_reconfigured_latch(store, &mut marker, target)?;
            store.clear_activation_expectation();
            return Ok(Activation::Normal { generation: target });
        }
        return Err(StoreError::Invariant {
            check: "commit_trial",
        });
    }
    let Some(trial) = marker.trial.as_ref() else {
        return Err(StoreError::Invariant {
            check: "commit_trial",
        });
    };
    if trial.target_gen != target {
        return Err(StoreError::Invariant {
            check: "commit_trial",
        });
    }

    // Step 3: boot/abort already swapped `current`; this is an assertion.
    if store.current()? != Some(target) {
        return Err(StoreError::Invariant {
            check: "commit_current",
        });
    }

    // Step 4: a quarantine recorded after activation must not silently leave a
    // required plugin disabled in the generation we are about to commit.
    let manifest = store.load_generation(target)?;
    let plugins: Vec<GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(GenerationPlugin::from)
        .collect();
    let entries = match quarantine::read(&store.state_dir()) {
        Ok(entries) => entries,
        Err(StoreError::CorruptState { .. }) => {
            // Fail closed. The trial stays untouched as evidence; the latch is
            // keyed to the synthetic fail-closed target so the next boot with
            // the same corrupt file stays in safe mode.
            let now = store.now_unix();
            let synthetic = quarantine::fail_closed(&plugins, now);
            let effective = quarantine::apply(&plugins, &synthetic);
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::CorruptQuarantine,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: Some(crate::safe_mode::activation_identity(
                    &manifest,
                    &effective.plugins,
                    &synthetic,
                )),
                attempts: 0,
            });
            write_marker(store, &marker)?;
            store.clear_activation_expectation();
            return Ok(Activation::SafeMode(safe_mode(
                store,
                None,
                SafeModeReason::CorruptQuarantine,
                Some(target),
                marker.last_good,
                effective.disabled,
                0,
            )));
        }
        Err(error) => return Err(error),
    };
    let effective = quarantine::apply(&plugins, &entries);
    if effective.conflict {
        // Do not commit the trial or write `last_good`; the trial remains as
        // evidence and the durable latch blocks the next boot.
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::QuarantineConflict,
            since_unix: store.now_unix(),
            source: SafeModeSource::Automatic,
            failed_identity: Some(crate::safe_mode::activation_identity(
                &manifest,
                &effective.plugins,
                &entries,
            )),
            attempts: 0,
        });
        write_marker(store, &marker)?;
        store.clear_activation_expectation();
        return Ok(Activation::SafeMode(safe_mode(
            store,
            None,
            SafeModeReason::QuarantineConflict,
            Some(target),
            marker.last_good,
            effective.disabled,
            0,
        )));
    }
    let identity = crate::safe_mode::activation_identity(&manifest, &effective.plugins, &entries);

    // Step 5: a latch for the same identity means the profile still needs
    // safe mode; refuse before mutating the marker.
    if let Some(record) = marker.safe_mode
        && (record.failed_identity == Some(identity)
            || (record.reason == SafeModeReason::Explicit && record.failed_identity.is_none()))
    {
        return Err(StoreError::SafeModeRequired {
            reason: record.reason,
        });
    }

    // Step 6: fix the durable marker, then the pointer.
    marker.trial = None;
    marker.last_good = Some(target);
    marker.safe_mode = None;
    marker.last_failure = None;
    failpoint::hit(FailPoint::BeforeCommitMarker);
    write_marker(store, &marker)?;
    failpoint::hit(FailPoint::AfterCommitMarker);
    failpoint::hit(FailPoint::BeforeLastGoodPointer);
    write_last_good(store, Some(target))?;
    failpoint::hit(FailPoint::AfterLastGoodPointer);

    // Step 8: a pending change aimed at this target is now complete.
    remove_committed_journal(store, target)?;

    store.clear_activation_expectation();
    Ok(Activation::Normal { generation: target })
}

/// Whether a durable latch still names this generation's effective identity.
///
/// A latch written for a different identity is exactly what boot step 5
/// released as `SafeModeReconfigured`; refusing its commit would leave the
/// boot -> Normal -> commit -> `SafeMode` loop with no way out. The Trial/Retry
/// path is deliberately not scoped: an explicit action cancels the trial
/// before `commit` sees it.
fn latch_applies(store: &Store, record: SafeModeRecord, generation: GenerationId) -> bool {
    record.failed_identity.is_none_or(|failed| {
        crate::safe_mode::effective_identity(store, Some(generation)) == Some(failed)
    })
}

/// True for the safe-mode reasons that refuse a commit (`design/47 §4.3` step 4).
fn quarantine_refusal(reason: SafeModeReason) -> bool {
    matches!(
        reason,
        SafeModeReason::QuarantineConflict | SafeModeReason::CorruptQuarantine
    )
}

/// Returns the refusal activation for a durable quarantine latch.
fn quarantine_refusal_activation(
    store: &mut Store,
    record: SafeModeRecord,
    failed_generation: GenerationId,
    last_good: Option<GenerationId>,
) -> Activation {
    store.clear_activation_expectation();
    Activation::SafeMode(safe_mode(
        store,
        None,
        record.reason,
        Some(failed_generation),
        last_good,
        Vec::new(),
        record.attempts,
    ))
}

/// Documents that the token is consumed and the target already last-good.
fn commit_stale(store: &mut Store, target: GenerationId) -> Result<Activation, StoreError> {
    let marker = require_marker(store)?;
    if let Some(record) = marker.safe_mode
        && quarantine_refusal(record.reason)
        && latch_applies(store, record, target)
    {
        return Ok(quarantine_refusal_activation(
            store,
            record,
            target,
            marker.last_good,
        ));
    }
    if marker.last_good == Some(target)
        && marker.trial.is_none()
        && store.current()? == Some(target)
    {
        return Ok(Activation::Normal { generation: target });
    }
    Err(StoreError::Invariant {
        check: "commit_token",
    })
}

/// Validates and performs an abort (`design/47 §4.4`).
#[allow(
    clippy::too_many_lines,
    reason = "one ordered abort checklist from design/47 §4.4"
)]
fn abort(
    store: &mut Store,
    activation: &Activation,
    fault: ActivationFault,
) -> Result<Activation, StoreError> {
    let now = store.now_unix();
    let mut marker = require_marker(store)?;
    let (target, attempt) = match activation {
        Activation::Normal { generation } => {
            if store.current()? != Some(*generation) {
                return Err(StoreError::Invariant {
                    check: "abort_current",
                });
            }
            // Mirror boot step 5: only a sticky latch keyed to the same
            // effective identity blocks a retry. A non-sticky record, or a
            // sticky one written for another identity, can coexist with a
            // legitimate `Normal` boot and must not swallow the failure. An
            // `Explicit` record with no identity (fresh root) latches
            // unconditionally until an explicit action.
            if let Some(record) = marker.safe_mode
                && crate::safe_mode::is_sticky(record.reason)
            {
                let effective = crate::safe_mode::effective_activation(store, Some(*generation));
                let blocks = if record.reason == SafeModeReason::Explicit
                    && record.failed_identity.is_none()
                {
                    true
                } else {
                    effective.identity.is_some() && effective.identity == record.failed_identity
                };
                if blocks {
                    return saved_activation(store, &marker, *generation);
                }
            }
            if marker
                .trial
                .as_ref()
                .is_some_and(|trial| trial.target_gen == *generation)
            {
                // A trial for this generation already exists: return the saved
                // activation without resetting the counter (`design/47 §4.4`).
                return saved_activation(store, &marker, *generation);
            }
            // `abort(Normal)` starts a durable trial before counting the
            // failure, so a kill before the counter write is recoverable.
            marker.trial = Some(Trial {
                target_gen: *generation,
                attempt: 0,
                max_attempts: MAX_ATTEMPTS,
                started_at_unix: now,
                cause: TrialCause::Boot,
                boot_nonce: next_nonce(store),
            });
            write_marker(store, &marker)?;
            (*generation, 0)
        }
        Activation::Trial {
            generation, token, ..
        } => {
            if !expects_trial(store, *token) {
                return saved_activation(store, &marker, *generation);
            }
            let Some(trial) = marker.trial.as_ref() else {
                return saved_activation(store, &marker, *generation);
            };
            if trial.target_gen != *generation {
                return Err(StoreError::Invariant {
                    check: "abort_trial_target",
                });
            }
            (*generation, trial.attempt)
        }
        Activation::Retry {
            generation, token, ..
        } => {
            if !expects_retry(store, *token) {
                return saved_activation(store, &marker, *generation);
            }
            let Some(trial) = marker.trial.as_ref() else {
                return saved_activation(store, &marker, *generation);
            };
            if trial.target_gen != *generation {
                return Err(StoreError::Invariant {
                    check: "abort_trial_target",
                });
            }
            (*generation, trial.attempt)
        }
        Activation::FirstRun | Activation::SafeMode(_) => {
            return Err(StoreError::InvalidArgument { what: "activation" });
        }
    };

    let failed = attempt.saturating_add(1);
    let (code, plugin, detail) = fault_parts(fault);
    marker.last_failure = Some(FailureRecord {
        code,
        plugin: plugin.clone(),
        generation: Some(target),
        attempts: failed,
        detail: bounded(&detail),
        at_unix: now,
        at: store.now_rfc3339(),
    });

    if failed >= MAX_ATTEMPTS {
        // Step 5a: auto-quarantine a named non-builtin plugin before the
        // marker write, unioning the user's decisions and keeping the trial.
        if let Some(plugin) = plugin.as_ref()
            && is_non_builtin(store, target, plugin)
        {
            auto_quarantine(store, plugin, failed, now)?;
            failpoint::hit(FailPoint::AfterAutoQuarantineWrite);
        }

        // Step 5b–5c: the trial stays as evidence; the identity is computed
        // under the quarantine that now applies.
        let effective = crate::safe_mode::effective_activation(store, Some(target));
        let mut trial = marker.trial.clone().unwrap_or(Trial {
            target_gen: target,
            attempt: 0,
            max_attempts: MAX_ATTEMPTS,
            started_at_unix: now,
            cause: TrialCause::Boot,
            boot_nonce: next_nonce(store),
        });
        trial.attempt = failed;
        marker.trial = Some(trial);
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::CrashLoop,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: effective.identity,
            attempts: failed,
        });
        write_marker(store, &marker)?;
        failpoint::hit(FailPoint::AfterAbortCounterWrite);
        store.clear_activation_expectation();
        return Ok(Activation::SafeMode(safe_mode_with_third_party(
            effective.third_party,
            SafeModeReason::CrashLoop,
            Some(target),
            marker.last_good,
            effective.disabled,
            failed,
        )));
    }

    // Step 6: advance the counter and mint the retry capability.
    let mut trial = marker.trial.clone().unwrap_or(Trial {
        target_gen: target,
        attempt: 0,
        max_attempts: MAX_ATTEMPTS,
        started_at_unix: now,
        cause: TrialCause::Boot,
        boot_nonce: next_nonce(store),
    });
    trial.attempt = failed;
    trial.boot_nonce = next_nonce(store);
    marker.trial = Some(trial);
    write_marker(store, &marker)?;
    let token = RetryToken::mint();
    store.expect_activation(ActivationToken::Retry(token));
    Ok(Activation::Retry {
        generation: target,
        attempt: failed,
        max_attempts: MAX_ATTEMPTS,
        token,
    })
}

/// The saved activation a repeated/stale `abort` returns without a write.
fn saved_activation(
    store: &mut Store,
    marker: &BootMarker,
    generation: GenerationId,
) -> Result<Activation, StoreError> {
    if let Some(record) = marker.safe_mode {
        store.clear_activation_expectation();
        return Ok(Activation::SafeMode(safe_mode_with_third_party(
            crate::safe_mode::third_party_in(store, generation),
            record.reason,
            Some(generation),
            marker.last_good,
            Vec::new(),
            record.attempts,
        )));
    }
    let Some(trial) = marker.trial.as_ref() else {
        // The activation was already committed: the stale abort is a no-op.
        if marker.last_good == Some(generation) {
            return Ok(Activation::Normal { generation });
        }
        return Err(StoreError::Invariant {
            check: "abort_without_trial",
        });
    };
    if trial.target_gen != generation {
        return Err(StoreError::Invariant {
            check: "abort_trial_target",
        });
    }
    let token = RetryToken::mint();
    store.expect_activation(ActivationToken::Retry(token));
    Ok(Activation::Retry {
        generation,
        attempt: trial.attempt,
        max_attempts: normalized_attempts(trial.max_attempts),
        token,
    })
}

/// True when `token` is the trial token the store minted last.
fn expects_trial(store: &Store, token: TrialToken) -> bool {
    store.expected_activation() == Some(ActivationToken::Trial(token))
}

/// True when `token` is the retry token the store minted last.
fn expects_retry(store: &Store, token: RetryToken) -> bool {
    store.expected_activation() == Some(ActivationToken::Retry(token))
}

/// Reads the durable marker, requiring it to exist in a usable form.
fn require_marker(store: &Store) -> Result<BootMarker, StoreError> {
    match read_marker(&store.state_dir().join(BOOT_FILE))? {
        MarkerRead::Present(marker) => Ok(marker),
        MarkerRead::Missing | MarkerRead::Corrupt | MarkerRead::TooNew(_) => {
            Err(StoreError::Invariant {
                check: "boot_marker",
            })
        }
    }
}

/// The failure code, plugin attribution and detail of a fault.
fn fault_parts(fault: ActivationFault) -> (&'static str, Option<PluginRef>, String) {
    match fault {
        ActivationFault::Load { plugin, detail } => ("store.activation.load", Some(plugin), detail),
        ActivationFault::Health { plugin, detail } => ("store.activation.health", plugin, detail),
        ActivationFault::Timeout { plugin } => (
            "store.activation.timeout",
            plugin,
            String::from("activation timed out"),
        ),
        ActivationFault::Host { detail } => ("store.activation.host", None, detail),
    }
}

/// Whether the named plugin exists in the target and is not builtin.
///
/// An unknown plugin is never quarantined: its provenance cannot be proven, so
/// the conservative answer keeps the user's decision set untouched.
fn is_non_builtin(store: &Store, target: GenerationId, plugin: &PluginRef) -> bool {
    let Ok(manifest) = store.load_generation(target) else {
        return false;
    };
    manifest
        .plugins
        .iter()
        .find(|candidate| candidate.id == plugin.id && candidate.version == plugin.version)
        .is_some_and(|candidate| !matches!(candidate.source, SourceClass::Builtin))
}

/// Adds the automatic quarantine record for `plugin`, unioning existing ones.
fn auto_quarantine(
    store: &mut Store,
    plugin: &PluginRef,
    failures: u8,
    now: u64,
) -> Result<(), StoreError> {
    let entries = match quarantine::read(&store.state_dir()) {
        Ok(entries) => entries,
        Err(StoreError::CorruptState { .. }) => {
            // Fail closed: leave the corrupt decision untouched. The next boot
            // turns it into SafeMode(CorruptQuarantine).
            store.record_warnings(vec![StoreWarning::new(
                "store.quarantine_corrupt",
                "quarantine.json is corrupt; automatic quarantine was skipped",
            )]);
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let entries = quarantine::with_entry(
        entries,
        QuarantineEntry {
            id: plugin.id.clone(),
            version: plugin.version,
            reason: QuarantineReason::ActivationFailed,
            first_seen_at_unix: now,
            failures: u32::from(failures),
        },
    );
    let warnings = quarantine::write(&store.state_dir(), &entries)?;
    store.record_warnings(warnings);
    Ok(())
}

/// A trial's `max_attempts` clamped to the documented range.
fn normalized_attempts(value: u8) -> u8 {
    if (1..=8).contains(&value) {
        value
    } else {
        MAX_ATTEMPTS
    }
}

/// Truncates a detail to the documented byte ceiling.
fn bounded(detail: &str) -> String {
    detail.chars().take(crate::MAX_DETAIL_BYTES).collect()
}

/// Removes `pending-change.json` when its target is now committed.
///
/// A malformed or unreadable journal is left for boot to fail closed on; only a
/// journal that unambiguously names `target` is deleted.
fn remove_committed_journal(store: &Store, target: GenerationId) -> Result<(), StoreError> {
    if let JournalRead::Present(journal) = journal::read(&store.state_dir())?
        && journal.to == Some(target)
    {
        journal::remove(store)?;
    }
    Ok(())
}

/// Runs the ordered boot steps, returning a report whose warnings are filled
/// by [`Store::boot`].
#[allow(
    clippy::too_many_lines,
    reason = "the boot state machine is one ordered checklist from design/47 §4.2"
)]
fn boot_state(
    store: &mut Store,
    options: BootOptions,
    input: BootInput<'_>,
) -> Result<BootReport, StoreError> {
    if let BootInput::Resolved(spec) = input {
        spec.validate()?;
    }
    // Any activation from a previous boot is consumed by this one; only a
    // token minted below is expected by `commit`/`abort`.
    store.clear_activation_expectation();
    let now = store.now_unix();
    let marker_path = store.state_dir().join(BOOT_FILE);
    let history = has_history(store)?;

    let mut recovered: Vec<Recovery> = Vec::new();
    let marker_read = read_marker(&marker_path)?;
    let mut marker = match marker_read {
        MarkerRead::TooNew(_version) => {
            let last_good = store.last_good().unwrap_or(None);
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    SafeModeReason::VersionTooNew,
                    None,
                    last_good,
                    Vec::new(),
                    0,
                )),
                last_good,
                recovered,
                Vec::new(),
                Vec::new(),
                None,
            ));
        }
        MarkerRead::Corrupt => {
            let last_good = reconstruct_last_good(store)?;
            move_corrupt_marker(&marker_path, now)?;
            let failed_identity = crate::safe_mode::effective_identity(store, store.current()?);
            let fresh = BootMarker {
                boot_version: STORE_BOOT_VERSION,
                trial: None,
                last_good,
                safe_mode: Some(SafeModeRecord {
                    reason: SafeModeReason::CorruptBootMarker,
                    since_unix: now,
                    source: SafeModeSource::Automatic,
                    failed_identity,
                    attempts: 0,
                }),
                last_failure: None,
            };
            write_marker(store, &fresh)?;
            recovered.push(recovery(
                RecoveryKind::CorruptBootMarker,
                last_good,
                "boot marker was corrupt; a fresh marker was written",
            ));
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    SafeModeReason::CorruptBootMarker,
                    crate::safe_mode::failed_generation(
                        SafeModeReason::CorruptBootMarker,
                        None,
                        None,
                        last_good,
                    ),
                    last_good,
                    Vec::new(),
                    0,
                )),
                last_good,
                recovered,
                Vec::new(),
                Vec::new(),
                None,
            ));
        }
        MarkerRead::Missing if !history => match input {
            BootInput::Unresolved(Unresolved::NoProfile) => {
                return Ok(report(
                    store,
                    input,
                    Activation::FirstRun,
                    None,
                    recovered,
                    Vec::new(),
                    Vec::new(),
                    None,
                ));
            }
            BootInput::Unresolved(reason) => {
                let reason = unresolved_reason(reason);
                let fresh = BootMarker {
                    boot_version: STORE_BOOT_VERSION,
                    trial: None,
                    last_good: None,
                    safe_mode: Some(SafeModeRecord {
                        reason,
                        since_unix: now,
                        source: SafeModeSource::Automatic,
                        failed_identity: None,
                        attempts: 0,
                    }),
                    last_failure: None,
                };
                write_marker(store, &fresh)?;
                return Ok(report(
                    store,
                    input,
                    Activation::SafeMode(safe_mode(store, None, reason, None, None, Vec::new(), 0)),
                    None,
                    recovered,
                    Vec::new(),
                    Vec::new(),
                    None,
                ));
            }
            BootInput::Resolved(_) => BootMarker::empty(),
        },
        MarkerRead::Missing => {
            let last_good = reconstruct_last_good(store)?;
            let failed_identity = crate::safe_mode::effective_identity(store, store.current()?);
            let fresh = BootMarker {
                boot_version: STORE_BOOT_VERSION,
                trial: None,
                last_good,
                safe_mode: Some(SafeModeRecord {
                    reason: SafeModeReason::CorruptBootMarker,
                    since_unix: now,
                    source: SafeModeSource::Automatic,
                    failed_identity,
                    attempts: 0,
                }),
                last_failure: None,
            };
            write_marker(store, &fresh)?;
            recovered.push(recovery(
                RecoveryKind::CorruptBootMarker,
                last_good,
                "boot marker was lost while profile state exists",
            ));
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    SafeModeReason::CorruptBootMarker,
                    crate::safe_mode::failed_generation(
                        SafeModeReason::CorruptBootMarker,
                        None,
                        None,
                        last_good,
                    ),
                    last_good,
                    Vec::new(),
                    0,
                )),
                last_good,
                recovered,
                Vec::new(),
                Vec::new(),
                None,
            ));
        }
        MarkerRead::Present(marker) => marker,
    };

    // Step 2: reconcile the pointers with the durable marker.
    let (pointer_recoveries, pointer_warnings) =
        pointer::reconcile_pointers(store.profile_dir(), marker.last_good)?;
    recovered.extend(pointer_recoveries);
    store.record_warnings(pointer_warnings);
    marker.last_good = store.last_good()?;

    // Step 3: consume the change journal before the latch and the trial. A
    // corrupt journal is unknown intent; fail closed without touching files.
    let journal_read = journal::read(&store.state_dir())?;
    if store.journal_corrupt() || matches!(journal_read, JournalRead::Corrupt) {
        let last_good = marker.last_good;
        let failed_identity = crate::safe_mode::effective_identity(store, store.current()?);
        marker.trial = None;
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::CorruptJournal,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity,
            attempts: 0,
        });
        write_marker(store, &marker)?;
        return Ok(report(
            store,
            input,
            Activation::SafeMode(safe_mode(
                store,
                spec_of(input),
                SafeModeReason::CorruptJournal,
                None,
                last_good,
                Vec::new(),
                0,
            )),
            last_good,
            recovered,
            Vec::new(),
            Vec::new(),
            marker.last_failure,
        ));
    }
    if let JournalRead::Present(journal) = journal_read {
        let replay = match journal.kind {
            ChangeKind::Rollback => {
                // The committed shortcut runs first: a journal at `done` whose
                // durable postconditions already hold is removed, not replayed.
                if journal::committed(store, &journal, &marker)? {
                    journal::remove(store)?;
                    recovered.push(recovery(
                        RecoveryKind::JournalCompleted,
                        journal.to,
                        "committed rollback journal removed",
                    ));
                    Replay::Completed
                } else {
                    journal::apply(store, &journal, &mut marker, &mut recovered, now)?
                }
            }
            ChangeKind::Quarantine | ChangeKind::Release | ChangeKind::DisableThirdParty => {
                journal::apply_decision(store, &journal, &mut marker, &mut recovered, now)?
            }
        };
        if replay == Replay::Corrupt {
            let last_good = marker.last_good;
            let failed_identity = crate::safe_mode::effective_identity(store, store.current()?);
            marker.trial = None;
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::CorruptJournal,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity,
                attempts: 0,
            });
            write_marker(store, &marker)?;
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    SafeModeReason::CorruptJournal,
                    None,
                    last_good,
                    Vec::new(),
                    0,
                )),
                last_good,
                recovered,
                Vec::new(),
                Vec::new(),
                marker.last_failure,
            ));
        }
    }

    // Step 4: `--safe-mode` applies to this boot only and writes nothing.
    if options.explicit_safe_mode {
        let last_good = marker.last_good;
        let current = store.current()?;
        return Ok(report(
            store,
            input,
            Activation::SafeMode(safe_mode(
                store,
                spec_of(input),
                SafeModeReason::Explicit,
                crate::safe_mode::failed_generation(
                    SafeModeReason::Explicit,
                    None,
                    current,
                    last_good,
                ),
                last_good,
                Vec::new(),
                0,
            )),
            last_good,
            recovered,
            Vec::new(),
            Vec::new(),
            marker.last_failure,
        ));
    }

    // Step 5: a sticky latch (including `enter_safe_mode`'s explicit record)
    // survives a boot with the same identity.
    if let Some(record) = marker.safe_mode
        && crate::safe_mode::is_sticky(record.reason)
    {
        // Compare the one manifest-derived identity of the current effective
        // activation, not a spec-derived one: `prepare` may have disabled an
        // optional unavailable plugin, and `enabled` is part of the target-set
        // hash. A spec-derived identity would release the latch early.
        let identity = crate::safe_mode::effective_identity(store, store.current()?);
        // A config/lock edit changes only the host's spec, not `current`;
        // comparing the full identity alone would keep the latch forever.
        // Compare the two semantic hashes the edit moves, deliberately not
        // `target_set_hash`: an optional plugin that `prepare` disabled must
        // not release the latch.
        let spec_changed = match (spec_of(input), record.failed_identity) {
            // N11: an unresolvable recorded identity is treated as changed, so
            // a fixed profile can boot.
            (Some(_), None) => true,
            (Some(spec), Some(failed)) => {
                spec.config_hash != failed.config_hash || spec.lock_hash != failed.lock_hash
            }
            (None, _) => false,
        };
        let current_changed = record
            .failed_identity
            .is_some_and(|failed| identity.is_some_and(|current| current != failed));
        // An explicit record with no identity (fresh root, or an unreadable
        // current/quarantine) latches unconditionally until an explicit action.
        let reconfigured = match record.reason {
            SafeModeReason::Explicit if record.failed_identity.is_none() => false,
            _ => spec_of(input).is_some() && (spec_changed || current_changed),
        };
        if !reconfigured {
            let last_good = marker.last_good;
            // The latch stores the failed identity, not the generation; the
            // trial kept as evidence still names the generation that crashed
            // (`design/47 §5.4`).
            let trial_target = marker.trial.as_ref().map(|trial| trial.target_gen);
            let current = store.current()?;
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    record.reason,
                    crate::safe_mode::failed_generation(
                        record.reason,
                        trial_target,
                        current,
                        last_good,
                    ),
                    last_good,
                    Vec::new(),
                    record.attempts,
                )),
                last_good,
                recovered,
                Vec::new(),
                Vec::new(),
                marker.last_failure,
            ));
        }
        recovered.push(recovery(
            RecoveryKind::SafeModeReconfigured,
            marker.last_good,
            "safe-mode identity changed; resolving the new profile",
        ));
    }

    // Step 6: a trial must be recovered before the normal path.
    if let Some(trial) = marker.trial.clone()
        && let Some(report) = recover_trial(store, input, &mut marker, &trial, &mut recovered, now)?
    {
        return Ok(fill_warnings(store, report));
    }

    // Step 7: the normal path.
    normal_path(store, input, &mut marker, &mut recovered, now)
}

/// Recovers a trial (`design/47 §4.2` step 6).
///
/// Returns `Some(report)` when the boot ends here; `None` means the trial was
/// cleared (`TrialExpired`) and the normal path must continue.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered trial-recovery checklist from design/47 §4.2 step 6"
)]
fn recover_trial(
    store: &mut Store,
    input: BootInput<'_>,
    marker: &mut BootMarker,
    trial: &Trial,
    recovered: &mut Vec<Recovery>,
    now: u64,
) -> Result<Option<BootReport>, StoreError> {
    let target = trial.target_gen;
    let Ok(manifest) = store.load_generation(target) else {
        mark_broken(
            store,
            target,
            "store.broken_generation",
            "trial target is missing or structurally broken",
        )?;
        recovered.push(recovery(
            RecoveryKind::BrokenGeneration,
            Some(target),
            "trial target is broken; the trial was removed",
        ));
        marker.trial = None;
        write_marker(store, marker)?;
        let activation = fallback(store, marker, FallbackCause::Structural, recovered, now)?;
        return Ok(Some(report(
            store,
            input,
            activation,
            marker.last_good,
            recovered.clone(),
            Vec::new(),
            Vec::new(),
            marker.last_failure.clone(),
        )));
    };

    let plugins: Vec<GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(GenerationPlugin::from)
        .collect();
    let quarantine_entries = match read_quarantine_state(store, &plugins, now)? {
        QuarantineState::Clean(entries) => entries,
        QuarantineState::Corrupt(synthetic) => {
            let effective = quarantine::apply(&plugins, &synthetic);
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::CorruptQuarantine,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: Some(crate::safe_mode::activation_identity(
                    &manifest,
                    &effective.plugins,
                    &synthetic,
                )),
                attempts: 0,
            });
            write_marker(store, marker)?;
            let last_good = marker.last_good;
            return Ok(Some(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    SafeModeReason::CorruptQuarantine,
                    None,
                    last_good,
                    effective.disabled,
                    0,
                )),
                last_good,
                recovered.clone(),
                synthetic,
                effective.skipped,
                marker.last_failure.clone(),
            )));
        }
    };
    let effective = quarantine::apply(&plugins, &quarantine_entries);
    if effective.conflict {
        marker.trial = None;
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::QuarantineConflict,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: Some(crate::safe_mode::activation_identity(
                &manifest,
                &effective.plugins,
                &quarantine_entries,
            )),
            attempts: 0,
        });
        write_marker(store, marker)?;
        let last_good = marker.last_good;
        return Ok(Some(report(
            store,
            input,
            Activation::SafeMode(safe_mode(
                store,
                spec_of(input),
                SafeModeReason::QuarantineConflict,
                None,
                last_good,
                effective.disabled,
                0,
            )),
            last_good,
            recovered.clone(),
            quarantine_entries,
            effective.skipped,
            marker.last_failure.clone(),
        )));
    }

    let prepared = match prepare(store, &plugins, &quarantine_entries) {
        Ok(prepared) => prepared,
        Err(PrepareFailure::ArtifactUnavailable) => {
            marker.trial = None;
            write_marker(store, marker)?;
            let activation = fallback(store, marker, FallbackCause::Artifact, recovered, now)?;
            return Ok(Some(report(
                store,
                input,
                activation,
                marker.last_good,
                recovered.clone(),
                quarantine_entries,
                Vec::new(),
                marker.last_failure.clone(),
            )));
        }
        Err(PrepareFailure::Structural(error)) => {
            mark_broken(
                store,
                target,
                error.store_code(),
                "trial target failed §3.5 verification",
            )?;
            recovered.push(recovery(
                RecoveryKind::BrokenGeneration,
                Some(target),
                "trial target failed §3.5 verification",
            ));
            marker.trial = None;
            write_marker(store, marker)?;
            let activation = fallback(store, marker, FallbackCause::Structural, recovered, now)?;
            return Ok(Some(report(
                store,
                input,
                activation,
                marker.last_good,
                recovered.clone(),
                quarantine_entries,
                Vec::new(),
                marker.last_failure.clone(),
            )));
        }
        Err(PrepareFailure::QuarantineConflict) => {
            marker.trial = None;
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::QuarantineConflict,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: Some(crate::safe_mode::activation_identity(
                    &manifest,
                    &effective.plugins,
                    &quarantine_entries,
                )),
                attempts: 0,
            });
            write_marker(store, marker)?;
            let last_good = marker.last_good;
            return Ok(Some(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    spec_of(input),
                    SafeModeReason::QuarantineConflict,
                    None,
                    last_good,
                    effective.disabled,
                    0,
                )),
                last_good,
                recovered.clone(),
                quarantine_entries,
                effective.skipped,
                marker.last_failure.clone(),
            )));
        }
    };

    // Step 6b: a human edit to the live config beats the trial.
    if !snapshot_matches_live(store, target)? {
        marker.trial = None;
        write_marker(store, marker)?;
        recovered.push(recovery(
            RecoveryKind::TrialExpired,
            Some(target),
            "live config.toml/lock.toml differs from the trial snapshot",
        ));
        return Ok(None);
    }

    // Step 6c–6d: the crash counter.
    let attempts = trial.attempt;
    if attempts >= MAX_ATTEMPTS || attempts == u8::MAX {
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::CrashLoop,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: Some(crate::safe_mode::activation_identity(
                &manifest,
                &prepared.plugins,
                &quarantine_entries,
            )),
            attempts,
        });
        write_marker(store, marker)?;
        return Ok(Some(report(
            store,
            input,
            Activation::SafeMode(safe_mode(
                store,
                spec_of(input),
                SafeModeReason::CrashLoop,
                Some(target),
                marker.last_good,
                prepared.disabled,
                attempts,
            )),
            marker.last_good,
            recovered.clone(),
            quarantine_entries,
            prepared.skipped,
            marker.last_failure.clone(),
        )));
    }
    let failed = attempts.saturating_add(1);
    if failed >= MAX_ATTEMPTS {
        marker.trial = Some(Trial {
            attempt: failed,
            ..trial.clone()
        });
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::CrashLoop,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: Some(crate::safe_mode::activation_identity(
                &manifest,
                &prepared.plugins,
                &quarantine_entries,
            )),
            attempts: failed,
        });
        write_marker(store, marker)?;
        return Ok(Some(report(
            store,
            input,
            Activation::SafeMode(safe_mode(
                store,
                spec_of(input),
                SafeModeReason::CrashLoop,
                Some(target),
                marker.last_good,
                prepared.disabled,
                failed,
            )),
            marker.last_good,
            recovered.clone(),
            quarantine_entries,
            prepared.skipped,
            marker.last_failure.clone(),
        )));
    }

    // Step 6e–6g: advance the counter, repair `current`, retry.
    marker.trial = Some(Trial {
        attempt: failed,
        boot_nonce: next_nonce(store),
        ..trial.clone()
    });
    write_marker(store, marker)?;
    failpoint::hit(FailPoint::BeforeCurrentSwap);
    if store.current()? != Some(target) {
        write_current(store, target)?;
    }
    failpoint::hit(FailPoint::AfterCurrentSwap);
    recovered.push(recovery(
        RecoveryKind::TrialRetried,
        Some(target),
        "trial recovered; the attempt counter advanced",
    ));
    let token = TrialToken::mint();
    store.expect_activation(ActivationToken::Trial(token));
    Ok(Some(report(
        store,
        input,
        Activation::Trial {
            generation: target,
            attempt: failed,
            max_attempts: MAX_ATTEMPTS,
            token,
        },
        marker.last_good,
        recovered.clone(),
        quarantine_entries,
        prepared.skipped,
        marker.last_failure.clone(),
    )))
}

/// Runs the normal path (`design/47 §4.2` step 7).
#[allow(
    clippy::too_many_lines,
    reason = "one ordered normal-boot checklist from design/47 §4.2 step 7"
)]
fn normal_path(
    store: &mut Store,
    input: BootInput<'_>,
    marker: &mut BootMarker,
    recovered: &mut Vec<Recovery>,
    now: u64,
) -> Result<BootReport, StoreError> {
    let spec = match input {
        BootInput::Unresolved(reason) => {
            let reason = unresolved_reason(reason);
            marker.trial = None;
            marker.safe_mode = Some(SafeModeRecord {
                reason,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: None,
                attempts: 0,
            });
            write_marker(store, marker)?;
            let last_good = marker.last_good;
            let current = store.current()?;
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    None,
                    reason,
                    crate::safe_mode::failed_generation(reason, None, current, last_good),
                    last_good,
                    Vec::new(),
                    0,
                )),
                last_good,
                recovered.clone(),
                Vec::new(),
                Vec::new(),
                marker.last_failure.clone(),
            ));
        }
        BootInput::Resolved(spec) => spec,
    };

    // 7.1: apply the current quarantine before `target_set_hash`.
    let (quarantine_entries, corrupt) = match quarantine::read(&store.state_dir()) {
        Ok(entries) => (entries, false),
        Err(StoreError::CorruptState { .. }) => {
            (quarantine::fail_closed(spec.target.plugins(), now), true)
        }
        Err(error) => return Err(error),
    };
    if corrupt {
        let effective = quarantine::apply(spec.target.plugins(), &quarantine_entries);
        marker.trial = None;
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::CorruptQuarantine,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: Some(identity_of_spec(
                spec,
                &effective.plugins,
                &quarantine_entries,
            )),
            attempts: 0,
        });
        write_marker(store, marker)?;
        return Ok(report(
            store,
            input,
            Activation::SafeMode(safe_mode(
                store,
                Some(spec),
                SafeModeReason::CorruptQuarantine,
                marker.last_good,
                marker.last_good,
                effective.disabled,
                0,
            )),
            marker.last_good,
            recovered.clone(),
            quarantine_entries,
            effective.skipped,
            marker.last_failure.clone(),
        ));
    }

    // 7.2: verify trees, manifests, signatures and components.
    let prepared = match prepare(store, spec.target.plugins(), &quarantine_entries) {
        Ok(prepared) => prepared,
        Err(PrepareFailure::QuarantineConflict) => {
            let effective = quarantine::apply(spec.target.plugins(), &quarantine_entries);
            marker.trial = None;
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::QuarantineConflict,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: Some(identity_of_spec(
                    spec,
                    &effective.plugins,
                    &quarantine_entries,
                )),
                attempts: 0,
            });
            write_marker(store, marker)?;
            return Ok(report(
                store,
                input,
                Activation::SafeMode(safe_mode(
                    store,
                    Some(spec),
                    SafeModeReason::QuarantineConflict,
                    marker.last_good,
                    marker.last_good,
                    effective.disabled,
                    0,
                )),
                marker.last_good,
                recovered.clone(),
                quarantine_entries,
                effective.skipped,
                marker.last_failure.clone(),
            ));
        }
        Err(PrepareFailure::ArtifactUnavailable) => {
            let activation = fallback(store, marker, FallbackCause::Artifact, recovered, now)?;
            return Ok(report(
                store,
                input,
                activation,
                marker.last_good,
                recovered.clone(),
                quarantine_entries,
                Vec::new(),
                marker.last_failure.clone(),
            ));
        }
        Err(PrepareFailure::Structural(error)) => {
            if let Some(victim) = current_or_identity_match(store, spec, &quarantine_entries)?
                && mark_broken(
                    store,
                    victim,
                    error.store_code(),
                    "§3.5 verification failed",
                )?
            {
                recovered.push(recovery(
                    RecoveryKind::BrokenGeneration,
                    Some(victim),
                    "§3.5 verification failed",
                ));
            }
            let activation = fallback(store, marker, FallbackCause::Structural, recovered, now)?;
            return Ok(report(
                store,
                input,
                activation,
                marker.last_good,
                recovered.clone(),
                quarantine_entries,
                Vec::new(),
                marker.last_failure.clone(),
            ));
        }
    };

    // 7.3: identity of the effective target.
    let identity = identity_of_spec(spec, &prepared.plugins, &quarantine_entries);

    // 7.4: an unchanged current generation is reused without writing.
    let current = store.current()?;
    if let Some(id) = current
        && !is_broken(store, id)?
    {
        match store.load_generation(id) {
            Ok(manifest) if manifest.identity() == identity => {
                return Ok(report(
                    store,
                    input,
                    Activation::Normal { generation: id },
                    marker.last_good,
                    recovered.clone(),
                    quarantine_entries,
                    prepared.skipped,
                    marker.last_failure.clone(),
                ));
            }
            Ok(_) => {}
            Err(_) => {
                if mark_broken(
                    store,
                    id,
                    "store.broken_generation",
                    "current generation failed structural validation",
                )? {
                    recovered.push(recovery(
                        RecoveryKind::BrokenGeneration,
                        Some(id),
                        "current generation failed structural validation",
                    ));
                }
                // Demote a tombstoned last-good before considering it as the
                // fallback target (design/47 §4.6).
                demote_broken_last_good(store, marker, recovered)?;
                // A broken current whose target is the healthy last-good
                // generation falls back to it instead of starting an identical
                // trial (design/47 §4.7 "generation.toml битый").
                if let Some(good) = marker.last_good
                    && !is_broken(store, good)?
                    && store
                        .load_generation(good)
                        .is_ok_and(|manifest| manifest.identity() == identity)
                {
                    if store.current()? != Some(good) {
                        write_current(store, good)?;
                    }
                    recovered.push(recovery(
                        RecoveryKind::FellBackToLastGood,
                        Some(good),
                        "broken current restored from last-good",
                    ));
                    return Ok(report(
                        store,
                        input,
                        Activation::Normal { generation: good },
                        marker.last_good,
                        recovered.clone(),
                        quarantine_entries,
                        prepared.skipped,
                        marker.last_failure.clone(),
                    ));
                }
            }
        }
    }

    // 7.5: reuse an existing generation with the same identity, else create one.
    let generations = store.profile_dir().join("generations");
    let ids = pointer::scan_generation_ids(&generations)?;
    let mut reusable = None;
    for id in &ids {
        if Some(*id) == current || is_broken(store, *id)? {
            continue;
        }
        if let Ok(manifest) = store.load_generation(*id)
            && manifest.identity() == identity
        {
            reusable = Some(*id);
            break;
        }
    }

    let generation = if let Some(id) = reusable {
        id
    } else {
        {
            let max = ids.last().map_or(0, |id| id.get());
            let next = max.saturating_add(1);
            if next > 999_999 {
                store.record_warnings(vec![StoreWarning::new(
                    "store.generation_exhausted",
                    "generation id space is exhausted; no new generation can be created",
                )]);
                marker.trial = None;
                marker.safe_mode = Some(SafeModeRecord {
                    reason: SafeModeReason::NoUsableGeneration,
                    since_unix: now,
                    source: SafeModeSource::Automatic,
                    failed_identity: None,
                    attempts: 0,
                });
                write_marker(store, marker)?;
                return Ok(report(
                    store,
                    input,
                    Activation::SafeMode(safe_mode(
                        store,
                        Some(spec),
                        SafeModeReason::NoUsableGeneration,
                        None,
                        marker.last_good,
                        prepared.disabled,
                        0,
                    )),
                    marker.last_good,
                    recovered.clone(),
                    quarantine_entries,
                    prepared.skipped,
                    marker.last_failure.clone(),
                ));
            }
            let next = GenerationId::new(next)?;
            let parent = current.filter(|id| store.load_generation(*id).is_ok());
            let manifest =
                build_manifest(store, next, parent, spec, &prepared, &quarantine_entries);
            create_generation(store, &manifest, spec)?;
            next
        }
    };

    // 7.6: durable trial.
    failpoint::hit(FailPoint::BeforeTrialWrite);
    marker.trial = Some(Trial {
        target_gen: generation,
        attempt: 0,
        max_attempts: MAX_ATTEMPTS,
        started_at_unix: now,
        cause: TrialCause::Boot,
        boot_nonce: next_nonce(store),
    });
    write_marker(store, marker)?;
    failpoint::hit(FailPoint::AfterTrialWrite);

    // 7.7: durable `current` swap.
    failpoint::hit(FailPoint::BeforeCurrentSwap);
    write_current(store, generation)?;
    failpoint::hit(FailPoint::AfterCurrentSwap);

    // 7.8: trial token is in memory only.
    failpoint::hit(FailPoint::AfterBootReturn);
    let token = TrialToken::mint();
    store.expect_activation(ActivationToken::Trial(token));
    Ok(report(
        store,
        input,
        Activation::Trial {
            generation,
            attempt: 0,
            max_attempts: MAX_ATTEMPTS,
            token,
        },
        marker.last_good,
        recovered.clone(),
        quarantine_entries,
        prepared.skipped,
        marker.last_failure.clone(),
    ))
}

/// Why the store falls back to `last_good`.
#[derive(Clone, Copy)]
enum FallbackCause {
    /// A manifest, signature, component or identity failure.
    Structural,
    /// A required tree is missing and its artifact did not restore it.
    Artifact,
}

/// Repairs `current` to `last_good` or enters safe mode (`design/47 §4.2`).
#[allow(
    clippy::too_many_lines,
    reason = "one ordered fallback checklist from design/47 §4.2 and §4.6"
)]
fn fallback(
    store: &mut Store,
    marker: &mut BootMarker,
    cause: FallbackCause,
    recovered: &mut Vec<Recovery>,
    now: u64,
) -> Result<Activation, StoreError> {
    marker.trial = None;

    let mut last_good = marker.last_good;
    if let Some(good) = last_good
        && is_broken(store, good)?
    {
        last_good = newest_usable(store, Some(good))?;
        marker.last_good = last_good;
        write_last_good(store, last_good)?;
        // Persist the authoritative marker together with the pointer.
        write_marker(store, marker)?;
        recovered.push(recovery(
            RecoveryKind::LastGoodDemoted,
            Some(good),
            "last-good generation is broken; demoted once",
        ));
    }

    let Some(candidate) = last_good else {
        let reason = match cause {
            FallbackCause::Structural => SafeModeReason::NoUsableGeneration,
            FallbackCause::Artifact => SafeModeReason::ArtifactUnavailable,
        };
        marker.safe_mode = Some(SafeModeRecord {
            reason,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: None,
            attempts: 0,
        });
        write_marker(store, marker)?;
        return Ok(Activation::SafeMode(safe_mode(
            store,
            None,
            reason,
            None,
            None,
            Vec::new(),
            0,
        )));
    };

    if store.load_generation(candidate).is_err() {
        mark_broken(
            store,
            candidate,
            "store.broken_generation",
            "last-good generation failed structural validation",
        )?;
        recovered.push(recovery(
            RecoveryKind::BrokenGeneration,
            Some(candidate),
            "last-good generation failed structural validation",
        ));
        let replacement = newest_usable(store, Some(candidate))?;
        marker.last_good = replacement;
        write_last_good(store, replacement)?;
        let Some(replacement) = replacement else {
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::NoUsableGeneration,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: None,
                attempts: 0,
            });
            write_marker(store, marker)?;
            return Ok(Activation::SafeMode(safe_mode(
                store,
                None,
                SafeModeReason::NoUsableGeneration,
                None,
                None,
                Vec::new(),
                0,
            )));
        };
        return fallback_from_manifest(store, marker, replacement, recovered, now);
    }

    fallback_from_manifest(store, marker, candidate, recovered, now)
}

/// The second half of [`fallback`] once a structurally valid candidate exists.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered fallback checklist from design/47 §4.2 and §4.6"
)]
fn fallback_from_manifest(
    store: &mut Store,
    marker: &mut BootMarker,
    candidate: GenerationId,
    recovered: &mut Vec<Recovery>,
    now: u64,
) -> Result<Activation, StoreError> {
    let manifest = store.load_generation(candidate)?;
    let plugins: Vec<GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(GenerationPlugin::from)
        .collect();
    let quarantine_entries = match read_quarantine_state(store, &plugins, now)? {
        QuarantineState::Clean(entries) => entries,
        QuarantineState::Corrupt(synthetic) => {
            let effective = quarantine::apply(&plugins, &synthetic);
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::CorruptQuarantine,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: Some(crate::safe_mode::activation_identity(
                    &manifest,
                    &effective.plugins,
                    &synthetic,
                )),
                attempts: 0,
            });
            write_marker(store, marker)?;
            return Ok(Activation::SafeMode(safe_mode(
                store,
                None,
                SafeModeReason::CorruptQuarantine,
                Some(candidate),
                Some(candidate),
                effective.disabled,
                0,
            )));
        }
    };
    let effective = quarantine::apply(&plugins, &quarantine_entries);
    if effective.conflict {
        marker.safe_mode = Some(SafeModeRecord {
            reason: SafeModeReason::QuarantineConflict,
            since_unix: now,
            source: SafeModeSource::Automatic,
            failed_identity: Some(crate::safe_mode::activation_identity(
                &manifest,
                &effective.plugins,
                &quarantine_entries,
            )),
            attempts: 0,
        });
        write_marker(store, marker)?;
        return Ok(Activation::SafeMode(safe_mode(
            store,
            None,
            SafeModeReason::QuarantineConflict,
            Some(candidate),
            Some(candidate),
            effective.disabled,
            0,
        )));
    }

    match prepare(store, &plugins, &quarantine_entries) {
        Ok(_) => {}
        Err(PrepareFailure::QuarantineConflict) => {
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::QuarantineConflict,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: Some(crate::safe_mode::activation_identity(
                    &manifest,
                    &effective.plugins,
                    &quarantine_entries,
                )),
                attempts: 0,
            });
            write_marker(store, marker)?;
            return Ok(Activation::SafeMode(safe_mode(
                store,
                None,
                SafeModeReason::QuarantineConflict,
                Some(candidate),
                Some(candidate),
                effective.disabled,
                0,
            )));
        }
        Err(PrepareFailure::Structural(_)) => {
            mark_broken(
                store,
                candidate,
                "store.broken_generation",
                "last-good target failed §3.5 verification",
            )?;
            recovered.push(recovery(
                RecoveryKind::BrokenGeneration,
                Some(candidate),
                "last-good target failed §3.5 verification",
            ));
            let replacement = newest_usable(store, Some(candidate))?;
            marker.last_good = replacement;
            write_last_good(store, replacement)?;
            let Some(replacement) = replacement else {
                marker.safe_mode = Some(SafeModeRecord {
                    reason: SafeModeReason::NoUsableGeneration,
                    since_unix: now,
                    source: SafeModeSource::Automatic,
                    failed_identity: None,
                    attempts: 0,
                });
                write_marker(store, marker)?;
                return Ok(Activation::SafeMode(safe_mode(
                    store,
                    None,
                    SafeModeReason::NoUsableGeneration,
                    None,
                    None,
                    Vec::new(),
                    0,
                )));
            };
            return fallback_from_manifest(store, marker, replacement, recovered, now);
        }
        Err(PrepareFailure::ArtifactUnavailable) => {
            marker.safe_mode = Some(SafeModeRecord {
                reason: SafeModeReason::ArtifactUnavailable,
                since_unix: now,
                source: SafeModeSource::Automatic,
                failed_identity: None,
                attempts: 0,
            });
            write_marker(store, marker)?;
            return Ok(Activation::SafeMode(safe_mode(
                store,
                None,
                SafeModeReason::ArtifactUnavailable,
                Some(candidate),
                Some(candidate),
                Vec::new(),
                0,
            )));
        }
    }

    if store.current()? != Some(candidate) {
        write_current(store, candidate)?;
    }
    marker.last_good = Some(candidate);
    marker.trial = None;
    write_marker(store, marker)?;
    recovered.push(recovery(
        RecoveryKind::FellBackToLastGood,
        Some(candidate),
        "fallback to last-good; current repaired",
    ));
    Ok(Activation::Normal {
        generation: candidate,
    })
}

/// Verifies every enabled plugin of a target and fills signature metadata.
fn prepare(
    store: &mut Store,
    plugins: &[GenerationPlugin],
    quarantine_entries: &[QuarantineEntry],
) -> Result<Prepared, PrepareFailure> {
    let effective = quarantine::apply(plugins, quarantine_entries);
    if effective.conflict {
        return Err(PrepareFailure::QuarantineConflict);
    }

    let mut prepared = Prepared {
        plugins: effective.plugins,
        skipped: effective.skipped,
        disabled: effective.disabled,
        signatures: BTreeMap::new(),
    };
    for plugin in &mut prepared.plugins {
        if !plugin.enabled {
            continue;
        }
        match check_plugin(store, plugin) {
            Ok(PluginCheck::Ok { key_id, signature }) => {
                prepared
                    .signatures
                    .insert(plugin.id.clone(), (key_id, signature));
            }
            Ok(PluginCheck::Unavailable(detail)) => {
                if plugin.required {
                    store.record_warnings(vec![StoreWarning::new(
                        "store.artifact_unavailable",
                        format!("{}: {detail}", plugin.id.as_str()),
                    )]);
                    return Err(PrepareFailure::ArtifactUnavailable);
                }
                plugin.enabled = false;
                prepared.skipped.push(SkippedPlugin {
                    plugin: fastform_api::PluginRef {
                        id: plugin.id.clone(),
                        version: plugin.version,
                    },
                    reason: SkipReason::Unavailable,
                });
                prepared.disabled.push(DisabledPlugin {
                    id: plugin.id.clone(),
                    version: plugin.version,
                    reason: crate::report::DisabledReason::NoArtifact,
                });
                store.record_warnings(vec![StoreWarning::new(
                    "store.artifact_unavailable",
                    format!("{}: {detail}", plugin.id.as_str()),
                )]);
            }
            Ok(PluginCheck::Structural(error)) | Err(error) => {
                return Err(PrepareFailure::Structural(error));
            }
        }
    }
    Ok(prepared)
}

/// Runs the boot half of `design/47 §3.5` for one plugin.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered §3.5 verification checklist"
)]
fn check_plugin(store: &mut Store, plugin: &GenerationPlugin) -> Result<PluginCheck, StoreError> {
    if !tree_valid(store, plugin)? {
        match restore_tree(store, plugin) {
            Ok(true) => {}
            Ok(false) => return Ok(PluginCheck::Unavailable("artifact is unavailable".into())),
            Err(error) => return Err(error),
        }
    }

    let tree = store.tree_path(plugin.tree_hash)?;
    let toml_bytes = match read_bounded(
        &tree.join("plugin.toml"),
        MAX_TREE_MANIFEST_BYTES,
        "plugin.toml",
    ) {
        Ok(bytes) => bytes,
        Err(error) => return Ok(PluginCheck::Structural(error)),
    };
    let Ok(text) = std::str::from_utf8(&toml_bytes) else {
        return Ok(PluginCheck::Structural(StoreError::Parse {
            file: "plugin.toml",
        }));
    };
    let manifest = match parse_manifest(text) {
        Ok(manifest) => manifest,
        Err(error) => return Ok(PluginCheck::Structural(error)),
    };
    if let Err(error) = validate_lock_against_manifest(plugin, &manifest) {
        return Ok(PluginCheck::Structural(error));
    }

    let (key_id, signature) = if plugin.bundled() {
        let Some(pin) = store.bundle_inventory().get(&plugin.id) else {
            return Ok(PluginCheck::Structural(StoreError::TierMismatch {
                id: plugin.id.as_str().to_owned(),
                claimed: plugin.tier_label.clone(),
                source: SourceClass::Builtin.as_str(),
            }));
        };
        if pin.version != plugin.version
            || pin.api_level != plugin.api_level
            || pin.tree_hash != plugin.tree_hash
            || pin.artifact_hash != plugin.artifact_hash
        {
            return Ok(PluginCheck::Structural(StoreError::TierMismatch {
                id: plugin.id.as_str().to_owned(),
                claimed: plugin.tier_label.clone(),
                source: SourceClass::Builtin.as_str(),
            }));
        }
        (None, None)
    } else {
        let Some(signature_file) = manifest.signature_file.as_ref() else {
            return Ok(PluginCheck::Structural(StoreError::SignatureInvalid {
                fault: crate::SignatureFault::MissingSignature,
            }));
        };
        let signature_bytes = match read_bounded(
            &tree.join(signature_file.as_str()),
            MAX_SIGNATURE_BYTES,
            "plugin.minisig",
        ) {
            Ok(bytes) => bytes,
            Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(PluginCheck::Structural(StoreError::SignatureInvalid {
                    fault: crate::SignatureFault::MissingSignature,
                }));
            }
            Err(error) => return Ok(PluginCheck::Structural(error)),
        };
        let trust = TrustStore::new(store.trust_keys_dir());
        match trust.verify(
            &crate::signature::policy_for(store),
            &manifest,
            &toml_bytes,
            plugin.tree_hash,
            &signature_bytes,
        ) {
            Ok((key_id, signature)) => (Some(key_id), Some(signature)),
            Err(error) => return Ok(PluginCheck::Structural(error)),
        }
    };

    let Some(entry) = manifest.entry.as_ref() else {
        return Ok(PluginCheck::Structural(StoreError::ManifestMismatch {
            field: "entry",
        }));
    };
    if let Err(error) = check_component(&tree, entry) {
        return Ok(PluginCheck::Structural(error));
    }

    sync_identity(store, plugin)?;
    Ok(PluginCheck::Ok { key_id, signature })
}

/// Checks that the content-addressed tree exists and hashes to its name.
fn tree_valid(store: &Store, plugin: &GenerationPlugin) -> Result<bool, StoreError> {
    match store.verify_tree(plugin.tree_hash) {
        Ok(()) => Ok(true),
        Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(StoreError::TreeHashMismatch { .. } | StoreError::PathEscape { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Re-extracts a missing or mismatched tree from its cached artifact.
///
/// Returns `Ok(false)` when the artifact is absent or does not restore the
/// expected tree; this is a cache miss, never `BrokenGeneration`.
fn restore_tree(store: &mut Store, plugin: &GenerationPlugin) -> Result<bool, StoreError> {
    let artifact = store
        .store_cache_dir()
        .join("artifacts")
        .join("blake3")
        .join(hex(plugin.artifact_hash))
        .join("plugin.tar.zst");
    match fs::symlink_metadata(&artifact) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Ok(false),
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(StoreError::Io {
                path: artifact,
                source,
            });
        }
    }
    match store.install_artifact(ArtifactInput {
        path: &artifact,
        source: plugin.source,
    }) {
        Ok(installed) => Ok(installed.tree_hash == plugin.tree_hash),
        Err(_) => Ok(false),
    }
}

/// Keeps `identities.json` consistent with the verified generation.
fn sync_identity(store: &Store, plugin: &GenerationPlugin) -> Result<(), StoreError> {
    let cache = store.store_cache_dir();
    match data::check_identity(&cache, &plugin.id, plugin.version, plugin.tree_hash) {
        Ok(()) => {}
        Err(StoreError::CorruptState { .. }) => {
            let warnings = data::rebuild_identities(store.profile_dir(), &cache)?;
            store.record_warnings(warnings);
            data::check_identity(&cache, &plugin.id, plugin.version, plugin.tree_hash)?;
        }
        Err(error) => return Err(error),
    }
    let warnings = register_identity(&cache, &plugin.id, plugin.version, plugin.tree_hash)?;
    store.record_warnings(warnings);
    Ok(())
}

/// Builds the persisted generation for a validated effective target.
fn build_manifest(
    store: &Store,
    generation: GenerationId,
    parent: Option<GenerationId>,
    spec: &GenerationSpec,
    prepared: &Prepared,
    quarantine_entries: &[QuarantineEntry],
) -> GenerationManifest {
    let plugins = prepared
        .plugins
        .iter()
        .map(|plugin| {
            let mut persisted = ManifestPlugin::from(plugin);
            if let Some((key_id, signature)) = prepared.signatures.get(&plugin.id) {
                persisted.signature_key_id.clone_from(key_id);
                persisted.signature_hash = *signature;
            }
            persisted
        })
        .collect();
    GenerationManifest {
        gen_version: crate::STORE_GEN_VERSION,
        r#gen: generation,
        parent_gen: parent,
        created_at: store.now_rfc3339(),
        host_api: spec.host_api,
        config_hash: spec.config_hash,
        lock_hash: spec.lock_hash,
        config_bytes_hash: bytes_hash(&spec.snapshot.config_toml),
        lock_bytes_hash: bytes_hash(&spec.snapshot.lock_toml),
        quarantine_hash: quarantine_hash(quarantine_entries),
        target_set_hash: target_set_hash(&prepared.plugins),
        reason: spec.reason.clone(),
        plugins,
    }
}

/// Publishes a generation directory atomically (`design/47 §4.2` step 7.5).
fn create_generation(
    store: &Store,
    manifest: &GenerationManifest,
    spec: &GenerationSpec,
) -> Result<(), StoreError> {
    let generations = store.profile_dir().join("generations");
    let destination = generations.join(manifest.r#gen.to_string());
    let nonce = next_nonce(store);
    let staging = generations.join(format!(".tmp-{nonce}"));
    create_dir_mode(&staging, 0o755)?;

    let result = (|| -> Result<(), StoreError> {
        failpoint::hit(FailPoint::BeforeGenerationTmpWrite);
        let generation_toml = manifest.to_toml()?;
        let warnings =
            write_atomic_collecting(&staging.join("generation.toml"), generation_toml.as_bytes())?;
        store.record_warnings(warnings);
        let warnings =
            write_atomic_collecting(&staging.join("config.toml"), &spec.snapshot.config_toml)?;
        store.record_warnings(warnings);
        let warnings =
            write_atomic_collecting(&staging.join("lock.toml"), &spec.snapshot.lock_toml)?;
        store.record_warnings(warnings);
        fsync_dir(store, &staging)?;
        failpoint::hit(FailPoint::AfterGenerationTmpFsync);
        fs::rename(&staging, &destination).map_err(|source| StoreError::Io {
            path: destination.clone(),
            source,
        })?;
        failpoint::hit(FailPoint::AfterGenerationRename);
        fsync_dir(store, &generations)
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Writes `current` and surfaces directory-fsync gaps.
fn write_current(store: &Store, generation: GenerationId) -> Result<(), StoreError> {
    let warnings = pointer::write_pointer(&store.profile_dir().join(pointer::CURRENT), generation)?;
    store.record_warnings(warnings);
    Ok(())
}

/// Writes or removes the `last-good` pointer.
fn write_last_good(store: &Store, generation: Option<GenerationId>) -> Result<(), StoreError> {
    let path = store.profile_dir().join(pointer::LAST_GOOD);
    match generation {
        Some(id) => {
            let warnings = pointer::write_pointer(&path, id)?;
            store.record_warnings(warnings);
        }
        None => remove_file(&path)?,
    }
    Ok(())
}

/// Writes the durable boot marker.
pub(crate) fn write_marker(store: &Store, marker: &BootMarker) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(marker).map_err(|_| StoreError::Invariant {
        check: "boot_marker_serialize",
    })?;
    if bytes.len() as u64 > MAX_BOOT_JSON_BYTES {
        return Err(StoreError::Invariant {
            check: "boot_marker_size",
        });
    }
    let warnings = write_atomic_collecting(&store.state_dir().join(BOOT_FILE), &bytes)?;
    store.record_warnings(warnings);
    Ok(())
}

/// Reads `state/boot.json` without writing anything.
pub(crate) fn read_marker(path: &Path) -> Result<MarkerRead, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            if metadata.len() > MAX_BOOT_JSON_BYTES {
                return Ok(MarkerRead::Corrupt);
            }
            let bytes = fs::read(path).map_err(|source| StoreError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            // Peek at the version before the strict parse: a newer marker may
            // contain unknown fields, and it must never be moved or rewritten
            // (`design/47 §4.2` step 1).
            let Ok(peek) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return Ok(MarkerRead::Corrupt);
            };
            let Some(version) = peek
                .get("boot_version")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
            else {
                return Ok(MarkerRead::Corrupt);
            };
            if version > STORE_BOOT_VERSION {
                return Ok(MarkerRead::TooNew(version));
            }
            match serde_json::from_value::<BootMarker>(peek) {
                Ok(marker) => Ok(MarkerRead::Present(marker)),
                Err(_) => Ok(MarkerRead::Corrupt),
            }
        }
        Ok(_) => Ok(MarkerRead::Corrupt),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(MarkerRead::Missing),
        Err(source) => Err(StoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Moves a corrupt marker aside so the fresh one can be written.
fn move_corrupt_marker(path: &Path, now: u64) -> Result<(), StoreError> {
    if !path_exists(path)? {
        return Ok(());
    }
    let nonce = NEXT_NONCE.fetch_add(1, Ordering::Relaxed);
    let aside = path.with_file_name(format!("{BOOT_FILE}.corrupt-{now}-{nonce}"));
    match fs::rename(path, &aside) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Writes the diagnostic of a structurally broken generation once.
pub(crate) fn mark_broken(
    store: &Store,
    generation: GenerationId,
    code: &'static str,
    detail: &str,
) -> Result<bool, StoreError> {
    let path = store
        .state_dir()
        .join("broken")
        .join(format!("{generation}.json"));
    if path_exists(&path)? {
        return Ok(false);
    }
    let record = BrokenRecord {
        generation: generation.get(),
        code: code.to_owned(),
        detail: detail.chars().take(crate::MAX_DETAIL_BYTES).collect(),
    };
    let bytes = serde_json::to_vec(&record).map_err(|_| StoreError::Invariant {
        check: "broken_record_serialize",
    })?;
    let warnings = write_atomic_collecting(&path, &bytes)?;
    store.record_warnings(warnings);
    Ok(true)
}

/// True when `state/broken/<id>.json` exists, whatever its contents.
///
/// A corrupt tombstone is still a tombstone: reuse stays forbidden
/// (`design/47 §4.6`, fail-closed).
fn is_broken(store: &Store, generation: GenerationId) -> Result<bool, StoreError> {
    path_exists(
        &store
            .state_dir()
            .join("broken")
            .join(format!("{generation}.json")),
    )
}

/// Finds the newest structurally valid generation that is not broken.
fn newest_usable(
    store: &Store,
    exclude: Option<GenerationId>,
) -> Result<Option<GenerationId>, StoreError> {
    let ids = pointer::scan_generation_ids(&store.profile_dir().join("generations"))?;
    for id in ids.into_iter().rev() {
        if Some(id) == exclude || is_broken(store, id)? {
            continue;
        }
        if store.load_generation(id).is_ok() {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Reconstructs `last_good` when the marker is lost (`design/47 §5.1`).
pub(crate) fn reconstruct_last_good(store: &Store) -> Result<Option<GenerationId>, StoreError> {
    let pointer = pointer::read_pointer(&store.profile_dir().join(pointer::LAST_GOOD))?;
    if let Some(id) = pointer
        && !is_broken(store, id)?
        && store.load_generation(id).is_ok()
    {
        return Ok(Some(id));
    }
    newest_usable(store, None)
}

/// Whether the profile has any durable history at all (`design/47 §4.2`).
fn has_history(store: &Store) -> Result<bool, StoreError> {
    let profile = store.profile_dir();
    for name in [pointer::CURRENT, pointer::LAST_GOOD] {
        if path_exists(&profile.join(name))? {
            return Ok(true);
        }
    }
    if !pointer::scan_generation_ids(&profile.join("generations"))?.is_empty() {
        return Ok(true);
    }
    for name in ["quarantine.json", "pins.json", "pending-change.json"] {
        if path_exists(&store.state_dir().join(name))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The quarantine decision as read during recovery.
enum QuarantineState {
    /// The file parsed; these are the user's decisions.
    Clean(Vec<QuarantineEntry>),
    /// The file is corrupt; the synthetic fail-closed set is in force.
    Corrupt(Vec<QuarantineEntry>),
}

/// Reads quarantine, distinguishing the fail-closed state from a clean set.
///
/// Every recovery path must turn `Corrupt` into `SafeMode(CorruptQuarantine)`;
/// silently proceeding would fail open (`design/47 §9.8`).
fn read_quarantine_state(
    store: &Store,
    plugins: &[GenerationPlugin],
    now: u64,
) -> Result<QuarantineState, StoreError> {
    match quarantine::read(&store.state_dir()) {
        Ok(entries) => Ok(QuarantineState::Clean(entries)),
        Err(StoreError::CorruptState { .. }) => Ok(QuarantineState::Corrupt(
            quarantine::fail_closed(plugins, now),
        )),
        Err(error) => Err(error),
    }
}

/// The `GenerationIdentity` of a `GenerationSpec` under an effective target.
fn identity_of_spec(
    spec: &GenerationSpec,
    plugins: &[GenerationPlugin],
    quarantine_entries: &[QuarantineEntry],
) -> GenerationIdentity {
    GenerationIdentity {
        config_hash: spec.config_hash,
        lock_hash: spec.lock_hash,
        target_set_hash: target_set_hash(plugins),
        quarantine_hash: quarantine_hash(quarantine_entries),
    }
}

/// Selects the generation that a structural failure makes broken.
///
/// Only a healthy generation whose identity is the verified target can be the
/// victim. A broken *new* target whose identity differs from a healthy
/// `current` must never tombstone that current or demote `last_good`
/// (`design/47 §4.2`, §4.7).
fn current_or_identity_match(
    store: &Store,
    spec: &GenerationSpec,
    quarantine_entries: &[QuarantineEntry],
) -> Result<Option<GenerationId>, StoreError> {
    let effective = quarantine::apply(spec.target.plugins(), quarantine_entries);
    let identity = identity_of_spec(spec, &effective.plugins, quarantine_entries);
    if let Some(current) = store.current()?
        && !is_broken(store, current)?
        && store
            .load_generation(current)
            .is_ok_and(|manifest| manifest.identity() == identity)
    {
        return Ok(Some(current));
    }
    for id in pointer::scan_generation_ids(&store.profile_dir().join("generations"))? {
        if is_broken(store, id)? {
            continue;
        }
        if let Ok(manifest) = store.load_generation(id)
            && manifest.identity() == identity
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Demotes a tombstoned `last_good` once (`design/47 §4.6`).
fn demote_broken_last_good(
    store: &Store,
    marker: &mut BootMarker,
    recovered: &mut Vec<Recovery>,
) -> Result<(), StoreError> {
    let Some(good) = marker.last_good else {
        return Ok(());
    };
    if !is_broken(store, good)? {
        return Ok(());
    }
    let replacement = newest_usable(store, Some(good))?;
    marker.last_good = replacement;
    write_last_good(store, replacement)?;
    // `boot.json` is authoritative in step 2: persist the demotion before
    // continuing, or the next boot reconciles the pointer back to the
    // tombstoned generation.
    write_marker(store, marker)?;
    recovered.push(recovery(
        RecoveryKind::LastGoodDemoted,
        Some(good),
        "last-good generation is broken; demoted once",
    ));
    Ok(())
}

/// Compares the live profile snapshots with the trial generation byte-for-byte.
fn snapshot_matches_live(store: &Store, generation: GenerationId) -> Result<bool, StoreError> {
    let dir = store
        .profile_dir()
        .join("generations")
        .join(generation.to_string());
    let live_config = read_live(
        &store.profile_dir().join("config.toml"),
        MAX_CONFIG_TOML_BYTES,
    )?;
    let live_lock = read_live(&store.profile_dir().join("lock.toml"), MAX_LOCK_TOML_BYTES)?;
    let snapshot_config = read_live(&dir.join("config.toml"), MAX_CONFIG_TOML_BYTES)?;
    let snapshot_lock = read_live(&dir.join("lock.toml"), MAX_LOCK_TOML_BYTES)?;
    Ok(live_config == snapshot_config && live_lock == snapshot_lock)
}

/// Reads a bounded file, mapping absence to `None` (which never equals a snapshot).
fn read_live(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, StoreError> {
    match read_bounded(path, limit, "snapshot") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Builds a report, filling the derived fields from the activation.
#[allow(
    clippy::too_many_arguments,
    reason = "the report needs the activation plus everything boot collected for it"
)]
fn report(
    store: &Store,
    input: BootInput<'_>,
    activation: Activation,
    last_good: Option<GenerationId>,
    recovered: Vec<Recovery>,
    quarantined: Vec<QuarantineEntry>,
    skipped: Vec<SkippedPlugin>,
    last_failure: Option<FailureRecord>,
) -> BootReport {
    BootReport {
        boot_version: STORE_BOOT_VERSION,
        generation: activation_generation(&activation),
        activation,
        last_good,
        recovered,
        quarantined,
        skipped,
        warnings: Vec::new(),
        last_failure,
        available_actions: crate::safe_mode::actions(store, spec_of(input), last_good),
        rollback: None,
    }
}

/// Fills the warnings drained from the store into a report.
fn fill_warnings(store: &mut Store, mut report: BootReport) -> BootReport {
    report.warnings.extend(store.take_warnings());
    report
}

/// The generation named by an activation, if any.
fn activation_generation(activation: &Activation) -> Option<GenerationId> {
    match activation {
        Activation::Normal { generation }
        | Activation::Trial { generation, .. }
        | Activation::Retry { generation, .. } => Some(*generation),
        Activation::FirstRun => None,
        Activation::SafeMode(safe_mode) => safe_mode.failed_generation,
    }
}

/// Builds a safe-mode view with the available actions.
fn safe_mode(
    store: &Store,
    spec: Option<&GenerationSpec>,
    reason: SafeModeReason,
    failed_generation: Option<GenerationId>,
    last_good: Option<GenerationId>,
    disabled: Vec<DisabledPlugin>,
    attempts: u8,
) -> SafeMode {
    SafeMode {
        reason,
        failed_generation,
        last_good,
        disabled,
        attempts,
        available_actions: crate::safe_mode::actions(store, spec, last_good),
    }
}

/// Builds a safe-mode view from an explicit third-party flag.
///
/// `abort` already holds the target manifest, so it can name the
/// `DisableThirdParty` action even when no `last_good` exists.
fn safe_mode_with_third_party(
    third_party: bool,
    reason: SafeModeReason,
    failed_generation: Option<GenerationId>,
    last_good: Option<GenerationId>,
    disabled: Vec<DisabledPlugin>,
    attempts: u8,
) -> SafeMode {
    SafeMode {
        reason,
        failed_generation,
        last_good,
        disabled,
        attempts,
        available_actions: crate::safe_mode::actions_for(third_party, last_good),
    }
}

/// Maps an unresolved input onto the safe-mode vocabulary.
fn unresolved_reason(reason: Unresolved) -> SafeModeReason {
    match reason {
        Unresolved::NoProfile | Unresolved::ConfigUnreadable => SafeModeReason::CorruptConfig,
        Unresolved::ConfigInvalid { .. } | Unresolved::ResolveFailed { .. } => {
            SafeModeReason::ConfigInvalid
        }
        Unresolved::LockMissing => SafeModeReason::LockMissing,
    }
}

/// `Some(spec)` for a resolved input.
fn spec_of(input: BootInput<'_>) -> Option<&GenerationSpec> {
    match input {
        BootInput::Resolved(spec) => Some(spec),
        BootInput::Unresolved(_) => None,
    }
}

/// The next process-local nonce.
pub(crate) fn next_nonce(store: &Store) -> u64 {
    store
        .now_unix()
        .wrapping_mul(1_000_000)
        .wrapping_add(NEXT_NONCE.fetch_add(1, Ordering::Relaxed))
}

/// Flushes a directory, recording the platform gap as a warning.
fn fsync_dir(store: &Store, path: &Path) -> Result<(), StoreError> {
    match atomic::fsync_dir(path) {
        Ok(()) => Ok(()),
        Err(StoreError::Io { path, source }) if atomic::is_dir_fsync_unsupported(&source) => {
            store.record_warnings(vec![StoreWarning::new(
                "store.dir_fsync",
                format!(
                    "directory fsync is unsupported for {}: {source}",
                    path.display()
                ),
            )]);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Whether any directory entry exists at `path`.
fn path_exists(path: &Path) -> Result<bool, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(StoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Removes a file, ignoring absence.
fn remove_file(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The 64 lowercase hex digits of a hash.
fn hex(hash: crate::Hash) -> String {
    hash.to_string()["blake3:".len()..].to_owned()
}

/// A recovery record with a bounded detail.
fn recovery(kind: RecoveryKind, generation: Option<GenerationId>, detail: &str) -> Recovery {
    Recovery {
        kind,
        generation,
        plugin: None,
        detail: detail.chars().take(crate::MAX_DETAIL_BYTES).collect(),
    }
}

/// Renders a [`BootReport`] as the text `--report` prints (`design/47 §5.4`).
///
/// The function is pure: it reads only the report, never the clock or the
/// disk, so the same state always renders the same text. Every line is derived
/// from a report field; no field asks the host for free-form text.
#[must_use]
#[allow(
    clippy::too_many_lines,
    reason = "design/47 §5.4 fixes one ordered block per report field group"
)]
pub fn render_report(report: &BootReport) -> String {
    let mut lines = Vec::new();
    match &report.activation {
        Activation::FirstRun => lines.push(String::from("Первый запуск.")),
        Activation::Normal { generation } => {
            lines.push(format!("Поколение {} запущено.", generation.get()));
        }
        Activation::Trial {
            generation,
            attempt,
            max_attempts,
            ..
        } => lines.push(format!(
            "Поколение {} на пробном запуске (попытка {attempt} из {max_attempts}).",
            generation.get()
        )),
        Activation::Retry {
            generation,
            attempt,
            max_attempts,
            ..
        } => lines.push(format!(
            "Поколение {} не запустилось (попытка {attempt} из {max_attempts}); можно повторить.",
            generation.get()
        )),
        Activation::SafeMode(safe_mode) => {
            render_safe_mode(report, safe_mode, &mut lines);
        }
    }

    if let Activation::SafeMode(safe_mode) = &report.activation
        && !safe_mode.disabled.is_empty()
    {
        let disabled = safe_mode
            .disabled
            .iter()
            .map(|plugin| {
                format!(
                    "{} {}.{}.{}",
                    plugin.id.as_str(),
                    plugin.version.major,
                    plugin.version.minor,
                    plugin.version.patch
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Отключено: {disabled}."));
    }

    if !report.recovered.is_empty() {
        let recovered = report
            .recovered
            .iter()
            .map(recovery_text)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Восстановлено: {recovered}."));
    }

    if !report.quarantined.is_empty() {
        let entries = report
            .quarantined
            .iter()
            .map(|entry| {
                format!(
                    "{} {}.{}.{} ({})",
                    entry.id.as_str(),
                    entry.version.major,
                    entry.version.minor,
                    entry.version.patch,
                    quarantine_reason_text(entry.reason)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Карантин: {entries}."));
    }

    if !report.warnings.is_empty() {
        let warnings = report
            .warnings
            .iter()
            .map(|warning| format!("{}: {}", warning.code, warning.detail))
            .collect::<Vec<_>>()
            .join("; ");
        lines.push(format!("Предупреждения: {warnings}."));
    }

    lines.push(format!(
        "Доступно: {}.",
        actions_text(&report.available_actions, report.last_good)
    ));
    lines.join("\n")
}

/// Renders the safe-mode activation block.
fn render_safe_mode(report: &BootReport, safe_mode: &SafeMode, lines: &mut Vec<String>) {
    if safe_mode.reason == SafeModeReason::CrashLoop {
        let subject = safe_mode.failed_generation.map_or_else(
            || String::from("Активация не удалась"),
            |generation| format!("Поколение {} не запустилось", generation.get()),
        );
        let attempts = plural_attempts(safe_mode.attempts);
        match report.last_failure.as_ref().map(failure_text) {
            Some(detail) if !detail.is_empty() => {
                lines.push(format!(
                    "{subject} ({attempts}): {detail}. Безопасный режим."
                ));
            }
            _ => lines.push(format!("{subject} ({attempts}). Безопасный режим.")),
        }
        return;
    }
    lines.push(format!(
        "Безопасный режим: {}.",
        safe_mode_reason_text(safe_mode.reason)
    ));
}

/// The failure summary embedded in the crash-loop line.
fn failure_text(failure: &FailureRecord) -> String {
    match failure.plugin.as_ref() {
        Some(plugin) => format!(
            "{}, {} {}.{}.{}",
            failure.detail,
            plugin.id.as_str(),
            plugin.version.major,
            plugin.version.minor,
            plugin.version.patch
        ),
        None => failure.detail.clone(),
    }
}

/// One recovery record, with the generation it names.
fn recovery_text(recovery: &Recovery) -> String {
    let detail = if recovery.detail.is_empty() {
        recovery_kind_text(recovery.kind).to_owned()
    } else {
        recovery.detail.clone()
    };
    match recovery.generation {
        Some(generation) => format!("{detail} (поколение {})", generation.get()),
        None => detail,
    }
}

/// Renders the action list, marking unavailable actions and their reason.
fn actions_text(actions: &[AvailableAction], last_good: Option<GenerationId>) -> String {
    if actions.is_empty() {
        return String::from("ничего");
    }
    actions
        .iter()
        .map(|action| {
            let text = action_text(action.action, last_good);
            if action.available {
                format!("[{text}]")
            } else {
                let reason = action
                    .unavailable_reason
                    .map_or("недоступно", action_unavailable_text);
                format!("[{text}: {reason}]")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One action's display name.
fn action_text(action: crate::SafeAction, last_good: Option<GenerationId>) -> String {
    match action {
        crate::SafeAction::DisableThirdParty => String::from("отключить все сторонние"),
        crate::SafeAction::RollbackLastGood => last_good.map_or_else(
            || String::from("откатиться на last-good"),
            |generation| format!("откатиться на {}", generation.get()),
        ),
        crate::SafeAction::ExportDiagnostics => String::from("экспорт диагностики"),
    }
}

/// Why an action is unavailable, in human text.
fn action_unavailable_text(reason: crate::ActionUnavailable) -> &'static str {
    match reason {
        crate::ActionUnavailable::NoThirdParty => "нет сторонних плагинов",
        crate::ActionUnavailable::NoLastGood => "нет last-good",
        crate::ActionUnavailable::NoGenerations => "нет поколений",
        crate::ActionUnavailable::DiagnosticsUnavailable => "диагностика недоступна",
    }
}

/// "2 попытки" for the crash-loop line.
fn plural_attempts(attempts: u8) -> String {
    match attempts {
        1 => String::from("1 попытка"),
        2..=4 => format!("{attempts} попытки"),
        _ => format!("{attempts} попыток"),
    }
}

/// The safe-mode reason in human text.
fn safe_mode_reason_text(reason: SafeModeReason) -> &'static str {
    match reason {
        SafeModeReason::Explicit => "запрошен явно",
        SafeModeReason::CrashLoop => "цикл падений",
        SafeModeReason::CorruptBootMarker => "маркер загрузки повреждён",
        SafeModeReason::CorruptConfig => "конфигурация повреждена",
        SafeModeReason::ConfigInvalid => "конфигурация недопустима",
        SafeModeReason::LockMissing => "lock.toml отсутствует",
        SafeModeReason::ArtifactUnavailable => "артефакт недоступен",
        SafeModeReason::NoUsableGeneration => "нет пригодного поколения",
        SafeModeReason::CorruptJournal => "журнал изменений повреждён",
        SafeModeReason::CorruptQuarantine => "карантин повреждён",
        SafeModeReason::QuarantineConflict => "конфликт карантина",
        SafeModeReason::VersionTooNew => "формат состояния новее сборки",
    }
}

/// The quarantine reason in human text.
fn quarantine_reason_text(reason: QuarantineReason) -> &'static str {
    match reason {
        QuarantineReason::ActivationFailed => "сбой активации",
        QuarantineReason::HealthFailed => "сбой health check",
        QuarantineReason::UserSafeMode => "безопасный режим",
        QuarantineReason::Manual => "вручную",
    }
}

/// The recovery kind in human text, used when the detail is empty.
fn recovery_kind_text(kind: RecoveryKind) -> &'static str {
    match kind {
        RecoveryKind::TrialRetried => "повтор пробного запуска",
        RecoveryKind::TrialExpired => "пробный запуск истёк",
        RecoveryKind::FellBackToLastGood => "fallback на last-good",
        RecoveryKind::BrokenGeneration => "сломанное поколение",
        RecoveryKind::LastGoodDemoted => "last-good понижен",
        RecoveryKind::CorruptBootMarker => "повреждённый маркер загрузки",
        RecoveryKind::PointerReconciled => "указатели согласованы",
        RecoveryKind::QuarantineApplied => "карантин применён",
        RecoveryKind::StagingCleaned => "временные каталоги очищены",
        RecoveryKind::UncommittedCurrent => "незакоммиченный current",
        RecoveryKind::SafeModeReconfigured => "safe mode перенастроен",
        RecoveryKind::ArtifactFallback => "артефакт восстановлен",
        RecoveryKind::JournalCompleted => "журнал завершён",
        RecoveryKind::LitterCleaned => "мусор очищен",
    }
}
