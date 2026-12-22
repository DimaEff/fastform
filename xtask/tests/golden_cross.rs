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

/// Runs `golden-cross` with extra suite arguments.
fn run_suite(dir: &Path, runner: &Path, suite_args: &[&str]) -> Command {
    let mut command = run(dir, runner);
    command.args(suite_args);
    command
}

#[test]
fn golden_cross_documents_suite_requires_human_bless() {
    let dir = tempfile::tempdir().unwrap();
    let split = digest('a');
    let restyle = digest('b');
    let geometry = digest('c');
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
               *golden_documents*)\n\
                 if [ \"$FASTFORM_GOLDEN_CANDIDATES\" = 1 ]; then\n\
                   echo \"DOCUMENT target=$FASTFORM_TARGET fixture=split_mask digest={split}\"\n\
                   echo \"DOCUMENT target=$FASTFORM_TARGET fixture=restyle_style_extra digest={restyle}\"\n\
                 fi\n\
                 ;;\n\
               *golden_geometry*)\n\
                 echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={geometry}\"\n\
                 ;;\n\
             esac\n"
        ),
    );

    // Strict documents mode without blessed files and without the candidate
    // flag is fail-closed.
    run_suite(dir.path(), &runner, &["--suite", "documents"])
        .env_remove("FASTFORM_GOLDEN_CANDIDATES")
        .assert()
        .code(1)
        .stderr(contains("no fixtures"))
        .stderr(contains("golden/documents"))
        .stderr(contains("golden bless"));

    // Agent candidates are selected with FASTFORM_GOLDEN_CANDIDATES=1.
    run_suite(dir.path(), &runner, &["--suite", "documents"])
        .env("FASTFORM_GOLDEN_CANDIDATES", "1")
        .assert()
        .success()
        .stdout(contains("fixture=split_mask ok across 3 targets"))
        .stdout(contains("fixture=restyle_style_extra ok across 3 targets"));

    // `--suite all` includes both suites when geometry is non-empty.
    run_suite(dir.path(), &runner, &["--suite", "all"])
        .env("FASTFORM_GOLDEN_CANDIDATES", "1")
        .assert()
        .success()
        .stdout(contains("fixture=pressure_ramp ok across 3 targets"))
        .stdout(contains("fixture=split_mask ok across 3 targets"));

    // `--suite all` still fails closed on empty geometry even when the
    // candidate documents are present.
    let empty_geometry = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
               *golden_documents*)\n\
                 echo \"DOCUMENT target=$FASTFORM_TARGET fixture=split_mask digest={split}\"\n\
                 ;;\n\
               *golden_geometry*)\n\
                 exit 0\n\
                 ;;\n\
             esac\n",
            split = digest('a')
        ),
    );
    run_suite(dir.path(), &empty_geometry, &["--suite", "all"])
        .env("FASTFORM_GOLDEN_CANDIDATES", "1")
        .assert()
        .code(1)
        .stderr(contains("no fixtures"))
        .stderr(contains("golden/inputs/geometry"))
        .stderr(contains("golden bless"));

    // `--suite all` also fails closed when the documents suite is empty.
    let empty_documents = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
               *golden_geometry*)\n\
                 echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={geometry}\"\n\
                 ;;\n\
               *golden_documents*)\n\
                 exit 0\n\
                 ;;\n\
             esac\n",
            geometry = digest('c')
        ),
    );
    run_suite(dir.path(), &empty_documents, &["--suite", "all"])
        .env_remove("FASTFORM_GOLDEN_CANDIDATES")
        .assert()
        .code(1)
        .stderr(contains("no fixtures"))
        .stderr(contains("golden/documents"))
        .stderr(contains("golden bless"));
}

#[test]
fn golden_cross_candidates_use_documents_suite_only() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.log");
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             echo \"args=$*|flag=$FASTFORM_GOLDEN_CANDIDATES|target=$FASTFORM_TARGET\" >> \"$GOLDEN_CROSS_LOG\"\n\
             case \"$*\" in\n\
               *golden_documents*)\n\
                 if [ \"$FASTFORM_GOLDEN_CANDIDATES\" = 1 ]; then\n\
                   echo \"DOCUMENT target=$FASTFORM_TARGET fixture=split_mask digest={digest}\"\n\
                 fi\n\
                 ;;\n\
               *golden_geometry*)\n\
                 exit 1\n\
                 ;;\n\
             esac\n",
            digest = digest('a')
        ),
    );

    // Acceptance M5a-09 runs the documents suite with the candidate flag; it
    // never invokes `--suite all` while golden/inputs/geometry is empty.
    run_suite(dir.path(), &runner, &["--suite", "documents"])
        .env("FASTFORM_GOLDEN_CANDIDATES", "1")
        .env("GOLDEN_CROSS_LOG", &log)
        .assert()
        .success()
        .stdout(contains("fixture=split_mask ok across 3 targets"));

    let log_text = std::fs::read_to_string(&log).unwrap();
    let calls: Vec<&str> = log_text.lines().collect();
    assert_eq!(calls.len(), 3, "one call per target: {log_text}");
    for call in &calls {
        assert!(call.contains("--test golden_documents"), "{call}");
        assert!(!call.contains("golden_geometry"), "{call}");
        assert!(call.contains("|flag=1|"), "{call}");
    }
    assert!(calls[0].contains("target=aarch64-apple-darwin"));
    assert!(calls[1].contains("target=x86_64-apple-darwin"));
    assert!(calls[2].contains("target=wasm32-wasip1"));
}

#[test]
fn golden_cross_geometry_suite_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.log");
    let runner = fake_cargo(
        dir.path(),
        &format!(
            "#!/bin/sh\n\
             echo \"args=$*|flag=$FASTFORM_GOLDEN_CANDIDATES|target=$FASTFORM_TARGET\" >> \"$GOLDEN_CROSS_LOG\"\n\
             case \"$*\" in\n\
               *golden_geometry*)\n\
                 echo \"GEOMETRY target=$FASTFORM_TARGET fixture=pressure_ramp digest={digest}\"\n\
                 ;;\n\
               *golden_documents*)\n\
                 exit 1\n\
                 ;;\n\
             esac\n",
            digest = digest('a')
        ),
    );

    // The default run (no --suite) is the unchanged geometry matrix.
    run(dir.path(), &runner)
        .env_remove("FASTFORM_GOLDEN_CANDIDATES")
        .env("GOLDEN_CROSS_LOG", &log)
        .assert()
        .success()
        .stdout(contains("fixture=pressure_ramp ok across 3 targets"));

    let check = |expected: Vec<&str>| {
        let log_text = std::fs::read_to_string(&log).unwrap();
        let calls: Vec<&str> = log_text.lines().collect();
        assert_eq!(calls.len(), 3, "one call per target: {log_text}");
        for (call, expected) in calls.iter().zip(expected) {
            assert_eq!(*call, expected, "geometry matrix invocation changed");
        }
    };
    check(vec![
        "args=test -q -p fastform-conformance --test golden_geometry -- --ignored --exact committed_fixtures_match_on_this_target --nocapture|flag=0|target=aarch64-apple-darwin",
        "args=test -q -p fastform-conformance --test golden_geometry --target x86_64-apple-darwin -- --ignored --exact committed_fixtures_match_on_this_target --nocapture|flag=0|target=x86_64-apple-darwin",
        "args=test -q -p fastform-conformance --test golden_geometry --target wasm32-wasip1 -- --ignored --exact committed_fixtures_match_on_this_target --nocapture|flag=0|target=wasm32-wasip1",
    ]);

    // Explicit `--suite geometry` produces the identical matrix.
    std::fs::write(&log, "").unwrap();
    run_suite(dir.path(), &runner, &["--suite", "geometry"])
        .env_remove("FASTFORM_GOLDEN_CANDIDATES")
        .env("GOLDEN_CROSS_LOG", &log)
        .assert()
        .success()
        .stdout(contains("fixture=pressure_ramp ok across 3 targets"));
    check(vec![
        "args=test -q -p fastform-conformance --test golden_geometry -- --ignored --exact committed_fixtures_match_on_this_target --nocapture|flag=0|target=aarch64-apple-darwin",
        "args=test -q -p fastform-conformance --test golden_geometry --target x86_64-apple-darwin -- --ignored --exact committed_fixtures_match_on_this_target --nocapture|flag=0|target=x86_64-apple-darwin",
        "args=test -q -p fastform-conformance --test golden_geometry --target wasm32-wasip1 -- --ignored --exact committed_fixtures_match_on_this_target --nocapture|flag=0|target=wasm32-wasip1",
    ]);
}
