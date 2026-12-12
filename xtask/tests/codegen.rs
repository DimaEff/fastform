//! `xtask codegen --check` against the generated TOML schemas.
//!
//! The check renders the schemas in memory and compares bytes; these tests
//! prove that the render is deterministic and that a hand edit is caught.

use std::fs;
use std::path::{Path, PathBuf};

use fastform_compose::{SCHEMA_DIR, generated_files};

/// Writes every generated artifact into `root`.
fn write_generated(root: &Path) {
    for (relative, contents) in generated_files() {
        let path = root.join(&relative);
        let parent = path.parent().expect("generated files have a parent");
        fs::create_dir_all(parent).expect("schema directory is created");
        fs::write(path, contents).expect("generated file is written");
    }
}

/// Path of the plugin schema inside `root`.
fn plugin_schema_path(root: &Path) -> PathBuf {
    root.join(SCHEMA_DIR).join("plugin.schema.json")
}

#[test]
fn generated_files_are_byte_identical_across_runs() {
    let first = generated_files();
    let second = generated_files();
    assert_eq!(first, second);
    assert!(
        first.iter().all(|(_, contents)| contents.ends_with('\n')),
        "every generated file ends with a newline"
    );
}

#[test]
fn codegen_accepts_current_contracts() {
    let directory = tempfile::tempdir().expect("temporary directory");
    write_generated(directory.path());
    let violations = xtask::codegen::check(directory.path()).expect("check runs");
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn codegen_rejects_a_stale_schema() {
    let directory = tempfile::tempdir().expect("temporary directory");
    write_generated(directory.path());
    fs::write(plugin_schema_path(directory.path()), "{}\n").expect("schema is overwritten");
    let violations = xtask::codegen::check(directory.path()).expect("check runs");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "codegen");
    assert_eq!(violations[0].path, plugin_schema_path(directory.path()));
}

#[test]
fn codegen_reports_a_missing_schema() {
    let directory = tempfile::tempdir().expect("temporary directory");
    write_generated(directory.path());
    fs::remove_file(plugin_schema_path(directory.path())).expect("schema is removed");
    let violations = xtask::codegen::check(directory.path()).expect("check runs");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].path, plugin_schema_path(directory.path()));
}
