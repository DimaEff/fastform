//! Bare-metal build check: product crates must compile without `std`.
//!
//! `no_std` is only real if `cargo check --target thumbv7em-none-eabihf`
//! succeeds. `fastform-math` is checked too: it pulls in `libm` and must stay
//! `no_std` without `alloc`. The conformance harness declares `#![no_std]` as
//! well, so the gate keeps that claim honest. A missing target or toolchain is
//! a violation, not a skip: the gate must never pass because it could not run.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, tool_violations};

/// Crates that declare `#![no_std]` and must compile for a target without it.
const NO_STD_CRATES: &[&str] = &["fastform-api", "fastform-conformance", "fastform-math"];

/// Compiles every product crate (or the given manifest) without `std`.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let manifest = root.join("Cargo.toml");
    if !manifest.is_file() {
        return vec![Violation {
            path: manifest,
            line: 0,
            rule: "no_std",
        }];
    }

    let mut violations = Vec::new();
    let mut checked = 0;
    for crate_name in NO_STD_CRATES {
        if !root
            .join("crates")
            .join(crate_name)
            .join("Cargo.toml")
            .is_file()
        {
            continue;
        }
        checked += 1;
        let mut command = Command::new("cargo");
        command
            .args(["check", "-p", crate_name, "--locked", "--manifest-path"])
            .arg(&manifest)
            .args(["--target", "thumbv7em-none-eabihf"]);
        violations.extend(tool_violations("no_std", &root, &mut command));
    }

    if checked == 0 {
        let mut command = Command::new("cargo");
        command
            .arg("check")
            .arg("--manifest-path")
            .arg(&manifest)
            .args(["--target", "thumbv7em-none-eabihf"]);
        violations.extend(tool_violations("no_std", &root, &mut command));
    }
    violations
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
