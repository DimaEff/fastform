//! Self-tests for the `wit` gate check.
//!
//! The check shells out to `wasm-tools component wit`; the fixtures exercise a
//! syntax error, a valid package, a missing package in a repository, a
//! non-repository fixture, and a missing tool.

use std::path::Path;

use assert_cmd::Command;
use predicates::str::contains;

/// Writes a minimal valid WIT package at `contracts/wit`.
fn write_valid_package(root: &Path) {
    let dir = root.join("contracts/wit");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("api.wit"),
        "package fixture:api@1.0.0;\n\ninterface api {\n  record point {\n    x: f32,\n    y: f32,\n  }\n\n  ping: func() -> point;\n}\n",
    )
    .unwrap();
}

#[test]
fn check_rejects_a_wit_file_with_a_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("contracts/wit")).unwrap();
    std::fs::write(
        dir.path().join("contracts/wit/bad.wit"),
        "package x; interface {",
    )
    .unwrap();

    let violations = xtask::checks::wit::run(dir.path()).unwrap();

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "wit");
}

#[test]
fn check_accepts_a_valid_package() {
    let dir = tempfile::tempdir().unwrap();
    write_valid_package(dir.path());

    let violations = xtask::checks::wit::run(dir.path()).unwrap();

    assert!(
        violations.is_empty(),
        "unexpected violations: {violations:?}"
    );
}

#[test]
fn missing_contracts_directory_in_a_repository_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    // A `.git` marker makes the fixture a repository, so the check must fail
    // closed instead of skipping the package it cannot find.
    std::fs::create_dir(dir.path().join(".git")).unwrap();

    let violations = xtask::checks::wit::run(dir.path()).unwrap();

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "wit");
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .ends_with("contracts/wit"),
        "expected the contracts path, got: {}",
        violations[0].path.display()
    );
}

#[test]
fn missing_contracts_directory_without_git_is_a_noop() {
    let dir = tempfile::tempdir().unwrap();

    let violations = xtask::checks::wit::run(dir.path()).unwrap();

    assert!(
        violations.is_empty(),
        "a throwaway fixture has nothing to validate: {violations:?}"
    );
}

#[test]
fn missing_wasm_tools_is_a_wit_tool_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_valid_package(dir.path());

    Command::cargo_bin("xtask")
        .unwrap()
        .args(["verify", "--only", "wit", "--root"])
        .arg(dir.path())
        .env("PATH", "")
        .assert()
        .code(1)
        .stderr(contains("wit-tool"))
        .stderr(contains("failed to run"));
}
