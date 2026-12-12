#![forbid(unsafe_code)]

use clap::Parser;

/// Developer tasks for the `FastForm` workspace.
#[derive(Debug, Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Report toolchain versions, required targets, and hook status.
    Doctor,
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Doctor => xtask::doctor::run(),
    }
}
