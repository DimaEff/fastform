//! Seeded tests for the pending-snapshot guard.

use xtask::checks::insta;

#[test]
fn snap_new_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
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
    std::fs::write(dir.path().join("render.snap"), "accepted").unwrap();
    std::fs::write(dir.path().join("notes.txt"), "unrelated").unwrap();

    assert!(insta::check(dir.path()).is_empty());
}

#[test]
fn top_level_build_output_and_vcs_internals_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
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
