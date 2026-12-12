//! `xtask golden`: the BLAKE3 manifest is the data lock, and only a human
//! may rewrite it.
//!
//! The compare tests use a throwaway directory; the bless tests go through
//! the real binary so the environment gate is exercised as CI runs it.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Writes a file and creates its parent directories.
fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

/// The default manifest location for `root`.
fn manifest(root: &Path) -> PathBuf {
    root.join("manifest.blake3")
}

/// Reads the manifest as lines.
fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn changed_file_fails_compare() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "one");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    write(&dir.path().join("a.txt"), "two");
    let error = xtask::golden::compare(dir.path(), &manifest).unwrap_err();

    assert!(error.to_string().contains("changed"), "{error}");
    assert!(error.to_string().contains("a.txt"), "{error}");
}

#[test]
fn unchanged_tree_compares_ok() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("nested/a.txt"), "one");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    xtask::golden::compare(dir.path(), &manifest).unwrap();
}

#[test]
fn missing_file_fails_compare() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "one");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    std::fs::remove_file(dir.path().join("a.txt")).unwrap();
    let error = xtask::golden::compare(dir.path(), &manifest).unwrap_err();

    assert!(error.to_string().contains("missing"), "{error}");
    assert!(error.to_string().contains("a.txt"), "{error}");
}

#[test]
fn extra_file_fails_compare() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "one");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    write(&dir.path().join("b.txt"), "two");
    let error = xtask::golden::compare(dir.path(), &manifest).unwrap_err();

    assert!(error.to_string().contains("extra"), "{error}");
    assert!(error.to_string().contains("b.txt"), "{error}");
}

#[test]
fn manifest_is_sorted_and_excludes_itself() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("b.txt"), "b");
    write(&dir.path().join("a.txt"), "a");
    write(&dir.path().join("nested/c.txt"), "c");
    // The root README is documentation; a nested README is data.
    write(&dir.path().join("README.md"), "docs");
    write(&dir.path().join("nested/README.md"), "data");
    let manifest = manifest(dir.path());

    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    let paths = lines(&manifest)
        .iter()
        .map(|line| {
            let (hash, path) = line.split_once("  ").expect("`hash  path` line");
            assert_eq!(hash.len(), 64, "BLAKE3 is 64 hex characters: {line}");
            path.to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        ["a.txt", "b.txt", "nested/README.md", "nested/c.txt"]
    );
    assert!(
        !paths.iter().any(|path| path == "README.md"),
        "the golden root README is documentation, not data"
    );
    assert!(
        !lines(&manifest)
            .iter()
            .any(|line| line.contains("manifest.blake3")),
        "the manifest must not hash itself"
    );
}

#[test]
fn editing_root_readme_does_not_fail_compare() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("README.md"), "docs v1");
    write(&dir.path().join("inputs/a.txt"), "one");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    write(&dir.path().join("README.md"), "docs v2, edited by a human");

    xtask::golden::compare(dir.path(), &manifest).unwrap();
}

#[test]
fn editing_nested_readme_still_fails_compare() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("README.md"), "docs");
    write(&dir.path().join("inputs/README.md"), "data v1");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();

    write(&dir.path().join("inputs/README.md"), "data v2");

    let error = xtask::golden::compare(dir.path(), &manifest).unwrap_err();
    assert!(error.to_string().contains("inputs/README.md"), "{error}");
    assert!(error.to_string().contains("changed"), "{error}");
}

#[test]
fn bless_refuses_in_ci() {
    let ci = |key: &str| (key == "CI").then(|| "true".to_string());
    let error = xtask::golden::bless_allowed_with(ci).unwrap_err();

    assert!(error.to_string().contains("CI"), "{error}");
}

#[test]
fn bless_refuses_without_explicit_human() {
    for value in [None, Some("agent"), Some("true")] {
        let get = |key: &str| (key == "GOLDEN_BLESS").then(|| value.unwrap_or_default().to_owned());
        assert!(
            xtask::golden::bless_allowed_with(get).is_err(),
            "GOLDEN_BLESS={value:?} must not bless"
        );
    }
}

#[test]
fn bless_allows_explicit_human() {
    let human = |key: &str| (key == "GOLDEN_BLESS").then(|| "human".to_string());
    xtask::golden::bless_allowed_with(human).unwrap();
}

#[test]
fn cli_bless_refuses_in_ci() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "one");

    xtask()
        .args(["golden", "bless", "--root"])
        .arg(dir.path())
        .env("CI", "true")
        .env("GOLDEN_BLESS", "human")
        .assert()
        .code(1)
        .stderr(contains("CI"));

    assert!(!manifest(dir.path()).exists());
}

#[test]
fn cli_bless_allows_human_and_compare_passes() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "one");

    xtask()
        .args(["golden", "bless", "--root"])
        .arg(dir.path())
        .env_remove("CI")
        .env("GOLDEN_BLESS", "human")
        .assert()
        .success();

    assert!(manifest(dir.path()).is_file());
    xtask()
        .args(["golden", "compare", "--root"])
        .arg(dir.path())
        .env_remove("CI")
        .assert()
        .success();
}

#[test]
fn verify_golden_check_catches_changed_data() {
    let dir = tempfile::tempdir().unwrap();
    let golden = dir.path().join("golden");
    write(&golden.join("inputs/a.txt"), "one");
    write(&golden.join("README.md"), "docs");
    xtask::golden::write_manifest(&golden, &golden.join("manifest.blake3")).unwrap();

    xtask()
        .args(["verify", "--only", "golden", "--root"])
        .arg(dir.path())
        .assert()
        .success();

    write(&golden.join("inputs/a.txt"), "two");
    xtask()
        .args(["verify", "--only", "golden", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("golden"))
        .stderr(contains("inputs/a.txt"));
}

#[test]
fn cli_compare_reports_changed_path() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "one");
    let manifest = manifest(dir.path());
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();
    write(&dir.path().join("a.txt"), "two");

    xtask()
        .args(["golden", "compare", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("a.txt"))
        .stderr(contains("agent").not());
}
