//! Compile gate: `cargo check --workspace --all-targets --locked`.
//!
//! The L0 layer of the ladder: the workspace must at least type-check before
//! the slower checks mean anything. A missing tool is a violation, not a skip.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Fails when the workspace does not compile.
///
/// `--all-targets` covers tests and benches, so a broken test target cannot
/// hide behind a clean library build.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut command = Command::new("cargo");
    command.args(["check", "--workspace", "--all-targets", "--locked"]);
    run_tool("compile", root, &mut command)
}
