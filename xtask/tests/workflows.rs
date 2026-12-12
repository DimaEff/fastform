//! GitHub Actions workflows: the pure permissions rule, then the external
//! linters in a repository.

use std::path::Path;

use assert_cmd::Command;
use xtask::checks::workflows;

/// Writes a workflow file under `.github/workflows`.
fn write_workflow(root: &Path, name: &str, contents: &str) {
    let dir = root.join(".github/workflows");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), contents).unwrap();
}

/// An otherwise valid workflow with the given top-level `permissions` block.
fn workflow_with_permissions(permissions: &str) -> String {
    format!(
        "{permissions}on: push\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n"
    )
}

/// Runs the pure rule on one workflow and returns the parsed violations.
fn pure_violations(contents: &str) -> (std::path::PathBuf, usize) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ci.yml");
    let violations = workflows::permission_violations(&file, contents);
    assert!(
        violations
            .iter()
            .all(|violation| violation.rule == "workflows" && violation.path == file),
        "pure rule violations must point at the workflow file: {violations:?}"
    );
    (file, violations.len())
}

#[test]
fn workflow_without_permissions_is_a_violation() {
    let (_, count) = pure_violations(
        "on: push\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n",
    );

    assert_eq!(count, 1);
}

#[test]
fn workflow_with_an_explicit_read_scope_passes() {
    let (_, count) = pure_violations(&workflow_with_permissions(
        "permissions:\n  contents: read\n",
    ));

    assert_eq!(count, 0);
}

#[test]
fn empty_permissions_mapping_passes() {
    let (_, count) = pure_violations(&workflow_with_permissions("permissions: {}\n"));

    assert_eq!(count, 0);
}

#[test]
fn non_mapping_permissions_is_a_violation() {
    let (_, count) = pure_violations(&workflow_with_permissions("permissions: read-all\n"));

    assert_eq!(count, 1);
}

#[test]
fn write_all_scope_is_a_violation() {
    let (_, count) = pure_violations(&workflow_with_permissions(
        "permissions:\n  contents: write-all\n",
    ));

    assert_eq!(count, 1);
}

#[test]
fn cache_write_is_a_violation() {
    let (_, count) = pure_violations(&workflow_with_permissions(
        "permissions:\n  contents: read\n  cache: write\n",
    ));

    assert_eq!(count, 1);
}

#[test]
fn pull_request_target_is_a_violation() {
    let (_, count) = pure_violations(
        "permissions:\n  contents: read\non: pull_request_target\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n",
    );

    assert_eq!(count, 1);
}

#[test]
fn pull_request_target_in_a_trigger_mapping_is_a_violation() {
    let (_, count) = pure_violations(
        "permissions:\n  contents: read\non:\n  pull_request_target:\n  push:\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n",
    );

    assert_eq!(count, 1);
}

#[test]
fn unparsable_workflow_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ci.yml");

    assert_eq!(workflows::permission_violations(&file, "on: [\n").len(), 1);
}

#[test]
fn non_git_fixture_without_workflows_is_a_no_op() {
    let dir = tempfile::tempdir().unwrap();

    assert!(workflows::check(dir.path()).is_empty());
}

#[test]
fn repository_without_workflows_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();

    let violations = workflows::check(dir.path());

    assert!(!violations.is_empty(), "{violations:?}");
}

#[test]
fn missing_actionlint_and_zizmor_in_a_repository_are_violations() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    write_workflow(
        dir.path(),
        "ci.yml",
        &workflow_with_permissions("permissions:\n  contents: read\n"),
    );

    let output = Command::cargo_bin("xtask")
        .unwrap()
        .args(["verify", "--only", "workflows", "--root"])
        .arg(dir.path())
        .env("PATH", "")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    for tool in ["actionlint", "zizmor"] {
        assert!(
            stderr.contains("workflows-tool") && stderr.contains(tool),
            "a missing {tool} must be a `workflows-tool` violation: {stderr}"
        );
    }
}
