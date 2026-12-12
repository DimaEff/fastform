//! Boundary scanners: `unsafe`, target `cfg`, import direction, forbidden API,
//! `no_std`, and the ast-grep defense-in-depth layer.
//!
//! The tests run with the `xtask` package as the working directory, so fixture
//! paths are relative to it. Each seeded test proves the defect it names: a
//! nonzero exit alone would also be produced by a missing tool.

use std::path::Path;

use xtask::checks::{ast_grep, cfg, forbidden_api, imports, no_std, unsafe_rules};

/// True when any violation points at a path containing `needle`.
fn points_at(violations: &[xtask::checks::Violation], needle: &str) -> bool {
    violations
        .iter()
        .any(|violation| violation.path.to_string_lossy().contains(needle))
}

#[test]
fn unsafe_outside_ffi_is_a_violation() {
    let violations = unsafe_rules::check(Path::new("tests/fixtures/unsafe"));
    assert!(
        !violations.is_empty(),
        "a seeded `unsafe fn` outside an FFI crate must be reported"
    );
    assert_eq!(violations[0].line, 1);
    assert!(points_at(&violations, "src/lib.rs"));
    assert_eq!(violations[0].rule, "unsafe");
}

#[test]
fn unsafe_inside_ffi_is_allowed() {
    let violations = unsafe_rules::check(Path::new("tests/fixtures/unsafe-ffi"));
    assert!(
        violations.is_empty(),
        "unsafe inside `fastform-ffi` must stay allowed, got: {violations:?}"
    );
}

#[test]
fn unsafe_in_comments_strings_and_forbid_is_ignored() {
    let violations = unsafe_rules::check(Path::new("tests/fixtures/unsafe-ok"));
    assert!(
        violations.is_empty(),
        "comments, strings, and `forbid(unsafe_code)` are not unsafe code, got: {violations:?}"
    );
}

#[test]
fn cfg_outside_allowlist_is_a_violation() {
    let violations = cfg::check(Path::new("tests/fixtures/cfg"));
    assert!(
        !violations.is_empty(),
        "a seeded target cfg outside the allowlist must be reported"
    );
    assert_eq!(violations[0].line, 1);
    assert!(points_at(&violations, "src/lib.rs"));
    assert_eq!(violations[0].rule, "cfg");
}

#[test]
fn cfg_inside_allowlist_is_allowed() {
    let violations = cfg::check(Path::new("tests/fixtures/cfg-allowlist"));
    assert!(
        violations.is_empty(),
        "target cfg inside `fastform-store` must stay allowed, got: {violations:?}"
    );
}

#[test]
fn reverse_import_is_a_violation() {
    // design/44 §3: `host -> domain` is allowed, `domain -> host` is not.
    // The reverse fixture therefore seeds `domain.rs` importing `crate::host`.
    let violations = imports::check(Path::new("tests/fixtures/imports/reverse"));
    assert!(
        !violations.is_empty(),
        "a domain module importing the host layer is a reverse edge"
    );
    assert!(
        points_at(&violations, "domain.rs"),
        "the violation must point at the importing file, got: {violations:?}"
    );
    assert_eq!(violations[0].line, 2);
    assert_eq!(violations[0].rule, "imports");
}

#[test]
fn valid_imports_pass() {
    // `host.rs` importing `crate::domain` is the important positive case.
    let violations = imports::check(Path::new("tests/fixtures/imports/ok"));
    assert!(
        violations.is_empty(),
        "`host -> domain` is an allowed edge, got: {violations:?}"
    );
}

#[test]
fn missing_plugins_directory_is_not_a_violation() {
    let directory = tempfile::tempdir().unwrap();
    let violations = imports::check(directory.path());
    assert!(
        violations.is_empty(),
        "a tree without `plugins/` must scan as empty, got: {violations:?}"
    );
}

#[test]
fn forbidden_api_rejects_product_crate() {
    let violations = forbidden_api::check(Path::new("tests/fixtures/forbidden"));
    assert!(
        points_at(&violations, "crates/fastform-math"),
        "`println!` and `HashMap` in a geometry crate must be reported, got: {violations:?}"
    );
    assert!(
        points_at(&violations, "crates/fastform-core"),
        "`HashSet` in `fastform-core` must be reported, got: {violations:?}"
    );
    assert_eq!(violations[0].rule, "forbidden_api");
}

#[test]
fn forbidden_api_allows_xtask_content() {
    let violations = forbidden_api::check(Path::new("tests/fixtures/forbidden"));
    assert!(
        !points_at(&violations, "/xtask/"),
        "`xtask` may print and spawn processes, got: {violations:?}"
    );
}

#[test]
fn forbidden_api_allows_hashmap_outside_geometry_crates() {
    let violations = forbidden_api::check(Path::new("tests/fixtures/forbidden"));
    assert!(
        !points_at(&violations, "crates/fastform-store"),
        "`HashMap` is banned only in geometry crates, got: {violations:?}"
    );
}

#[test]
fn no_std_rejects_a_std_crate() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("Cargo.toml"),
        "[package]\nname = \"std-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(
        directory.path().join("src/lib.rs"),
        "pub fn answer() -> u32 {\n    42\n}\n",
    )
    .unwrap();

    let violations = no_std::check(directory.path());
    assert!(
        !violations.is_empty(),
        "a crate that needs `std` must fail the bare-metal check"
    );
    assert_eq!(violations[0].rule, "no_std");
    let message = violations[0].path.to_string_lossy();
    assert!(
        message.contains("can't find crate for `std`"),
        "the failure must be the missing `std`, not a missing manifest: {message}"
    );
}

#[test]
fn verify_wires_boundary_checks() {
    let fixtures = std::env::current_dir().unwrap().join("tests/fixtures");

    assert_cmd::Command::cargo_bin("xtask")
        .unwrap()
        .args(["verify", "--only", "unsafe", "--root"])
        .arg(fixtures.join("unsafe"))
        .assert()
        .code(1)
        .stderr(predicates::str::contains("src/lib.rs"));

    assert_cmd::Command::cargo_bin("xtask")
        .unwrap()
        .args(["verify", "--only", "forbidden_api", "--root"])
        .arg(fixtures.join("forbidden"))
        .assert()
        .code(1)
        .stderr(predicates::str::contains("fastform-math"));
}

#[test]
fn ast_grep_reports_seeded_unsafe() {
    let violations = ast_grep::check(Path::new("tests/fixtures/ast_grep"));
    assert!(
        points_at(&violations, "src/lib.rs"),
        "ast-grep must report the seeded `unsafe fn`, got: {violations:?}"
    );
    assert!(
        violations[0].path.is_file(),
        "the violation must point at a real file, not a command error: {:?}",
        violations[0].path
    );
    assert_eq!(violations[0].line, 1);
    assert_eq!(violations[0].rule, "ast_grep");
}
