//! Task 12 P11 malicious WASM fixture expectations (contract/fixtures only;
//! Wasmtime enforcement is M6). These tests prove the committed binary
//! fixtures and expectations are present, valid and consistent, that normal
//! fixtures never import WASI fs/net/CLI, and that the four named adversarial
//! outcomes (sibling read, telemetry spoof, repeated crash, import denial)
//! are pinned.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("conformance crate lives under crates/")
        .to_path_buf()
}

fn expectations(root: &Path) -> Value {
    let text = fs::read_to_string(root.join("contracts/wasm/fixtures/expectations.json"))
        .expect("expectations.json reads");
    serde_json::from_str(&text).expect("expectations.json parses")
}

fn fixture<'a>(value: &'a Value, file: &str) -> &'a Value {
    value["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .find(|fixture| fixture["file"] == file)
        .unwrap_or_else(|| panic!("fixture {file} is declared"))
}

fn wasm_files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(root.join("contracts/wasm/fixtures"))
        .expect("fixtures directory")
        .map(|entry| entry.expect("fixture entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "wasm")
        })
        .collect();
    files.sort();
    files
}

fn contains_bytes(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn no_wasi_fs_or_net_imports_in_fixtures() {
    let root = repository_root();
    let forbidden = [
        "wasi:filesystem",
        "wasi:sockets",
        "wasi:cli",
        "wasi:environment",
        "wasi:args",
        "wasi:io",
    ];
    let files = wasm_files(&root);
    assert_eq!(files.len(), 8, "eight malicious fixtures are committed");
    for path in &files {
        let bytes = fs::read(path).expect("fixture reads");
        assert!(
            bytes.starts_with(b"\0asm\x01\0\0\0"),
            "{} is a wasm binary",
            path.display()
        );
        assert!(
            path.file_name().and_then(|name| name.to_str()) == Some("file-net-import.wasm")
                || forbidden
                    .iter()
                    .all(|needle| !contains_bytes(&bytes, needle)),
            "{} must not import WASI filesystem/sockets/CLI",
            path.display()
        );
    }

    // The host world itself has no WASI imports; only the designated attack
    // fixture attempts them and it expects a link denial.
    let wit = fs::read_to_string(root.join("contracts/wit/host.wit")).expect("host.wit reads");
    assert!(!wit.contains("wasi:"));
    let attempt = fs::read(root.join("contracts/wasm/fixtures/file-net-import.wasm"))
        .expect("file-net fixture reads");
    assert!(contains_bytes(&attempt, "wasi:filesystem"));
    assert!(contains_bytes(&attempt, "wasi:sockets"));
    let expectations = expectations(&root);
    let record = fixture(&expectations, "file-net-import.wasm");
    assert_eq!(record["expected_outcome"], "denied");
}

#[test]
fn malicious_fixtures_have_expected_outcomes() {
    let root = repository_root();
    let expectations = expectations(&root);
    let fixtures = expectations["fixtures"].as_array().expect("fixtures array");
    assert_eq!(fixtures.len(), 8, "all eight attacks are covered");
    let expected_attacks = [
        "infinite_loop",
        "memory_bomb",
        "huge_output",
        "file_net_import",
        "host_call_spam",
        "telemetry_spoof",
        "cross_plugin_read",
        "repeated_crash",
    ];
    let expected_outcomes = [
        ("infinite-loop.wasm", "infinite_loop", "deadline_exceeded"),
        ("memory-bomb.wasm", "memory_bomb", "limit"),
        ("huge-output.wasm", "huge_output", "reject"),
        ("file-net-import.wasm", "file_net_import", "denied"),
        ("host-call-spam.wasm", "host_call_spam", "trap"),
        ("telemetry-spoof.wasm", "telemetry_spoof", "reject"),
        ("cross-plugin-read.wasm", "cross_plugin_read", "denied"),
        ("repeated-crash.wasm", "repeated_crash", "quarantine"),
    ];
    let actual_attacks: Vec<&str> = fixtures
        .iter()
        .map(|fixture| fixture["attack"].as_str().expect("attack name"))
        .collect();
    for attack in expected_attacks {
        assert!(actual_attacks.contains(&attack), "missing attack {attack}");
    }
    for (file, attack, outcome) in expected_outcomes {
        let record = fixture(&expectations, file);
        assert_eq!(record["attack"], attack, "{file}");
        assert_eq!(record["expected_outcome"], outcome, "{file}");
        assert_eq!(record["host_alive"], true, "{file}");
        assert!(
            record["reason"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{file}"
        );
        let path = root.join("contracts/wasm/fixtures").join(file);
        let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{file}: {error}"));
        assert!(bytes.starts_with(b"\0asm\x01\0\0\0"), "{file} is wasm");
        let status = Command::new("wasm-tools")
            .args(["validate"])
            .arg(&path)
            .status()
            .expect("wasm-tools runs");
        assert!(status.success(), "{file} must validate as a wasm module");
    }
}

#[test]
fn cross_plugin_read_fixture_expects_denied() {
    let root = repository_root();
    let expectations = expectations(&root);
    let record = fixture(&expectations, "cross-plugin-read.wasm");
    assert_eq!(record["attack"], "cross_plugin_read");
    assert_eq!(record["expected_outcome"], "denied");
    assert_eq!(record["slot_error"], "denied");
    assert_eq!(record["host_alive"], true);
    assert!(
        record["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("sibling") || reason.contains("scene-read"))
    );
    let bytes = fs::read(root.join("contracts/wasm/fixtures/cross-plugin-read.wasm"))
        .expect("cross-plugin fixture reads");
    assert!(contains_bytes(&bytes, "scene-read"));
    assert!(!contains_bytes(&bytes, "wasi:filesystem"));
}

#[test]
fn telemetry_spoof_fixture_expects_reject() {
    let root = repository_root();
    let expectations = expectations(&root);
    let record = fixture(&expectations, "telemetry-spoof.wasm");
    assert_eq!(record["attack"], "telemetry_spoof");
    assert_eq!(record["expected_outcome"], "reject");
    assert_eq!(record["host_alive"], true);
    let spoofed: Vec<&str> = record["spoof_fields"]
        .as_array()
        .expect("spoof_fields")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for field in ["trace_id", "span_id", "plugin_id", "outcome"] {
        assert!(spoofed.contains(&field), "spoof fixture pins {field}");
    }
    let bytes = fs::read(root.join("contracts/wasm/fixtures/telemetry-spoof.wasm"))
        .expect("telemetry fixture reads");
    assert!(contains_bytes(&bytes, "trace_id"));
    assert!(contains_bytes(&bytes, "span_id"));
    assert!(!contains_bytes(&bytes, "wasi:filesystem"));
}

#[test]
fn repeated_crash_fixture_expects_quarantine() {
    let root = repository_root();
    let expectations = expectations(&root);
    let record = fixture(&expectations, "repeated-crash.wasm");
    assert_eq!(record["attack"], "repeated_crash");
    assert_eq!(record["expected_outcome"], "quarantine");
    assert_eq!(record["host_alive"], true);
    assert_eq!(record["plugin_state"], "quarantined");
    assert!(
        record["crashes_before_quarantine"]
            .as_u64()
            .is_some_and(|crashes| crashes >= 2)
    );
    let bytes = fs::read(root.join("contracts/wasm/fixtures/repeated-crash.wasm"))
        .expect("repeated-crash fixture reads");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    assert!(!contains_bytes(&bytes, "wasi:filesystem"));
}
