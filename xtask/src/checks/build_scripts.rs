//! Build-script policy: every `build.rs` must be explicitly allowlisted.
//!
//! `cargo-deny` 0.22 has no `bans.build` section, so the allowlist lives in
//! `.config/supply-chain.toml` and the check reads `cargo metadata`.

use std::path::Path;
use std::process::Command;

use anyhow::Result;
use serde::Deserialize;

use super::{Violation, command_output, supply_chain};

/// Reports packages that ship a `custom-build` target without being allowlisted.
///
/// `metadata` is the output of `cargo metadata --format-version 1`. Package
/// names in `allow` are exempt; the violation points at the package manifest.
#[must_use]
pub fn parse(metadata: &str, allow: &[&str]) -> Vec<Violation> {
    let metadata: Metadata = match serde_json::from_str(metadata) {
        Ok(metadata) => metadata,
        Err(error) => {
            return vec![Violation {
                path: format!("could not parse `cargo metadata` output: {error}").into(),
                line: 0,
                rule: "build_scripts",
            }];
        }
    };

    metadata
        .packages
        .into_iter()
        .filter(|package| package.has_build_script() && !allow.contains(&package.name.as_str()))
        .map(|package| Violation {
            path: package.manifest_path.into(),
            line: 0,
            rule: "unlisted-build-script",
        })
        .collect()
}

/// The parts of `cargo metadata` the check needs.
#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

/// One resolved package.
#[derive(Debug, Deserialize)]
struct Package {
    name: String,
    manifest_path: String,
    targets: Vec<Target>,
}

impl Package {
    /// Whether the package ships a `build.rs`.
    fn has_build_script(&self) -> bool {
        self.targets
            .iter()
            .any(|target| target.kind.iter().any(|kind| kind == "custom-build"))
    }
}

/// One build target of a package.
#[derive(Debug, Deserialize)]
struct Target {
    kind: Vec<String>,
}

/// Runs the real build-script check against the workspace in `root`.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let config = match supply_chain::load(root) {
        Ok(config) => config,
        Err(error) => {
            return vec![Violation {
                path: error.into(),
                line: 0,
                rule: "build_scripts",
            }];
        }
    };
    let allow: Vec<&str> = config
        .build_scripts
        .allow
        .iter()
        .map(String::as_str)
        .collect();

    let mut command = Command::new("cargo");
    command.args(["metadata", "--format-version", "1", "--locked"]);
    match command.current_dir(root).output() {
        Ok(output) if output.status.success() => {
            parse(&String::from_utf8_lossy(&output.stdout), &allow)
        }
        Ok(output) => vec![Violation {
            path: command_output(&output).into(),
            line: 0,
            rule: "build_scripts",
        }],
        Err(error) => vec![Violation {
            path: format!("failed to run `cargo metadata`: {error}").into(),
            line: 0,
            rule: "build_scripts",
        }],
    }
}

/// Registry adapter: findings are violations, not errors.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
