//! `xtask golden-cross`: the matrix fails closed on every missing target, tool
//! or digest.
//!
//! The tests drive the real CLI with a fake `cargo` runner, so no target
//! toolchain, Rosetta or `wasmtime` is needed: the script prints the same
//! `GEOMETRY` lines the conformance test prints.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::str::contains;

/// 64 lowercase hex characters.
fn digest(byte: char) -> String {
    std::iter::repeat_n(byte, 64).collect()
}

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Writes an executable fake `cargo` runner and returns its path.
fn fake_cargo(dir: &Path, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let path = dir.join("fake-cargo");
    std::fs::write(&path, script).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).unwrap();
    path
}

/// Runs `golden-cross` against the fake runner in `dir`.
fn run(dir: &Path, runner: &Path) -> Command {
    let mut command = xtask();
    command
        .args(["golden-cross", "--cargo"])
        .arg(runner)
        .arg("--root")
        .arg(dir);
    command
}

#[test]
fn matching_digests_across_all_targets_pass() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             d={}\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest=$d\"\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=taper_both digest=$d\"\n",
            digest('a')
        ),
    );

    run(dir.path(), &runner)
        .assert()
        .success()
        .stdout(contains("fixture=pressure_ramp ok across 3 targets"))
        .stdout(contains("fixture=taper_both ok across 3 targets"));
}

#[test]
fn different_digests_across_targets_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             d={same}\n\
             if [ \"$FASTFORM_TARGET\" = x86_64-apple-darwin ]; then d={different}; fi\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest=$d\"\n",
            same = digest('a'),
            different = digest('b')
        ),
    );

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("fixture=pressure_ramp"))
        .stderr(contains("x86_64-apple-darwin"));
}

#[test]
fn a_failing_target_is_a_violation_not_a_skip() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             if [ \"$FASTFORM_TARGET\" = wasm32-wasip1 ]; then \
               echo 'wasmtime: not found' >&2; exit 1; fi\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={}\"\n",
            digest('a')
        ),
    );

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("wasm32-wasip1"))
        .stderr(contains("not a skip"));
}

#[test]
fn a_missing_target_line_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             if [ \"$FASTFORM_TARGET\" = x86_64-apple-darwin ]; then exit 0; fi\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={}\"\n",
            digest('a')
        ),
    );

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("x86_64-apple-darwin"))
        .stderr(contains("fixture=pressure_ramp"));
}

#[test]
fn no_fixtures_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(dir.path(), "#!/bin/sh\nexit 0\n");

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("no fixtures"))
        .stderr(contains("golden bless"));
}

#[test]
fn a_malformed_digest_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        "#!/bin/sh\n\
         echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest=not-a-digest\"\n",
    );

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("not-a-digest"))
        .stderr(contains("64 lowercase"));
}

#[test]
fn a_missing_cargo_executable_names_the_target() {
    let dir = tempfile::tempdir().unwrap();

    run(dir.path(), &dir.path().join("does-not-exist"))
        .assert()
        .code(1)
        .stderr(contains("aarch64-apple-darwin"))
        .stderr(contains("failed to start"));
}

#[test]
fn duplicate_lines_for_one_target_must_agree() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={}\"\n\
             echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={}\"\n",
            digest('a'),
            digest('b')
        ),
    );

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("two digests"))
        .stderr(contains("fixture=pressure_ramp"));
}

#[test]
fn a_line_for_the_wrong_target_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             echo \"GEOMETRY target=some-other-target fixture=pressure_ramp digest={}\"\n",
            digest('a')
        ),
    );

    run(dir.path(), &runner)
        .assert()
        .code(1)
        .stderr(contains("some-other-target"))
        .stderr(contains("aarch64-apple-darwin"));
}
