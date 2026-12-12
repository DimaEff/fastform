//! Supply-chain policy: default features, build scripts, `cargo-deny`, `cargo-shear`.

use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;

use xtask::checks::{CHECKS, Level, build_scripts, features};

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Writes `contents` to `path`, creating parent directories.
fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

/// Writes a minimal library package.
fn write_package(root: &Path, name: &str) {
    write(
        &root.join("Cargo.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
    );
    write(&root.join("src/lib.rs"), "");
}

/// Generates a lockfile for a project whose dependencies are all local.
fn generate_lockfile(root: &Path) {
    let status = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "cargo generate-lockfile failed in {}",
        root.display()
    );
}

/// Seeds a root package with one path dependency whose `default` is enabled.
fn seeded_feature_project(root: &Path) {
    write(
        &root.join("dep/Cargo.toml"),
        "[package]\nname = \"seeded-dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [features]\ndefault = [\"on\"]\non = []\n",
    );
    write(&root.join("dep/src/lib.rs"), "");
    write(
        &root.join("Cargo.toml"),
        "[package]\nname = \"seeded-root\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [dependencies]\nseeded-dep = { path = \"dep\" }\n",
    );
    write(&root.join("src/lib.rs"), "");
    write(
        &root.join(".config/supply-chain.toml"),
        "[features]\nallow-default = []\n\n[build-scripts]\nallow = []\n",
    );
    generate_lockfile(root);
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
    let reported: Vec<String> = features::parse(tree, &[])
        .iter()
        .map(|violation| violation.path.display().to_string())
        .collect();

    // `fastform-math` is a workspace root, and `serde_core` is only a feature
    // of a direct dependency; `libm` is the only real finding.
    assert_eq!(reported, ["libm"]);
}

#[test]
fn features_fail_closed_on_unparsable_tree() {
    let violations = features::parse("this is not a cargo tree\n", &[]);

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "features");
}

#[test]
fn features_fail_closed_when_cargo_colorizes_output() {
    let dir = tempfile::tempdir().unwrap();
    seeded_feature_project(dir.path());

    // `cargo tree` honors `CARGO_TERM_COLOR=always` even on a pipe. Without
    // `--color never` the branch glyphs are wrapped in escape codes and the
    // gate used to return `features: ok`.
    xtask()
        .args(["verify", "--only", "features", "--root"])
        .arg(dir.path())
        .env("CARGO_TERM_COLOR", "always")
        .assert()
        .code(1)
        .stderr(contains("seeded-dep"));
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
fn malformed_policy_file_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join(".config/supply-chain.toml"), "[features\n");

    xtask()
        .args(["verify", "--only", "features", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("failed to parse"));
}

#[test]
fn unknown_policy_key_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join(".config/supply-chain.toml"),
        "[features]\nallow-default = []\nbogus = true\n",
    );

    xtask()
        .args(["verify", "--only", "features", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("unknown field"));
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

#[test]
fn shear_reports_an_unused_dependency() {
    let dir = tempfile::tempdir().unwrap();
    write_package(&dir.path().join("dep"), "unused-dep");
    write(
        &dir.path().join("Cargo.toml"),
        "[package]\nname = \"seeded-shear\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [dependencies]\nunused-dep = { path = \"dep\" }\n",
    );
    write(&dir.path().join("src/lib.rs"), "");
    generate_lockfile(dir.path());

    xtask()
        .args(["verify", "--only", "shear", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("unused-dep").and(contains("unused dependency")));
}

#[test]
fn shear_accepts_the_workspace_fixtures() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace");

    // The real tree, not a copy: all 47 fixture files must stay ignored.
    xtask()
        .args(["verify", "--only", "shear", "--root"])
        .arg(root)
        .assert()
        .success();
}

#[test]
fn deny_check_reports_a_missing_config() {
    let dir = tempfile::tempdir().unwrap();

    xtask()
        .args(["verify", "--only", "deny", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("deny.toml"));
}

#[test]
fn deny_check_maps_an_invalid_config_to_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_package(dir.path(), "seeded-deny");
    generate_lockfile(dir.path());
    write(&dir.path().join("deny.toml"), "this is not toml\n");

    xtask()
        .args(["verify", "--only", "deny", "--root"])
        .arg(dir.path())
        .assert()
        .code(1)
        .stderr(contains("failed to parse config"));
}

#[test]
fn supply_chain_checks_run_at_l2() {
    for name in ["features", "build_scripts", "deny", "shear"] {
        let check = CHECKS
            .iter()
            .find(|check| check.name == name)
            .unwrap_or_else(|| panic!("{name} is not registered"));
        assert_eq!(check.level, Level::L2, "{name}");
    }
}
