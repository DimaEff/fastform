//! `xtask ios`: the minimal iOS build/test harness (plan/59 Task 9).
//!
//! Task 9 owns the harness: building the Rust static library for the chosen
//! SDK slice, regenerating the Xcode project and running `xcodebuild`.
//! Task 10 extends this module with `arch-check` and `test-guard`; Task 22
//! adds `fixture`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args as ClapArgs, Subcommand, ValueEnum};
use fastform_api::{
    ActorId, ActorRecord, Color, DecodedDocument, DocumentHeader, DocumentId, Mat2x3, ObjId,
    ObjStamp, ObjectRecord, OrderKey, Payload, PluginId, PluginRef, PrefixVersion, Rect, Sample,
    StrokePayload, StrokeStyle, encode_container,
};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::checks::Violation;
use crate::manifest::sha256_bytes;

/// The simulator chosen for Task 9/10 test runs.
const SIMULATOR_NAME: &str = "iPad Air 11-inch (M3)";

/// The only supported deterministic fixture seed (`plan/59` Task 22).
pub const FIXTURE_SEED: u64 = 7;

/// The supported fixture sizes: 1k for the save budget and 10k for the p95
/// acceptance gates (`design/48 §1.3`, `§1.8`, `§7.3`).
pub const FIXTURE_SIZES: [u32; 2] = [1_000, 10_000];

/// The bundled T0 pencil identity recorded in each fixture stroke.
const FIXTURE_BRUSH_ID: &str = "com.fastform.brush.pencil";
/// The bundled T0 pencil version from `plugins/brush-pencil/plugin.toml`.
const FIXTURE_BRUSH_VERSION: PrefixVersion = PrefixVersion::new(0, 1, 0);
/// Samples per fixture stroke.
const FIXTURE_SAMPLES_PER_STROKE: usize = 4;
/// Fixture grid column count (100 columns × 20 pt).
const FIXTURE_COLUMNS: u64 = 100;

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
    /// Scan Swift sources for forbidden FSD-lite layer edges.
    ArchCheck(ArchCheckArgs),
    /// Verify the declared Swift tests are present, pinned, and assert.
    TestGuard(TestGuardArgs),
    /// Generate the deterministic 1k/10k acceptance `.fastform` fixture.
    Fixture(FixtureArgs),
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

/// Arguments of `xtask ios arch-check`.
#[derive(Debug, ClapArgs)]
pub struct ArchCheckArgs {
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Arguments of `xtask ios test-guard`.
#[derive(Debug, ClapArgs)]
pub struct TestGuardArgs {
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
    /// Rewrite the pinned `sha256` fields for the declared tests.
    #[arg(long)]
    record: bool,
}

/// Arguments of `xtask ios fixture`.
#[derive(Debug, ClapArgs)]
pub struct FixtureArgs {
    /// Number of strokes: 1000 (save budget) or 10000 (10k p95 gates).
    #[arg(long, default_value_t = 10_000)]
    strokes: u32,
    /// Deterministic seed: 7 is the only supported acceptance seed.
    #[arg(long, default_value_t = 7)]
    seed: u64,
    /// Output path; defaults to `target/ios-fixture-<strokes>-seed<seed>.fastform`.
    #[arg(long, value_name = "PATH")]
    out: Option<PathBuf>,
    /// Repository root used for the default output path.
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
        IosCommand::ArchCheck(args) => run_arch_check(&args.root),
        IosCommand::TestGuard(args) => run_test_guard(&args.root, args.record),
        IosCommand::Fixture(args) => run_fixture(args),
    }
}

// MARK: - Deterministic acceptance fixture

/// Generates the deterministic `.fastform` acceptance fixture bytes.
///
/// Only the documented seed `7` and sizes `1000`/`10000` are accepted; an
/// unknown seed or size is an explicit error rather than a silently
/// different fixture (`plan/59` Task 22).
///
/// # Errors
///
/// Returns an error for an unsupported seed/size, an invalid order key, or
/// when the container cannot be encoded.
pub fn generate_fixture(strokes: u32, seed: u64) -> Result<Vec<u8>> {
    ensure!(
        seed == FIXTURE_SEED,
        "unsupported fixture seed {seed}; supported seeds: {FIXTURE_SEED}"
    );
    ensure!(
        FIXTURE_SIZES.contains(&strokes),
        "unsupported fixture size {strokes} strokes; supported sizes: 1000, 10000"
    );

    let actor = ActorId::new(1).context("actor 1 is valid")?;
    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([7; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor,
            name: None,
            color: None,
            next_counter: u64::from(strokes) + 2,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    };
    let brush = PluginRef {
        id: PluginId::new(FIXTURE_BRUSH_ID).context("fixture brush id is valid")?,
        version: FIXTURE_BRUSH_VERSION,
    };
    let mut objects = Vec::with_capacity(strokes as usize);
    for index in 0..strokes {
        let object_id = u64::from(index) + 2;
        let id = ObjId::new(actor, object_id).context("fixture object id is valid")?;
        let pos = fixture_order_key(index)?;
        let position = fixture_position(index);
        let samples = fixture_samples(index, seed, position);
        let bounds = Rect::new(position.x - 2.0, position.y - 2.0, 14.0, 12.0);
        objects.push(ObjectRecord {
            id,
            parent: ObjId::ROOT,
            pos,
            at: ObjStamp { lamport: 0, actor },
            transform: Mat2x3::IDENTITY,
            bounds,
            payload: Payload::Stroke(StrokePayload {
                brush: brush.clone(),
                seed: seed.wrapping_add(object_id),
                samples,
                style: StrokeStyle {
                    size: 3.0,
                    color: Color(0xFF1C_1815),
                    opacity: 1.0,
                    extra: Vec::new(),
                },
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        });
    }

    let decoded = DecodedDocument {
        header,
        objects,
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    encode_container(&decoded, &[])
        .map_err(|error| anyhow::anyhow!("fixture container encodes: {error:?}"))
}

/// Writes the deterministic fixture to `out`, creating parent directories.
///
/// # Errors
///
/// Returns an error for an unsupported seed/size or when the file cannot be
/// created or written. A rejected fixture never creates the output file.
pub fn write_fixture(out: &Path, strokes: u32, seed: u64) -> Result<usize> {
    let bytes = generate_fixture(strokes, seed)?;
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    std::fs::write(out, &bytes).with_context(|| format!("failed to write {}", out.display()))?;
    Ok(bytes.len())
}

/// Runs `xtask ios fixture`, writing the deterministic document.
fn run_fixture(args: &FixtureArgs) -> Result<()> {
    let out = args.out.clone().unwrap_or_else(|| {
        args.root.join(format!(
            "target/ios-fixture-{}-seed{}.fastform",
            args.strokes, args.seed
        ))
    });
    let bytes = write_fixture(&out, args.strokes, args.seed)?;
    println!(
        "ios fixture: wrote {} ({} strokes, seed {}, {} bytes)",
        out.display(),
        args.strokes,
        args.seed,
        bytes
    );
    Ok(())
}

/// Grid origin of one fixture stroke.
#[derive(Clone, Copy)]
struct FixturePosition {
    x: f32,
    y: f32,
}

/// Base grid placement of stroke `index` (100 columns × 20 pt).
fn fixture_position(index: u32) -> FixturePosition {
    let index = u64::from(index);
    let column = index % FIXTURE_COLUMNS;
    let row = index / FIXTURE_COLUMNS;
    FixturePosition {
        x: f32::from(u16::try_from(column).unwrap_or(u16::MAX)) * 20.0,
        y: f32::from(u16::try_from(row).unwrap_or(u16::MAX)) * 20.0,
    }
}

/// Four deterministic raw samples per stroke, jittered from `(seed, index)`.
fn fixture_samples(index: u32, seed: u64, position: FixturePosition) -> Vec<Sample> {
    let index_u64 = u64::from(index);
    let per_stroke = u64::try_from(FIXTURE_SAMPLES_PER_STROKE).unwrap_or(4);
    let jitter_x = fixture_jitter(seed, index_u64, 1);
    let jitter_y = fixture_jitter(seed, index_u64, 2);
    let mut samples = Vec::with_capacity(FIXTURE_SAMPLES_PER_STROKE);
    for step in 0..FIXTURE_SAMPLES_PER_STROKE {
        let step_time = u64::try_from(step).unwrap_or(0);
        let step_offset = f32::from(u16::try_from(step).unwrap_or(0));
        let x = position.x + step_offset * 1.5 + jitter_x;
        let y = position.y + step_offset * 1.0 + jitter_y;
        let t_micros = (index_u64 * per_stroke + step_time + 1) * 1_000;
        samples.push(Sample::new(x, y, 0.5, 0.0, 0.0, t_micros));
    }
    samples
}

/// Small deterministic jitter in `0.0..5.0` derived from seed and index.
fn fixture_jitter(seed: u64, index: u64, salt: u64) -> f32 {
    let value = fixture_mix(seed, index, salt) % 500;
    f32::from(u16::try_from(value).unwrap_or(0)) / 100.0
}

/// SplitMix64-style mix used only for deterministic fixture geometry.
fn fixture_mix(seed: u64, index: u64, salt: u64) -> u64 {
    let mut value =
        seed ^ index.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value ^= value >> 30;
    value = value.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

/// Four base-62 digits uniquely order every fixture stroke.
fn fixture_order_key(index: u32) -> Result<OrderKey> {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut value = usize::try_from(index).unwrap_or(0);
    let mut bytes = [b'0'; 4];
    for slot in bytes.iter_mut().rev() {
        *slot = ALPHABET[value % ALPHABET.len()];
        value /= ALPHABET.len();
    }
    OrderKey::parse(&bytes).with_context(|| format!("invalid fixture order key for stroke {index}"))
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

// MARK: - FSD-lite arch-check

/// Rule name reported by every FSD-lite source-scan violation.
const ARCH_RULE: &str = "ios-arch";

/// Shared sub-layers from `design/48 §6.1–§6.2`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum SharedLayer {
    Contracts,
    State,
    Ui,
    Ffi,
    Commands,
    Localization,
    Diagnostics,
    Platform,
    Other(String),
}

/// FSD-lite layer of a Swift source file (`design/48 §6.1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Layer {
    App,
    Screen(String),
    Feature(String),
    Entities,
    Shared(SharedLayer),
    Unknown(String),
}

/// One parsed Swift source for the arch-check pass.
struct SwiftSource {
    path: PathBuf,
    layer: Layer,
    masked: String,
    code: String,
    line_starts: Vec<usize>,
    scoped_ffi: bool,
}

/// Scans `apps/ios/Sources` for forbidden FSD-lite references
/// (`design/48 §6.2–§6.3`).
#[must_use]
pub fn arch_check(root: &Path) -> Vec<Violation> {
    let sources = arch_sources_root(root);
    if !sources.is_dir() {
        return Vec::new();
    }
    let files = match swift_files(&sources) {
        Ok(files) => files,
        Err(error) => {
            return vec![Violation {
                path: PathBuf::from(error),
                line: 0,
                rule: ARCH_RULE,
            }];
        }
    };

    let mut parsed = Vec::with_capacity(files.len());
    let mut index: BTreeMap<String, BTreeSet<Layer>> = BTreeMap::new();
    for path in files {
        let Some(layer) = layer_for_file(&sources, &path) else {
            continue;
        };
        let relative = path
            .strip_prefix(&sources)
            .map_or_default(|relative| relative.to_string_lossy().replace('\\', "/"));
        let scoped_ffi = is_scoped_features_ffi_path(&relative);
        let Ok(text) = std::fs::read_to_string(&path) else {
            parsed.push(SwiftSource {
                path,
                layer,
                masked: String::new(),
                code: String::new(),
                line_starts: vec![0],
                scoped_ffi,
            });
            continue;
        };
        let masked = mask_swift(&text);
        let code = blank_import_lines(&masked);
        for name in top_level_declarations(&code) {
            index.entry(name).or_default().insert(layer.clone());
        }
        let line_starts = line_starts(&text);
        parsed.push(SwiftSource {
            path,
            layer,
            masked,
            code,
            line_starts,
            scoped_ffi,
        });
    }

    let mut violations = Vec::new();
    for source in &parsed {
        collect_arch_violations(source, &index, &mut violations);
    }
    violations
}

/// Resolves the source root from a repository root or a bare Sources tree.
fn arch_sources_root(root: &Path) -> PathBuf {
    let nested = root.join("apps/ios/Sources");
    if nested.is_dir() {
        nested
    } else {
        root.join("Sources")
    }
}

/// Every `.swift` file under `sources`, sorted for stable output.
fn swift_files(sources: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(sources) {
        let entry =
            entry.map_err(|error| format!("failed to walk {}: {error}", sources.display()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.into_path();
        if path
            .extension()
            .is_some_and(|extension| extension == "swift")
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Maps a source file path to its FSD-lite layer.
fn layer_for_file(sources: &Path, file: &Path) -> Option<Layer> {
    let relative = file.strip_prefix(sources).ok()?;
    let parts: Vec<&str> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let first = *parts.first()?;
    match first {
        "App" => Some(Layer::App),
        "Screens" => Some(Layer::Screen(
            parts.get(1).copied().unwrap_or("").to_owned(),
        )),
        "Features" => Some(Layer::Feature(
            parts.get(1).copied().unwrap_or("").to_owned(),
        )),
        "Entities" => Some(Layer::Entities),
        "Shared" => Some(Layer::Shared(shared_layer(
            parts.get(1).copied().unwrap_or(""),
        ))),
        other => Some(Layer::Unknown(other.to_owned())),
    }
}

/// Maps a `Shared/<name>` directory to its sub-layer.
fn shared_layer(name: &str) -> SharedLayer {
    match name {
        "Contracts" => SharedLayer::Contracts,
        "State" => SharedLayer::State,
        "UI" => SharedLayer::Ui,
        "FFI" => SharedLayer::Ffi,
        "Commands" => SharedLayer::Commands,
        "Localization" => SharedLayer::Localization,
        "Diagnostics" => SharedLayer::Diagnostics,
        "Platform" => SharedLayer::Platform,
        other => SharedLayer::Other(other.to_owned()),
    }
}

/// Whether `from` may reference or import `to` (`design/48 §6.2`).
///
/// The plan's Task 10 enforcement is `Shared/** -> Entities|Features|Screens|
/// App`, `Entities/** -> Features|Screens|App`, `Features/X -> Features/Y`,
/// `Shared/Contracts -> Shared/FFI`, and the handler/plugin FFI ban. The
/// additional Shared sub-layer edges below mirror the "cannot" column of
/// `design/48 §6.2`; `Shared/Contracts` deliberately does not forbid
/// `Shared/UI` because the frozen Task 9 `UiNode` carries `A11yNode` from
/// `Shared/UI/A11y`.
fn edge_allowed(from: &Layer, to: &Layer) -> bool {
    if from == to {
        return true;
    }
    match from {
        Layer::App | Layer::Unknown(_) => true,
        Layer::Screen(_) => matches!(to, Layer::Feature(_) | Layer::Entities | Layer::Shared(_)),
        Layer::Feature(_) => matches!(to, Layer::Entities | Layer::Shared(_)),
        Layer::Entities => matches!(to, Layer::Shared(SharedLayer::Contracts)),
        Layer::Shared(shared) => match shared {
            SharedLayer::Contracts => !matches!(
                to,
                Layer::Shared(SharedLayer::Ffi)
                    | Layer::Entities
                    | Layer::Feature(_)
                    | Layer::Screen(_)
                    | Layer::App
            ),
            SharedLayer::State => !matches!(
                to,
                Layer::Shared(SharedLayer::Ui)
                    | Layer::Entities
                    | Layer::Feature(_)
                    | Layer::Screen(_)
                    | Layer::App
            ),
            SharedLayer::Ui => !matches!(
                to,
                Layer::Entities | Layer::Feature(_) | Layer::Screen(_) | Layer::App
            ),
            SharedLayer::Ffi => !matches!(
                to,
                Layer::Shared(SharedLayer::Ui)
                    | Layer::Entities
                    | Layer::Feature(_)
                    | Layer::Screen(_)
                    | Layer::App
            ),
            SharedLayer::Diagnostics => !matches!(
                to,
                Layer::Shared(SharedLayer::State | SharedLayer::Ui)
                    | Layer::Entities
                    | Layer::Feature(_)
                    | Layer::Screen(_)
                    | Layer::App
            ),
            SharedLayer::Commands
            | SharedLayer::Localization
            | SharedLayer::Platform
            | SharedLayer::Other(_) => !matches!(
                to,
                Layer::Entities | Layer::Feature(_) | Layer::Screen(_) | Layer::App
            ),
        },
    }
}

/// True when `file` is a `*Handler.swift` or `*Plugin.swift` file.
fn is_handler_or_plugin(file: &Path) -> bool {
    file.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| name.ends_with("Handler.swift") || name.ends_with("Plugin.swift"))
}

/// New M5 Swift files whose Features layer is scoped out of `Shared/FFI`
/// (`design/50 §10.4`).
const SCOPED_FEATURES_FFI_FILES: [&str; 4] = [
    "Features/Tools/ImportPresenter.swift",
    "Features/Export/ExportPresenter.swift",
    "Features/Export/ExportFrameOverlay.swift",
    "Features/Tools/ToolOptionsPresenter.swift",
];

/// Explicit M4 legacy allowlist of presenters with existing FFI references
/// (`design/50 §10.4`). New M5 code in these files must use neutral protocols.
const LEGACY_FEATURES_FFI_ALLOWLIST: [&str; 6] = [
    "Features/Library/LibraryPresenter.swift",
    "Features/Tools/BrushPanelPresenter.swift",
    "Features/Recovery/RecoveryPresenter.swift",
    "Features/Drawing/CanvasPresenter.swift",
    "Features/Tools/EraserPresenter.swift",
    "Features/Tools/SelectionPresenter.swift",
];

/// True for the M4 legacy presenter allowlist (`design/50 §10.4`).
fn is_legacy_features_ffi_allowlist(relative: &str) -> bool {
    LEGACY_FEATURES_FFI_ALLOWLIST.contains(&relative)
        || relative.starts_with("Features/Drawing/Platform/")
}

/// True when a `Features/**` source is inside the scoped Features→FFI ban.
fn is_scoped_features_ffi_path(relative: &str) -> bool {
    if is_legacy_features_ffi_allowlist(relative) {
        return false;
    }
    relative.starts_with("Features/Inspector/") || SCOPED_FEATURES_FFI_FILES.contains(&relative)
}

/// True when a masked Swift line names `FastForm`/`FastFormError`, an `Ff*`
/// ABI type, or an `ff_*` ABI function (`design/50 §10.4`).
fn features_ffi_token_violation(line: &str) -> bool {
    line_identifiers(line).iter().any(|word| {
        *word == "FastForm"
            || *word == "FastFormError"
            || is_ffi_type_identifier(word)
            || is_ffi_function_identifier(word)
    })
}

/// True for `Ff[A-Z][A-Za-z0-9_]*` identifiers, never `FastForm`.
fn is_ffi_type_identifier(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() >= 3 && bytes[0] == b'F' && bytes[1] == b'f' && bytes[2].is_ascii_uppercase()
}

/// True for `ff_[a-z0-9_]+` ABI function identifiers.
fn is_ffi_function_identifier(word: &str) -> bool {
    word.strip_prefix("ff_").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    })
}

/// True when `source` may not target `target`; handlers/plugins never touch
/// `Shared/FFI` (`design/48 §6.3`), and the scoped Features files never touch
/// it after the M5 move (`design/50 §10.4`).
fn target_forbidden(
    source: &Layer,
    target: &Layer,
    handler_or_plugin: bool,
    scoped_ffi: bool,
) -> bool {
    if source == target {
        return false;
    }
    if scoped_ffi
        && matches!(source, Layer::Feature(_))
        && target == &Layer::Shared(SharedLayer::Ffi)
    {
        return true;
    }
    if handler_or_plugin
        && target == &Layer::Shared(SharedLayer::Ffi)
        && source != &Layer::Shared(SharedLayer::Ffi)
    {
        return true;
    }
    !edge_allowed(source, target)
}

/// Identifiers a handler/plugin may never use: `fatalError` is forbidden in
/// T0 handlers, and a non-FFI handler has no document, applier, telemetry or
/// runtime reference (`design/48 §3.10`, `§4.7`, `§6.3`). `EffectApplier` is
/// the unique mutation path for slot effects and lives in `Shared/State`.
const HANDLER_FORBIDDEN_IDENTIFIERS: [&str; 17] = [
    "DocumentEditing",
    "EffectApplier",
    "SlotTelemetry",
    "SlotRuntime",
    "SlotUIEffectApplying",
    "ChangeSet",
    "FfEdit",
    "FfTool",
    "FfDoc",
    "FfObjId",
    "FfTransform",
    "FfArrange",
    "ff_doc_apply",
    "ff_edit_commit",
    "ff_tool_begin",
    "ff_tool_update",
    "ff_tool_end",
];

/// Identifiers that would add a global Fastify-style decorator instead of
/// returning typed contributions through `PluginContext`.
const GLOBAL_DECORATE_IDENTIFIERS: [&str; 5] = [
    "decorate",
    "globalDecorate",
    "addDecorator",
    "addGlobalDecorator",
    "registerDecorator",
];

/// Selectors forbidden in the restricted `object-content` vocabulary. They
/// are checked in handler/plugin files that build `ObjectViewOutput` or
/// `ObjectContentNode`.
const OBJECT_CONTENT_FORBIDDEN: [&str; 12] = [
    "slot",
    "canvasSurface",
    "canvas_surface",
    "button",
    "menu",
    "toggle",
    "slider",
    "colorSwatch",
    "color_swatch",
    "segmented",
    "canvasPreview",
    "canvas_preview",
];

/// Iterates the ASCII identifiers on one Swift code line.
fn line_identifiers(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut words = Vec::new();
    let mut i = 0_usize;
    while i < bytes.len() {
        if is_ident_start(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            words.push(&line[start..i]);
        } else {
            i += 1;
        }
    }
    words
}

/// True when a non-FFI handler/plugin line names a forbidden boundary
/// identifier. Comments, strings and imports are already blanked from
/// `source.code`.
fn handler_boundary_violation(line: &str, is_ffi_layer: bool) -> bool {
    if is_ffi_layer {
        return line_identifiers(line).contains(&"fatalError");
    }
    line_identifiers(line)
        .iter()
        .any(|word| *word == "fatalError" || HANDLER_FORBIDDEN_IDENTIFIERS.contains(word))
}

/// True when a non-FFI handler/plugin line builds restricted object content
/// using a forbidden slot/chrome selector.
fn object_content_violation(line: &str) -> bool {
    let words = line_identifiers(line);
    let touches_object_view = words
        .iter()
        .any(|word| word.starts_with("ObjectView") || word.starts_with("ObjectContent"));
    if !touches_object_view {
        return false;
    }
    words
        .iter()
        .any(|word| OBJECT_CONTENT_FORBIDDEN.contains(word))
}

/// True when source code names a global decorate-style API.
fn global_decorate_violation(line: &str) -> bool {
    line_identifiers(line)
        .iter()
        .any(|word| GLOBAL_DECORATE_IDENTIFIERS.contains(word))
}

/// Collects import and type-reference violations for one source file.
fn collect_arch_violations(
    source: &SwiftSource,
    index: &BTreeMap<String, BTreeSet<Layer>>,
    violations: &mut Vec<Violation>,
) {
    let handler = is_handler_or_plugin(&source.path);
    let ffi_layer = source.layer == Layer::Shared(SharedLayer::Ffi);
    for (line_index, line) in source.masked.lines().enumerate() {
        let line_no = u32::try_from(line_index + 1).unwrap_or(u32::MAX);
        for target in imported_layers(line) {
            if target_forbidden(&source.layer, &target, handler, source.scoped_ffi) {
                violations.push(Violation {
                    path: source.path.clone(),
                    line: line_no,
                    rule: ARCH_RULE,
                });
            }
        }
    }
    for (line_index, line) in source.code.lines().enumerate() {
        let line_no = u32::try_from(line_index + 1).unwrap_or(u32::MAX);
        if global_decorate_violation(line) {
            violations.push(Violation {
                path: source.path.clone(),
                line: line_no,
                rule: ARCH_RULE,
            });
        }
        if handler && handler_boundary_violation(line, ffi_layer) {
            violations.push(Violation {
                path: source.path.clone(),
                line: line_no,
                rule: ARCH_RULE,
            });
        }
        if handler && !ffi_layer && object_content_violation(line) {
            violations.push(Violation {
                path: source.path.clone(),
                line: line_no,
                rule: ARCH_RULE,
            });
        }
        if source.scoped_ffi && features_ffi_token_violation(line) {
            violations.push(Violation {
                path: source.path.clone(),
                line: line_no,
                rule: ARCH_RULE,
            });
        }
    }

    let bytes = source.code.as_bytes();
    let mut flagged_lines = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        if is_ident_start(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            let word = &source.code[start..i];
            if is_declaration_name(&source.code, start) {
                continue;
            }
            if let Some(layers) = index.get(word) {
                for target in layers {
                    if target != &source.layer
                        && target_forbidden(&source.layer, target, handler, source.scoped_ffi)
                    {
                        let line = line_at(&source.line_starts, start);
                        if flagged_lines.insert(line) {
                            violations.push(Violation {
                                path: source.path.clone(),
                                line,
                                rule: ARCH_RULE,
                            });
                        }
                    }
                }
            }
            continue;
        }
        i += 1;
    }
}

/// Layers named by an `import` statement on `line`.
fn imported_layers(line: &str) -> Vec<Layer> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("@testable")
        .map_or(trimmed, str::trim_start);
    let Some(rest) = rest.strip_prefix("import") else {
        return Vec::new();
    };
    if !rest.chars().next().is_some_and(char::is_whitespace) {
        return Vec::new();
    }
    let mut tokens = rest.split_whitespace();
    let Some(first) = tokens.next() else {
        return Vec::new();
    };
    let path = match first {
        "struct" | "class" | "enum" | "protocol" | "func" | "var" | "let" | "typealias" => {
            match tokens.next() {
                Some(path) => path,
                None => return Vec::new(),
            }
        }
        _ => first,
    };
    layer_for_import(path.trim_end_matches(';'))
        .into_iter()
        .collect()
}

/// Maps an imported module path to its layer, if it names an FSD layer.
fn layer_for_import(path: &str) -> Option<Layer> {
    let parts: Vec<&str> = path.split('.').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    if let Some(index) = parts.iter().position(|part| *part == "Shared") {
        let Some(next) = parts.get(index + 1) else {
            return Some(Layer::Shared(SharedLayer::Other(String::new())));
        };
        return Some(Layer::Shared(match *next {
            "Contracts" => SharedLayer::Contracts,
            "State" => SharedLayer::State,
            "UI" => SharedLayer::Ui,
            "FFI" => SharedLayer::Ffi,
            "Commands" => SharedLayer::Commands,
            "Localization" => SharedLayer::Localization,
            "Diagnostics" => SharedLayer::Diagnostics,
            "Platform" => SharedLayer::Platform,
            other => SharedLayer::Other(other.to_owned()),
        }));
    }
    for (index, part) in parts.iter().enumerate() {
        let layer = match *part {
            "App" => Some(Layer::App),
            "Screens" => Some(Layer::Screen(
                parts.get(index + 1).copied().unwrap_or("").to_owned(),
            )),
            "Features" => Some(Layer::Feature(
                parts.get(index + 1).copied().unwrap_or("").to_owned(),
            )),
            "Entities" => Some(Layer::Entities),
            "FFI" | "Ffi" | "SharedFFI" | "FastFormFFI" | "FastForm" => {
                Some(Layer::Shared(SharedLayer::Ffi))
            }
            "Contracts" | "SharedContracts" => Some(Layer::Shared(SharedLayer::Contracts)),
            "State" | "SharedState" => Some(Layer::Shared(SharedLayer::State)),
            "UI" | "SharedUI" => Some(Layer::Shared(SharedLayer::Ui)),
            "Commands" => Some(Layer::Shared(SharedLayer::Commands)),
            "Localization" => Some(Layer::Shared(SharedLayer::Localization)),
            "Diagnostics" => Some(Layer::Shared(SharedLayer::Diagnostics)),
            "Platform" => Some(Layer::Shared(SharedLayer::Platform)),
            _ => None,
        };
        if let Some(layer) = layer {
            return Some(layer);
        }
    }
    None
}

/// Top-level type declarations (`struct|class|enum|protocol|typealias|actor`)
/// in already-masked Swift code.
fn top_level_declarations(code: &str) -> Vec<String> {
    let bytes = code.as_bytes();
    let mut names = Vec::new();
    let mut depth = 0_usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            byte if is_ident_start(byte) => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_char(bytes[i]) {
                    i += 1;
                }
                let word = &code[start..i];
                if depth == 0 && is_decl_keyword(word) {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && is_ident_start(bytes[j]) {
                        let name_start = j;
                        j += 1;
                        while j < bytes.len() && is_ident_char(bytes[j]) {
                            j += 1;
                        }
                        let name = &code[name_start..j];
                        if !is_swift_keyword(name) {
                            names.push(name.to_owned());
                        }
                        i = j;
                    }
                }
            }
            _ => i += 1,
        }
    }
    names
}

/// True for the declaration keywords in the arch-check index.
fn is_decl_keyword(word: &str) -> bool {
    matches!(
        word,
        "struct" | "class" | "enum" | "protocol" | "typealias" | "actor"
    )
}

/// Swift keywords that may follow `class`/`struct` without naming a type.
fn is_swift_keyword(word: &str) -> bool {
    matches!(
        word,
        "var"
            | "func"
            | "let"
            | "subscript"
            | "init"
            | "deinit"
            | "override"
            | "static"
            | "final"
            | "private"
            | "fileprivate"
            | "internal"
            | "public"
            | "open"
            | "class"
            | "struct"
            | "enum"
            | "protocol"
            | "actor"
            | "typealias"
            | "extension"
            | "import"
            | "where"
            | "case"
            | "in"
            | "return"
            | "throw"
            | "throws"
            | "async"
            | "await"
            | "nonisolated"
            | "mutating"
            | "weak"
            | "unowned"
            | "lazy"
            | "dynamic"
            | "convenience"
            | "required"
            | "indirect"
    )
}

/// True when the identifier starting at `start` is a type declaration name
/// (`struct`/`class`/`enum`/`protocol`/`typealias`/`actor`), including
/// nested declarations. A declaration name in one layer is not a reference to
/// a same-named type in another layer (for example `UiTokens.Presence` vs an
/// Entities `Presence`).
fn is_declaration_name(code: &str, start: usize) -> bool {
    let trimmed = code[..start].trim_end();
    let bytes = trimmed.as_bytes();
    let mut word_start = bytes.len();
    while word_start > 0 && is_ident_char(bytes[word_start - 1]) {
        word_start -= 1;
    }
    if word_start == bytes.len() {
        return false;
    }
    matches!(
        &trimmed[word_start..],
        "struct" | "class" | "enum" | "protocol" | "typealias" | "actor"
    )
}

/// Identifier start for the ASCII Swift tokens the scanner indexes.
fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

/// Identifier continuation for the ASCII Swift tokens the scanner indexes.
fn is_ident_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Replaces comments and string literals with spaces, preserving byte offsets
/// and newlines so line numbers match the source.
fn mask_swift(text: &str) -> String {
    let source = text.as_bytes();
    let mut out = source.to_vec();
    let mut i = 0;
    while i < source.len() {
        if source[i] == b'/' && i + 1 < source.len() && source[i + 1] == b'/' {
            i = blank_line_comment(&mut out, source, i);
        } else if source[i] == b'/' && i + 1 < source.len() && source[i + 1] == b'*' {
            i = blank_block_comment(&mut out, source, i);
        } else if source[i] == b'"' {
            i = blank_string(&mut out, source, i);
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Blanks a `//` comment up to the newline, returning the next index.
fn blank_line_comment(out: &mut [u8], source: &[u8], start: usize) -> usize {
    let mut j = start;
    while j < source.len() && source[j] != b'\n' {
        out[j] = b' ';
        j += 1;
    }
    j
}

/// Blanks a (possibly nested) `/* ... */` comment, returning the next index.
fn blank_block_comment(out: &mut [u8], source: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut j = start;
    while j < source.len() {
        if source[j] == b'/' && j + 1 < source.len() && source[j + 1] == b'*' {
            depth += 1;
            out[j] = b' ';
            out[j + 1] = b' ';
            j += 2;
        } else if source[j] == b'*' && j + 1 < source.len() && source[j + 1] == b'/' {
            depth = depth.saturating_sub(1);
            out[j] = b' ';
            out[j + 1] = b' ';
            j += 2;
            if depth == 0 {
                break;
            }
        } else {
            if source[j] != b'\n' {
                out[j] = b' ';
            }
            j += 1;
        }
    }
    j
}

/// Blanks a normal or multiline string literal, returning the next index.
fn blank_string(out: &mut [u8], source: &[u8], start: usize) -> usize {
    if start + 2 < source.len() && source[start + 1] == b'"' && source[start + 2] == b'"' {
        let mut j = start + 3;
        for byte in &mut out[start..j] {
            *byte = b' ';
        }
        while j < source.len() {
            if source[j] == b'"'
                && j + 2 < source.len()
                && source[j + 1] == b'"'
                && source[j + 2] == b'"'
            {
                out[j] = b' ';
                out[j + 1] = b' ';
                out[j + 2] = b' ';
                return j + 3;
            }
            if source[j] != b'\n' {
                out[j] = b' ';
            }
            j += 1;
        }
        return j;
    }

    out[start] = b' ';
    let mut j = start + 1;
    while j < source.len() {
        if source[j] == b'\\' {
            out[j] = b' ';
            j += 1;
            if j < source.len() {
                if source[j] != b'\n' {
                    out[j] = b' ';
                }
                j += 1;
            }
            continue;
        }
        if source[j] == b'"' {
            out[j] = b' ';
            return j + 1;
        }
        if source[j] != b'\n' {
            out[j] = b' ';
        }
        j += 1;
    }
    j
}

/// Blanks `import` and `@testable import` statements in already-masked code
/// so declaration/reference scanning does not treat the import as code.
fn blank_import_lines(masked: &str) -> String {
    let mut bytes = masked.as_bytes().to_vec();
    let mut offset = 0_usize;
    for line in masked.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let rest = trimmed
            .strip_prefix("@testable")
            .map_or(trimmed, str::trim_start);
        if rest
            .strip_prefix("import")
            .is_some_and(|after| after.chars().next().is_some_and(char::is_whitespace))
        {
            for byte in &mut bytes[offset..offset + line.len()] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
        }
        offset += line.len();
    }
    String::from_utf8(bytes).unwrap_or_default()
}

/// Byte offsets where each source line starts.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

/// One-based line number for a byte offset.
fn line_at(starts: &[usize], offset: usize) -> u32 {
    u32::try_from(starts.partition_point(|&start| start <= offset)).unwrap_or(u32::MAX)
}

/// Runs `xtask ios arch-check`, printing violations and failing on any.
fn run_arch_check(root: &Path) -> Result<()> {
    let violations = arch_check(root);
    if violations.is_empty() {
        println!("ios arch-check: ok");
        return Ok(());
    }
    report_violations(&violations);
    bail!("ios arch-check: {} violation(s)", violations.len())
}

// MARK: - Swift test guard

/// Repository-relative path of the Swift test list.
pub const TEST_MANIFEST_PATH: &str = "apps/ios/test-manifest.toml";

/// Repository-relative path of the `XcodeGen` project spec that defines the
/// test targets and scheme `testTargets`.
const PROJECT_PATH: &str = "apps/ios/project.yml";

/// Unit-test bundle target name (`plan/59` Task 9/21).
const UNIT_TEST_TARGET: &str = "FastFormDemoTests";

/// UI-test bundle target name (`plan/59` Task 9/21).
const UI_TEST_TARGET: &str = "FastFormDemoUITests";

/// Test targets parsed from `apps/ios/project.yml`.
struct ProjectTestTargets {
    types: BTreeMap<String, String>,
    scheme_targets: BTreeSet<String>,
}

/// Reads the test targets and scheme `testTargets` from `project.yml`.
fn project_test_targets(root: &Path) -> std::result::Result<ProjectTestTargets, String> {
    let path = root.join(PROJECT_PATH);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text)
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    let targets = yaml_get(&yaml, "targets")
        .and_then(serde_yaml_ng::Value::as_mapping)
        .ok_or_else(|| format!("{}: missing targets mapping", path.display()))?;
    let mut types = BTreeMap::new();
    for (name, value) in targets {
        let Some(name) = name.as_str() else { continue };
        if let Some(kind) = yaml_get(value, "type").and_then(serde_yaml_ng::Value::as_str) {
            types.insert(name.to_owned(), kind.to_owned());
        }
    }
    let app = targets
        .get(serde_yaml_ng::Value::String("FastFormDemo".to_owned()))
        .ok_or_else(|| format!("{}: missing FastFormDemo target", path.display()))?;
    let scheme_targets = yaml_get(app, "scheme")
        .and_then(|scheme| yaml_get(scheme, "testTargets"))
        .and_then(serde_yaml_ng::Value::as_sequence)
        .ok_or_else(|| format!("{}: FastFormDemo scheme misses testTargets", path.display()))?
        .iter()
        .filter_map(serde_yaml_ng::Value::as_str)
        .map(str::to_owned)
        .collect();
    Ok(ProjectTestTargets {
        types,
        scheme_targets,
    })
}

/// Looks up a string key in a YAML mapping.
fn yaml_get<'a>(value: &'a serde_yaml_ng::Value, key: &str) -> Option<&'a serde_yaml_ng::Value> {
    value
        .as_mapping()?
        .get(serde_yaml_ng::Value::String(key.to_owned()))
}

/// Validates the manifest targets against the `XcodeGen` project targets and
/// the scheme's `testTargets` (`plan/59` Task 21: manifest entries match
/// xcodebuild targets).
fn project_target_violations(root: &Path, manifest: &SwiftTestManifest) -> Vec<Violation> {
    let path = root.join(PROJECT_PATH);
    let Ok(project) = project_test_targets(root) else {
        return vec![guard_violation(&path, 0, "ios-test-target")];
    };
    let mut violations = Vec::new();
    for (target, expected_type) in [
        (UNIT_TEST_TARGET, "bundle.unit-test"),
        (UI_TEST_TARGET, "bundle.ui-testing"),
    ] {
        if project.types.get(target).map(String::as_str) != Some(expected_type) {
            violations.push(guard_violation(&path, 0, "ios-test-target"));
        }
        if !project.scheme_targets.contains(target) {
            violations.push(guard_violation(&path, 0, "ios-test-target"));
        }
    }
    for entry in &manifest.tests {
        let expected = if entry.file.starts_with("apps/ios/Tests/") {
            UNIT_TEST_TARGET
        } else if entry.file.starts_with("apps/ios/UITests/") {
            UI_TEST_TARGET
        } else {
            violations.push(guard_violation(
                &root.join(&entry.file),
                0,
                "ios-test-target",
            ));
            continue;
        };
        if entry.target != expected || !project.types.contains_key(&entry.target) {
            violations.push(guard_violation(
                &root.join(&entry.file),
                0,
                "ios-test-target",
            ));
        }
    }
    violations
}

/// Manifest schema version understood by the guard.
const TEST_MANIFEST_VERSION: u32 = 1;

/// Header written above the serialized manifest.
const TEST_MANIFEST_HEADER: &str = "# Swift test list for the iOS targets (plan/59 Tasks 9-10).\n#\n# `xtask ios test-guard` pins each listed test body's `sha256` and rejects a\n# removed test, a missing assertion, or a body that differs from the manifest.\n# Refresh the hashes with `xtask ios test-guard --record`.\n\n";

/// The `apps/ios/test-manifest.toml` file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwiftTestManifest {
    version: u32,
    #[serde(default, rename = "test", skip_serializing_if = "Vec::is_empty")]
    tests: Vec<SwiftTestEntry>,
}

/// One declared Swift test.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwiftTestEntry {
    target: String,
    file: String,
    name: String,
    #[serde(default)]
    sha256: String,
}

impl SwiftTestManifest {
    /// Writes the manifest with its explanatory header.
    fn save(&self, root: &Path) -> Result<()> {
        let body = toml::to_string_pretty(self).context("failed to serialize iOS test manifest")?;
        let mut text = TEST_MANIFEST_HEADER.to_owned();
        text.push_str(&body);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let path = root.join(TEST_MANIFEST_PATH);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(&path, text).with_context(|| format!("failed to write {}", path.display()))
    }
}

/// Reads and parses `apps/ios/test-manifest.toml`.
fn load_test_manifest(root: &Path) -> Result<SwiftTestManifest> {
    let path = root.join(TEST_MANIFEST_PATH);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
}

/// Rewrites the pinned `sha256` of every declared Swift test body.
///
/// # Errors
///
/// Returns an error when the manifest is missing or invalid, or when a declared
/// test cannot be found in its file.
pub fn record_test_manifest(root: &Path) -> Result<usize> {
    let mut manifest = load_test_manifest(root)?;
    ensure!(
        manifest.version == TEST_MANIFEST_VERSION,
        "unsupported iOS test manifest version {}; expected {TEST_MANIFEST_VERSION}",
        manifest.version
    );
    let mut recorded = 0_usize;
    for entry in &mut manifest.tests {
        let path = root.join(&entry.file);
        let source = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let body = find_test_body(&source, &entry.name)
            .with_context(|| format!("test `{}` not found in {}", entry.name, entry.file))?;
        entry.sha256 = sha256_bytes(body.body.trim().as_bytes());
        recorded += 1;
    }
    manifest.save(root)?;
    Ok(recorded)
}

/// Validates the Swift test list, pinned bodies, assertions, and coverage of
/// every `func test...` method in `apps/ios/Tests` and `apps/ios/UITests`.
#[must_use]
pub fn test_guard(root: &Path) -> Vec<Violation> {
    let manifest_path = root.join(TEST_MANIFEST_PATH);
    let Ok(manifest) = load_test_manifest(root) else {
        return vec![guard_violation(&manifest_path, 0, "ios-test-manifest")];
    };
    let mut violations = Vec::new();
    if manifest.version != TEST_MANIFEST_VERSION {
        violations.push(guard_violation(&manifest_path, 0, "ios-test-manifest"));
    }

    let mut declared = BTreeSet::new();
    for entry in &manifest.tests {
        let file_path = root.join(&entry.file);
        let Ok(source) = std::fs::read_to_string(&file_path) else {
            violations.push(guard_violation(&file_path, 0, "ios-test-removed"));
            continue;
        };
        let Some(body) = find_test_body(&source, &entry.name) else {
            violations.push(guard_violation(&file_path, 0, "ios-test-removed"));
            continue;
        };
        declared.insert((entry.file.clone(), entry.name.clone()));
        let pinned =
            entry.sha256.len() == 64 && entry.sha256 == sha256_bytes(body.body.trim().as_bytes());
        if !pinned || !has_assertion(body.body) {
            violations.push(guard_violation(&file_path, body.line, "ios-test-weakened"));
        }
    }

    for (file_path, relative) in swift_test_files(root) {
        let Ok(source) = std::fs::read_to_string(&file_path) else {
            continue;
        };
        for (name, line) in test_functions(&source) {
            if !declared.contains(&(relative.clone(), name)) {
                violations.push(guard_violation(&file_path, line, "ios-test-unlisted"));
            }
        }
    }
    violations.extend(project_target_violations(root, &manifest));
    violations
}

/// One located test method body and the line of its `func` declaration.
struct TestBody<'a> {
    body: &'a str,
    line: u32,
}

/// Returns the raw body substring of the Swift test `name` in `source`,
/// matching the `xtask ios test-guard` pinning semantics.
pub(crate) fn swift_test_body<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    find_test_body(source, name).map(|body| body.body)
}

/// True when the Swift test `name` in `source` carries a test assertion.
pub(crate) fn swift_test_body_has_assertion(source: &str, name: &str) -> Option<bool> {
    swift_test_body(source, name).map(has_assertion)
}

/// Finds `func <name>` and returns the substring inside its braces.
fn find_test_body<'a>(source: &'a str, name: &str) -> Option<TestBody<'a>> {
    let masked = mask_swift(source);
    let bytes = masked.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if is_ident_start(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            if &masked[start..i] == "func" {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && is_ident_start(bytes[j]) {
                    let name_start = j;
                    j += 1;
                    while j < bytes.len() && is_ident_char(bytes[j]) {
                        j += 1;
                    }
                    if &masked[name_start..j] == name {
                        let open = find_open_brace(bytes, j)?;
                        let close = matching_brace(bytes, open)?;
                        return Some(TestBody {
                            body: &source[open + 1..close],
                            line: line_of(source, start),
                        });
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    None
}

/// Finds the opening brace of a method signature, not crossing a new `func`.
fn find_open_brace(bytes: &[u8], from: usize) -> Option<usize> {
    let mut j = from;
    while j < bytes.len() {
        if bytes[j] == b'{' {
            return Some(j);
        }
        if bytes[j] == b'f' && bytes[j..].starts_with(b"func") {
            return None;
        }
        j += 1;
    }
    None
}

/// Finds the matching closing brace for `open`, using masked bytes.
fn matching_brace(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut k = open;
    while k < bytes.len() {
        match bytes[k] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

/// True when a test body contains at least one `XCTest` assertion call.
fn has_assertion(body: &str) -> bool {
    let masked = mask_swift(body);
    ["XCTAssert", "XCTFail", "XCTUnwrap"]
        .iter()
        .any(|marker| masked.contains(marker))
}

/// Every `func test...` method in a Swift test file with its one-based line.
fn test_functions(source: &str) -> Vec<(String, u32)> {
    let masked = mask_swift(source);
    let bytes = masked.as_bytes();
    let mut functions = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if is_ident_start(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            if &masked[start..i] == "func" {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && is_ident_start(bytes[j]) {
                    let name_start = j;
                    j += 1;
                    while j < bytes.len() && is_ident_char(bytes[j]) {
                        j += 1;
                    }
                    let name = &masked[name_start..j];
                    if name.starts_with("test") && next_non_whitespace(bytes, j) == Some(b'(') {
                        functions.push((name.to_owned(), line_of(source, start)));
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    functions
}

/// Next non-whitespace byte at or after `from`.
fn next_non_whitespace(bytes: &[u8], from: usize) -> Option<u8> {
    bytes
        .get(from..)?
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
}

/// One-based line number for a byte offset.
fn line_of(source: &str, offset: usize) -> u32 {
    let newlines = source
        .as_bytes()
        .iter()
        .take(offset.min(source.len()))
        .filter(|&&byte| byte == b'\n')
        .count();
    u32::try_from(newlines + 1).unwrap_or(u32::MAX)
}

/// Swift test files under `apps/ios/Tests` and `apps/ios/UITests`.
fn swift_test_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    for directory in ["apps/ios/Tests", "apps/ios/UITests"] {
        let base = root.join(directory);
        if !base.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&base) {
            let Ok(entry) = entry else {
                continue;
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.into_path();
            if path
                .extension()
                .is_none_or(|extension| extension != "swift")
            {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            files.push((path, relative));
        }
    }
    files.sort();
    files
}

/// A test-guard violation.
fn guard_violation(path: &Path, line: u32, rule: &'static str) -> Violation {
    Violation {
        path: path.to_path_buf(),
        line,
        rule,
    }
}

/// Runs `xtask ios test-guard`, optionally recording hashes first.
fn run_test_guard(root: &Path, record: bool) -> Result<()> {
    if record {
        let count = record_test_manifest(root)?;
        println!("ios test-guard: recorded {count} test hashes");
    }
    let violations = test_guard(root);
    if violations.is_empty() {
        println!("ios test-guard: ok");
        return Ok(());
    }
    report_violations(&violations);
    bail!("ios test-guard: {} violation(s)", violations.len())
}

/// Prints violations in the same `rule: path (line N)` shape as `verify`.
fn report_violations(violations: &[Violation]) {
    for violation in violations {
        eprintln!(
            "{}: {} (line {})",
            violation.rule,
            violation.path.display(),
            violation.line
        );
    }
}
