//! Formatting check: `cargo fmt --all -- --check`.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, run_tool};

/// Fails when cargo or rustfmt would rewrite any workspace source file.
///
/// # Errors
///
/// Never fails today; command failures are reported as violations. The
/// `Result` keeps the registry signature uniform across checks.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let manifest = root.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(vec![Violation {
            path: manifest,
            line: 0,
            rule: "fmt",
        }]);
    }
    let mut command = Command::new("cargo");
    command
        .arg("fmt")
        .arg("--all")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--")
        .arg("--check");
    run_tool("fmt", root, &mut command)
}
