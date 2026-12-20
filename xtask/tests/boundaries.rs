//! Boundary scanners: `unsafe`, target `cfg`, import direction, forbidden API,
//! `no_std`, and the ast-grep defense-in-depth layer.
//!
//! The tests run with the `xtask` package as the working directory, so fixture
//! paths are relative to it. Each seeded test proves the defect it names: a
//! nonzero exit alone would also be produced by a missing tool.

use std::path::Path;

use xtask::checks::Violation;
use xtask::checks::{ast_grep, cfg, forbidden_api, imports, no_alloc, no_std, unsafe_rules};

/// True when any violation points at a path containing `needle`.
fn points_at(violations: &[Violation], needle: &str) -> bool {
    violations
        .iter()
        .any(|violation| violation.path.to_string_lossy().contains(needle))
}

/// Violations whose path contains `needle`.
fn violations_at<'a>(violations: &'a [Violation], needle: &str) -> Vec<&'a Violation> {
    violations
        .iter()
        .filter(|violation| violation.path.to_string_lossy().contains(needle))
        .collect()
}

/// Writes a fixture file, creating parent directories.
fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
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
fn nested_directory_named_fastform_ffi_does_not_bypass_the_ban() {
    // Only the owning crate may be `fastform-ffi`; a nested directory with
    // that name must not exempt `fastform-math`.
    let violations = unsafe_rules::check(Path::new("tests/fixtures/unsafe-nested"));
    assert!(
        points_at(&violations, "fastform-ffi/evil.rs"),
        "unsafe in a nested `fastform-ffi` directory must be reported, got: {violations:?}"
    );
    assert_eq!(violations[0].line, 1);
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
fn non_directory_crates_path_is_a_violation() {
    // Deterministic on any euid: `crates` is a file, so inspecting it as a
    // directory must fail closed instead of scanning nothing.
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("crates"),
        "this path must be a directory\n",
    );

    let violations = unsafe_rules::check(directory.path());
    assert!(
        !violations.is_empty(),
        "a non-directory `crates/` must fail closed, not pass clean"
    );
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .contains("is not a directory"),
        "the violation must describe the traversal error, got: {violations:?}"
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
fn grouped_reverse_import_is_a_violation() {
    // A use tree must not hide the edge: `use crate::{host::Service};`.
    let violations = imports::check(Path::new("tests/fixtures/imports/reverse-grouped"));
    let at_domain = violations_at(&violations, "domain.rs");
    assert_eq!(
        at_domain.len(),
        1,
        "the grouped `domain -> host` edge must be reported, got: {violations:?}"
    );
    assert_eq!(at_domain[0].line, 2);
    assert_eq!(at_domain[0].rule, "imports");
}

#[test]
fn multi_line_grouped_reverse_import_is_a_violation() {
    // `use crate::{\n host::Service,\n};` must not hide a `domain -> host` edge.
    let violations = imports::check(Path::new("tests/fixtures/imports/multiline-reverse"));
    let at_domain = violations_at(&violations, "domain.rs");
    assert_eq!(
        at_domain.len(),
        1,
        "the multi-line `domain -> host` edge must be reported, got: {violations:?}"
    );
    assert_eq!(at_domain[0].line, 2);
    assert_eq!(at_domain[0].rule, "imports");
}

#[test]
fn multi_line_grouped_allowed_imports_pass() {
    // `use crate::{\n api::Widget,\n math::Scalar,\n};` from `host` is legal.
    let violations = imports::check(Path::new("tests/fixtures/imports/multiline-ok"));
    assert!(
        violations.is_empty(),
        "a multi-line `host -> api` edge is allowed, got: {violations:?}"
    );
}

#[test]
fn contract_and_state_may_not_import_host() {
    let violations = imports::check(Path::new("tests/fixtures/imports/contract-host"));
    assert_eq!(
        violations.len(),
        2,
        "both `contract -> host` and `state -> host` must be rejected, got: {violations:?}"
    );
    for file in ["contract.rs", "state.rs"] {
        let at_file = violations_at(&violations, file);
        assert_eq!(
            at_file.len(),
            1,
            "expected a {file} violation: {violations:?}"
        );
        assert_eq!(at_file[0].line, 1);
        assert_eq!(at_file[0].rule, "imports");
    }
}

#[test]
fn valid_imports_pass() {
    // Positive cases: `host -> domain`, `ui -> api::ui`, `ui -> tokens`,
    // `domain -> domain` (same layer), and a grouped allowed use tree.
    let violations = imports::check(Path::new("tests/fixtures/imports/ok"));
    assert!(
        violations.is_empty(),
        "allowed edges must pass, got: {violations:?}"
    );
}

#[test]
fn reversed_crate_edge_is_a_violation() {
    // plan/56 Review Focus #1: `cargo metadata` edges, not just `use crate`.
    // The fixture seeds every unlisted edge shape from `design/42 §2.3`,
    // including a layer reaching a non-layer crate (`core -> conformance`)
    // and a layer reaching a terminal facade (`api -> wasm`).
    let violations = imports::check(Path::new("tests/fixtures/imports/workspace-reverse"));
    for crate_name in [
        "fastform-api",
        "fastform-compose",
        "fastform-core",
        "fastform-math",
        "plugins/demo",
        "fastform-render",
        "fastform-store",
    ] {
        assert!(
            points_at(&violations, &format!("{crate_name}/Cargo.toml")),
            "the forbidden {crate_name} edge must be reported, got: {violations:?}"
        );
    }
    assert!(
        violations
            .iter()
            .all(|violation| violation.rule == "imports")
    );
}

#[test]
fn allowed_crate_edges_pass() {
    let violations = imports::check(Path::new("tests/fixtures/imports/workspace-ok"));
    assert!(
        violations.is_empty(),
        "allowed crate edges must pass, got: {violations:?}"
    );
}

#[test]
fn crate_edge_check_fails_closed_on_bad_metadata() {
    let directory = tempfile::tempdir().unwrap();
    write(&directory.path().join("Cargo.toml"), "this is not TOML\n");

    let violations = imports::check(directory.path());
    assert!(
        !violations.is_empty(),
        "a workspace whose metadata cannot be read must fail closed"
    );
    assert!(
        violations
            .iter()
            .all(|violation| violation.rule == "imports")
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
fn stray_files_inside_roots_are_ignored() {
    // Entries inside `plugins/` and `crates/` are enumerated, not expected
    // roots: a README or `.DS_Store` must not become a violation.
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    write(&root.join("plugins/README.md"), "# plugins\n");
    write(&root.join("plugins/.DS_Store"), "stray\n");
    write(&root.join("crates/.DS_Store"), "stray\n");

    assert!(
        imports::check(root).is_empty(),
        "stray files inside `plugins/` are not plugins"
    );
    assert!(
        unsafe_rules::check(root).is_empty(),
        "stray files inside `crates/` are not crates"
    );
    assert!(
        forbidden_api::check(root).is_empty(),
        "stray files inside `crates/` are not crates"
    );
}

#[test]
fn plugins_path_as_a_regular_file_is_a_violation() {
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("plugins"),
        "this path must be a directory\n",
    );

    let violations = imports::check(directory.path());
    assert_eq!(
        violations.len(),
        1,
        "a non-directory `plugins/` must fail closed: {violations:?}"
    );
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .contains("is not a directory")
    );
}

#[test]
fn plugin_directory_without_src_is_a_violation() {
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("plugins/example/layout.toml"),
        "[layers]\nhost = \"host\"\n",
    );

    let violations = imports::check(directory.path());
    assert_eq!(
        violations.len(),
        1,
        "a real plugin directory without `src/` must fail closed: {violations:?}"
    );
    assert!(violations[0].path.ends_with("layout.toml"));
}

#[test]
fn imports_fail_closed_on_empty_layers() {
    let directory = tempfile::tempdir().unwrap();
    write(&directory.path().join("layout.toml"), "[layers]\n");
    write(&directory.path().join("src/host.rs"), "pub fn host() {}\n");

    let violations = imports::check(directory.path());
    assert_eq!(
        violations.len(),
        1,
        "empty layers must fail closed: {violations:?}"
    );
    assert!(violations[0].path.ends_with("layout.toml"));
    assert_eq!(violations[0].rule, "imports");
}

#[test]
fn imports_fail_closed_on_unknown_stem() {
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("layout.toml"),
        "[layers]\nhost = \"missing\"\n",
    );
    write(&directory.path().join("src/host.rs"), "pub fn host() {}\n");

    let violations = imports::check(directory.path());
    assert_eq!(
        violations.len(),
        1,
        "a stem that does not resolve must fail closed: {violations:?}"
    );
    assert!(violations[0].path.ends_with("layout.toml"));
}

#[test]
fn imports_fail_closed_without_src() {
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("layout.toml"),
        "[layers]\nhost = \"host\"\n",
    );

    let violations = imports::check(directory.path());
    assert_eq!(
        violations.len(),
        1,
        "a layout without `src/` must fail closed: {violations:?}"
    );
    assert!(violations[0].path.ends_with("layout.toml"));
}

#[test]
fn forbidden_api_rejects_each_banned_construct() {
    let violations = forbidden_api::check(Path::new("tests/fixtures/forbidden"));
    let expected = [
        ("crates/fastform-math/src/printing.rs", 1),
        ("crates/fastform-math/src/error_printing.rs", 1),
        ("crates/fastform-math/src/command.rs", 1),
        ("crates/fastform-math/src/command_group.rs", 1),
        ("crates/fastform-math/src/map.rs", 1),
        ("crates/fastform-math/src/set.rs", 1),
    ];
    assert_eq!(
        violations.len(),
        expected.len(),
        "each banned construct must be the sole reason for its violation: {violations:?}"
    );
    for (needle, line) in expected {
        let at_file = violations_at(&violations, needle);
        assert_eq!(
            at_file.len(),
            1,
            "expected exactly one violation for {needle}: {violations:?}"
        );
        assert_eq!(at_file[0].line, line);
        assert_eq!(at_file[0].rule, "forbidden_api");
    }
}

// A "forbidden_api allows xtask content" test would be vacuous: the scanner
// only reads `crates/*/src`, so it never visits `xtask/` and the assertion
// could not fail. The allowance is a property of the scan scope, not of a
// filter that a regression could remove.

#[test]
fn forbidden_api_rejects_hash_map_in_fastform_api() {
    // design/42 §8 day 1: adding `HashMap` to `api` must fail `verify`.
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("crates/fastform-api/src/lib.rs"),
        "pub type Index = std::collections::HashMap<u32, u32>;\n",
    );

    let violations = forbidden_api::check(directory.path());
    let at_api = violations_at(&violations, "crates/fastform-api/src/lib.rs");
    assert_eq!(
        at_api.len(),
        1,
        "a hash map in `fastform-api` must be reported: {violations:?}"
    );
    assert_eq!(at_api[0].rule, "forbidden_api");
    assert_eq!(at_api[0].line, 1);
}

#[test]
fn unsafe_in_fastform_api_is_a_violation() {
    // design/42 §8 day 1: adding `unsafe` to `api` must fail `verify`.
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("crates/fastform-api/src/lib.rs"),
        "pub unsafe fn touch() {}\n",
    );

    let violations = unsafe_rules::check(directory.path());
    let at_api = violations_at(&violations, "crates/fastform-api/src/lib.rs");
    assert_eq!(
        at_api.len(),
        1,
        "unsafe code in `fastform-api` must be reported: {violations:?}"
    );
    assert_eq!(at_api[0].rule, "unsafe");
    assert_eq!(at_api[0].line, 1);
}

#[test]
fn forbidden_api_allows_hash_maps_outside_geometry_crates() {
    let violations = forbidden_api::check(Path::new("tests/fixtures/forbidden"));
    assert!(
        !points_at(&violations, "crates/fastform-store"),
        "`HashMap` and `HashSet` are banned only in geometry crates, got: {violations:?}"
    );
}

#[test]
fn no_alloc_rejects_each_alloc_construct_in_math() {
    let violations = no_alloc::check(Path::new("tests/fixtures/no-alloc"));
    let expected = [
        ("crates/fastform-math/src/extern_alloc.rs", 1),
        ("crates/fastform-math/src/alloc_path.rs", 1),
        ("crates/fastform-math/src/vec.rs", 1),
        ("crates/fastform-math/src/string.rs", 1),
        ("crates/fastform-math/src/boxed.rs", 1),
    ];
    assert_eq!(
        violations.len(),
        expected.len(),
        "each alloc construct must be the sole reason for its violation: {violations:?}"
    );
    for (needle, line) in expected {
        let at_file = violations_at(&violations, needle);
        assert_eq!(
            at_file.len(),
            1,
            "expected exactly one violation for {needle}: {violations:?}"
        );
        assert_eq!(at_file[0].line, line);
        assert_eq!(at_file[0].rule, "no_alloc");
    }
}

#[test]
fn no_alloc_ignores_other_crates_and_masked_mentions() {
    let violations = no_alloc::check(Path::new("tests/fixtures/no-alloc"));
    // `ok.rs` holds allocation words only in a comment and a string; the API
    // and store crates are outside the math-only rule.
    assert!(
        !points_at(&violations, "ok.rs")
            && !points_at(&violations, "fastform-api")
            && !points_at(&violations, "fastform-store"),
        "only real allocation in `fastform-math` is a violation, got: {violations:?}"
    );
}

#[test]
fn no_std_rejects_a_std_crate() {
    let directory = tempfile::tempdir().unwrap();
    write(
        &directory.path().join("Cargo.toml"),
        "[package]\nname = \"std-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &directory.path().join("src/lib.rs"),
        "pub fn answer() -> u32 {\n    42\n}\n",
    );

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
    assert!(
        !message.contains("may not be installed"),
        "this test needs the `thumbv7em-none-eabihf` target installed: {message}"
    );
}

#[test]
fn no_std_covers_fastform_math() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    write(
        &root.join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
    );
    write(
        &root.join("crates/fastform-api/Cargo.toml"),
        "[package]\nname = \"fastform-api\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &root.join("crates/fastform-api/src/lib.rs"),
        "#![no_std]\n\npub fn answer() -> u32 {\n    42\n}\n",
    );
    write(
        &root.join("crates/fastform-math/Cargo.toml"),
        "[package]\nname = \"fastform-math\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    // No `#![no_std]`: this crate must be caught by the math check.
    write(
        &root.join("crates/fastform-math/src/lib.rs"),
        "pub fn answer() -> u32 {\n    42\n}\n",
    );

    let status = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .status()
        .unwrap();
    assert!(status.success(), "failed to prepare the fixture lockfile");

    let violations = no_std::check(root);
    let messages = violations
        .iter()
        .map(|violation| violation.path.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        messages.contains("could not compile `fastform-math`"),
        "`fastform-math` must be compiled for the bare target: {messages}"
    );
    assert!(
        !messages.contains("could not compile `fastform-api`"),
        "the `no_std` API crate must stay clean: {messages}"
    );
    assert!(
        !messages.contains("may not be installed"),
        "this test needs the `thumbv7em-none-eabihf` target installed: {messages}"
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

#[test]
fn swift_sources_do_not_contain_change_set_symbols() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives under the repository root");
    let clean = ast_grep::check_swift_sources(repo);
    assert!(
        clean.is_empty(),
        "Swift sources must not build ChangeSet/OrderKey/Op symbols: {clean:?}"
    );

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ast_grep_swift");
    let violations = ast_grep::check_swift_sources(&fixture);
    let mut lines: Vec<u32> = violations
        .iter()
        .filter(|violation| {
            violation
                .path
                .ends_with(Path::new("apps/ios/Sources/Seeded.swift"))
        })
        .map(|violation| violation.line)
        .collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        vec![12, 13, 14, 15, 16, 17],
        "the Swift guard must find each seeded symbol exactly once and ignore comments, strings and longer identifiers: {violations:?}"
    );
    assert!(
        violations
            .iter()
            .all(|violation| violation.rule == "ast_grep"),
        "seeded Swift violations use the ast_grep rule: {violations:?}"
    );
    // The whole check wires the guard into the ast_grep check.
    let checked = ast_grep::check(&fixture);
    assert!(
        checked
            .iter()
            .any(|violation| violation.path.ends_with("Seeded.swift")),
        "ast_grep::check must include the Swift guard: {checked:?}"
    );
}
