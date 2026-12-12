//! TOML formatting check: `taplo fmt --check` with the repository's `.taplo.toml`.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Fails when `taplo` would reformat any manifest outside the excluded spike.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut command = Command::new("taplo");
    command.args(["fmt", "--check"]);
    run_tool("taplo", root, &mut command)
}
