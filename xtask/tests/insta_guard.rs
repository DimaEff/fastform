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
fn build_output_and_vcs_internals_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    for skipped in ["target", ".git"] {
        let nested = dir.path().join(skipped).join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("artifact.snap.new"), "generated").unwrap();
    }

    assert!(
        insta::check(dir.path()).is_empty(),
        "build output and VCS internals must not be scanned"
    );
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
}
