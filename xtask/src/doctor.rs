//! `xtask doctor`: a quick, read-only report about the development environment.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

/// Build targets required by `design/42` §8.
pub const TARGETS: [&str; 3] = [
    "aarch64-apple-ios-sim",
    "wasm32-wasip1",
    "thumbv7em-none-eabihf",
];

/// Hook installed by the L1 gate; its presence means hooks are installed.
const PRE_COMMIT_HOOK: &str = "pre-commit";

/// Prints toolchain versions, required targets, and hook installation status.
///
/// The command is intentionally fast: it never builds anything.
///
/// # Errors
///
/// Returns an error if a tool cannot be run, exits non-zero, or prints
/// non-UTF-8 output.
pub fn run() -> Result<()> {
    println!("rustc: {}", tool_version("rustc")?);
    println!("cargo: {}", tool_version("cargo")?);
    println!("targets: {}", TARGETS.join(", "));
    println!("hooks: {}", hooks_status());
    Ok(())
}

/// Returns the version reported by `<tool> --version`, without the tool name.
fn tool_version(tool: &str) -> Result<String> {
    let output = Command::new(tool)
        .arg("--version")
        .output()
        .with_context(|| format!("failed to run `{tool} --version`"))?;
    anyhow::ensure!(
        output.status.success(),
        "`{tool} --version` exited with {}",
        output.status
    );
    let stdout = String::from_utf8(output.stdout)
        .with_context(|| format!("`{tool} --version` printed non-UTF-8 output"))?;
    let line = stdout.trim();
    let version = line.strip_prefix(&format!("{tool} ")).unwrap_or(line);
    Ok(version.to_owned())
}

/// Reports `installed` only when this repository configures a hooks directory
/// that actually contains the pre-commit hook.
///
/// A user-global `core.hooksPath` must not mask a missing repository setup, so
/// only the local scope is read.
fn hooks_status() -> &'static str {
    let Some(configured) = configured_hooks_path() else {
        return hooks_label(None, false);
    };
    let hook_exists =
        resolve_hooks_dir(&configured).is_some_and(|dir| dir.join(PRE_COMMIT_HOOK).is_file());
    hooks_label(Some(configured.as_str()), hook_exists)
}

/// Pure status mapping, so the decision is testable without `git`.
fn hooks_label(configured: Option<&str>, pre_commit_exists: bool) -> &'static str {
    match configured {
        Some(path) if !path.trim().is_empty() && pre_commit_exists => "installed",
        _ => "not installed",
    }
}

/// Reads `core.hooksPath` from the repository-local config only.
///
/// `git config --get` exits with 1 when the value is unset; any other failure
/// is reported on stderr and treated as "not installed".
fn configured_hooks_path() -> Option<String> {
    let output = match Command::new("git")
        .args(["config", "--local", "--get", "core.hooksPath"])
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            eprintln!("doctor: cannot run git: {error}");
            return None;
        }
    };
    if !output.status.success() {
        if output.status.code() != Some(1) {
            eprintln!(
                "doctor: `git config --local --get core.hooksPath` exited with {}",
                output.status
            );
        }
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if path.is_empty() { None } else { Some(path) }
}

/// Resolves a relative `core.hooksPath` against the repository root.
fn resolve_hooks_dir(configured: &str) -> Option<PathBuf> {
    let dir = Path::new(configured);
    if dir.is_absolute() {
        return Some(dir.to_path_buf());
    }
    repo_root().map(|root| root.join(dir))
}

fn repo_root() -> Option<PathBuf> {
    let output = match Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            eprintln!("doctor: cannot run git: {error}");
            return None;
        }
    };
    if !output.status.success() {
        eprintln!(
            "doctor: `git rev-parse --show-toplevel` exited with {}",
            output.status
        );
        return None;
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if root.is_empty() {
        None
    } else {
        Some(PathBuf::from(root))
    }
}

#[cfg(test)]
mod tests {
    use super::{TARGETS, hooks_label};

    #[test]
    fn hooks_are_installed_only_with_a_hook_file() {
        assert_eq!(hooks_label(None, true), "not installed");
        assert_eq!(hooks_label(Some(".githooks"), false), "not installed");
        assert_eq!(hooks_label(Some(".githooks"), true), "installed");
        assert_eq!(hooks_label(Some("   "), true), "not installed");
    }

    #[test]
    fn targets_match_the_toolchain_manifest() {
        let manifest_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../rust-toolchain.toml");
        let manifest_text = std::fs::read_to_string(manifest_path).unwrap();
        let manifest: toml::Value = toml::from_str(&manifest_text).unwrap();
        let declared = manifest["toolchain"]["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|target| target.as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(declared.as_slice(), TARGETS.as_slice());
    }
}
