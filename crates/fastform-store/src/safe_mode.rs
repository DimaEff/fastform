//! Durable safe mode, sticky classification and the safe-mode action list
//! (`design/47 §5.1`, §5.3–5.4).
//!
//! Safe mode is a durable record in `boot.json`, not a computed mood. This
//! module owns the two entry points that differ subtly: `--safe-mode`
//! (`BootOptions::explicit_safe_mode`, handled by `boot`, writes nothing) and
//! [`Store::enter_safe_mode`], which durably writes `source = Explicit` and
//! clears the trial.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

use fastform_api::{PluginId, PluginRef, PrefixVersion};
use serde::{Deserialize, Serialize};

use crate::GenerationId;
use crate::GenerationPlugin;
use crate::boot::{
    BOOT_FILE, BootMarker, MarkerRead, Trial, read_marker, reconstruct_last_good, write_marker,
};
use crate::error::{SafeModeReason, StoreError, StoreWarning};
use crate::hash::{Hash, quarantine_hash, target_set_hash};
use crate::journal::{self, ChangeKind, ChangePhase, PendingChange};
use crate::manifest::{GenerationManifest, GenerationSpec, ManifestPlugin, TrialCause};
use crate::pointer;
use crate::quarantine;
use crate::report::{
    ActionUnavailable, AvailableAction, DisabledPlugin, FailureRecord, GenerationIdentity,
    QuarantineEntry, SafeAction, SafeMode, SafeModeRecord, SafeModeSource,
};
use crate::store::Store;
use crate::{STORE_BOOT_VERSION, STORE_GEN_VERSION, STORE_SUPPORTED_MANIFEST_SCHEMA, SourceClass};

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

    /// Quarantines every non-bundled plugin of the complete inventory
    /// (`design/47 §5.3`, §9.8).
    ///
    /// The set is the union of the current decision (manual builtin records
    /// included) and every `source != Builtin` plugin of every readable
    /// generation plus `spec`. An unreadable generation is marked broken and
    /// the action refuses without writing. When nothing is enumerable the
    /// report marks the action unavailable with [`ActionUnavailable::NoThirdParty`].
    ///
    /// # Errors
    ///
    /// [`StoreError::Unsupported`] on a read-only store, [`StoreError::Invariant`]
    /// when `boot.json` has a newer format, and [`StoreError::Io`] when state
    /// cannot be read or written.
    pub fn disable_third_party(
        &mut self,
        spec: Option<&GenerationSpec>,
    ) -> Result<SafeMode, StoreError> {
        self.require_writable()?;
        disable_third_party(self, spec)
    }

    /// Exports one bounded, deterministic diagnostics JSON to `path`
    /// (`design/47 §5.3`, §9.7).
    ///
    /// The document is an allowlist: store format versions, the durable boot
    /// marker, the generation inventory, `quarantine.json`, the last failure
    /// from `boot.json` and the `state/broken/*.json` tombstones. `config.toml`,
    /// `lock.toml`, signing keys, plugin trees and `data/` are never read into
    /// the output, and the `$APP_DATA` path itself is not echoed.
    ///
    /// Free-text fault details come from the host and cannot be proven
    /// secret-free, so they are exported as `[redacted]`; the stable `store.*`
    /// code and its i18n key carry the diagnostic meaning. Codes read from
    /// state files must belong to the closed diagnostics vocabulary before
    /// they are echoed; anything else becomes `store.unknown`.
    ///
    /// A source that cannot be read (permissions, corrupt state) degrades to a
    /// status in `boot.marker`/`boot.pointers`, `quarantine.status` or
    /// `inventory.unreadable` instead of failing the export: the file exists
    /// precisely to explain a broken store. `inventory` counters cover every
    /// generation; the `generations`, `plugins` and `broken` arrays are
    /// bounded and flag their own truncation.
    ///
    /// The file is created with `create_new` and mode `0600`, so an existing
    /// file (including a symlink) is never overwritten. A target inside the
    /// store root is refused.
    ///
    /// # Errors
    ///
    /// [`StoreError::DiagnosticsRefused`] when `path` is inside `$APP_DATA`,
    /// already exists, is a symlink, or its parent is missing or a symlink;
    /// [`StoreError::Io`] for target filesystem failures;
    /// [`StoreError::LimitExceeded`] when even the bounded document is too
    /// large; and [`StoreError::Invariant`] when serialization fails.
    pub fn export_diagnostics(&self, path: &Path) -> Result<(), StoreError> {
        let destination = self.diagnostics_destination(path)?;
        let document = self.diagnostics_document();
        let bytes = serde_json::to_vec(&document).map_err(|_| StoreError::Invariant {
            check: "diagnostics_serialize",
        })?;
        if bytes.len() as u64 > MAX_DIAGNOSTICS_BYTES {
            return Err(StoreError::LimitExceeded {
                limit: "diagnostics",
            });
        }
        write_new_private_file(&destination, &bytes)
    }

    /// Validates the export target and returns its normalized absolute path.
    ///
    /// Containment is lexical and component-wise, exactly like the store's
    /// other paths: no `canonicalize`, no symlink traversal. The final parent
    /// is checked with `symlink_metadata`, and `create_new` closes the
    /// check/open race on the target itself.
    fn diagnostics_destination(&self, path: &Path) -> Result<PathBuf, StoreError> {
        if path.as_os_str().is_empty() || path.to_string_lossy().contains('\0') {
            return Err(StoreError::DiagnosticsRefused);
        }
        let root = normalized_absolute(self.root_dir())?;
        let target = normalized_absolute(path)?;
        if target.starts_with(&root) {
            return Err(StoreError::DiagnosticsRefused);
        }
        let Some(name) = target.file_name() else {
            return Err(StoreError::DiagnosticsRefused);
        };
        if name.is_empty() {
            return Err(StoreError::DiagnosticsRefused);
        }
        let Some(parent) = target.parent() else {
            return Err(StoreError::DiagnosticsRefused);
        };
        match fs::symlink_metadata(parent) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(StoreError::DiagnosticsRefused),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::DiagnosticsRefused);
            }
            Err(source) => return Err(io_error(parent, source)),
        }
        match fs::symlink_metadata(&target) {
            Ok(_) => Err(StoreError::DiagnosticsRefused),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(target),
            Err(source) => Err(io_error(&target, source)),
        }
    }

    /// Builds the allowlisted document from durable state without writing.
    ///
    /// Every source that can be unreadable degrades to a status field instead
    /// of aborting the export: the diagnostics file exists precisely to
    /// explain a broken store.
    fn diagnostics_document(&self) -> DiagnosticsDocument {
        let marker = read_marker(&self.state_dir().join(BOOT_FILE));
        let (marker_status, marker_value) = match &marker {
            Ok(MarkerRead::Present(value)) => ("present", Some(value)),
            Ok(MarkerRead::Missing) => ("missing", None),
            Ok(MarkerRead::Corrupt) => ("corrupt", None),
            Ok(MarkerRead::TooNew(_)) => ("too_new", None),
            Err(_) => ("unreadable", None),
        };
        let current_result = self.current();
        let last_good_result = self.last_good();
        let pointers = if current_result.is_ok() && last_good_result.is_ok() {
            "ok"
        } else {
            "unreadable"
        };
        let current = current_result.ok().flatten();
        let pointer_last_good = last_good_result.ok().flatten();
        let last_good = match marker_value {
            Some(value) => value.last_good,
            None => pointer_last_good,
        };
        let trial = marker_value.and_then(|value| value.trial.as_ref());
        let safe_mode = marker_value.and_then(|value| value.safe_mode.as_ref());
        let activation = if safe_mode.is_some() {
            "safe_mode"
        } else if trial.is_some() {
            "trial"
        } else if current.is_some() {
            "normal"
        } else {
            "first_run"
        };

        let broken = self.diagnostics_broken();
        let broken_ids: Vec<GenerationId> = broken
            .records
            .iter()
            .map(|record| record.generation)
            .collect();
        let (generations, mut inventory) = self.diagnostics_generations(&broken_ids, broken.total);
        inventory.truncated.broken = broken.truncated;
        inventory.unreadable.broken = broken.unreadable;
        let (quarantine_status, mut quarantine_entries) = match quarantine::read(&self.state_dir())
        {
            Ok(entries) => ("ok", entries),
            Err(StoreError::CorruptState { .. }) => ("corrupt", Vec::new()),
            Err(_) => ("unreadable", Vec::new()),
        };
        quarantine_entries.sort_by(|left, right| {
            left.id
                .as_str()
                .cmp(right.id.as_str())
                .then(left.version.cmp(&right.version))
        });
        inventory.quarantined = quarantine_entries.len() as u64;
        let last_failure = marker_value
            .and_then(|value| value.last_failure.as_ref())
            .map(failure_diagnostics);

        DiagnosticsDocument {
            diagnostics_version: DIAGNOSTICS_VERSION,
            generated_at_unix: self.now_unix(),
            generated_at: self.now_rfc3339(),
            versions: VersionDiagnostics {
                boot: STORE_BOOT_VERSION,
                generation: STORE_GEN_VERSION,
                manifest_schema: STORE_SUPPORTED_MANIFEST_SCHEMA,
            },
            boot: BootDiagnostics {
                marker: marker_status,
                boot_version: marker_value.map(|value| value.boot_version),
                activation,
                pointers,
                current,
                last_good,
                trial: trial.map(trial_diagnostics),
                safe_mode: safe_mode.map(safe_mode_diagnostics),
            },
            generations,
            quarantine: QuarantineDiagnostics {
                status: quarantine_status,
                entries: quarantine_entries,
            },
            last_failure,
            broken: broken.records,
            inventory,
        }
    }

    /// The generation inventory: the newest entries plus counters over all.
    ///
    /// Counters (`generations`, `plugins`, `third_party`) deliberately cover
    /// every generation, not only the bounded `generations` array, so an
    /// export never silently undercounts.
    fn diagnostics_generations(
        &self,
        broken_ids: &[GenerationId],
        total_broken: u64,
    ) -> (Vec<GenerationDiagnostics>, InventoryDiagnostics) {
        let (ids, generations_unreadable) =
            match pointer::scan_generation_ids(&self.profile_dir().join("generations")) {
                Ok(ids) => (ids, false),
                Err(_) => (Vec::new(), true),
            };
        let total_generations = ids.len() as u64;
        let first_included = ids.len().saturating_sub(MAX_DIAGNOSTICS_GENERATIONS);
        let generations_truncated = first_included > 0;
        let mut plugin_budget = MAX_DIAGNOSTICS_PLUGINS;
        let mut plugins_truncated = false;
        let mut total_plugins = 0_u64;
        let mut third_party = 0_u64;
        let mut generations = Vec::with_capacity(MAX_DIAGNOSTICS_GENERATIONS);
        for (index, id) in ids.iter().copied().enumerate() {
            let included = index >= first_included;
            match self.load_generation(id) {
                Ok(manifest) => {
                    total_plugins += manifest.plugins.len() as u64;
                    third_party += manifest
                        .plugins
                        .iter()
                        .filter(|plugin| !matches!(plugin.source, SourceClass::Builtin))
                        .count() as u64;
                    if included {
                        let (plugins, truncated) =
                            diagnostics_plugins(&manifest.plugins, &mut plugin_budget);
                        plugins_truncated |= truncated;
                        generations.push(generation_diagnostics(
                            id,
                            &manifest,
                            broken_ids.contains(&id),
                            plugins,
                            truncated,
                        ));
                    }
                }
                Err(_) => {
                    if included {
                        generations.push(GenerationDiagnostics {
                            generation: id,
                            gen_version: None,
                            created_at: None,
                            reason: None,
                            target_set_hash: None,
                            broken: true,
                            plugins: Vec::new(),
                            plugins_truncated: false,
                        });
                    }
                }
            }
        }
        (
            generations,
            InventoryDiagnostics {
                generations: total_generations,
                plugins: total_plugins,
                quarantined: 0,
                broken: total_broken,
                third_party,
                truncated: TruncationDiagnostics {
                    generations: generations_truncated,
                    plugins: plugins_truncated,
                    broken: false,
                },
                unreadable: UnreadableDiagnostics {
                    generations: generations_unreadable,
                    broken: false,
                },
            },
        )
    }

    /// The broken-generation tombstones, sorted and deduplicated before the cap.
    fn diagnostics_broken(&self) -> BrokenReading {
        let dir = self.state_dir().join("broken");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return BrokenReading::default();
            }
            Err(_) => {
                return BrokenReading {
                    unreadable: true,
                    ..BrokenReading::default()
                };
            }
        };
        let mut total = 0_u64;
        let mut unreadable = false;
        let mut records = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                unreadable = true;
                continue;
            };
            let Ok(file_type) = entry.file_type() else {
                unreadable = true;
                continue;
            };
            if file_type.is_symlink() || !file_type.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            let Ok(id) = stem.parse::<GenerationId>() else {
                continue;
            };
            total += 1;
            records.push((id, broken_code(&entry.path())));
        }
        records.sort_by_key(|(id, _)| *id);
        records.dedup_by_key(|(id, _)| *id);
        let truncated = records.len() > MAX_DIAGNOSTICS_BROKEN;
        records.truncate(MAX_DIAGNOSTICS_BROKEN);
        let records = records
            .into_iter()
            .map(|(generation, code)| BrokenDiagnostics {
                generation,
                i18n_key: format!("error.{code}"),
                code,
                detail: DIAGNOSTICS_REDACTED,
            })
            .collect();
        BrokenReading {
            total,
            records,
            truncated,
            unreadable,
        }
    }
}

/// The bounded tombstone view and the statuses needed by `inventory`.
#[derive(Default)]
struct BrokenReading {
    total: u64,
    records: Vec<BrokenDiagnostics>,
    truncated: bool,
    unreadable: bool,
}

/// Format version of the diagnostics JSON (`design/47 §9.7`).
const DIAGNOSTICS_VERSION: u32 = 1;
/// Placeholder for free text that must not leave the store.
const DIAGNOSTICS_REDACTED: &str = "[redacted]";
/// Code used for any state-derived code outside the closed `store.*` grammar.
const DIAGNOSTICS_UNKNOWN_CODE: &str = "store.unknown";
/// Newest generations included in one export.
const MAX_DIAGNOSTICS_GENERATIONS: usize = 256;
/// Plugin records included across the whole export.
const MAX_DIAGNOSTICS_PLUGINS: usize = 4096;
/// Broken tombstones included in one export.
const MAX_DIAGNOSTICS_BROKEN: usize = 1024;
/// Hard cap on the serialized document, independent of the record caps.
const MAX_DIAGNOSTICS_BYTES: u64 = 4 * 1024 * 1024;
/// Closed set of codes that `boot.json` and `broken/*.json` can name.
///
/// This is every [`StoreError::store_code`](crate::StoreError::store_code)
/// value (tombstones store the structural error that broke the generation)
/// plus the four `ActivationFault` codes and the local `store.unknown`
/// fallback. Only these codes are echoed; a hostile state file cannot smuggle
/// free text through the `code` field (`design/47 §9.7`). The list is guarded
/// by `every_store_code_is_exportable` in `error.rs`.
pub(crate) const DIAGNOSTICS_CODES: &[&str] = &[
    "store.activation.health",
    "store.activation.host",
    "store.activation.load",
    "store.activation.timeout",
    "store.already_open",
    "store.artifact_hash_mismatch",
    "store.artifact_unavailable",
    "store.broken_generation",
    "store.confirmation_required",
    "store.corrupt_state",
    "store.diagnostics_refused",
    "store.duplicate_tree_identity",
    "store.format_too_new",
    "store.gc_incomplete",
    "store.generation_exhausted",
    "store.generation_not_found",
    "store.incomplete_inventory",
    "store.invalid_archive",
    "store.invalid_argument",
    "store.invariant",
    "store.io",
    "store.limit_exceeded",
    "store.manifest_mismatch",
    "store.no_usable_generation",
    "store.parse",
    "store.path_escape",
    "store.pending_change_corrupt",
    "store.quarantine_corrupt",
    "store.rollback_plan_stale",
    "store.safe_mode_required",
    "store.signature_invalid",
    "store.source_not_allowed",
    "store.tier_mismatch",
    "store.tree_hash_mismatch",
    "store.unknown",
    "store.unknown_signing_key",
    "store.unsupported",
];
/// Longest timestamp echoed from a state file.
const MAX_DIAGNOSTICS_TIMESTAMP_BYTES: usize = 40;

/// One diagnostics document, field-ordered and closed (`design/47 §9.7`).
///
/// Serialization is by struct, so an unknown field in a state file can never
/// reach the output: only the fields declared here are written.
#[derive(Serialize)]
struct DiagnosticsDocument {
    diagnostics_version: u32,
    generated_at_unix: u64,
    generated_at: String,
    versions: VersionDiagnostics,
    boot: BootDiagnostics,
    generations: Vec<GenerationDiagnostics>,
    quarantine: QuarantineDiagnostics,
    last_failure: Option<FailureDiagnostics>,
    broken: Vec<BrokenDiagnostics>,
    inventory: InventoryDiagnostics,
}

/// Store format versions understood by this build.
#[derive(Serialize)]
struct VersionDiagnostics {
    boot: u32,
    generation: u32,
    manifest_schema: u32,
}

/// Durable boot state without any free text.
#[derive(Serialize)]
struct BootDiagnostics {
    marker: &'static str,
    boot_version: Option<u32>,
    activation: &'static str,
    pointers: &'static str,
    current: Option<GenerationId>,
    last_good: Option<GenerationId>,
    trial: Option<TrialDiagnostics>,
    safe_mode: Option<SafeModeDiagnostics>,
}

/// The active trial, as numbers and a closed cause.
#[derive(Serialize)]
struct TrialDiagnostics {
    target: GenerationId,
    attempt: u8,
    max_attempts: u8,
    started_at_unix: u64,
    cause: &'static str,
    rollback_to: Option<GenerationId>,
}

/// The durable safe-mode latch, without the failed identity hashes.
#[derive(Serialize)]
struct SafeModeDiagnostics {
    reason: SafeModeReason,
    since_unix: u64,
    source: &'static str,
    attempts: u8,
}

/// One generation and its bounded plugin view.
#[derive(Serialize)]
struct GenerationDiagnostics {
    generation: GenerationId,
    gen_version: Option<u32>,
    created_at: Option<String>,
    reason: Option<String>,
    target_set_hash: Option<Hash>,
    broken: bool,
    plugins: Vec<PluginDiagnostics>,
    plugins_truncated: bool,
}

/// The allowlisted plugin fields; capabilities, paths and signatures stay out.
#[derive(Serialize)]
struct PluginDiagnostics {
    #[serde(with = "crate::report::plugin_id_serde")]
    id: PluginId,
    #[serde(with = "crate::report::prefix_version_serde")]
    version: PrefixVersion,
    source: SourceClass,
    enabled: bool,
    required: bool,
}

/// The quarantine decision and whether it was readable.
#[derive(Serialize)]
struct QuarantineDiagnostics {
    status: &'static str,
    entries: Vec<QuarantineEntry>,
}

/// The last failure from `boot.json`, with its freed text redacted.
#[derive(Serialize)]
struct FailureDiagnostics {
    code: String,
    i18n_key: String,
    #[serde(default, with = "crate::report::optional_plugin_ref_serde")]
    plugin: Option<PluginRef>,
    generation: Option<GenerationId>,
    attempts: u8,
    at_unix: u64,
    at: Option<String>,
    detail: &'static str,
}

/// One broken-generation tombstone.
#[derive(Serialize)]
struct BrokenDiagnostics {
    generation: GenerationId,
    code: String,
    i18n_key: String,
    detail: &'static str,
}

/// Counters over the full state, independent of the record caps.
#[derive(Serialize)]
struct InventoryDiagnostics {
    generations: u64,
    plugins: u64,
    quarantined: u64,
    broken: u64,
    third_party: u64,
    truncated: TruncationDiagnostics,
    unreadable: UnreadableDiagnostics,
}

/// Which bounded lists dropped records.
#[derive(Serialize)]
struct TruncationDiagnostics {
    generations: bool,
    plugins: bool,
    broken: bool,
}

/// Which sources could not be read at all.
#[derive(Serialize)]
struct UnreadableDiagnostics {
    generations: bool,
    broken: bool,
}

/// Lenient view of `state/broken/<id>.json`.
///
/// Diagnostics must not fail on a future or damaged tombstone; unknown fields
/// are ignored and only a valid `code` is echoed.
#[derive(Deserialize)]
struct BrokenFile {
    #[serde(default)]
    code: String,
}

/// Builds one generation entry from an already validated manifest.
fn generation_diagnostics(
    id: GenerationId,
    manifest: &GenerationManifest,
    broken: bool,
    plugins: Vec<PluginDiagnostics>,
    plugins_truncated: bool,
) -> GenerationDiagnostics {
    GenerationDiagnostics {
        generation: id,
        gen_version: Some(manifest.gen_version),
        created_at: safe_timestamp(&manifest.created_at).map(ToOwned::to_owned),
        reason: Some(manifest.reason.to_string()),
        target_set_hash: Some(manifest.target_set_hash),
        broken,
        plugins,
        plugins_truncated,
    }
}

/// Copies the allowlisted plugin fields until the shared budget is spent.
fn diagnostics_plugins(
    plugins: &[ManifestPlugin],
    budget: &mut usize,
) -> (Vec<PluginDiagnostics>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    for plugin in plugins {
        if *budget == 0 {
            truncated = true;
            break;
        }
        *budget -= 1;
        out.push(PluginDiagnostics {
            id: plugin.id.clone(),
            version: plugin.version,
            source: plugin.source,
            enabled: plugin.enabled,
            required: plugin.required,
        });
    }
    out.sort_by(|left, right| {
        left.id
            .as_str()
            .cmp(right.id.as_str())
            .then(left.version.cmp(&right.version))
    });
    (out, truncated)
}

/// Maps the trial cause to a closed string and an optional rollback target.
fn trial_diagnostics(trial: &Trial) -> TrialDiagnostics {
    let (cause, rollback_to) = match trial.cause {
        TrialCause::Boot => ("boot", None),
        TrialCause::Rollback { to } => ("rollback", Some(to)),
    };
    TrialDiagnostics {
        target: trial.target_gen,
        attempt: trial.attempt,
        max_attempts: trial.max_attempts,
        started_at_unix: trial.started_at_unix,
        cause,
        rollback_to,
    }
}

/// Maps the durable safe-mode latch to allowlisted fields.
fn safe_mode_diagnostics(record: &SafeModeRecord) -> SafeModeDiagnostics {
    let source = match record.source {
        SafeModeSource::Automatic => "automatic",
        SafeModeSource::Explicit => "explicit",
        SafeModeSource::Journal => "journal",
    };
    SafeModeDiagnostics {
        reason: record.reason,
        since_unix: record.since_unix,
        source,
        attempts: record.attempts,
    }
}

/// Maps a failure record, redacting the host-supplied detail.
fn failure_diagnostics(record: &FailureRecord) -> FailureDiagnostics {
    let code = safe_code(record.code);
    FailureDiagnostics {
        code: code.to_owned(),
        i18n_key: format!("error.{code}"),
        plugin: record.plugin.clone(),
        generation: record.generation,
        attempts: record.attempts,
        at_unix: record.at_unix,
        at: safe_timestamp(&record.at).map(ToOwned::to_owned),
        detail: DIAGNOSTICS_REDACTED,
    }
}

/// Reads the `store.*` code of one tombstone, falling back to `store.unknown`.
fn broken_code(path: &Path) -> String {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return DIAGNOSTICS_UNKNOWN_CODE.to_owned();
    };
    if !metadata.is_file() || metadata.len() > crate::limits::MAX_STATE_FILE_BYTES {
        return DIAGNOSTICS_UNKNOWN_CODE.to_owned();
    }
    let Ok(bytes) = fs::read(path) else {
        return DIAGNOSTICS_UNKNOWN_CODE.to_owned();
    };
    let code = serde_json::from_slice::<BrokenFile>(&bytes)
        .map_or_else(|_| String::new(), |file| file.code);
    safe_code(&code).to_owned()
}

/// Accepts only a code from [`DIAGNOSTICS_CODES`].
fn safe_code(code: &str) -> &str {
    if DIAGNOSTICS_CODES.contains(&code) {
        code
    } else {
        DIAGNOSTICS_UNKNOWN_CODE
    }
}

/// Accepts only the store's strict UTC RFC 3339 spelling.
///
/// `FailureRecord.at` and `GenerationManifest.created_at` are host-writable
/// strings; anything outside `YYYY-MM-DDTHH:MM:SS[.fraction]Z` with in-range
/// fields is dropped instead of echoed. Offsets and lowercase `t`/`z` are
/// deliberately not accepted: the store clock never emits them.
fn safe_timestamp(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    if bytes.len() < 20 || bytes.len() > MAX_DIAGNOSTICS_TIMESTAMP_BYTES {
        return None;
    }
    let year = decimal(bytes.get(0..4)?)?;
    let month = decimal(bytes.get(5..7)?)?;
    let day = decimal(bytes.get(8..10)?)?;
    let hour = decimal(bytes.get(11..13)?)?;
    let minute = decimal(bytes.get(14..16)?)?;
    let second = decimal(bytes.get(17..19)?)?;
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
        || bytes.last() != Some(&b'Z')
        || year == 0
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let tail = bytes.get(19..bytes.len() - 1)?;
    if !tail.is_empty() {
        let fraction = tail.strip_prefix(b".")?;
        if fraction.is_empty() || !fraction.iter().all(u8::is_ascii_digit) {
            return None;
        }
    }
    Some(value)
}

/// Parses an ASCII-decimal byte slice, rejecting signs and overflow.
fn decimal(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0_u32, |value, byte| {
        value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))
    })
}

/// Creates `path` exclusively with mode `0600`, never overwriting anything.
fn write_new_private_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    set_private_mode(&mut options);
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            return Err(StoreError::DiagnosticsRefused);
        }
        Err(source) => return Err(io_error(path, source)),
    };
    if let Err(source) = file.write_all(bytes) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(io_error(path, source));
    }
    drop(file);
    if let Err(error) = enforce_private_mode(path) {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_mode(options: &mut fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
fn set_private_mode(_options: &mut fs::OpenOptions) {}

#[cfg(unix)]
fn enforce_private_mode(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|source| io_error(path, source))
}

#[cfg(not(unix))]
fn enforce_private_mode(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

/// Lexically resolves `.`/`..` without touching the filesystem or symlinks.
fn normalized_absolute(path: &Path) -> Result<PathBuf, StoreError> {
    let absolute = std::path::absolute(path).map_err(|_| StoreError::DiagnosticsRefused)?;
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(StoreError::DiagnosticsRefused);
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    Ok(out)
}

fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The journaled `disable_third_party` action.
fn disable_third_party(
    store: &mut Store,
    spec: Option<&GenerationSpec>,
) -> Result<SafeMode, StoreError> {
    let now = store.now_unix();
    if journal::journal_is_corrupt(store)? {
        let last_good = store.last_good().unwrap_or(None);
        return Ok(SafeMode {
            reason: SafeModeReason::CorruptJournal,
            failed_generation: None,
            last_good,
            disabled: Vec::new(),
            attempts: 0,
            available_actions: actions(store, spec, last_good),
        });
    }
    let Some(inventory) = journal::inventory(store, spec)? else {
        return Ok(refusal(store, spec));
    };
    let (base, corrupt) = journal::base_entries(store, &inventory, now)?;
    let after = quarantine::union(base.clone(), quarantine::fail_closed(&inventory, now));

    // A corrupt decision with nothing to reconstruct is incomplete: never
    // publish an empty or partial fail-closed set (`design/47 §9.8`).
    if corrupt && base.is_empty() && after.is_empty() {
        return Ok(refusal(store, spec));
    }

    let mut marker = journal::read_or_reconstruct_marker(store)?;
    let current = store.current()?;
    let trial_present = marker.trial.is_some();
    let last_good = match marker.last_good {
        Some(generation) => Some(generation),
        None => store.last_good()?,
    };

    // Nothing to enumerate: the decision is still durable and journaled, so it
    // releases the latch (`design/47 §5.3`, R-A). With nothing to disable the
    // action is a no-op for activation too: an existing trial is left alone
    // (`trial_cancelled=false`), because there is no third-party plugin whose
    // removal would justify cancelling it.
    if !corrupt && quarantine_hash(&after) == quarantine_hash(&base) {
        let pending = pending_change(now, current, &base, &after, false);
        journal::write(store, &pending)?;
        marker.safe_mode = None;
        write_marker(store, &marker)?;
        journal::remove(store)?;
        return Ok(SafeMode {
            reason: SafeModeReason::Explicit,
            failed_generation: current,
            last_good,
            disabled: Vec::new(),
            attempts: 0,
            available_actions: actions_for(false, last_good),
        });
    }

    let mut pending = pending_change(now, current, &base, &after, trial_present);
    journal::write(store, &pending)?;
    journal::write_quarantine(store, &after)?;
    pending.phase = ChangePhase::DecisionWritten;
    journal::write(store, &pending)?;
    crate::failpoint::hit(crate::failpoint::FailPoint::AfterDisableDecisionWrite);

    if trial_present {
        marker.trial = None;
        let warnings = pointer::clear(&store.profile_dir().join(pointer::CURRENT))?;
        store.record_warnings(warnings);
    }
    marker.safe_mode = None;
    write_marker(store, &marker)?;
    pending.phase = ChangePhase::Done;
    journal::write(store, &pending)?;
    journal::remove(store)?;

    let disabled = current
        .or(last_good)
        .and_then(|generation| journal::effective_view(store, generation, &after))
        .map_or_default(|view| view.disabled);
    Ok(SafeMode {
        reason: SafeModeReason::Explicit,
        failed_generation: current,
        last_good,
        disabled,
        attempts: 0,
        available_actions: actions_for(false, last_good),
    })
}

/// The `fail-closed` refusal view for an incomplete inventory.
fn refusal(store: &Store, spec: Option<&GenerationSpec>) -> SafeMode {
    let last_good = store.last_good().unwrap_or(None);
    SafeMode {
        reason: SafeModeReason::CorruptQuarantine,
        failed_generation: None,
        last_good,
        disabled: Vec::new(),
        attempts: 0,
        available_actions: actions(store, spec, last_good),
    }
}

/// Builds the `disable_third_party` journal record.
fn pending_change(
    now: u64,
    current: Option<GenerationId>,
    before: &[QuarantineEntry],
    after: &[QuarantineEntry],
    trial_cancelled: bool,
) -> PendingChange {
    PendingChange {
        change_version: 1,
        kind: ChangeKind::DisableThirdParty,
        from: current,
        to: None,
        plugin: None,
        quarantine_before: Some(journal::keys(before)),
        quarantine_after: Some(journal::keys(after)),
        trial_cancelled,
        current_after: None,
        phase: ChangePhase::Prepared,
        created_at_unix: now,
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
    let current = store.current()?;
    let effective = effective_activation(store, current);
    // Key the durable record to the current effective identity so the next
    // plain boot with the same profile stays in safe mode instead of re-arming
    // the plugins the user just disabled. A different identity is a deliberate
    // reconfiguration and is released through `SafeModeReconfigured` + commit.
    // If the identity cannot be derived (no current, unreadable generation or
    // quarantine), the record stays `None` and latches unconditionally until an
    // explicit action; boot already safe-modes in those states.
    marker.safe_mode = Some(SafeModeRecord {
        reason: SafeModeReason::Explicit,
        since_unix: store.now_unix(),
        source: SafeModeSource::Explicit,
        failed_identity: effective.identity,
        attempts: 0,
    });
    write_marker(store, &marker)?;

    let last_good = marker.last_good;
    Ok(SafeMode {
        reason: SafeModeReason::Explicit,
        failed_generation: failed_generation(SafeModeReason::Explicit, None, current, last_good),
        last_good,
        disabled: effective.disabled,
        attempts: 0,
        available_actions: actions(store, None, last_good),
    })
}

/// Removes the durable safe-mode record for an explicit action
/// (`quarantine`/`release`/`rollback`/`disable_third_party`).
///
/// `enter_safe_mode` deliberately does not use this: it writes or replaces the
/// record. Tasks 9–10 call this from their journaled actions, so the decision
/// and the trial cannot diverge across a kill (`design/47 §5.1`, §6.2).
///
/// Returns whether a record was removed; a missing or corrupt marker has no
/// record to remove.
pub(crate) fn clear_latch(store: &mut Store) -> Result<bool, StoreError> {
    let path = store.state_dir().join(BOOT_FILE);
    let mut marker = match read_marker(&path)? {
        MarkerRead::Present(marker) => marker,
        MarkerRead::Missing | MarkerRead::Corrupt => return Ok(false),
        MarkerRead::TooNew(_) => {
            return Err(StoreError::Invariant {
                check: "boot_marker",
            });
        }
    };
    if marker.safe_mode.take().is_none() {
        return Ok(false);
    }
    write_marker(store, &marker)?;
    Ok(true)
}

/// Clears the latch when `generation`'s effective identity differs from the
/// identity the record names.
///
/// This is the `commit` half of `RecoveryKind::SafeModeReconfigured`: a boot
/// that released a sticky record because the current activation changed must
/// not leave the record behind. An `Explicit` record with no identity (fresh
/// root) is never cleared here — only an explicit action removes it.
pub(crate) fn clear_reconfigured_latch(
    store: &Store,
    marker: &mut BootMarker,
    generation: GenerationId,
) -> Result<bool, StoreError> {
    let Some(record) = marker.safe_mode else {
        return Ok(false);
    };
    let Some(failed) = record.failed_identity else {
        return Ok(false);
    };
    if effective_identity(store, Some(generation)) == Some(failed) {
        return Ok(false);
    }
    marker.safe_mode = None;
    write_marker(store, marker)?;
    Ok(true)
}

/// True for the safe-mode reasons that latch across boots (`design/47 §5.1`).
///
/// A sticky latch is only released by an action or by a commit of a different
/// identity; a repeat boot with the same identity must not fall back into the
/// same crash loop.
///
/// `Explicit` is sticky only as a durable record written by
/// [`Store::enter_safe_mode`]. The `--safe-mode` flag reuses the same reason
/// but writes no record, so boot never sees it and it stays one-boot.
pub(crate) fn is_sticky(reason: SafeModeReason) -> bool {
    matches!(
        reason,
        SafeModeReason::Explicit
            | SafeModeReason::CrashLoop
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

/// The one identity formula for an effective activation (`design/47 §3.4`).
///
/// The hashes come from the persisted generation manifest and the plugins the
/// current quarantine actually leaves enabled. Every latch writer and reader
/// (`enter_safe_mode`, boot step 5, `abort`, `commit`) calls this or
/// [`effective_identity`], so an optional plugin that `prepare` disabled
/// because its artifact was unavailable cannot make the two sides diverge:
/// `enabled` is part of `target_set_hash`.
pub(crate) fn activation_identity(
    manifest: &GenerationManifest,
    plugins: &[GenerationPlugin],
    entries: &[QuarantineEntry],
) -> GenerationIdentity {
    GenerationIdentity {
        config_hash: manifest.config_hash,
        lock_hash: manifest.lock_hash,
        target_set_hash: target_set_hash(plugins),
        quarantine_hash: quarantine_hash(entries),
    }
}

/// The current effective activation of `generation`: identity, disabled set
/// and third-party flag, all from one manifest read under one quarantine read.
///
/// This is the single "current effective activation" computation. Every latch
/// writer and reader (`enter_safe_mode`, boot step 5, `abort`, `commit`) goes
/// through it or [`activation_identity`], so an optional plugin that `prepare`
/// disabled because its artifact was unavailable cannot make the stored and
/// compared identities diverge: `enabled` is part of `target_set_hash`.
#[derive(Clone, Debug, Default)]
pub(crate) struct EffectiveActivation {
    /// Manifest-derived identity; `None` when the generation or quarantine
    /// cannot be read (the latch then becomes action-only for `Explicit`).
    pub(crate) identity: Option<GenerationIdentity>,
    /// Plugins the quarantine disables for the report.
    pub(crate) disabled: Vec<DisabledPlugin>,
    /// Whether the persisted generation contains a non-builtin plugin.
    pub(crate) third_party: bool,
}

/// The one manifest-derived computation of the current effective activation.
pub(crate) fn effective_activation(
    store: &Store,
    generation: Option<GenerationId>,
) -> EffectiveActivation {
    let Some(id) = generation else {
        return EffectiveActivation::default();
    };
    let Ok(manifest) = store.load_generation(id) else {
        return EffectiveActivation::default();
    };
    let plugins: Vec<GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(GenerationPlugin::from)
        .collect();
    let third_party = plugins.iter().any(|plugin| !plugin.bundled());
    let Some(entries) = applied_quarantine(store, &plugins) else {
        return EffectiveActivation {
            identity: None,
            disabled: Vec::new(),
            third_party,
        };
    };
    let effective = quarantine::apply(&plugins, &entries);
    EffectiveActivation {
        identity: Some(activation_identity(&manifest, &effective.plugins, &entries)),
        disabled: effective.disabled,
        third_party,
    }
}

/// Convenience view for callers that only need the identity.
pub(crate) fn effective_identity(
    store: &Store,
    generation: Option<GenerationId>,
) -> Option<GenerationIdentity> {
    effective_activation(store, generation).identity
}

/// The quarantine entries in force: the user's file or the fail-closed set.
///
/// A corrupt quarantine uses the same synthetic set boot applies and surfaces
/// `store.quarantine_corrupt`, as the abort latch did before the identity
/// unification. An I/O failure is not rewritten either: it surfaces the same
/// warning and callers treat `None` as "cannot derive" (`design/47 §9.8`).
fn applied_quarantine(store: &Store, plugins: &[GenerationPlugin]) -> Option<Vec<QuarantineEntry>> {
    match quarantine::read(&store.state_dir()) {
        Ok(entries) => Some(entries),
        Err(StoreError::CorruptState { .. }) => {
            store.record_warnings(vec![StoreWarning::new(
                "store.quarantine_corrupt",
                "quarantine.json is corrupt; the latch uses the fail-closed set",
            )]);
            Some(quarantine::fail_closed(plugins, store.now_unix()))
        }
        Err(_) => {
            store.record_warnings(vec![StoreWarning::new(
                "store.quarantine_corrupt",
                "quarantine.json is unreadable; the effective identity cannot be derived",
            )]);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::bundle::BundleInventory;
    use crate::id::ProfileName;
    use crate::store::OpenOptions;

    use super::*;

    fn open(root: &Path) -> Store {
        Store::open(
            root,
            ProfileName::new("default").expect("valid profile"),
            BundleInventory::empty(),
            &OpenOptions::default(),
        )
        .expect("open store")
    }

    fn marker(store: &Store) -> BootMarker {
        match read_marker(&store.state_dir().join(BOOT_FILE)).expect("read marker") {
            MarkerRead::Present(marker) => marker,
            _ => panic!("boot marker missing"),
        }
    }

    #[test]
    fn explicit_action_clear_latch_removes_the_record() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = open(dir.path());
        store.enter_safe_mode().expect("enter safe mode");
        assert!(marker(&store).safe_mode.is_some());

        assert!(clear_latch(&mut store).expect("clear latch"));
        assert!(marker(&store).safe_mode.is_none());

        // A second clear is a no-op, not an error.
        assert!(!clear_latch(&mut store).expect("clear again"));
    }

    #[test]
    fn unreadable_quarantine_records_the_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = open(dir.path());
        std::fs::write(
            store.profile_dir().join("state/quarantine.json"),
            b"not json",
        )
        .expect("corrupt quarantine");

        let entries = applied_quarantine(&store, &[]).expect("fail-closed set");
        assert_eq!(entries.len(), 0);

        let warnings = store.take_warnings();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "store.quarantine_corrupt"),
            "the lost Task 7 R2 warning must be recorded: {warnings:?}"
        );
    }
}
