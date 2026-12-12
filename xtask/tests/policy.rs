//! Supply-chain policy: default features, build scripts, `cargo-deny`, `cargo-shear`.

use assert_cmd::Command;
use predicates::str::contains;

use xtask::checks::{build_scripts, features};

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

#[test]
fn default_feature_of_external_dep_is_a_violation() {
    let tree = include_str!("fixtures/cargo_tree.txt");
    let violations = features::parse(tree, &[]);

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].path.to_string_lossy(), "libm");
    assert_eq!(violations[0].rule, "external-default-features");
}

#[test]
fn allowed_default_feature_is_not_a_violation() {
    let tree = include_str!("fixtures/cargo_tree.txt");

    assert!(features::parse(tree, &["libm"]).is_empty());
}

#[test]
fn features_ignore_workspace_members_and_transitive_packages() {
    let tree = include_str!("fixtures/cargo_tree.txt");

    // `fastform-math` is a workspace root, and `serde_core` is only a feature
    // of a direct dependency, so neither may be reported.
    for violation in features::parse(tree, &[]) {
        let name = violation.path.to_string_lossy();
        assert_ne!(name, "fastform-math");
        assert_ne!(name, "serde_core");
    }
}

#[test]
fn unknown_build_script_is_a_violation() {
    let meta = include_str!("fixtures/cargo_metadata.json");
    let violations = build_scripts::parse(meta, &["libc"]);

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "unlisted-build-script");
    assert!(
        violations[0].path.to_string_lossy().contains("evil-crate"),
        "expected the offending package in the path, got: {}",
        violations[0].path.display()
    );
}

#[test]
fn allowed_build_script_is_not_a_violation() {
    let meta = include_str!("fixtures/cargo_metadata.json");

    assert!(build_scripts::parse(meta, &["libc", "evil-crate"]).is_empty());
}

#[test]
fn unreadable_metadata_is_a_violation() {
    let violations = build_scripts::parse("{not json", &[]);

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule, "build_scripts");
}

#[test]
fn policy_checks_require_the_supply_chain_file() {
    let dir = tempfile::tempdir().unwrap();

    for check in ["features", "build_scripts"] {
        xtask()
            .args(["verify", "--only", check, "--root"])
            .arg(dir.path())
            .assert()
            .code(1)
            .stderr(contains(".config/supply-chain.toml"));
    }
}

#[test]
fn missing_shear_tool_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();

    xtask()
        .args(["verify", "--only", "shear", "--root"])
        .arg(dir.path())
        .env("PATH", "")
        .assert()
        .code(1)
        .stderr(contains("failed to run"));
}
