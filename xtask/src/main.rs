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
    /// Run the static checks that gate the repository.
    Verify(xtask::verify::Args),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Doctor => xtask::doctor::run(),
        Command::Verify(args) => xtask::verify::run(&args),
    }
}
