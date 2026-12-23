//! `xtask codegen --check` against the generated TOML schemas.
//!
//! The check renders the schemas in memory and compares bytes; these tests
//! prove that the render is deterministic, that the committed repository is
//! current, and that a hand edit is caught.

use std::fs;
use std::path::{Path, PathBuf};

use fastform_compose::schema::CDDL_FILES;
use fastform_compose::{SCHEMA_DIR, generated_files};

/// Repository root derived from the `xtask` manifest.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repository root resolves")
}

/// Writes the handwritten CDDL oracles the registry hashes.
fn write_cddl(root: &Path) {
    let directory = root.join(SCHEMA_DIR);
    fs::create_dir_all(&directory).expect("schema directory is created");
    for file in CDDL_FILES {
        fs::write(directory.join(file), format!("; fixture {file}\n"))
            .expect("CDDL fixture is written");
    }
}

/// Writes every generated artifact into `root`.
fn write_generated(root: &Path) {
    write_cddl(root);
    for (relative, contents) in generated_files(root).expect("generated files render") {
        let path = root.join(&relative);
        let parent = path.parent().expect("generated files have a parent");
        fs::create_dir_all(parent).expect("schema directory is created");
        fs::write(path, contents).expect("generated file is written");
    }
    let crash = root.join(fastform_diagnostics::CRASH_SCHEMA_PATH);
    let crash_parent = crash.parent().expect("crash schema has a parent");
    fs::create_dir_all(crash_parent).expect("crash schema directory is created");
    fs::write(crash, fastform_diagnostics::crash_schema()).expect("crash schema is written");
}

/// Path of the plugin schema inside `root`.
fn plugin_schema_path(root: &Path) -> PathBuf {
    root.join(SCHEMA_DIR).join("plugin.schema.json")
}

#[test]
fn generated_files_are_byte_identical_across_runs() {
    let root = repository_root();
    let first = generated_files(&root).expect("generated files render");
    let second = generated_files(&root).expect("generated files render");
    assert_eq!(first, second);
    assert!(
        first.iter().all(|(_, contents)| contents.ends_with('\n')),
        "every generated file ends with a newline"
    );
}

#[test]
fn codegen_accepts_the_repository() {
    let violations = xtask::codegen::check(&repository_root()).expect("check runs");
    assert!(violations.is_empty(), "{violations:?}");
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

#[test]
fn codegen_check_rejects_a_missing_header() {
    let directory = tempfile::tempdir().expect("temporary directory");
    fs::create_dir_all(directory.path().join("contracts/ffi")).expect("directory is created");
    let violations = xtask::codegen::check(directory.path()).expect("check runs");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "codegen");
    assert_eq!(
        violations[0].path,
        directory.path().join("contracts/ffi/fastform.h")
    );
}

#[test]
fn ffi_header_renders_deterministically() {
    let root = repository_root();
    let first = xtask::codegen::render_ffi_header(&root).expect("header renders");
    let second = xtask::codegen::render_ffi_header(&root).expect("header renders");
    assert_eq!(first, second);
    assert!(first.ends_with(b"\n"), "the header ends with a newline");
}

#[test]
fn crash_schema_generated_matches_codegen() {
    let root = repository_root();
    let rendered = fastform_diagnostics::crash_schema();
    assert_eq!(rendered, fastform_diagnostics::crash_schema());
    assert!(rendered.ends_with('\n'), "crash schema ends with a newline");
    let committed = fs::read_to_string(root.join(fastform_diagnostics::CRASH_SCHEMA_PATH))
        .expect("committed crash schema is readable");
    assert_eq!(committed, rendered, "contracts/schema/crash.json is stale");

    let stale = tempfile::tempdir().expect("temporary directory");
    write_generated(stale.path());
    let stale_path = stale.path().join(fastform_diagnostics::CRASH_SCHEMA_PATH);
    fs::write(&stale_path, "{}\n").expect("crash schema is overwritten");
    let violations = xtask::codegen::check(stale.path()).expect("check runs");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "codegen");
    assert_eq!(violations[0].path, stale_path);

    let missing = tempfile::tempdir().expect("temporary directory");
    write_generated(missing.path());
    let missing_path = missing.path().join(fastform_diagnostics::CRASH_SCHEMA_PATH);
    fs::remove_file(&missing_path).expect("crash schema is removed");
    let violations = xtask::codegen::check(missing.path()).expect("check runs");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "codegen");
    assert_eq!(violations[0].path, missing_path);
}

#[test]
fn codegen_reports_a_missing_cddl_oracle() {
    let directory = tempfile::tempdir().expect("temporary directory");
    write_generated(directory.path());
    fs::remove_file(directory.path().join(SCHEMA_DIR).join("document.cddl"))
        .expect("CDDL oracle is removed");
    let violations = xtask::codegen::check(directory.path()).expect("check runs");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "codegen");
}
