//! Hook contract: pre-commit calls the prebuilt `xtask` at L1, pre-push runs
//! the same `mise run ci` task CI runs, and neither hook shells out to cargo.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The repository root, one level above `xtask`.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
        .to_path_buf()
}

/// Reads a hook script.
fn hook(root: &Path, name: &str) -> String {
    std::fs::read_to_string(root.join(".githooks").join(name)).unwrap()
}

/// No hook may build anything: `xtask hooks install` places the binary, so a
/// literal `cargo` call would silently bring back a build on every commit.
fn assert_no_build_tool(name: &str, text: &str) {
    for forbidden in ["cargo", "xcodebuild"] {
        assert!(
            !text.contains(forbidden),
            "{name} must not mention {forbidden}: {text}"
        );
    }
}

#[test]
fn pre_commit_delegates_to_the_prebuilt_binary_at_l1() {
    let text = hook(&repository_root(), "pre-commit");
    assert!(
        text.contains("./target/xtask-path verify --level l1"),
        "pre-commit: {text}"
    );
    assert_no_build_tool("pre-commit", &text);
}

#[test]
fn pre_push_runs_the_ci_task() {
    let text = hook(&repository_root(), "pre-push");
    assert!(text.contains("exec mise run ci"), "pre-push: {text}");
    assert_no_build_tool("pre-push", &text);
}

#[test]
fn ci_task_runs_l2_and_the_test_suite() {
    let root = repository_root();
    let text = std::fs::read_to_string(root.join("mise.toml")).unwrap();
    let manifest: toml::Value = toml::from_str(&text).unwrap();
    let run = manifest["tasks"]["ci"]["run"]
        .as_str()
        .expect("`tasks.ci.run` must be a string");
    assert!(
        run.contains("verify --level l2"),
        "the ci task must run the L2 gate: {run}"
    );
    assert!(
        run.contains("nextest") && run.contains("test --workspace --doc"),
        "the ci task must run nextest and the doc tests: {run}"
    );
}

#[test]
fn install_copies_the_release_binary_and_sets_the_hooks_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("target/release")).unwrap();
    std::fs::write(root.join("target/release/xtask"), b"binary").unwrap();
    std::fs::create_dir_all(root.join(".githooks")).unwrap();
    std::fs::write(root.join(".githooks/pre-commit"), "#!/bin/sh\n").unwrap();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git init failed");

    xtask::hooks::install(root).unwrap();

    assert_eq!(
        std::fs::read(root.join("target/xtask-path")).unwrap(),
        b"binary"
    );
    let output = Command::new("git")
        .args(["config", "--local", "--get", "core.hooksPath"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), ".githooks");
}

#[test]
fn install_requires_a_built_binary() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".githooks")).unwrap();
    std::fs::write(dir.path().join(".githooks/pre-commit"), "#!/bin/sh\n").unwrap();

    assert!(xtask::hooks::install(dir.path()).is_err());
}
