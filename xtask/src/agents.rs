//! `xtask agents check`: the `AGENTS.md` path map must match the tree.

use std::path::PathBuf;

use anyhow::Result;

use crate::checks::{self, Violation};

/// Arguments of `xtask agents`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, global = true, value_name = "PATH", default_value = ".")]
    root: PathBuf,
    /// Operation to run.
    #[command(subcommand)]
    command: Command,
}

/// `agents` subcommands.
#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Check every repository path named in `AGENTS.md`.
    Check,
}

/// Runs `agents check`.
///
/// # Errors
///
/// Returns an error when `AGENTS.md` names a path that does not exist.
pub fn run(args: &Args) -> Result<()> {
    match args.command {
        Command::Check => {
            let violations: Vec<Violation> = checks::agents::check(&args.root);
            if violations.is_empty() {
                println!("agents: ok");
                return Ok(());
            }
            for violation in &violations {
                eprintln!(
                    "{}: {} (line {})",
                    violation.rule,
                    violation.path.display(),
                    violation.line
                );
            }
            anyhow::bail!("agents: {} missing path(s)", violations.len())
        }
    }
}
