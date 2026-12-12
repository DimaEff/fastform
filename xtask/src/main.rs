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
    /// Build, check, and record the protected-test manifest.
    TestManifest(xtask::manifest::Args),
    /// Prove that a test fails on its parent revision.
    RedCheck(xtask::red_check::Args),
    /// Reject changes to reviewed tests without a `test-change` commit.
    TestDiffGuard(xtask::test_diff_guard::Args),
    /// Compare or bless the BLAKE3 manifest of the golden data.
    Golden(xtask::golden::Args),
    /// Triage a cargo-mutants report.
    MutantsGate(xtask::mutants::Args),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Doctor => xtask::doctor::run(),
        Command::Verify(args) => xtask::verify::run(&args),
        Command::TestManifest(args) => xtask::manifest::run(&args),
        Command::RedCheck(args) => xtask::red_check::run(&args),
        Command::TestDiffGuard(args) => xtask::test_diff_guard::run(&args),
        Command::Golden(args) => xtask::golden::run(&args),
        Command::MutantsGate(args) => xtask::mutants::run(&args),
    }
}
