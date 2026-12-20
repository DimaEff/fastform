//! `xtask ios test-guard`: the Swift test list and its anti-weakening pin
//! (plan/59 Task 10, design/48 §6.7), plus the iOS target structure checks.

use std::path::{Path, PathBuf};

use serde_yaml_ng::Value;

/// Repository root derived from the `xtask` manifest.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repository root resolves")
}

/// Writes a file under `root`, creating parent directories.
fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("fixture directory is created");
    }
    std::fs::write(path, contents).expect("fixture file is written");
}

/// The manifest path relative to the repository root.
const MANIFEST: &str = "apps/ios/test-manifest.toml";
/// The declared test file used by the fixtures.
const TEST_FILE: &str = "apps/ios/Tests/DemoTests.swift";
/// The declared test name used by the fixtures.
const TEST_NAME: &str = "testExample";

/// The `XcodeGen` project specification used by the throwaway fixtures.
fn project_yml() -> String {
    "name: FastFormDemo\n\
     targets:\n\
     \x20 FastFormDemo:\n\
     \x20   type: application\n\
     \x20   scheme:\n\
     \x20     testTargets:\n\
     \x20       - FastFormDemoTests\n\
     \x20       - FastFormDemoUITests\n\
     \x20 FastFormDemoTests:\n\
     \x20   type: bundle.unit-test\n\
     \x20 FastFormDemoUITests:\n\
     \x20   type: bundle.ui-testing\n"
        .to_owned()
}

/// A valid Swift test file carrying one assertion.
fn valid_test() -> String {
    format!(
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {{\n    func {TEST_NAME}() {{\n        XCTAssertEqual(1 + 1, 2)\n    }}\n}}\n"
    )
}

/// Writes the fixture manifest with one declared test and records its hash.
fn manifest_with_one_test(root: &Path) {
    write(root, "apps/ios/project.yml", &project_yml());
    write(
        root,
        MANIFEST,
        &format!(
            "version = 1\n\n[[test]]\ntarget = \"FastFormDemoTests\"\nfile = \"{TEST_FILE}\"\nname = \"{TEST_NAME}\"\n"
        ),
    );
    let recorded = xtask::ios::record_test_manifest(root).expect("record succeeds");
    assert_eq!(recorded, 1, "one test hash is recorded");
}

/// True when a violation rule starts with `rule`.
fn has_rule(violations: &[xtask::checks::Violation], rule: &str) -> bool {
    violations.iter().any(|violation| violation.rule == rule)
}

#[test]
fn test_guard_rejects_removed_test() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write(root, TEST_FILE, &valid_test());
    manifest_with_one_test(root);
    assert!(
        xtask::ios::test_guard(root).is_empty(),
        "a recorded test passes the guard: {:?}",
        xtask::ios::test_guard(root)
    );

    // Deleting the declared test method removes it from the proof gates.
    write(
        root,
        TEST_FILE,
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {\n}\n",
    );
    let violations = xtask::ios::test_guard(root);
    assert!(
        has_rule(&violations, "ios-test-removed"),
        "a removed Swift test must fail the guard: {violations:?}"
    );
}

#[test]
fn test_guard_rejects_weakened_test() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write(root, TEST_FILE, &valid_test());
    manifest_with_one_test(root);
    assert!(
        xtask::ios::test_guard(root).is_empty(),
        "the recorded fixture starts clean: {:?}",
        xtask::ios::test_guard(root)
    );

    // Removing the assertion weakens the test without changing its name.
    write(
        root,
        TEST_FILE,
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {\n    func testExample() {\n        print(1 + 1)\n    }\n}\n",
    );
    let without_assertion = xtask::ios::test_guard(root);
    assert!(
        has_rule(&without_assertion, "ios-test-weakened"),
        "removing assertions must fail the guard: {without_assertion:?}"
    );

    // Changing the expected outcome also changes the pinned test body.
    write(
        root,
        TEST_FILE,
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {\n    func testExample() {\n        XCTAssertEqual(1 + 1, 3)\n    }\n}\n",
    );
    let changed_outcome = xtask::ios::test_guard(root);
    assert!(
        has_rule(&changed_outcome, "ios-test-weakened"),
        "changing the expected outcome must fail the guard: {changed_outcome:?}"
    );
}

#[test]
fn project_has_unit_and_ui_targets() {
    let root = repository_root();
    let text = std::fs::read_to_string(root.join("apps/ios/project.yml"))
        .expect("apps/ios/project.yml reads");
    let yaml: Value = serde_yaml_ng::from_str(&text).expect("project.yml is valid YAML");

    let targets = mapping_get(&yaml, "targets").expect("project.yml has targets");
    let unit = mapping_get(targets, "FastFormDemoTests").expect("unit test target exists");
    assert_eq!(
        mapping_get(unit, "type").and_then(Value::as_str),
        Some("bundle.unit-test"),
        "FastFormDemoTests must be a unit-test bundle"
    );
    let ui = mapping_get(targets, "FastFormDemoUITests").expect("UI test target exists");
    assert_eq!(
        mapping_get(ui, "type").and_then(Value::as_str),
        Some("bundle.ui-testing"),
        "FastFormDemoUITests must be a UI-testing bundle"
    );

    let app = mapping_get(targets, "FastFormDemo").expect("app target exists");
    let scheme = mapping_get(app, "scheme").expect("app target has a scheme");
    let test_targets = mapping_get(scheme, "testTargets")
        .and_then(Value::as_sequence)
        .expect("scheme lists testTargets");
    let names: Vec<&str> = test_targets.iter().filter_map(Value::as_str).collect();
    assert!(
        names.contains(&"FastFormDemoTests"),
        "scheme must include FastFormDemoTests: {names:?}"
    );
    assert!(
        names.contains(&"FastFormDemoUITests"),
        "scheme must include FastFormDemoUITests: {names:?}"
    );
}

/// Looks up a string key in a YAML mapping.
fn mapping_get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_mapping()?.get(Value::String(key.to_owned()))
}

#[test]
fn repository_test_guard_is_clean() {
    let violations = xtask::ios::test_guard(&repository_root());
    assert!(
        violations.is_empty(),
        "the committed Swift test list and hashes must pass the guard: {violations:?}"
    );
}

#[test]
#[allow(
    non_snake_case,
    reason = "named Swift test required by plan/59 Task 21"
)]
fn testGuardListsEverySwiftTest() {
    let root = repository_root();
    let violations = xtask::ios::test_guard(&root);
    assert!(
        !violations
            .iter()
            .any(|violation| violation.rule == "ios-test-unlisted"),
        "every Swift test must be listed in the test manifest: {violations:?}"
    );
    assert!(
        violations.is_empty(),
        "the repository test list must pass the guard: {violations:?}"
    );
    let manifest = std::fs::read_to_string(root.join(MANIFEST)).expect("manifest reads");
    let listed = manifest.matches("[[test]]").count();
    assert!(
        listed >= 185,
        "the manifest lists every pre-existing and Task 21 Swift test: {listed}"
    );
}

#[test]
#[allow(
    non_snake_case,
    reason = "named Swift test required by plan/59 Task 21"
)]
fn testGuardRejectsRemovedOrWeakenedTest() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write(root, TEST_FILE, &valid_test());
    manifest_with_one_test(root);
    assert!(xtask::ios::test_guard(root).is_empty());

    write(
        root,
        TEST_FILE,
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {\n}\n",
    );
    let removed = xtask::ios::test_guard(root);
    assert!(
        has_rule(&removed, "ios-test-removed"),
        "removing a declared test must fail the guard: {removed:?}"
    );

    write(root, TEST_FILE, &valid_test());
    write(
        root,
        TEST_FILE,
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {\n    func testExample() {\n        print(1 + 1)\n    }\n}\n",
    );
    let weakened = xtask::ios::test_guard(root);
    assert!(
        has_rule(&weakened, "ios-test-weakened"),
        "an assertion-free test must fail the guard: {weakened:?}"
    );

    write(
        root,
        TEST_FILE,
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {\n    func testExample() {\n        XCTAssertEqual(1 + 1, 3)\n    }\n}\n",
    );
    let changed = xtask::ios::test_guard(root);
    assert!(
        has_rule(&changed, "ios-test-weakened"),
        "changing the expected outcome must fail the guard: {changed:?}"
    );
}

#[test]
#[allow(
    non_snake_case,
    reason = "named Swift test required by plan/59 Task 21"
)]
fn testTestManifestMatchesXcodeTargets() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write(root, TEST_FILE, &valid_test());
    manifest_with_one_test(root);
    assert!(xtask::ios::test_guard(root).is_empty());

    // A manifest entry whose target disagrees with its file location fails.
    write(
        root,
        MANIFEST,
        &format!(
            "version = 1\n\n[[test]]\ntarget = \"FastFormDemoUITests\"\nfile = \"{TEST_FILE}\"\nname = \"{TEST_NAME}\"\n"
        ),
    );
    let wrong_target = xtask::ios::test_guard(root);
    assert!(
        has_rule(&wrong_target, "ios-test-target"),
        "a mismatched manifest/xcode target must fail: {wrong_target:?}"
    );

    // Restore the manifest; removing the UI target from the project fails.
    write(
        root,
        MANIFEST,
        &format!(
            "version = 1\n\n[[test]]\ntarget = \"FastFormDemoTests\"\nfile = \"{TEST_FILE}\"\nname = \"{TEST_NAME}\"\n"
        ),
    );
    write(
        root,
        "apps/ios/project.yml",
        "name: FastFormDemo\ntargets:\n  FastFormDemo:\n    type: application\n    scheme:\n      testTargets:\n        - FastFormDemoTests\n  FastFormDemoTests:\n    type: bundle.unit-test\n",
    );
    let missing_ui = xtask::ios::test_guard(root);
    assert!(
        has_rule(&missing_ui, "ios-test-target"),
        "a project without the UI test target must fail: {missing_ui:?}"
    );
    assert!(
        xtask::ios::test_guard(&repository_root())
            .iter()
            .find(|violation| violation.rule == "ios-test-target")
            .is_none()
    );
}

#[test]
#[allow(
    non_snake_case,
    reason = "named Swift test required by plan/59 Task 21"
)]
fn testGuardRejectsChangeSetSymbols() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write(
        root,
        "apps/ios/Sources/Seeded.swift",
        "import Foundation\n\nstruct Seeded {\n    func run() {\n        let a = ChangeSet()\n        let b = encode_change_set()\n        let c = decode_change_set()\n        let d = OrderKey::parse()\n        let e = Op::Delete\n    }\n}\n",
    );
    let violations = xtask::checks::ast_grep::check_swift_sources(root);
    assert!(
        violations.len() >= 5,
        "ChangeSet/encode/OrderKey/Op symbols must be rejected: {violations:?}"
    );
    assert!(
        violations
            .iter()
            .all(|violation| violation.rule == "ast_grep"),
        "{violations:?}"
    );

    write(
        root,
        "apps/ios/Sources/Seeded.swift",
        "import Foundation\n\nstruct Seeded {\n    let proposal = ChangeSetProposal(intents: [])\n    let opacity = Opacity()\n    let erase = EraseOp()\n    func request() { _ = requestChangeSet(proposal) }\n}\n",
    );
    assert!(
        xtask::checks::ast_grep::check_swift_sources(root).is_empty(),
        "allowed near-name symbols (ChangeSetProposal/Opacity/EraseOp) pass"
    );
    assert!(
        xtask::checks::ast_grep::check_swift_sources(&repository_root()).is_empty(),
        "the committed Swift sources carry no forbidden ChangeSet symbols"
    );
}
