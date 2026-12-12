//! `xtask golden-cross`: prove that golden geometry is byte-identical on every
//! target (`design/46 §5.3`).
//!
//! The conformance test prints one line per fixture:
//! `GEOMETRY target=<t> fixture=<name> digest=<hex>`. This command runs that
//! test natively (aarch64 on an Apple-silicon host), through Rosetta
//! (`x86_64-apple-darwin`) and through `wasmtime` (`wasm32-wasip1`), parses the
//! lines and requires one digest per fixture across all three targets.
//!
//! A missing target, a missing tool, a failing command, a missing line, or a
//! digest mismatch is a violation: there is no "skip this target" path, because
//! a silently shorter matrix is exactly the cross-target drift this gate
//! exists to catch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

/// The integration test that replays fixtures and prints `GEOMETRY` lines.
const TEST_NAME: &str = "golden_geometry";

/// One target in the golden matrix.
#[derive(Clone, Copy, Debug)]
struct Target {
    /// Label printed by the test and matched in `GEOMETRY` lines.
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

/// Arguments of `xtask golden-cross`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Cargo executable to drive; tests point this at a fake runner.
    #[arg(long, value_name = "PATH", default_value = "cargo")]
    pub cargo: PathBuf,
    /// Repository root; the current directory by default.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
}

/// Runs the cross-target matrix and prints a per-fixture summary.
///
/// # Errors
///
/// Returns an error when a target command cannot start or fails, when a target
/// prints no digest for a fixture, when a digest is malformed, when the same
/// target reports two digests, or when the target digests disagree.
pub fn run(args: &Args) -> Result<()> {
    let mut per_fixture: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    for target in &TARGETS {
        let output = invoke(&args.cargo, &args.root, *target)
            .with_context(|| format!("golden-cross: target {}", target.label))?;
        if !output.success {
            bail!(
                "golden-cross: target {} failed; a missing target or tool is a violation, not a skip:\n{}",
                target.label,
                tail(&output.stderr)
            );
        }
        for line in parse_geometry_lines(&output.stdout)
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
        bail!(
            "golden-cross: no fixtures; golden/inputs/geometry has no .ffgeom data. \
             This is the fail-closed state before a human golden bless."
        );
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

/// One parsed `GEOMETRY` line.
#[derive(Debug, PartialEq, Eq)]
struct GeometryLine {
    target: String,
    fixture: String,
    digest: String,
}

/// Spawns `cargo test` for one target with `--ignored --nocapture`.
fn invoke(cargo: &Path, root: &Path, target: Target) -> Result<Output> {
    let mut command = Command::new(cargo);
    command
        .current_dir(root)
        .arg("test")
        .arg("-q")
        .arg("-p")
        .arg("fastform-conformance")
        .arg("--test")
        .arg(TEST_NAME);
    if let Some(triple) = target.triple {
        command.arg("--target").arg(triple);
    }
    command
        .arg("--")
        .arg("--ignored")
        .arg("--exact")
        .arg("committed_fixtures_match_on_this_target")
        .arg("--nocapture")
        .env("FASTFORM_TARGET", target.label);
    let output = command
        .output()
        .with_context(|| format!("failed to start `{}`", cargo.display()))?;
    Ok(Output {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Parses every `GEOMETRY` line in `stdout`.
///
/// Other output is allowed: cargo and the test harness print diagnostics too.
/// A line that starts with `GEOMETRY` but cannot be parsed fails closed.
fn parse_geometry_lines(stdout: &str) -> Result<Vec<GeometryLine>> {
    let mut lines = Vec::new();
    for raw in stdout.lines() {
        let Some(rest) = raw.trim().strip_prefix("GEOMETRY ") else {
            continue;
        };
        let mut target = None;
        let mut fixture = None;
        let mut digest = None;
        for field in rest.split_whitespace() {
            let Some((key, value)) = field.split_once('=') else {
                bail!("golden-cross: malformed GEOMETRY field `{field}`");
            };
            match key {
                "target" => target = Some(value.to_owned()),
                "fixture" => fixture = Some(value.to_owned()),
                "digest" => digest = Some(value.to_owned()),
                other => bail!("golden-cross: unknown GEOMETRY field `{other}`"),
            }
        }
        let target = target.context("golden-cross: GEOMETRY line without target")?;
        let fixture = fixture.context("golden-cross: GEOMETRY line without fixture")?;
        let digest = digest.context("golden-cross: GEOMETRY line without digest")?;
        ensure!(
            is_hex_digest(&digest),
            "golden-cross: fixture={fixture} target={target}: digest `{digest}` \
             is not 64 lowercase hexadecimal characters"
        );
        lines.push(GeometryLine {
            target,
            fixture,
            digest,
        });
    }
    Ok(lines)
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
    use super::{GeometryLine, is_hex_digest, parse_geometry_lines};

    #[test]
    fn parses_a_well_formed_line() {
        let digest = "a".repeat(64);
        let text =
            format!("GEOMETRY target=aarch64-apple-darwin fixture=pressure_ramp digest={digest}");
        assert_eq!(
            parse_geometry_lines(&text).unwrap(),
            vec![GeometryLine {
                target: String::from("aarch64-apple-darwin"),
                fixture: String::from("pressure_ramp"),
                digest,
            }]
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
