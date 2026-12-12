//! Small git helpers shared by the manifest, `red-check`, and the guard.
//!
//! Every helper runs git with the repository root as the working directory and
//! reports a readable error instead of leaking a bare status code.

use std::path::Path;
use std::process::{Command, Output};

use anyhow::{Context, Result, bail};

/// Runs git and returns its raw output, including a non-zero exit status.
///
/// # Errors
///
/// Fails only when git cannot be spawned at all.
pub(crate) fn output(root: &Path, args: &[&str]) -> Result<Output> {
    Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .with_context(|| format!("failed to run `git {}`", args.join(" ")))
}

/// Runs git and returns trimmed stdout, failing on a non-zero exit.
///
/// # Errors
///
/// Fails when git cannot be spawned or exits non-zero; the message carries the
/// tool's stderr so the caller can show the real reason.
pub(crate) fn text(root: &Path, args: &[&str]) -> Result<String> {
    let output = output(root, args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "`git {}` exited with {}: {}",
            args.join(" "),
            output.status,
            stderr.trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Runs git and returns stdout bytes, failing on a non-zero exit.
///
/// # Errors
///
/// Fails when git cannot be spawned or exits non-zero; the message carries the
/// tool's stderr so the caller can show the real reason.
pub(crate) fn bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = output(root, args)?;
    if !output.status.success() {
        bail!(
            "`git {}` exited with {}: {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

/// Tells whether git considers `revision` a commit.
///
/// # Errors
///
/// Fails only when git cannot be spawned; an unknown revision is `Ok(false)`.
pub(crate) fn is_commit(root: &Path, revision: &str) -> Result<bool> {
    let output = output(
        root,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    )?;
    Ok(output.status.success())
}
