// xtask/tests/doctor.rs
use assert_cmd::Command;
use predicates::str::contains;

#[test]
fn doctor_reports_toolchain_and_targets() {
    Command::cargo_bin("xtask")
        .unwrap()
        .arg("doctor")
        .assert()
        .success()
        .stdout(contains("rustc"))
        .stdout(contains("targets:"))
        .stdout(contains("hooks:"));
}
