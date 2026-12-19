//! `xtask ios`: the minimal iOS build/test harness (plan/59 Task 9).
//!
//! Task 9 owns the harness: building the Rust static library for the chosen
//! SDK slice, regenerating the Xcode project and running `xcodebuild`.
//! Task 10 extends this module with `arch-check` and `test-guard`; Task 22
//! adds `fixture`.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::{Args as ClapArgs, Subcommand, ValueEnum};

/// The simulator chosen for Task 9/10 test runs.
const SIMULATOR_NAME: &str = "iPad Air 11-inch (M3)";

/// Arguments of `xtask ios`.
#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    command: IosCommand,
}

#[derive(Debug, Subcommand)]
enum IosCommand {
    /// Build the Rust static library, generate the Xcode project, and build
    /// the `FastFormDemo` app.
    Build(BuildArgs),
    /// Run the unit and UI test bundles on the iPad Air 11-inch (M3)
    /// simulator.
    Test(TestArgs),
}

/// Arguments of `xtask ios build`.
#[derive(Debug, ClapArgs)]
pub struct BuildArgs {
    /// SDK slice: the simulator or a device build.
    #[arg(long, value_enum, default_value = "simulator")]
    sdk: Sdk,
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Arguments of `xtask ios test`.
#[derive(Debug, ClapArgs)]
pub struct TestArgs {
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// The two target SDK slices supported by `xtask ios build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Sdk {
    /// Build the arm64 iOS Simulator slice.
    Simulator,
    /// Build the arm64 device slice.
    Device,
}

impl Sdk {
    /// Rust target triple of the static library slice.
    fn rust_target(self) -> &'static str {
        match self {
            Self::Simulator => "aarch64-apple-ios-sim",
            Self::Device => "aarch64-apple-ios",
        }
    }

    /// `xcodebuild` destination for the slice.
    fn xcode_destination(self) -> &'static str {
        match self {
            Self::Simulator => "generic/platform=iOS Simulator",
            Self::Device => "generic/platform=iOS",
        }
    }
}

/// Runs `xtask ios`.
///
/// # Errors
///
/// Returns an error when `cargo`, `xcodegen` or `xcodebuild` fails or when the
/// generated static library cannot be copied into `apps/ios/Vendor`.
pub fn run(args: &Args) -> Result<()> {
    match &args.command {
        IosCommand::Build(args) => build(&args.root, args.sdk),
        IosCommand::Test(args) => test(&args.root),
    }
}

/// Builds the Rust slice, regenerates the project, then runs `xcodebuild build`.
fn build(root: &Path, sdk: Sdk) -> Result<()> {
    prepare(root, sdk)?;
    let destination = sdk.xcode_destination();
    let mut command = xcodebuild(root);
    command.args([
        "-destination",
        destination,
        "-derivedDataPath",
        "build",
        "CODE_SIGNING_ALLOWED=NO",
        "ARCHS=arm64",
        "build",
    ]);
    run_command(&mut command, "xcodebuild build")
}

/// Builds the simulator library, regenerates the project, then runs
/// `xcodebuild test` on the pinned iPad simulator.
fn test(root: &Path) -> Result<()> {
    prepare(root, Sdk::Simulator)?;
    let destination = format!("platform=iOS Simulator,name={SIMULATOR_NAME}");
    let mut command = xcodebuild(root);
    command.args([
        "-destination",
        &destination,
        "-derivedDataPath",
        "build",
        "CODE_SIGNING_ALLOWED=NO",
        "ARCHS=arm64",
        "test",
    ]);
    run_command(&mut command, "xcodebuild test")
}

/// Compiles the Rust static library for `sdk`, copies it into
/// `apps/ios/Vendor`, and regenerates the Xcode project.
fn prepare(root: &Path, sdk: Sdk) -> Result<()> {
    let target = sdk.rust_target();
    let mut cargo = Command::new("cargo");
    cargo.current_dir(root).args([
        "build",
        "--locked",
        "-p",
        "fastform-ffi",
        "--release",
        "--target",
        target,
    ]);
    run_command(&mut cargo, "cargo build fastform-ffi")?;

    let source = root
        .join("target")
        .join(target)
        .join("release")
        .join("libfastform_ffi.a");
    let vendor = root.join("apps/ios/Vendor");
    std::fs::create_dir_all(&vendor)
        .with_context(|| format!("failed to create {}", vendor.display()))?;
    let destination = vendor.join("libfastform_ffi.a");
    std::fs::copy(&source, &destination).with_context(|| {
        format!(
            "failed to copy {} to {}",
            source.display(),
            destination.display()
        )
    })?;

    let mut xcodegen = Command::new("xcodegen");
    xcodegen.current_dir(root.join("apps/ios")).arg("generate");
    run_command(&mut xcodegen, "xcodegen generate")
}

/// Returns an `xcodebuild` command rooted in `apps/ios` with the shared
/// project and scheme arguments.
fn xcodebuild(root: &Path) -> Command {
    let mut command = Command::new("xcodebuild");
    command
        .current_dir(root.join("apps/ios"))
        .args([
            "-project",
            "FastFormDemo.xcodeproj",
            "-scheme",
            "FastFormDemo",
        ])
        .args(["-configuration", "Debug"]);
    command
}

/// Runs a command, maps launch errors with context, and turns a non-zero exit
/// status into an error carrying the command description.
fn run_command(command: &mut Command, description: &str) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("failed to start {description}"))?;
    if !status.success() {
        bail!("{description} failed with {status}");
    }
    Ok(())
}
