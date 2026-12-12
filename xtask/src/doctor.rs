//! `xtask doctor`: a quick, read-only report about the development
//! environment and the gate's own policy digest.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::checks::policy_digest;

/// Build targets required by `design/42` §8.
pub const TARGETS: [&str; 4] = [
    "aarch64-apple-ios-sim",
    "wasm32-wasip1",
    "x86_64-apple-darwin",
    "thumbv7em-none-eabihf",
];

/// Hook installed by the L1 gate; its presence means hooks are installed.
const PRE_COMMIT_HOOK: &str = "pre-commit";

/// File that pins the exact external tool versions the gates invoke.
const TOOL_VERSIONS: &str = ".config/tool-versions.toml";

/// Arguments of `xtask doctor`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Rewrite the pinned policy digest from the current protected files.
    #[arg(long)]
    pub write_policy: bool,
    /// Repository root; the current directory by default.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
}

/// One external tool: how to ask it for its version.
struct ToolPin {
    /// Key in `.config/tool-versions.toml`.
    key: &'static str,
    /// Executable to run.
    program: &'static str,
    /// Arguments that print the version.
    args: &'static [&'static str],
}

/// Every external tool the gates invoke (Rust is pinned by `rust-toolchain`).
const TOOL_PINS: [ToolPin; 13] = [
    ToolPin {
        key: "rust",
        program: "rustc",
        args: &["--version"],
    },
    ToolPin {
        key: "taplo",
        program: "taplo",
        args: &["--version"],
    },
    ToolPin {
        key: "typos",
        program: "typos",
        args: &["--version"],
    },
    ToolPin {
        key: "cargo-nextest",
        program: "cargo",
        args: &["nextest", "--version"],
    },
    ToolPin {
        key: "cargo-deny",
        program: "cargo",
        args: &["deny", "--version"],
    },
    ToolPin {
        key: "cargo-shear",
        program: "cargo",
        args: &["shear", "--version"],
    },
    ToolPin {
        key: "ast-grep",
        program: "ast-grep",
        args: &["--version"],
    },
    ToolPin {
        key: "actionlint",
        program: "actionlint",
        args: &["--version"],
    },
    ToolPin {
        key: "zizmor",
        program: "zizmor",
        args: &["--version"],
    },
    ToolPin {
        key: "wasm-tools",
        program: "wasm-tools",
        args: &["--version"],
    },
    ToolPin {
        key: "wasmtime",
        program: "wasmtime",
        args: &["--version"],
    },
    ToolPin {
        key: "cbindgen",
        program: "cbindgen",
        args: &["--version"],
    },
    ToolPin {
        key: "cargo-mutants",
        program: "cargo",
        args: &["mutants", "--version"],
    },
];

/// Prints toolchain versions, pinned tool versions, required targets, hook
/// installation status, and the policy-digest verdict.
///
/// The command is intentionally fast: it never builds anything. Version
/// mismatches are warnings (the report still succeeds); a policy-digest
/// mismatch is a violation and exits non-zero. `--write-policy` re-pins the
/// digest and refuses while `CI=true`.
///
/// # Errors
///
/// Returns an error if a tool cannot be run, exits non-zero, prints non-UTF-8
/// output, the pinned-version file is malformed, or the policy digest
/// violates its rule.
pub fn run(args: &Args) -> Result<()> {
    println!("rustc: {}", tool_version("rustc")?);
    println!("cargo: {}", tool_version("cargo")?);
    println!("targets: {}", TARGETS.join(", "));
    println!("hooks: {}", hooks_status());

    let root = policy_root(&args.root);
    report_tool_pins(&root)?;

    if args.write_policy {
        policy_digest::write(&root, ci_env())?;
        println!(
            "policy: wrote {} ({})",
            policy_digest::POLICY_FILE,
            policy_digest::current_digest(&root)?
        );
        return Ok(());
    }

    let violations = policy_digest::check(&root);
    if violations.is_empty() {
        println!("policy: ok ({})", policy_digest::current_digest(&root)?);
        return Ok(());
    }
    for violation in &violations {
        eprintln!("{}: {}", violation.rule, violation.path.display());
    }
    anyhow::bail!("{} policy-digest violation(s)", violations.len())
}

/// Resolves the repository root so the digest does not depend on the caller's
/// working directory (`cargo test` runs inside `xtask/`).
fn policy_root(configured: &Path) -> PathBuf {
    let output = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(configured)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let root = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if root.is_empty() {
                configured.to_path_buf()
            } else {
                PathBuf::from(root)
            }
        }
        _ => configured.to_path_buf(),
    }
}

/// Prints every installed tool version next to its pin and warns on mismatch.
fn report_tool_pins(root: &Path) -> Result<()> {
    let path = root.join(TOOL_VERSIONS);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("warn: cannot read {}: {error}", path.display());
            return Ok(());
        }
    };
    let document: toml::Value =
        toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))?;
    let tools = document.get("tools");

    for pin in &TOOL_PINS {
        let pinned = tools
            .and_then(|tools| tools.get(pin.key))
            .and_then(toml::Value::as_str);
        let installed = installed_version(pin);
        match (pinned, installed) {
            (Some(pinned), Some(installed)) => {
                println!("{}: {installed} (pinned {pinned})", pin.key);
                if installed != pinned {
                    eprintln!("warn: {}: pinned {pinned}, installed {installed}", pin.key);
                }
            }
            (Some(pinned), None) => {
                println!("{}: missing (pinned {pinned})", pin.key);
                eprintln!("warn: {}: not installed; pinned {pinned}", pin.key);
            }
            (None, installed) => {
                println!(
                    "{}: {} (not pinned)",
                    pin.key,
                    installed.as_deref().unwrap_or("missing")
                );
                eprintln!("warn: {}: not listed in {TOOL_VERSIONS}", pin.key);
            }
        }
    }
    Ok(())
}

/// Runs `<program> <args>` and extracts the version from its output.
fn installed_version(pin: &ToolPin) -> Option<String> {
    let output = Command::new(pin.program).args(pin.args).output().ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    extract_version(&stdout).or_else(|| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        extract_version(&stderr)
    })
}

/// First whitespace-separated token that looks like a version.
///
/// Covers `taplo 0.10.0`, `Version: 1.14.1`, `release: 0.9.152`, and
/// `rustc 1.100.0 (0ef1bc386 2026-11-09)`.
fn extract_version(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .map(|token| {
            token.trim_matches(|character: char| {
                !character.is_ascii_alphanumeric() && character != '.'
            })
        })
        .find(|token| {
            token
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_digit())
                && token.contains('.')
        })
        .map(str::to_owned)
}

/// Whether the current process runs under CI, where re-pinning is forbidden.
fn ci_env() -> bool {
    std::env::var("CI").is_ok_and(|value| value.eq_ignore_ascii_case("true"))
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
    use super::{TARGETS, TOOL_PINS, extract_version, hooks_label};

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

    #[test]
    fn version_extraction_handles_tool_output() {
        assert_eq!(extract_version("taplo 0.10.0").as_deref(), Some("0.10.0"));
        assert_eq!(
            extract_version("release: 0.9.152\nhost: aarch64-apple-darwin").as_deref(),
            Some("0.9.152")
        );
        assert_eq!(
            extract_version("Version: 1.14.1").as_deref(),
            Some("1.14.1")
        );
        assert_eq!(
            extract_version("rustc 1.100.0 (0ef1bc386 2026-11-09)").as_deref(),
            Some("1.100.0")
        );
        assert_eq!(extract_version("no version here"), None);
    }

    #[test]
    fn every_pin_has_a_version_command_and_a_pinned_entry() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../.config/tool-versions.toml");
        let text = std::fs::read_to_string(path).unwrap();
        let document: toml::Value = toml::from_str(&text).unwrap();
        let tools = document["tools"].as_table().unwrap();
        for pin in &TOOL_PINS {
            assert!(tools.contains_key(pin.key), "{} is not pinned", pin.key);
        }
        for key in tools.keys() {
            assert!(
                TOOL_PINS.iter().any(|pin| pin.key == key),
                "{key} has no version command in doctor"
            );
        }
    }
}
