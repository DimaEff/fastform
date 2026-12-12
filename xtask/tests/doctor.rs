// xtask/tests/doctor.rs
use assert_cmd::Command;
use predicates::str::{contains, is_match};

#[test]
fn doctor_reports_toolchain_and_targets() {
    Command::cargo_bin("xtask")
        .unwrap()
        .arg("doctor")
        .assert()
        .success()
        .stdout(contains("rustc"))
        .stdout(contains("cargo:"))
        .stdout(contains("targets:"))
        .stdout(is_match(r"(?m)^hooks: (installed|not installed)$").unwrap());
}
