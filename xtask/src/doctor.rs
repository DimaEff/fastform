//! `xtask doctor`: a quick, read-only report about the development environment.

use std::process::Command;

use anyhow::{Context, Result};

/// Build targets required by `design/42` §8.
pub const TARGETS: [&str; 3] = [
    "aarch64-apple-ios-sim",
    "wasm32-wasip1",
    "thumbv7em-none-eabihf",
];

/// Prints toolchain versions, required targets, and hook installation status.
///
/// The command is intentionally fast: it never builds anything.
///
/// # Errors
///
/// Returns an error if `rustc --version` or `cargo --version` cannot be run.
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

/// Hooks count as installed when `core.hooksPath` has a value.
fn hooks_status() -> &'static str {
    let configured = Command::new("git")
        .args(["config", "--get", "core.hooksPath"])
        .output()
        .is_ok_and(|output| {
            output.status.success() && !output.stdout.iter().all(u8::is_ascii_whitespace)
        });
    if configured {
        "installed"
    } else {
        "not installed"
    }
}
