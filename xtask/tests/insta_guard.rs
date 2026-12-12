//! Seeded tests for the pending-snapshot guard and the insta configuration.

use std::path::Path;
use std::process::{Command as StdCommand, Output};

use assert_cmd::Command;
use predicates::str::contains;
use xtask::checks::insta;

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Writes the pinned `INSTA_UPDATE` default into `<root>/.cargo/config.toml`.
fn write_config(root: &Path) {
    let path = root.join(".cargo/config.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        "[env]\nINSTA_UPDATE = { value = \"no\", force = false }\n",
    )
    .unwrap();
}

/// Runs git in `root` and fails the test on a non-zero exit.
fn git(root: &Path, args: &[&str]) -> String {
    let output: Output = StdCommand::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        root.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A git repository with one accepted `.snap` staged for commit.
fn repo_with_staged_snapshot() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_config(root);
    std::fs::write(root.join("seed.txt"), "seed\n").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=insta test",
            "-c",
            "user.email=insta@example.com",
            "commit",
            "-q",
            "-m",
            "seed",
        ],
    );
    std::fs::write(root.join("accepted.snap"), "accepted\n").unwrap();
    git(root, &["add", "accepted.snap"]);
    dir
}

#[test]
fn snap_new_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    std::fs::write(dir.path().join("x.snap.new"), "pending").unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "expected one violation, got {violations:?}"
    );
    assert_eq!(violations[0].rule, "pending-snapshot");
    assert!(
        violations[0].path.ends_with("x.snap.new"),
        "violation must point at the pending snapshot: {:?}",
        violations[0].path
    );
}

#[test]
fn inline_pending_snap_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    std::fs::write(dir.path().join("render.pending-snap"), "pending").unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "inline pending snapshots must be caught too, got {violations:?}"
    );
    assert_eq!(violations[0].rule, "pending-snapshot");
    assert!(violations[0].path.ends_with("render.pending-snap"));
}

#[test]
fn nested_snap_new_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    let snapshots = dir.path().join("crates/demo/src/__snapshots__");
    std::fs::create_dir_all(&snapshots).unwrap();
    std::fs::write(snapshots.join("render.snap.new"), "pending").unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "expected one violation, got {violations:?}"
    );
}

#[test]
fn accepted_snapshot_and_ordinary_files_are_clean() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    std::fs::write(dir.path().join("render.snap"), "accepted").unwrap();
    std::fs::write(dir.path().join("notes.txt"), "unrelated").unwrap();

    assert!(insta::check(dir.path()).is_empty());
}

#[test]
fn missing_insta_config_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "a missing INSTA_UPDATE default must fail closed, got {violations:?}"
    );
    assert_eq!(violations[0].rule, "insta-config");
    assert!(
        violations[0].path.to_string_lossy().contains("config.toml"),
        "the violation must name the config file: {:?}",
        violations[0].path
    );
}

#[test]
fn wrong_insta_config_value_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".cargo/config.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "[env]\nINSTA_UPDATE = { value = \"always\", force = false }\n",
    )
    .unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "`INSTA_UPDATE = \"always\"` must not satisfy the gate, got {violations:?}"
    );
    assert_eq!(violations[0].rule, "insta-config");
}

#[test]
fn a_staged_snapshot_without_snapshot_bless_is_a_violation() {
    let dir = repo_with_staged_snapshot();

    xtask()
        .args(["verify", "--only", "insta", "--root"])
        .arg(dir.path())
        .env_remove("SNAPSHOT_BLESS")
        .assert()
        .code(1)
        .stderr(contains("snapshot-accept"))
        .stderr(contains("accepted.snap"));
}

#[test]
fn a_staged_snapshot_with_a_human_bless_passes() {
    let dir = repo_with_staged_snapshot();

    xtask()
        .args(["verify", "--only", "insta", "--root"])
        .arg(dir.path())
        .env("SNAPSHOT_BLESS", "human")
        .assert()
        .success();
}

#[test]
fn top_level_build_output_and_vcs_internals_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    for skipped in ["target", ".git"] {
        let nested = dir.path().join(skipped).join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("artifact.snap.new"), "generated").unwrap();
    }

    assert!(
        insta::check(dir.path()).is_empty(),
        "top-level build output and VCS internals must not be scanned"
    );
}

#[test]
fn root_named_target_is_still_scanned() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("target");
    std::fs::create_dir(&root).unwrap();
    write_config(&root);
    std::fs::write(root.join("inside.snap.new"), "pending").unwrap();

    let violations = insta::check(&root);

    assert_eq!(
        violations.len(),
        1,
        "a root that happens to be named `target` must still be scanned"
    );
}

#[test]
fn nested_directory_named_target_is_still_scanned() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    let nested = dir.path().join("crates/demo/target");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("inside.snap.new"), "pending").unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "only top-level `target` is pruned, got {violations:?}"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_directory_is_followed() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("linked.snap.new"), "pending").unwrap();
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "a snapshot reachable only through a symlink must be found, got {violations:?}"
    );
    assert_eq!(violations[0].rule, "pending-snapshot");
}

#[cfg(unix)]
#[test]
fn broken_symlink_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path());
    std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("broken")).unwrap();

    let violations = insta::check(dir.path());

    assert_eq!(
        violations.len(),
        1,
        "an unreadable link must be a walk violation, got {violations:?}"
    );
    assert_eq!(violations[0].rule, "insta-walk");
}

#[test]
fn missing_root_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");

    let violations = insta::check(&missing);

    assert_eq!(
        violations.len(),
        1,
        "an unwalkable root must be a violation, not a silent pass"
    );
    assert_eq!(
        violations[0].rule, "insta-walk",
        "walk failures must not be labelled as a pending snapshot"
    );
}
