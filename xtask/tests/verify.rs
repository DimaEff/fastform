// xtask/tests/verify.rs
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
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

/// Writes a standalone Cargo project with the given `src/lib.rs` and a
/// lockfile, so `--locked` gates can run against it.
fn cargo_project(root: &Path, source: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"verify-cargo-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), source).unwrap();
    let status = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "failed to prepare the fixture lockfile in {}",
        root.display()
    );
}

#[test]
fn verify_lists_checks_in_stable_order() {
    xtask()
        .args(["verify", "--list"])
        .assert()
        .success()
        .stdout(
            "fmt\ntaplo\ntypos\nunsafe\ncfg\nimports\nforbidden_api\nno_alloc\ninsta\ntest_manifest\nagents\ntasks\ncodegen\nworkspace_lints\nworkflows\ncompile\nclippy\nno_std\nast_grep\nfeatures\nbuild_scripts\ndeny\nshear\ntest_diff_guard\ngolden\npolicy_digest\nwit\n",
        );
}

#[test]
fn verify_list_honors_only() {
    xtask()
        .args(["verify", "--list", "--only", "typos"])
        .assert()
        .success()
        .stdout("typos\n");
}

#[test]
fn verify_rejects_list_with_json() {
    xtask()
        .args(["verify", "--list", "--json"])
        .assert()
        .code(1)
        .stderr(contains("cannot be combined"));
}

#[test]
fn verify_rejects_unknown_check() {
    xtask()
        .args(["verify", "--only", "no-such-check"])
        .assert()
        .code(1)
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
        .code(1)
        .stderr(contains("src/lib.rs"))
        .stderr(contains("failed to run").not());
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
        .code(1)
        .stderr(contains("note.txt"))
        .stderr(contains("failed to run").not());
}

#[test]
fn insta_check_catches_a_pending_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    // The insta gate requires the pinned default, so the fixture carries it;
    // the seeded finding is the pending snapshot, not a missing config.
    let cargo = dir.path().join(".cargo");
    std::fs::create_dir_all(&cargo).unwrap();
    std::fs::write(
        cargo.join("config.toml"),
        "[env]\nINSTA_UPDATE = { value = \"no\", force = false }\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("x.snap.new"), "pending").unwrap();

    xtask()
        .args(["verify", "--only", "insta", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("x.snap.new"))
        .stderr(contains("failed to run").not());
}

#[test]
fn taplo_check_catches_misformatted_toml() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bad.toml"), "[package]\nname=\"x\"\n").unwrap();

    xtask()
        .args(["verify", "--only", "taplo", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("bad.toml"))
        .stderr(contains("failed to run").not());
}

#[test]
fn clippy_check_catches_a_lint_warning() {
    let dir = tempfile::tempdir().unwrap();
    cargo_project(dir.path(), "pub fn answer() -> i32 {\n    return 42;\n}\n");

    xtask()
        .args(["verify", "--only", "clippy", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("needless_return"))
        .stderr(contains("failed to run").not());
}

#[test]
fn clippy_check_accepts_a_clean_crate() {
    let dir = tempfile::tempdir().unwrap();
    cargo_project(dir.path(), "pub fn answer() -> i32 {\n    42\n}\n");

    xtask()
        .args(["verify", "--only", "clippy", "--root"])
        .arg(dir.path())
        .assert()
        .success();
}

#[test]
fn missing_clippy_tool_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();

    xtask()
        .args(["verify", "--only", "clippy", "--root"])
        .arg(dir.path())
        .env("PATH", "")
        .assert()
        .code(1)
        .stderr(contains("failed to run"));
}

#[test]
fn compile_check_catches_a_type_error() {
    let dir = tempfile::tempdir().unwrap();
    cargo_project(
        dir.path(),
        "pub fn answer() -> i32 {\n    \"not a number\"\n}\n",
    );

    xtask()
        .args(["verify", "--only", "compile", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("mismatched types"))
        .stderr(contains("failed to run").not());
}

#[test]
fn compile_check_accepts_a_clean_crate() {
    let dir = tempfile::tempdir().unwrap();
    cargo_project(dir.path(), "pub fn answer() -> i32 {\n    42\n}\n");

    xtask()
        .args(["verify", "--only", "compile", "--root"])
        .arg(dir.path())
        .assert()
        .success();
}

#[test]
fn missing_cargo_for_compile_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();

    xtask()
        .args(["verify", "--only", "compile", "--root"])
        .arg(dir.path())
        .env("PATH", "")
        .assert()
        .code(1)
        .stderr(contains("failed to run"));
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

    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert_eq!(report["checks"][0]["name"], "typos");
    let violation = &report["checks"][0]["violations"][0];
    assert_eq!(violation["rule"], "typos");
    let path = violation["path"].as_str().unwrap();
    assert!(
        path.contains("note.txt"),
        "expected the seeded file in the violation path, got: {path}"
    );
    assert!(
        !path.contains("failed to run"),
        "expected a real violation, got a missing-tool error: {path}"
    );
}

#[test]
fn missing_tool_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();

    xtask()
        .args(["verify", "--only", "typos", "--root"])
        .arg(dir.path())
        .env("PATH", "")
        .assert()
        .code(1)
        .stderr(contains("failed to run"));
}
