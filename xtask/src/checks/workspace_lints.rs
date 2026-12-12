//! Every workspace member must inherit the workspace lint table.
//!
//! `Cargo.toml` turns the three gate-repair lints on (`unknown_lints`,
//! `allow_attributes_without_reason`, `missing_lints_inheritance`), but those
//! lints protect a member only when the member opts in with
//! `[lints] workspace = true`. This check closes the gap a new crate would
//! otherwise open: a crate without the table silently loses the whole
//! workspace lint set.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::Violation;

/// Tooling crate whose manifest must inherit as well.
const XTASK_MANIFEST: &str = "xtask/Cargo.toml";

/// Scans `xtask/Cargo.toml` and every `crates/*/Cargo.toml`.
///
/// A repository without the tooling manifest fails closed: the check cannot
/// prove the rule. A non-git fixture is a no-op, so tests can exercise the
/// rule on a standalone tree.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut manifests = Vec::new();
    let tooling = root.join(XTASK_MANIFEST);
    if tooling.is_file() {
        manifests.push(tooling);
    } else if root.join(".git").exists() {
        return vec![violation(format!("{XTASK_MANIFEST}: missing"))];
    }

    if let Ok(entries) = std::fs::read_dir(root.join("crates")) {
        for entry in entries.flatten() {
            let manifest = entry.path().join("Cargo.toml");
            if manifest.is_file() {
                manifests.push(manifest);
            }
        }
    }
    manifests.sort();

    manifests
        .into_iter()
        .filter_map(|manifest| audit(&manifest))
        .collect()
}

/// Registry adapter with the uniform check signature.
///
/// # Errors
///
/// Never fails; findings are violations.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Returns a violation when `manifest` does not inherit the workspace lints.
fn audit(manifest: &Path) -> Option<Violation> {
    let text = match std::fs::read_to_string(manifest) {
        Ok(text) => text,
        Err(error) => {
            return Some(violation(format!(
                "{}: failed to read: {error}",
                manifest.display()
            )));
        }
    };
    let value: toml::Value = match toml::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            return Some(violation(format!(
                "{}: invalid TOML: {error}",
                manifest.display()
            )));
        }
    };
    let inherits = value
        .get("lints")
        .and_then(|lints| lints.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true);
    if inherits {
        None
    } else {
        Some(violation(format!(
            "{}: missing `[lints] workspace = true`",
            manifest.display()
        )))
    }
}

/// One violation naming the manifest that does not inherit.
fn violation(path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule: "workspace-lints",
    }
}
