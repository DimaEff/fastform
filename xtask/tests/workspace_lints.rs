//! `workspace_lints`: every member must inherit the workspace lint table.

use std::path::Path;

use xtask::checks::workspace_lints;

/// Writes a file, creating its parent directories.
fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// A manifest that inherits the workspace lints.
const INHERITS: &str =
    "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[lints]\nworkspace = true\n";

/// A manifest without the lint table.
const OMITS: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";

#[test]
fn crate_without_the_lint_table_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    write(dir.path(), "xtask/Cargo.toml", INHERITS);
    write(dir.path(), "crates/good/Cargo.toml", INHERITS);
    write(dir.path(), "crates/bad/Cargo.toml", OMITS);

    let violations = workspace_lints::check(dir.path());

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "workspace-lints");
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .contains("crates/bad/Cargo.toml"),
        "{violations:?}"
    );
}

#[test]
fn workspace_false_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    write(dir.path(), "xtask/Cargo.toml", INHERITS);
    write(
        dir.path(),
        "crates/opted-out/Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[lints]\nworkspace = false\n",
    );

    let violations = workspace_lints::check(dir.path());

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "workspace-lints");
}

#[test]
fn every_member_inheriting_passes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    write(dir.path(), "xtask/Cargo.toml", INHERITS);
    write(dir.path(), "crates/one/Cargo.toml", INHERITS);
    write(dir.path(), "crates/two/Cargo.toml", INHERITS);

    assert!(workspace_lints::check(dir.path()).is_empty());
}

#[test]
fn repository_without_the_tooling_manifest_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();

    let violations = workspace_lints::check(dir.path());

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "workspace-lints");
}

#[test]
fn non_git_fixture_without_manifests_is_a_no_op() {
    let dir = tempfile::tempdir().unwrap();

    assert!(workspace_lints::check(dir.path()).is_empty());
}
