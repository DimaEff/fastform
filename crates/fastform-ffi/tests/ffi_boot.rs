#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its store fixture and assertions in one readable flow"
)]

//! Behavioural tests of the Task 7 read-only boot report ABI
//! (`design/48 §1.7`, `design/49 §7`, ADR-0003): schema version, safe-mode
//! reason projection, the `BufferFull` size query/retry, root validation,
//! truncation, read-only behaviour and the pinned `fastform.boot-report/1`
//! fixture.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;

use fastform_ffi as ffi;
use fastform_ffi::FfStatus;
use serde_json::{Value, json};
use tempfile::TempDir;

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const BUFFER_FULL: FfStatus = 11;

const BOOT_REPORT_SCHEMA: &str = "fastform.boot-report/1";
const MAX_REPORT_BYTES: usize = 64 * 1024;
const MAX_REPORT_ARRAY: usize = 256;
const MAX_REPORT_STRING: usize = 4 * 1024;
const FIXTURE: &[u8] = include_bytes!("../../../contracts/fixtures/boot_report_v1.json");

/// An owned store handle.
struct Store(*mut ffi::FfStore);

impl Store {
    /// Opens `root` read-only through the C ABI.
    fn open(root: &Path) -> Self {
        let root = CString::new(root.to_str().expect("utf-8 temp path")).expect("no NUL in path");
        let mut pointer = ptr::null_mut();
        // SAFETY: `root` is a NUL-terminated UTF-8 path and `pointer` is writable.
        let status = unsafe { ffi::ff_store_open(root.as_ptr(), &raw mut pointer) };
        assert_eq!(status, OK, "ff_store_open must accept a UTF-8 root");
        assert!(!pointer.is_null());
        Self(pointer)
    }

    /// Returns the raw handle.
    fn as_mut(&self) -> *mut ffi::FfStore {
        self.0
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and closes it once.
        unsafe { ffi::ff_store_close(self.0) };
    }
}

/// Seeds `profiles/default` with the given marker and pointers.
fn seed_profile(
    root: &Path,
    marker: &Value,
    current: Option<u32>,
    last_good: Option<u32>,
    quarantine: Option<&Value>,
) {
    let profile = root.join("profiles/default");
    let state = profile.join("state");
    fs::create_dir_all(&state).expect("state dir");
    fs::write(
        state.join("boot.json"),
        serde_json::to_vec(marker).expect("marker json"),
    )
    .expect("boot.json");
    if let Some(current) = current {
        fs::write(profile.join("current"), format!("{current:06}\n")).expect("current");
    }
    if let Some(last_good) = last_good {
        fs::write(profile.join("last-good"), format!("{last_good:06}\n")).expect("last-good");
    }
    if let Some(quarantine) = quarantine {
        fs::write(
            state.join("quarantine.json"),
            serde_json::to_vec(quarantine).expect("quarantine json"),
        )
        .expect("quarantine.json");
    }
}

/// A crash-loop marker with an optional failure record and trial target.
fn crash_loop_marker(
    trial_target: Option<u32>,
    last_good: Option<u32>,
    last_failure: Option<&Value>,
) -> Value {
    json!({
        "boot_version": 1,
        "trial": trial_target.map(|target| json!({
            "target_gen": target,
            "attempt": 2,
            "max_attempts": 2,
            "started_at_unix": 1_790_000_000u64,
            "cause": "boot",
            "boot_nonce": 1
        })),
        "last_good": last_good,
        "safe_mode": {
            "reason": "crash_loop",
            "since_unix": 1_790_000_000u64,
            "source": "automatic",
            "failed_identity": null,
            "attempts": 2
        },
        "last_failure": last_failure
    })
}

/// A failure record for plugin `com.example.brush.pencil-texture` 1.3.0.
fn health_failure(at: &str) -> Value {
    json!({
        "code": "store.activation.health",
        "plugin": {"id": "com.example.brush.pencil-texture", "version": "1.3.0"},
        "generation": 7,
        "attempts": 2,
        "detail": "health check failed",
        "at_unix": 1_790_000_000u64,
        "at": at
    })
}

/// The single quarantine entry derived from the M3 safe-mode golden.
fn health_quarantine() -> Value {
    json!([{
        "id": "com.example.brush.pencil-texture",
        "version": "1.3.0",
        "reason": "health_failed",
        "first_seen_at_unix": 1_790_000_000u64,
        "failures": 2
    }])
}

/// Seeds the canonical safe-mode store used by the pinned fixture.
fn seed_canonical_safe_mode(root: &Path) {
    let failure = health_failure("2026-09-21T00:00:00Z");
    seed_profile(
        root,
        &crash_loop_marker(Some(7), Some(6), Some(&failure)),
        Some(7),
        Some(6),
        Some(&health_quarantine()),
    );
}

/// Reads the report with the size-query/retry protocol.
fn read_report(store: &Store) -> Vec<u8> {
    let mut needed = 0_usize;
    // SAFETY: the handle is live, a null buffer is the size query and
    // `needed` is writable.
    let status =
        unsafe { ffi::ff_boot_report(store.as_mut(), ptr::null_mut(), 0, &raw mut needed) };
    assert_eq!(status, BUFFER_FULL);
    assert!(needed > 0 && needed <= MAX_REPORT_BYTES);
    let mut buffer = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the buffer has `needed` writable bytes and `written` is writable.
    let status = unsafe {
        ffi::ff_boot_report(
            store.as_mut(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, needed);
    buffer
}

/// Parses a rendered report as JSON.
fn parse_report(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("report is valid UTF-8 JSON")
}

/// Asserts every string in `value` is at most the string limit.
fn assert_strings_bounded(value: &Value) {
    match value {
        Value::String(text) => assert!(text.len() <= MAX_REPORT_STRING, "string too long"),
        Value::Array(items) => items.iter().for_each(assert_strings_bounded),
        Value::Object(map) => map.values().for_each(assert_strings_bounded),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Validates the closed `fastform.boot-report/1` shape from ADR-0003.
fn validate_report(bytes: &[u8]) {
    assert!(bytes.len() <= MAX_REPORT_BYTES, "report exceeds 64 KiB");
    assert!(!bytes.ends_with(b"\n"), "report has no trailing newline");
    let text = std::str::from_utf8(bytes).expect("report is UTF-8");
    let report: Value = serde_json::from_str(text).expect("report is JSON");
    let object = report.as_object().expect("report is an object");

    let allowed = [
        "schema",
        "outcome",
        "reason",
        "failed",
        "pending",
        "skipped",
        "warnings",
        "actions",
        "truncated",
        "diagnostics_path",
        "generation",
        "current",
        "last_good",
    ];
    for key in object.keys() {
        assert!(allowed.contains(&key.as_str()), "unknown key {key}");
    }
    for required in [
        "schema",
        "outcome",
        "reason",
        "failed",
        "pending",
        "skipped",
        "warnings",
        "actions",
        "truncated",
    ] {
        assert!(object.contains_key(required), "missing {required}");
    }
    assert_eq!(object["schema"], BOOT_REPORT_SCHEMA);
    assert!(
        matches!(
            object["outcome"].as_str(),
            Some("normal" | "safe_mode" | "recovery")
        ),
        "invalid outcome {:?}",
        object["outcome"]
    );
    let reason = object["reason"].as_str().expect("reason is a string");
    assert_ne!(reason, "");
    assert!(reason.len() <= MAX_REPORT_STRING);
    assert!(object["truncated"].is_boolean());

    for name in ["failed", "pending", "skipped", "warnings", "actions"] {
        let array = object[name].as_array().expect("array field");
        assert!(array.len() <= MAX_REPORT_ARRAY, "{name} exceeds 256");
    }
    for item in object["failed"].as_array().expect("failed array") {
        let item = item.as_object().expect("failed item object");
        for key in ["id", "version", "code", "detail"] {
            assert!(item[key].is_string(), "failed.{key} must be a string");
        }
        assert!(item["attempts"].is_u64(), "failed.attempts must be u64");
        if let Some(generation) = item.get("generation") {
            assert!(generation.is_u64());
        }
        if let Some(at) = item.get("at") {
            assert!(at.is_string());
        }
        for key in item.keys() {
            assert!(
                [
                    "id",
                    "version",
                    "code",
                    "detail",
                    "attempts",
                    "generation",
                    "at"
                ]
                .contains(&key.as_str()),
                "unknown failed key {key}"
            );
        }
    }
    for item in object["pending"].as_array().expect("pending array") {
        let item = item.as_object().expect("pending item object");
        assert!(item["id"].is_string());
        assert!(item["awaiting_capability"].is_string());
        assert_eq!(item.len(), 2);
    }
    for item in object["skipped"].as_array().expect("skipped array") {
        let item = item.as_object().expect("skipped item object");
        for key in ["id", "version", "reason"] {
            assert!(item[key].is_string());
        }
        assert_eq!(item.len(), 3);
    }
    for item in object["warnings"].as_array().expect("warnings array") {
        let item = item.as_object().expect("warning item object");
        for key in ["code", "detail"] {
            assert!(item[key].is_string());
        }
        assert_eq!(item.len(), 2);
    }
    for item in object["actions"].as_array().expect("actions array") {
        let item = item.as_object().expect("action item object");
        assert!(matches!(
            item["action"].as_str(),
            Some("disable_third_party" | "rollback_last_good" | "export_diagnostics")
        ));
        assert!(item["available"].is_boolean());
        assert!(item.contains_key("unavailable_reason"));
        assert!(item["unavailable_reason"].is_string() || item["unavailable_reason"].is_null());
    }
    if let Some(path) = object.get("diagnostics_path") {
        let path = path.as_str().expect("diagnostics_path is a string");
        assert!(!path.is_empty() && path.len() <= MAX_REPORT_STRING);
    }
    for name in ["generation", "current", "last_good"] {
        if let Some(value) = object.get(name) {
            let value = value.as_u64().expect("generation number");
            assert!(value > 0 && u32::try_from(value).is_ok());
        }
    }
    assert_strings_bounded(&report);
}

/// Recursively snapshots every file under `root`.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).expect("read directory") {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).expect("metadata");
            if metadata.is_dir() {
                walk(root, &path, files);
            } else if metadata.is_file() {
                let relative = path.strip_prefix(root).expect("inside root").to_path_buf();
                files.insert(relative, fs::read(&path).expect("read file"));
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

#[test]
fn boot_report_schema_is_one() {
    assert_eq!(ffi::ff_boot_report_schema(), 1);
}

#[test]
fn boot_report_reads_safe_mode_reason_from_store() {
    let root = TempDir::new().expect("tempdir");
    seed_canonical_safe_mode(root.path());
    let store = Store::open(root.path());
    let report = parse_report(&read_report(&store));

    assert_eq!(report["schema"], BOOT_REPORT_SCHEMA);
    assert_eq!(report["outcome"], "safe_mode");
    assert_eq!(report["reason"], "crash_loop");
    assert_eq!(report["generation"], 7);
    assert_eq!(report["current"], 7);
    assert_eq!(report["last_good"], 6);
    assert_eq!(report["truncated"], false);
    let failed = report["failed"].as_array().expect("failed array");
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0]["code"], "store.activation.health");
    assert_eq!(failed[0]["detail"], "health check failed");
    assert_eq!(failed[0]["id"], "com.example.brush.pencil-texture");
    assert_eq!(failed[0]["version"], "1.3.0");
    assert_eq!(failed[0]["attempts"], 2);
    assert_eq!(failed[0]["generation"], 7);
    assert_eq!(failed[0]["at"], "2026-09-21T00:00:00Z");
    assert_eq!(failed[1]["code"], "quarantined.health_failed");
    assert_eq!(failed[1]["attempts"], 2);
    assert_eq!(report["pending"].as_array().expect("pending").len(), 0);
    assert_eq!(report["skipped"].as_array().expect("skipped").len(), 0);
    assert_eq!(report["warnings"].as_array().expect("warnings").len(), 0);
    let actions = report["actions"].as_array().expect("actions");
    assert_eq!(actions.len(), 3);
    assert_eq!(actions[0]["action"], "disable_third_party");
    assert_eq!(actions[0]["available"], false);
    assert_eq!(actions[0]["unavailable_reason"], "no_third_party");
    assert_eq!(actions[1]["action"], "rollback_last_good");
    assert_eq!(actions[1]["available"], true);
    assert_eq!(actions[2]["action"], "export_diagnostics");
    assert_eq!(actions[2]["available"], true);

    // A second safe-mode reason is read from durable state, not invented.
    let other_root = TempDir::new().expect("tempdir");
    seed_profile(
        other_root.path(),
        &json!({
            "boot_version": 1,
            "trial": null,
            "last_good": null,
            "safe_mode": {
                "reason": "quarantine_conflict",
                "since_unix": 1_790_000_000u64,
                "source": "automatic",
                "failed_identity": null,
                "attempts": 0
            },
            "last_failure": null
        }),
        Some(4),
        None,
        None,
    );
    let other = Store::open(other_root.path());
    let other_report = parse_report(&read_report(&other));
    assert_eq!(other_report["outcome"], "safe_mode");
    assert_eq!(other_report["reason"], "quarantine_conflict");
    assert_eq!(other_report["generation"], 4);
    assert_eq!(other_report["current"], 4);
    assert!(other_report.get("last_good").is_none());

    // An empty profile is a normal first run.
    let empty_root = TempDir::new().expect("tempdir");
    let empty = Store::open(empty_root.path());
    let empty_report = parse_report(&read_report(&empty));
    assert_eq!(empty_report["outcome"], "normal");
    assert_eq!(empty_report["reason"], "ok");
    assert_eq!(empty_report["truncated"], false);
    assert_eq!(empty_report["failed"].as_array().expect("failed").len(), 0);
    assert_eq!(empty_report["pending"].as_array().expect("array").len(), 0);
    assert_eq!(empty_report["skipped"].as_array().expect("array").len(), 0);
    assert_eq!(empty_report["warnings"].as_array().expect("array").len(), 0);
    let empty_actions = empty_report["actions"].as_array().expect("actions");
    assert_eq!(empty_actions.len(), 3);
    assert_eq!(empty_actions[0]["available"], false);
    assert_eq!(empty_actions[1]["available"], false);
    assert_eq!(empty_actions[2]["action"], "export_diagnostics");
    assert_eq!(empty_actions[2]["available"], true);
    assert!(empty_report.get("generation").is_none());
    assert!(empty_report.get("current").is_none());
    assert!(empty_report.get("last_good").is_none());

    // A corrupt quarantine surfaces as a structured store warning.
    let corrupt_root = TempDir::new().expect("tempdir");
    seed_profile(
        corrupt_root.path(),
        &crash_loop_marker(Some(7), Some(6), None),
        Some(7),
        Some(6),
        None,
    );
    fs::write(
        corrupt_root
            .path()
            .join("profiles/default/state/quarantine.json"),
        b"not json",
    )
    .expect("corrupt quarantine");
    let corrupt = Store::open(corrupt_root.path());
    let corrupt_report = parse_report(&read_report(&corrupt));
    assert_eq!(corrupt_report["outcome"], "safe_mode");
    let warnings = corrupt_report["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["code"], "store.quarantine_corrupt");
    assert!(warnings[0]["detail"].as_str().expect("detail").len() <= MAX_REPORT_STRING);
}

#[test]
fn boot_report_size_query_writes_nothing() {
    let root = TempDir::new().expect("tempdir");
    seed_canonical_safe_mode(root.path());
    let store = Store::open(root.path());

    let mut needed = 0_usize;
    // SAFETY: the handle is live and `needed` is writable.
    let status =
        unsafe { ffi::ff_boot_report(store.as_mut(), ptr::null_mut(), 0, &raw mut needed) };
    assert_eq!(status, BUFFER_FULL);
    assert!(needed > 0);
    assert!(needed <= MAX_REPORT_BYTES);

    // A null buffer with enough space is still a size query and writes nothing.
    let mut second = 0_usize;
    // SAFETY: null buffer and writable size output.
    let status =
        unsafe { ffi::ff_boot_report(store.as_mut(), ptr::null_mut(), needed, &raw mut second) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(second, needed);

    // A too-small buffer returns BufferFull + the required size and is untouched.
    let mut sentinel = vec![0xA5_u8; needed];
    let mut small_written = 0_usize;
    // SAFETY: the buffer has `needed - 1` writable bytes; one trailing byte
    // stays outside the declared capacity.
    let status = unsafe {
        ffi::ff_boot_report(
            store.as_mut(),
            sentinel.as_mut_ptr(),
            needed - 1,
            &raw mut small_written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(small_written, needed);
    assert!(
        sentinel.iter().all(|&byte| byte == 0xA5),
        "small capacity wrote bytes"
    );

    let mut buffer = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the buffer has `needed` writable bytes.
    let status = unsafe {
        ffi::ff_boot_report(
            store.as_mut(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, needed);
    let parsed = parse_report(&buffer);
    assert_eq!(parsed["schema"], BOOT_REPORT_SCHEMA);

    // Missing outputs are argument errors.
    // SAFETY: the handle is live; a null `written` must be rejected.
    assert_eq!(
        unsafe {
            ffi::ff_boot_report(
                store.as_mut(),
                buffer.as_mut_ptr(),
                buffer.len(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: a null handle must be rejected.
    assert_eq!(
        unsafe {
            ffi::ff_boot_report(
                ptr::null_mut(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        },
        INVALID_ARGUMENT
    );
}

#[test]
fn boot_report_rejects_invalid_root_utf8() {
    let sentinel = || {
        // A non-null sentinel pointer to check that failures clear `out`.
        ptr::NonNull::<u8>::dangling()
            .as_ptr()
            .cast::<ffi::FfStore>()
    };

    let assert_invalid = |root: *const std::ffi::c_char| {
        let mut out = sentinel();
        // SAFETY: `out` is a valid writable pointer; invalid roots must not be dereferenced beyond
        // the documented bounded scan.
        let status = unsafe { ffi::ff_store_open(root, &raw mut out) };
        assert_eq!(status, INVALID_ARGUMENT);
        assert!(out.is_null(), "failure must clear *out");
    };

    // Null root.
    assert_invalid(ptr::null());
    // Invalid UTF-8 with a NUL terminator.
    let non_utf8 = [0xFF_u8, 0xFE, 0x00];
    assert_invalid(non_utf8.as_ptr().cast());
    // No NUL inside the first 4096 bytes.
    let no_nul = vec![b'a'; 4096];
    assert_invalid(no_nul.as_ptr().cast());
    // NUL at byte 4096 means the string needs 4097 bytes including NUL.
    let mut too_long = vec![b'a'; 4097];
    too_long[4096] = 0;
    assert_invalid(too_long.as_ptr().cast());
    // Empty root is not a profile root.
    let empty = [0_u8];
    assert_invalid(empty.as_ptr().cast());

    // A valid root requires a writable output pointer.
    let root = TempDir::new().expect("tempdir");
    let valid = CString::new(root.path().to_str().expect("utf-8")).expect("path");
    // SAFETY: `valid` is a valid C string; a null output must be rejected.
    let status = unsafe { ffi::ff_store_open(valid.as_ptr(), ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);
}

#[test]
fn boot_report_truncates_arrays_and_sets_flag() {
    // 300 quarantine entries become 300 failed entries; only 256 survive.
    let root = TempDir::new().expect("tempdir");
    let quarantine: Vec<Value> = (0_u64..300)
        .map(|index| {
            json!({
                "id": format!("com.example.plugin{index}"),
                "version": "1.0.0",
                "reason": "manual",
                "first_seen_at_unix": index,
                "failures": 1
            })
        })
        .collect();
    seed_profile(
        root.path(),
        &crash_loop_marker(Some(7), Some(6), None),
        Some(7),
        Some(6),
        Some(&Value::Array(quarantine)),
    );
    let store = Store::open(root.path());
    let bytes = read_report(&store);
    assert!(bytes.len() <= MAX_REPORT_BYTES);
    let report = parse_report(&bytes);
    assert_eq!(report["truncated"], true);
    let failed = report["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), MAX_REPORT_ARRAY);
    assert_eq!(failed[0]["id"], "com.example.plugin0");
    assert_eq!(failed[MAX_REPORT_ARRAY - 1]["id"], "com.example.plugin255");
    let text = std::str::from_utf8(&bytes).expect("utf8");
    assert!(!text.contains("com.example.plugin256"));

    // A string longer than 4 KiB is clipped on a UTF-8 boundary and sets the flag.
    let string_root = TempDir::new().expect("tempdir");
    let long_at = format!("a{}", "é".repeat(3000));
    assert!(long_at.len() > MAX_REPORT_STRING);
    let long_failure = health_failure(&long_at);
    seed_profile(
        string_root.path(),
        &crash_loop_marker(Some(7), Some(6), Some(&long_failure)),
        Some(7),
        Some(6),
        None,
    );
    let string_store = Store::open(string_root.path());
    let bytes = read_report(&string_store);
    let report = parse_report(&bytes);
    assert_eq!(report["truncated"], true);
    let failed = report["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), 1);
    let at = failed[0]["at"].as_str().expect("at string");
    assert_eq!(at.len(), 4095, "clip to the last complete UTF-8 boundary");
    assert!(at.ends_with('é'));
    assert!(at.len() <= MAX_REPORT_STRING);

    // Escaped content can still exceed 64 KiB; the report trims the longest
    // array tail until the serialized bytes fit, keeping the flag set.
    let total_root = TempDir::new().expect("tempdir");
    let escaped_at = "\0".repeat(MAX_REPORT_STRING);
    let escaped_at_failure = health_failure(&escaped_at);
    let long_prefix = format!("com.{}", "a".repeat(89));
    let many: Vec<Value> = (0_u64..300)
        .map(|index| {
            json!({
                "id": format!("{long_prefix}{index:03}"),
                "version": "65535.65535.65535",
                "reason": "activation_failed",
                "first_seen_at_unix": index,
                "failures": u32::MAX
            })
        })
        .collect();
    seed_profile(
        total_root.path(),
        &crash_loop_marker(Some(7), Some(6), Some(&escaped_at_failure)),
        Some(7),
        Some(6),
        Some(&Value::Array(many)),
    );
    let total_store = Store::open(total_root.path());
    let bytes = read_report(&total_store);
    assert!(bytes.len() <= MAX_REPORT_BYTES, "{}", bytes.len());
    let report = parse_report(&bytes);
    assert_eq!(report["truncated"], true);
    let failed = report["failed"].as_array().expect("failed");
    assert!(!failed.is_empty() && failed.len() < MAX_REPORT_ARRAY);
    assert_eq!(failed[0]["code"], "store.activation.health");
    assert_eq!(
        failed[0]["at"].as_str().expect("at").len(),
        MAX_REPORT_STRING
    );
}

#[test]
fn boot_report_does_not_activate_generation() {
    let root = TempDir::new().expect("tempdir");
    seed_canonical_safe_mode(root.path());
    let generation = root.path().join("profiles/default/generations/000007");
    fs::create_dir_all(&generation).expect("generation dir");
    fs::write(
        generation.join("generation.toml"),
        b"not parsed by read-only report",
    )
    .expect("generation.toml");
    fs::write(generation.join("config.toml"), b"[general]\n").expect("config.toml");
    fs::write(generation.join("lock.toml"), b"[lock]\n").expect("lock.toml");
    fs::write(generation.join("marker.bin"), [1_u8, 2, 3, 4]).expect("generation marker");

    let before = snapshot(root.path());
    let store = Store::open(root.path());
    let bytes = read_report(&store);
    let report = parse_report(&bytes);
    assert_eq!(report["outcome"], "safe_mode");
    // A second call is deterministic and still does not write.
    assert_eq!(read_report(&store), bytes);
    drop(store);
    let after = snapshot(root.path());
    assert_eq!(
        after, before,
        "the report must not create, delete or touch files"
    );
    assert!(
        !root.path().join("profiles/default/store.lock").exists(),
        "open_for_report never takes the writer lock"
    );
}

#[test]
fn pinned_boot_report_fixture_decodes_against_schema() {
    validate_report(FIXTURE);

    let root = TempDir::new().expect("tempdir");
    seed_canonical_safe_mode(root.path());
    let store = Store::open(root.path());
    let actual = read_report(&store);
    assert_eq!(
        std::str::from_utf8(&actual).expect("utf8"),
        std::str::from_utf8(FIXTURE).expect("fixture utf8"),
        "the pinned fastform.boot-report/1 fixture must equal the store-rendered JSON"
    );
}
