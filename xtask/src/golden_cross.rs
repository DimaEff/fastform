//! `xtask golden-cross`: prove that golden data is byte-identical on every
//! target (`design/46 §5.3`, `design/50 §12.2`).
//!
//! Two suites share one matrix:
//!
//! - `geometry` (default): `golden_geometry` reads `.ffgeom` fixtures and
//!   prints `GEOMETRY target=<t> fixture=<name> digest=<hex>`;
//! - `documents`: `golden_documents` reads `.fastform` golden documents and
//!   prints `DOCUMENT target=<t> fixture=<name> digest=<hex>`.
//!
//! The command runs the selected test natively (aarch64 on an Apple-silicon
//! host), through Rosetta (`x86_64-apple-darwin`) and through `wasmtime`
//! (`wasm32-wasip1`), parses the digest lines and requires one digest per
//! fixture across all three targets. `FASTFORM_GOLDEN_CANDIDATES=1` is
//! forwarded to every child so the documents suite can read the agent's
//! candidates before a human bless.
//!
//! A missing target, a missing tool, a failing command, a missing line, an
//! empty suite or a digest mismatch is a violation: there is no "skip this
//! target" path, because a silently shorter matrix is exactly the cross-target
//! drift this gate exists to catch. `--suite all` runs both suites and fails
//! closed on an empty geometry suite until the human geometry bless.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;

/// One golden suite: its conformance test, line tag and empty matrix message.
#[derive(Clone, Copy, Debug)]
struct SuiteSpec {
    /// Integration test that replays the suite's fixtures.
    test_name: &'static str,
    /// Line prefix printed by the test and parsed here.
    line_prefix: &'static str,
}

/// The geometry suite (`golden/inputs/geometry/*.ffgeom`).
const GEOMETRY_SUITE: SuiteSpec = SuiteSpec {
    test_name: "golden_geometry",
    line_prefix: "GEOMETRY",
};

/// The documents suite (`golden/documents/*.fastform` or candidates).
const DOCUMENTS_SUITE: SuiteSpec = SuiteSpec {
    test_name: "golden_documents",
    line_prefix: "DOCUMENT",
};

/// The fail-closed message for an empty geometry matrix.
const GEOMETRY_NO_FIXTURES: &str = "golden-cross: no fixtures; golden/inputs/geometry has no \
     .ffgeom data. This is the fail-closed state before a human golden bless.";

/// The fail-closed message for an empty documents matrix.
const DOCUMENTS_NO_FIXTURES: &str = "golden-cross: no fixtures; golden/documents has no \
     .fastform data. This is the fail-closed state before a human golden bless; agents run \
     `FASTFORM_GOLDEN_CANDIDATES=1 xtask golden-cross --suite documents` over \
     reports/rc/golden-candidates/documents.";

/// One target in the golden matrix.
#[derive(Clone, Copy, Debug)]
struct Target {
    /// Label printed by the test and matched in digest lines.
    label: &'static str,
    /// Cargo target triple; `None` runs the host target natively.
    triple: Option<&'static str>,
}

/// The three targets `design/46 §5.3` requires.
const TARGETS: [Target; 3] = [
    Target {
        label: "aarch64-apple-darwin",
        triple: None,
    },
    Target {
        label: "x86_64-apple-darwin",
        triple: Some("x86_64-apple-darwin"),
    },
    Target {
        label: "wasm32-wasip1",
        triple: Some("wasm32-wasip1"),
    },
];

/// Golden suite selection for `golden-cross`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Suite {
    /// `.ffgeom` geometry fixtures (the default, unchanged M2 matrix).
    Geometry,
    /// `.fastform` golden documents (candidates before bless).
    Documents,
    /// Both suites; valid only after a documented human geometry bless.
    All,
}

/// Arguments of `xtask golden-cross`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Cargo executable to drive; tests point this at a fake runner.
    #[arg(long, value_name = "PATH", default_value = "cargo")]
    pub cargo: PathBuf,
    /// Repository root; the current directory by default.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
    /// Golden suite to compare across the three targets.
    #[arg(long, value_enum, default_value = "geometry")]
    pub suite: Suite,
}

/// Runs the selected cross-target suite(s) and prints a per-fixture summary.
///
/// `--suite all` requires both suites to produce fixtures; an empty geometry
/// suite fails closed before the documents suite runs.
///
/// # Errors
///
/// Returns an error when a target command cannot start or fails, when a target
/// prints no digest for a fixture, when a digest is malformed, when the same
/// target reports two digests, when the target digests disagree, or when the
/// selected suite has no fixtures.
pub fn run(args: &Args) -> Result<()> {
    let candidates = std::env::var("FASTFORM_GOLDEN_CANDIDATES").is_ok_and(|value| value == "1");
    match args.suite {
        Suite::Geometry => run_suite(&GEOMETRY_SUITE, GEOMETRY_NO_FIXTURES, args, candidates),
        Suite::Documents => run_suite(&DOCUMENTS_SUITE, DOCUMENTS_NO_FIXTURES, args, candidates),
        Suite::All => {
            run_suite(&GEOMETRY_SUITE, GEOMETRY_NO_FIXTURES, args, candidates)?;
            run_suite(&DOCUMENTS_SUITE, DOCUMENTS_NO_FIXTURES, args, candidates)
        }
    }
}

/// Runs one suite across [`TARGETS`].
fn run_suite(
    suite: &SuiteSpec,
    no_fixtures: &'static str,
    args: &Args,
    candidates: bool,
) -> Result<()> {
    let mut per_fixture: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    for target in &TARGETS {
        let output = invoke(&args.cargo, &args.root, *target, suite, candidates)
            .with_context(|| format!("golden-cross: target {}", target.label))?;
        if !output.success {
            bail!(
                "golden-cross: target {} failed; a missing target or tool is a violation, not a skip:\n{}",
                target.label,
                tail(&output.stderr)
            );
        }
        for line in parse_lines(&output.stdout, suite.line_prefix)
            .with_context(|| format!("golden-cross: target {}", target.label))?
        {
            if line.target != target.label {
                bail!(
                    "golden-cross: target {} printed a line for target={}",
                    target.label,
                    line.target
                );
            }
            let entry = per_fixture.entry(line.fixture.clone()).or_default();
            if let Some(previous) = entry.insert(line.target.clone(), line.digest.clone()) {
                ensure!(
                    previous == line.digest,
                    "golden-cross: target {} reported two digests for fixture={}: \
                     {previous} and {}",
                    line.target,
                    line.fixture,
                    line.digest
                );
            }
        }
    }

    if per_fixture.is_empty() {
        bail!("{no_fixtures}");
    }

    for (fixture, digests) in &per_fixture {
        let mut reference: Option<(&str, &str)> = None;
        for target in &TARGETS {
            let Some(digest) = digests.get(target.label) else {
                bail!(
                    "golden-cross: target {} produced no digest for fixture={}",
                    target.label,
                    fixture
                );
            };
            match reference {
                None => reference = Some((target.label, digest)),
                Some((label, expected)) if expected != digest => {
                    bail!(
                        "golden-cross: digest mismatch for fixture={fixture}: \
                         target {label}={expected}, target {}={digest}",
                        target.label
                    );
                }
                Some(_) => {}
            }
        }
        if let Some((_, digest)) = reference {
            println!("golden-cross: fixture={fixture} ok across 3 targets ({digest})");
        }
    }

    Ok(())
}

/// Output of one target command.
struct Output {
    success: bool,
    stdout: String,
    stderr: String,
}

/// One parsed digest line (`GEOMETRY ...` or `DOCUMENT ...`).
#[derive(Debug, PartialEq, Eq)]
struct DigestLine {
    target: String,
    fixture: String,
    digest: String,
}

/// Spawns `cargo test` for one target with `--ignored --nocapture`.
fn invoke(
    cargo: &Path,
    root: &Path,
    target: Target,
    suite: &SuiteSpec,
    candidates: bool,
) -> Result<Output> {
    let mut command = Command::new(cargo);
    command
        .current_dir(root)
        .arg("test")
        .arg("-q")
        .arg("-p")
        .arg("fastform-conformance")
        .arg("--test")
        .arg(suite.test_name);
    if let Some(triple) = target.triple {
        command.arg("--target").arg(triple);
    }
    command
        .arg("--")
        .arg("--ignored")
        .arg("--exact")
        .arg("committed_fixtures_match_on_this_target")
        .arg("--nocapture")
        .env("FASTFORM_TARGET", target.label)
        .env(
            "FASTFORM_GOLDEN_CANDIDATES",
            if candidates { "1" } else { "0" },
        );
    let output = command
        .output()
        .with_context(|| format!("failed to start `{}`", cargo.display()))?;
    Ok(Output {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Parses every `<prefix> ...` digest line in `stdout`.
///
/// Other output is allowed: cargo and the test harness print diagnostics too.
/// A line that starts with `prefix ` but cannot be parsed fails closed.
fn parse_lines(stdout: &str, prefix: &str) -> Result<Vec<DigestLine>> {
    let mut lines = Vec::new();
    for raw in stdout.lines() {
        let Some(rest) = raw
            .trim()
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(' '))
        else {
            continue;
        };
        let mut target = None;
        let mut fixture = None;
        let mut digest = None;
        for field in rest.split_whitespace() {
            let Some((key, value)) = field.split_once('=') else {
                bail!("golden-cross: malformed {prefix} field `{field}`");
            };
            match key {
                "target" => target = Some(value.to_owned()),
                "fixture" => fixture = Some(value.to_owned()),
                "digest" => digest = Some(value.to_owned()),
                other => bail!("golden-cross: unknown {prefix} field `{other}`"),
            }
        }
        let target = target.context(format!("golden-cross: {prefix} line without target"))?;
        let fixture = fixture.context(format!("golden-cross: {prefix} line without fixture"))?;
        let digest = digest.context(format!("golden-cross: {prefix} line without digest"))?;
        ensure!(
            is_hex_digest(&digest),
            "golden-cross: fixture={fixture} target={target}: digest `{digest}` \
             is not 64 lowercase hexadecimal characters"
        );
        lines.push(DigestLine {
            target,
            fixture,
            digest,
        });
    }
    Ok(lines)
}

/// Parses every `GEOMETRY` line in `stdout`.
#[cfg(test)]
fn parse_geometry_lines(stdout: &str) -> Result<Vec<DigestLine>> {
    parse_lines(stdout, GEOMETRY_SUITE.line_prefix)
}

/// True for exactly 64 lowercase hexadecimal characters.
fn is_hex_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The last lines of a failed command, so the report names the real cause.
fn tail(stderr: &str) -> String {
    let lines = stderr.lines().collect::<Vec<_>>();
    let start = lines.len().saturating_sub(20);
    lines[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::{
        DOCUMENTS_SUITE, DigestLine, GEOMETRY_SUITE, is_hex_digest, parse_geometry_lines,
        parse_lines,
    };

    #[test]
    fn parses_a_well_formed_line() {
        let digest = "a".repeat(64);
        let text =
            format!("GEOMETRY target=aarch64-apple-darwin fixture=pressure_ramp digest={digest}");
        assert_eq!(
            parse_geometry_lines(&text).unwrap(),
            vec![DigestLine {
                target: String::from("aarch64-apple-darwin"),
                fixture: String::from("pressure_ramp"),
                digest,
            }]
        );
    }

    #[test]
    fn parses_a_document_line_with_its_own_prefix() {
        let digest = "b".repeat(64);
        let text = format!("DOCUMENT target=wasm32-wasip1 fixture=split_mask digest={digest}");
        assert_eq!(parse_geometry_lines(&text).unwrap(), Vec::new());
        assert_eq!(
            parse_lines(&text, DOCUMENTS_SUITE.line_prefix).unwrap(),
            vec![DigestLine {
                target: String::from("wasm32-wasip1"),
                fixture: String::from("split_mask"),
                digest,
            }]
        );
        assert_eq!(
            parse_lines(&text, GEOMETRY_SUITE.line_prefix).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn ignores_unrelated_output() {
        let text = "running 1 test\ntest committed_fixtures ... ok\n";
        assert_eq!(parse_geometry_lines(text).unwrap(), Vec::new());
    }

    #[test]
    fn rejects_a_malformed_digest() {
        let text = "GEOMETRY target=host fixture=pressure_ramp digest=zz";
        assert!(parse_geometry_lines(text).is_err());
    }

    #[test]
    fn digest_is_64_lowercase_hex_characters() {
        assert!(is_hex_digest(&"0".repeat(64)));
        assert!(!is_hex_digest(&"A".repeat(64)));
        assert!(!is_hex_digest(&"0".repeat(63)));
    }
}
