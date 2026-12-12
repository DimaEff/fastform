//! `xtask hooks install`: point git at the checked-in hooks.
//!
//! Installation never builds. `mise run xtask-build` produces
//! `target/release/xtask`; install copies it to `target/xtask-path`, where the
//! hooks expect it, and sets the repository-local `core.hooksPath`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

/// Hook installed into the repository-local `.githooks` directory.
const PRE_COMMIT: &str = ".githooks/pre-commit";

/// Arguments of `xtask hooks`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, global = true, value_name = "PATH", default_value = ".")]
    root: PathBuf,
    /// Operation to run.
    #[command(subcommand)]
    command: Command,
}

/// `hooks` subcommands.
#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Copy the release binary and set `core.hooksPath`.
    Install,
}

/// Runs `hooks install`.
///
/// # Errors
///
/// Returns an error when the release binary or `.githooks/pre-commit` is
/// missing, the copy fails, or `git config --local` fails.
pub fn run(args: &Args) -> Result<()> {
    match args.command {
        Command::Install => install(&args.root),
    }
}

/// Copies `target/release/xtask` to `target/xtask-path` and sets
/// `core.hooksPath=.githooks` locally.
///
/// # Errors
///
/// Returns an error for a missing binary or hook file, a failed copy, or a
/// failed `git config`.
pub fn install(root: &Path) -> Result<()> {
    let binary = root.join("target/release/xtask");
    ensure!(
        binary.is_file(),
        "{} is missing; run `mise run xtask-build` first",
        binary.display()
    );
    let hook = root.join(PRE_COMMIT);
    ensure!(hook.is_file(), "{} is missing", hook.display());

    let installed = root.join("target/xtask-path");
    std::fs::copy(&binary, &installed).with_context(|| {
        format!(
            "failed to copy {} to {}",
            binary.display(),
            installed.display()
        )
    })?;

    let status = std::process::Command::new("git")
        .args(["config", "--local", "core.hooksPath", ".githooks"])
        .current_dir(root)
        .status()
        .context("failed to run git config")?;
    ensure!(
        status.success(),
        "`git config --local` exited with {status}"
    );

    println!(
        "hooks: installed {} and set core.hooksPath=.githooks",
        installed.display()
    );
    Ok(())
}
