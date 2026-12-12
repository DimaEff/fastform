//! Unused-dependency policy: `cargo shear`.
//!
//! A missing binary is a violation, not a skip: the gate must not pass because
//! it could not run.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Runs `cargo shear` in `root`.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut command = Command::new("cargo");
    command.arg("shear");
    run_tool("shear", root, &mut command)
}
