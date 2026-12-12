//! Policy from `.config/supply-chain.toml`.
//!
//! `cargo-deny` 0.22 only understands its own schema, so the checks that no
//! external tool can express read their allowlists from this file instead.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The whole supply-chain policy.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    /// Feature policy.
    #[serde(default)]
    pub(super) features: Features,
    /// Build-script policy.
    #[serde(default, rename = "build-scripts")]
    pub(super) build_scripts: BuildScripts,
}

/// Default-feature policy: packages allowed to keep `default` enabled.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Features {
    /// Direct external packages that may use their default feature set.
    #[serde(default, rename = "allow-default")]
    pub(super) allow_default: Vec<String>,
}

/// Build-script policy.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BuildScripts {
    /// Packages allowed to ship a `build.rs`.
    #[serde(default)]
    pub(super) allow: Vec<String>,
}

/// Path of the policy file below `root`.
#[must_use]
fn path(root: &Path) -> PathBuf {
    root.join(".config").join("supply-chain.toml")
}

/// Reads and parses the policy file.
///
/// # Errors
///
/// Returns a human-readable message when the file is missing or invalid; the
/// checks turn that message into a violation so the gate cannot pass silently.
pub(super) fn load(root: &Path) -> Result<Config, String> {
    let path = path(root);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| format!("failed to parse {}: {error}", path.display()))
}
