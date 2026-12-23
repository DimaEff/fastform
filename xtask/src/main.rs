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
    /// Report toolchain versions, required targets, hook status, and the
    /// policy digest.
    Doctor(xtask::doctor::Args),
    /// Run the static checks that gate the repository.
    Verify(xtask::verify::Args),
    /// Build, check, and record the protected-test manifest.
    TestManifest(xtask::manifest::Args),
    /// Prove that a test fails on its parent revision.
    RedCheck(xtask::red_check::Args),
    /// Write the machine-readable store test report.
    StoreTestsCsv(xtask::store_tests_csv::Args),
    /// Reject changes to reviewed tests without a `test-change` commit.
    TestDiffGuard(xtask::test_diff_guard::Args),
    /// Compare or bless the BLAKE3 manifest of the golden data.
    Golden(xtask::golden::Args),
    /// Run the golden geometry matrix on `aarch64`, `x86_64` and `wasm32`.
    GoldenCross(xtask::golden_cross::Args),
    /// Triage a cargo-mutants report.
    MutantsGate(xtask::mutants::Args),
    /// Validate tasks, regenerate their index, and pick the next one.
    Tasks(xtask::tasks::Args),
    /// Compare generated files with the working tree.
    Codegen(xtask::codegen::Args),
    /// Build/test the iOS app, scan FSD boundaries, and guard Swift tests.
    Ios(xtask::ios::Args),
    /// Install the checked-in git hooks.
    Hooks(xtask::hooks::Args),
    /// Check agent documents.
    Agents(xtask::agents::Args),
    /// Run the local L4 release gate (strict by default; `--ci-unsigned` is NO-GO).
    ReleaseCheck(xtask::release_check::Args),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Doctor(args) => xtask::doctor::run(&args),
        Command::Verify(args) => xtask::verify::run(&args),
        Command::TestManifest(args) => xtask::manifest::run(&args),
        Command::RedCheck(args) => xtask::red_check::run(&args),
        Command::StoreTestsCsv(args) => xtask::store_tests_csv::run(&args),
        Command::TestDiffGuard(args) => xtask::test_diff_guard::run(&args),
        Command::Golden(args) => xtask::golden::run(&args),
        Command::GoldenCross(args) => xtask::golden_cross::run(&args),
        Command::MutantsGate(args) => xtask::mutants::run(&args),
        Command::Tasks(args) => xtask::tasks::run(&args),
        Command::Codegen(args) => xtask::codegen::run(&args),
        Command::Ios(args) => xtask::ios::run(&args),
        Command::Hooks(args) => xtask::hooks::run(&args),
        Command::Agents(args) => xtask::agents::run(&args),
        Command::ReleaseCheck(args) => xtask::release_check::run(&args),
    }
}
