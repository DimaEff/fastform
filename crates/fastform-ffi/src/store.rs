//! Read-only boot/report ABI (`design/48 §1.7`, `design/49 §7`, ADR-0003).
//!
//! `ff_store_open` opens a store for reading only through
//! [`Store::open_for_report`]: no lock, no writes and no generation
//! activation. `ff_boot_report` projects `fastform_store::BootReport` into the
//! pinned `fastform.boot-report/1` JSON with size query/retry, bounded arrays,
//! strings and total bytes, and a truncation flag.

use std::ffi::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::ptr;
use std::thread::{self, ThreadId};

use fastform_api::{ErrorCode, PrefixVersion};
use fastform_store::{
    Activation, AvailableAction, BootReport, DisabledPlugin, FailureRecord, GenerationId,
    ProfileName, Store, StoreWarning,
};
use serde::Serialize;

use crate::{FfStatus, catch_status};

/// The schema identifier emitted in every report.
const REPORT_SCHEMA: &str = "fastform.boot-report/1";
/// The integer schema version returned by [`ff_boot_report_schema`].
const REPORT_SCHEMA_VERSION: u32 = 1;
/// The only profile the read-only store opens.
const DEFAULT_PROFILE: &str = "default";
/// Longest root path including the terminating NUL (`design/49 §9`).
const MAX_ROOT_BYTES: usize = 4096;
/// Largest serialized report in bytes (`design/48 §1.7`).
const MAX_REPORT_BYTES: usize = 64 * 1024;
/// Largest number of entries in one report array.
const MAX_REPORT_ARRAY: usize = 256;
/// Longest string value in bytes of UTF-8.
const MAX_REPORT_STRING: usize = 4 * 1024;

/// The opaque read-only store handle.
///
/// Like [`crate::FfDoc`] it has no `#[repr(C)]`: it only crosses the ABI
/// behind a pointer, so cbindgen emits a forward declaration.
pub struct FfStore {
    /// Keeps the type zero-sized and non-constructible from C.
    _private: [u8; 0],
}

impl std::fmt::Debug for FfStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FfStore")
    }
}

/// One live read-only store handle and its FFI bookkeeping.
struct StoreHandle {
    /// The read-only store.
    store: Store,
    /// The thread that opened the handle.
    owner: ThreadId,
    /// Set when a panic was caught on the boundary.
    poisoned: bool,
}

impl StoreHandle {
    /// Rejects a call from a thread other than the creating one.
    ///
    /// This is intentionally a panic: the thread contract is a programming
    /// error, and the boundary turns it into a poisoned handle.
    fn ensure_thread(&self) {
        assert!(
            self.owner == thread::current().id(),
            "FfStore called from a different thread"
        );
    }
}

/// One failure or quarantine record in `failed[]` (ADR-0003 §2).
#[derive(Serialize)]
struct FailedJson {
    /// Plugin id, or empty when the failure is not plugin-attributed.
    id: String,
    /// Exact plugin version, or empty when unknown.
    version: String,
    /// Stable failure or quarantine code.
    code: String,
    /// Bounded human-readable detail (may be empty).
    detail: String,
    /// Failed activation count.
    attempts: u32,
    /// Generation the failure names, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<u32>,
    /// RFC 3339 timestamp, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
}

/// One host activation wait in `pending[]` (ADR-0003 §2).
///
/// The read-only store report has no host inventory and always emits an empty
/// array; the shape is reserved for the host merge in the pinned schema.
#[allow(
    dead_code,
    reason = "store read-only report has no host pending inventory; the shape is pinned by ADR-0003"
)]
#[derive(Serialize)]
struct PendingJson {
    /// Plugin id waiting on a capability.
    id: String,
    /// Capability whose host provider has not materialized yet.
    awaiting_capability: String,
}

/// One plugin excluded from activation in `skipped[]`.
#[derive(Serialize)]
struct SkippedJson {
    /// Plugin id.
    id: String,
    /// Exact plugin version.
    version: String,
    /// Stable skip or disabled reason token.
    reason: String,
}

/// One non-fatal condition in `warnings[]`.
#[derive(Serialize)]
struct WarningJson {
    /// Stable `store.*` warning code.
    code: String,
    /// Bounded human-readable detail.
    detail: String,
}

/// The closed `fastform.boot-report/1` JSON document (ADR-0003 §1).
#[derive(Serialize)]
struct ReportJson {
    /// Schema identifier.
    schema: &'static str,
    /// `normal`, `safe_mode` or `recovery`.
    outcome: &'static str,
    /// Stable reason token.
    reason: String,
    /// Failures and quarantine records.
    failed: Vec<FailedJson>,
    /// Host activation waits (always empty from the read-only store).
    pending: Vec<PendingJson>,
    /// Plugins excluded from activation.
    skipped: Vec<SkippedJson>,
    /// Non-fatal store warnings.
    warnings: Vec<WarningJson>,
    /// Store recovery actions and their availability.
    actions: Vec<AvailableAction>,
    /// True when any string, array or the total size was truncated.
    truncated: bool,
    /// Exported diagnostics path; omitted by the read-only store report.
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostics_path: Option<String>,
    /// Activated or failed generation, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<u32>,
    /// Current pointer, when readable and present.
    #[serde(skip_serializing_if = "Option::is_none")]
    current: Option<u32>,
    /// Last-good generation, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_good: Option<u32>,
}

/// Opens a store root read-only.
///
/// `root_utf8` must be a NUL-terminated, non-empty, valid UTF-8 path of at
/// most 4096 bytes including the terminator; otherwise `InvalidArgument` and
/// `*out = null`. Opening never locks or writes the store and never activates
/// a generation. The caller owns the handle and releases it with
/// [`ff_store_close`].
///
/// # Safety
///
/// `root_utf8` must be null or point to a NUL-terminated string with at most
/// 4096 readable bytes including the NUL, and `out` must be null or point to a
/// writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_store_open(
    root_utf8: *const c_char,
    out: *mut *mut FfStore,
) -> FfStatus {
    catch_status(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = ptr::null_mut() };
        // SAFETY: `root_utf8` is null or a bounded NUL-terminated string by
        // the contract above.
        let root = unsafe { read_root(root_utf8) }?;
        let profile = ProfileName::new(DEFAULT_PROFILE).map_err(|error| error.error_code())?;
        let store = Store::open_for_report(PathBuf::from(root), profile)
            .map_err(|error| error.error_code())?;
        let handle = Box::new(StoreHandle {
            store,
            owner: thread::current().id(),
            poisoned: false,
        });
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = Box::into_raw(handle).cast::<FfStore>() };
        Ok(())
    })
}

/// Closes a read-only store handle.
///
/// Passing null is a no-op. The handle must not be used after this call.
///
/// # Safety
///
/// `store` must be null or a handle returned by [`ff_store_open`] that has
/// not been closed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_store_close(store: *mut FfStore) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if store.is_null() {
            return;
        }
        // SAFETY: the caller guarantees a live boxed `StoreHandle` from
        // `ff_store_open`; the box owns it again and drops it exactly once.
        drop(unsafe { Box::from_raw(store.cast::<StoreHandle>()) });
    }));
}

/// Returns the `fastform.boot-report/1` schema version; always `1`.
#[unsafe(no_mangle)]
#[must_use]
pub extern "C" fn ff_boot_report_schema() -> u32 {
    catch_unwind(|| REPORT_SCHEMA_VERSION).unwrap_or(0)
}

/// Renders the read-only boot report as `fastform.boot-report/1` JSON.
///
/// `*written` receives the required byte length, including on `BufferFull`.
/// When `buf` is null or `cap` is smaller, nothing is written to `buf` and
/// `BufferFull` is returned so the caller can retry with the reported size.
/// A null handle or null `written` returns `InvalidArgument`. A panic or a
/// foreign-thread call poisons the handle and returns `Poisoned`.
///
/// # Safety
///
/// `store` must be a live handle, `buf` must be null or point to `cap`
/// writable bytes, and `written` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_boot_report(
    store: *mut FfStore,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = 0 };
        if store.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `store` is a live handle by the contract above.
        let handle = unsafe { &mut *store.cast::<StoreHandle>() };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        let report = handle
            .store
            .read_report()
            .map_err(|error| error.error_code())?;
        let current = handle.store.current().map_err(|error| error.error_code())?;
        let bytes = render_report_json(&report, current)?;
        let required = bytes.len();
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = required };
        if buf.is_null() || cap < required {
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `buf` points to `cap >= required` writable bytes and
        // `bytes` is readable for `required` bytes.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf, required) };
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            if !store.is_null() {
                // SAFETY: `store` was a valid handle inside the caught closure.
                unsafe { (*store.cast::<StoreHandle>()).poisoned = true };
            }
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Reads a bounded NUL-terminated root path.
///
/// # Safety
///
/// `root_utf8` must be null or point to a NUL-terminated string with at most
/// 4096 readable bytes including the NUL.
unsafe fn read_root(root_utf8: *const c_char) -> Result<String, ErrorCode> {
    if root_utf8.is_null() {
        return Err(ErrorCode::InvalidArgument);
    }
    let mut bytes = Vec::new();
    for offset in 0..MAX_ROOT_BYTES {
        // SAFETY: the caller guarantees a NUL-terminated string; we read at
        // most `MAX_ROOT_BYTES` bytes and stop at the terminator.
        let byte = unsafe { root_utf8.cast::<u8>().add(offset).read() };
        if byte == 0 {
            if bytes.is_empty() {
                return Err(ErrorCode::InvalidArgument);
            }
            let text = std::str::from_utf8(&bytes).map_err(|_| ErrorCode::InvalidArgument)?;
            return Ok(text.to_owned());
        }
        bytes.push(byte);
    }
    Err(ErrorCode::InvalidArgument)
}

/// Renders a [`BootReport`] into bounded canonical JSON bytes.
fn render_report_json(
    report: &BootReport,
    current: Option<GenerationId>,
) -> Result<Vec<u8>, ErrorCode> {
    let mut document = build_report(report, current);
    loop {
        let bytes = serialize(&document)?;
        if bytes.len() <= MAX_REPORT_BYTES {
            return Ok(bytes);
        }
        document.truncated = true;
        if pop_longest_tail(&mut document) {
            continue;
        }
        if document.diagnostics_path.take().is_some() {
            continue;
        }
        return Err(ErrorCode::Internal);
    }
}

/// Builds the report document with string and array limits applied.
fn build_report(report: &BootReport, current: Option<GenerationId>) -> ReportJson {
    let mut truncated = false;
    let (outcome, reason) = outcome_and_reason(report);
    let reason = clip(&reason, &mut truncated);

    let mut failed = project_failed(report, &mut truncated);
    cap_array(&mut failed, &mut truncated);
    let pending = Vec::<PendingJson>::new();
    let mut skipped = project_skipped(report, &mut truncated);
    cap_array(&mut skipped, &mut truncated);
    let mut warnings = project_warnings(&report.warnings, &mut truncated);
    cap_array(&mut warnings, &mut truncated);
    let mut actions = report.available_actions.clone();
    cap_array(&mut actions, &mut truncated);

    ReportJson {
        schema: REPORT_SCHEMA,
        outcome,
        reason,
        failed,
        pending,
        skipped,
        warnings,
        actions,
        truncated,
        diagnostics_path: None,
        generation: report.generation.map(GenerationId::get),
        current: current.map(GenerationId::get),
        last_good: report.last_good.map(GenerationId::get),
    }
}

/// Maps the activation and report records onto `outcome` and `reason`.
fn outcome_and_reason(report: &BootReport) -> (&'static str, String) {
    if let Activation::SafeMode(safe_mode) = &report.activation {
        return ("safe_mode", token(&safe_mode.reason));
    }
    let first_recovery = report.recovered.first();
    let retry = matches!(&report.activation, Activation::Retry { .. });
    if first_recovery.is_none()
        && report.rollback.is_none()
        && report.quarantined.is_empty()
        && !retry
    {
        return ("normal", String::from("ok"));
    }
    let reason = if let Some(recovery) = first_recovery {
        token(&recovery.kind)
    } else if report.rollback.is_some() {
        String::from("rollback")
    } else if !report.quarantined.is_empty() {
        String::from("quarantined")
    } else {
        String::from("retry")
    };
    ("recovery", reason)
}

/// Projects `last_failure` and quarantine records into `failed[]`.
fn project_failed(report: &BootReport, truncated: &mut bool) -> Vec<FailedJson> {
    let mut failed = Vec::new();
    if let Some(failure) = &report.last_failure {
        failed.push(failure_json(failure, truncated));
    }
    for entry in &report.quarantined {
        let code = format!("quarantined.{}", token(&entry.reason));
        failed.push(FailedJson {
            id: clip(entry.id.as_str(), truncated),
            version: clip(&version_text(entry.version), truncated),
            code: clip(&code, truncated),
            detail: String::new(),
            attempts: entry.failures,
            generation: None,
            at: None,
        });
    }
    failed
}

/// Projects one `FailureRecord` into its `failed[]` element.
fn failure_json(failure: &FailureRecord, truncated: &mut bool) -> FailedJson {
    let plugin = failure.plugin.as_ref();
    let id = plugin.map_or_else(String::new, |plugin| clip(plugin.id.as_str(), truncated));
    let version = plugin.map_or_else(String::new, |plugin| {
        clip(&version_text(plugin.version), truncated)
    });
    let generation = failure.generation.map(GenerationId::get);
    FailedJson {
        id,
        version,
        code: clip(failure.code, truncated),
        detail: clip(&failure.detail, truncated),
        attempts: u32::from(failure.attempts),
        generation,
        at: (!failure.at.is_empty()).then(|| clip(&failure.at, truncated)),
    }
}

/// Projects `skipped` and safe-mode `disabled` plugins into `skipped[]`.
fn project_skipped(report: &BootReport, truncated: &mut bool) -> Vec<SkippedJson> {
    let mut skipped = Vec::new();
    for item in &report.skipped {
        skipped.push(skipped_json(
            item.plugin.id.as_str(),
            item.plugin.version,
            &token(&item.reason),
            truncated,
        ));
    }
    if let Activation::SafeMode(safe_mode) = &report.activation {
        for plugin in &safe_mode.disabled {
            if contains_plugin(&skipped, plugin) {
                continue;
            }
            skipped.push(skipped_json(
                plugin.id.as_str(),
                plugin.version,
                &token(&plugin.reason),
                truncated,
            ));
        }
    }
    skipped
}

/// True when `skipped` already names the same plugin id and version.
fn contains_plugin(skipped: &[SkippedJson], plugin: &DisabledPlugin) -> bool {
    let version = version_text(plugin.version);
    skipped
        .iter()
        .any(|item| item.id == plugin.id.as_str() && item.version == version)
}

/// Builds one `skipped[]` element.
fn skipped_json(
    id: &str,
    version: PrefixVersion,
    reason: &str,
    truncated: &mut bool,
) -> SkippedJson {
    SkippedJson {
        id: clip(id, truncated),
        version: clip(&version_text(version), truncated),
        reason: clip(reason, truncated),
    }
}

/// Projects store warnings into `warnings[]`.
fn project_warnings(warnings: &[StoreWarning], truncated: &mut bool) -> Vec<WarningJson> {
    warnings
        .iter()
        .map(|warning| WarningJson {
            code: clip(warning.code, truncated),
            detail: clip(&warning.detail, truncated),
        })
        .collect()
}

/// Formats a plugin version as `major.minor.patch`.
fn version_text(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

/// Returns the `snake_case` serde token of a closed store enum.
fn token<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| match value {
            serde_json::Value::String(text) => Some(text),
            _ => None,
        })
        .unwrap_or_default()
}

/// Clips a string to [`MAX_REPORT_STRING`] bytes on a UTF-8 boundary.
fn clip(text: &str, truncated: &mut bool) -> String {
    if text.len() <= MAX_REPORT_STRING {
        return text.to_owned();
    }
    *truncated = true;
    let mut end = MAX_REPORT_STRING;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Caps an array at [`MAX_REPORT_ARRAY`] entries, dropping the tail.
fn cap_array<T>(items: &mut Vec<T>, truncated: &mut bool) {
    if items.len() > MAX_REPORT_ARRAY {
        items.truncate(MAX_REPORT_ARRAY);
        *truncated = true;
    }
}

/// Drops the tail element of the longest non-empty array.
///
/// Ties keep the earlier array in the ADR order `failed`, `pending`,
/// `skipped`, `warnings`, `actions`.
fn pop_longest_tail(document: &mut ReportJson) -> bool {
    let lengths = [
        document.failed.len(),
        document.pending.len(),
        document.skipped.len(),
        document.warnings.len(),
        document.actions.len(),
    ];
    let mut longest = 0_usize;
    let mut victim = None;
    for (index, length) in lengths.into_iter().enumerate() {
        if length > longest {
            longest = length;
            victim = Some(index);
        }
    }
    match victim {
        Some(0) => {
            document.failed.pop();
        }
        Some(1) => {
            document.pending.pop();
        }
        Some(2) => {
            document.skipped.pop();
        }
        Some(3) => {
            document.warnings.pop();
        }
        Some(_) => {
            document.actions.pop();
        }
        None => return false,
    }
    true
}

/// Serializes the report document compactly.
fn serialize(document: &ReportJson) -> Result<Vec<u8>, ErrorCode> {
    serde_json::to_vec(document).map_err(|_| ErrorCode::Internal)
}
