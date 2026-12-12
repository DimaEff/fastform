//! WIT contracts: `wasm-tools component wit contracts/wit`.
//!
//! The WIT package is the schema half of the plugin contract (`design/41 §6`,
//! `design/45 §6`). This check only proves that the package parses and
//! resolves; record shapes are reviewed against the Rust types, not compared
//! byte-for-byte, because WIT is a schema and not the canonical ABI.
//!
//! Two failures are deliberately distinct:
//!
//! - `wit` — the package exists but does not parse, or a repository has no
//!   package at all. Both are gate findings.
//! - `wit-tool` — `wasm-tools` cannot be spawned. A missing tool must not look
//!   like a skipped check: the gate cannot claim the contracts are valid.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;

use super::{Violation, command_output};

/// Directory holding the WIT package.
pub const CONTRACTS_DIR: &str = "contracts/wit";

/// Marker that makes a tree a repository rather than a throwaway fixture.
///
/// A fixture without `.git` is a scratch tree in a test; it has nothing to
/// validate when the package is absent. A repository must carry the package,
/// so a missing directory is a violation, not a silent pass.
const GIT_MARKER: &str = ".git";

/// Runs the WIT check.
///
/// # Errors
///
/// Never fails today; every finding is a violation so the L2 registry can
/// report it uniformly.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Returns every WIT violation for `root`.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let package = root.join(CONTRACTS_DIR);
    if !package.is_dir() {
        if root.join(GIT_MARKER).exists() {
            return vec![Violation {
                path: PathBuf::from(CONTRACTS_DIR),
                line: 0,
                rule: "wit",
            }];
        }
        return Vec::new();
    }

    let mut command = Command::new("wasm-tools");
    command.args(["component", "wit"]).arg(&package);
    match command.current_dir(root).output() {
        Ok(output) if output.status.success() => Vec::new(),
        Ok(output) => vec![Violation {
            path: PathBuf::from(command_output(&output)),
            line: 0,
            rule: "wit",
        }],
        Err(error) => vec![Violation {
            path: PathBuf::from(format!(
                "failed to run `wasm-tools component wit {CONTRACTS_DIR}`: {error}"
            )),
            line: 0,
            rule: "wit-tool",
        }],
    }
}
