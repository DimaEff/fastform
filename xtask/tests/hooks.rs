//! Hook contract: the hooks call only the prebuilt `xtask`, and `install`
//! copies without building.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The repository root, one level above `xtask`.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
        .to_path_buf()
}

#[test]
fn hooks_delegate_to_the_prebuilt_binary() {
    let root = repository_root();
    for (name, level) in [("pre-commit", "l1"), ("pre-push", "l2")] {
        let text = std::fs::read_to_string(root.join(".githooks").join(name)).unwrap();
        assert!(
            text.contains("./target/xtask-path verify --level "),
            "{name}: {text}"
        );
        assert!(text.contains(level), "{name}: {text}");
        for forbidden in ["cargo", "xcodebuild"] {
            assert!(
                !text.contains(forbidden),
                "{name} must not mention {forbidden}"
            );
        }
    }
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
