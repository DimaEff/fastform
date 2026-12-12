//! Bare-metal build check: the API crate must compile without `std`.
//!
//! `no_std` is only real if `cargo check --target thumbv7em-none-eabihf`
//! succeeds. A missing target or toolchain is a violation, not a skip: the
//! gate must never pass because it could not run.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, tool_violations};

/// Compiles the API crate (or the given manifest) for a target without `std`.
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
    let mut command = Command::new("cargo");
    command.arg("check");
    if root.join("crates/fastform-api/Cargo.toml").is_file() {
        command.args(["-p", "fastform-api", "--locked"]);
    }
    command
        .arg("--manifest-path")
        .arg(&manifest)
        .args(["--target", "thumbv7em-none-eabihf"]);
    tool_violations("no_std", &root, &mut command)
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
