//! Dependency policy: `cargo deny check`.
//!
//! The configuration lives in `deny.toml`; this check only runs the tool and
//! maps a missing binary or a failed run to a violation.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Runs `cargo deny check` in `root`.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let config = root.join("deny.toml");
    if !config.is_file() {
        return Ok(vec![Violation {
            path: config,
            line: 0,
            rule: "deny",
        }]);
    }

    let mut command = Command::new("cargo");
    command.args(["deny", "check"]);
    run_tool("deny", root, &mut command)
}
