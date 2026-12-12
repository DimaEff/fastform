//! Spelling check: `typos` with the repository's `.typos.toml`.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Fails when `typos` finds a misspelling outside the excluded frozen docs.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut command = Command::new("typos");
    command.args(["--format", "brief"]);
    run_tool("typos", root, &mut command)
}
