// xtask/tests/verify.rs
use std::path::Path;

use assert_cmd::Command;
use predicates::str::contains;

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// A misspelling used by the self-tests. It is assembled from pieces so the
/// repository-wide `typos` check does not flag this source file itself.
const TYPO: &str = concat!("t", "e", "h");

/// Writes a minimal Cargo project whose `src/lib.rs` is badly formatted.
fn bad_cargo_project(root: &Path) {
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"verify-fmt-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn answer()->i32{42}\n").unwrap();
}

#[test]
fn verify_lists_checks_in_stable_order() {
    xtask()
        .args(["verify", "--list"])
        .assert()
        .success()
        .stdout("fmt\ntaplo\ntypos\n");
}

#[test]
fn verify_rejects_unknown_check() {
    xtask()
        .args(["verify", "--only", "no-such-check"])
        .assert()
        .failure()
        .stderr(contains("no-such-check"));
}

#[test]
fn fmt_check_catches_bad_file() {
    let dir = tempfile::tempdir().unwrap();
    bad_cargo_project(dir.path());

    xtask()
        .args(["verify", "--only", "fmt", "--root"])
        .arg(dir.path())
        .assert()
        .failure();
}

#[test]
fn typos_check_catches_typo() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("note.txt"),
        format!("{TYPO} quick brown fox\n"),
    )
    .unwrap();

    xtask()
        .args(["verify", "--only", "typos", "--root"])
        .arg(dir.path())
        .assert()
        .failure();
}

#[test]
fn taplo_check_catches_misformatted_toml() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bad.toml"), "[package]\nname=\"x\"\n").unwrap();

    xtask()
        .args(["verify", "--only", "taplo", "--root"])
        .arg(dir.path())
        .assert()
        .failure();
}

#[test]
fn json_output_reports_violations() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("note.txt"),
        format!("{TYPO} quick brown fox\n"),
    )
    .unwrap();

    let output = xtask()
        .args(["verify", "--only", "typos", "--json", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();

    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert_eq!(report["checks"][0]["name"], "typos");
    assert_eq!(report["checks"][0]["violations"][0]["rule"], "typos");
}
