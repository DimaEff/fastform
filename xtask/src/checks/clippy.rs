//! Lint gate: `cargo clippy --workspace --all-targets --locked -- -D warnings`.
//!
//! `clippy.toml` and `[workspace.lints.clippy]` are policy text until a gate
//! runs the linter. A missing `clippy` component is a violation, not a skip:
//! the gate must not pass because it could not run.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Fails when `cargo clippy` reports any warning in the workspace.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut command = Command::new("cargo");
    // `-D warnings` turns every lint into a finding, including the `pedantic`
    // group enabled by the workspace lints.
    command.args([
        "clippy",
        "--workspace",
        "--all-targets",
        "--locked",
        "--",
        "-D",
        "warnings",
    ]);
    run_tool("clippy", root, &mut command)
}
