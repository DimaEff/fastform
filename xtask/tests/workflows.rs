//! GitHub Actions workflows: top-level permissions, then external linters.

use std::path::Path;

use xtask::checks::workflows;

/// Writes a workflow file under `.github/workflows`.
fn write_workflow(root: &Path, name: &str, contents: &str) {
    let dir = root.join(".github/workflows");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), contents).unwrap();
}

#[test]
fn workflow_without_permissions_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_workflow(
        dir.path(),
        "ci.yml",
        "on: push\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n",
    );

    let violations = workflows::check(dir.path());

    assert!(!violations.is_empty(), "{violations:?}");
    assert_eq!(violations[0].rule, "workflows");
}

#[test]
fn workflow_with_permissions_passes() {
    let dir = tempfile::tempdir().unwrap();
    write_workflow(
        dir.path(),
        "ci.yml",
        "permissions:\n  contents: read\non: push\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n",
    );

    assert!(workflows::check(dir.path()).is_empty());
}

#[test]
fn unparsable_workflow_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_workflow(dir.path(), "ci.yml", "on: [\n");

    let violations = workflows::check(dir.path());

    assert!(!violations.is_empty(), "{violations:?}");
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
