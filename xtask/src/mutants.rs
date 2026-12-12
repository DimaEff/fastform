//! `xtask mutants-gate`: triage a cargo-mutants report instead of demanding a
//! raw zero.
//!
//! `fastform-api` and `fastform-math` must have no missed mutant.
//! `fastform-core` may have one only when `mutants/review.json` names it with
//! a non-empty reason and approver. A timeout is always a failure. A report
//! that is missing, unparsable, internally inconsistent, or produced by a
//! different cargo-mutants version fails closed.
//!
//! The schema below mirrors cargo-mutants 27.1.0. The version is pinned here
//! because the operator set, and therefore the score denominator, changes
//! between releases (design/42 §8).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::checks::Violation;

/// Default cargo-mutants report inside the output directory.
pub const REPORT_PATH: &str = "mutants.out/outcomes.json";

/// Default triage file for approved `fastform-core` survivors.
pub const REVIEW_PATH: &str = "mutants/review.json";

/// cargo-mutants release this gate understands; `.cargo/mutants.toml` pins it.
pub const EXPECTED_VERSION: &str = "27.1.0";

/// Crates that must have zero missed mutants.
const GATED_PACKAGES: &[&str] = &["fastform-api", "fastform-math"];

/// Crate whose missed mutants may be triaged in `mutants/review.json`.
const TRIAGED_PACKAGE: &str = "fastform-core";

/// The part of cargo-mutants' `LabOutcome` this gate reads.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    outcomes: Vec<Outcome>,
    total_mutants: usize,
    missed: usize,
    caught: usize,
    timeout: usize,
    unviable: usize,
    success: usize,
    start_time: String,
    end_time: Option<String>,
    cargo_mutants_version: String,
}

/// One `ScenarioOutcome`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    scenario: Scenario,
    summary: Summary,
    log_path: String,
    diff_path: Option<String>,
    #[expect(
        dead_code,
        reason = "deserialized to pin the report schema; phase details do not change the verdict"
    )]
    phase_results: Vec<PhaseResult>,
}

/// A baseline run or one mutant.
#[derive(Debug, Deserialize)]
enum Scenario {
    /// The unmutated baseline.
    Baseline,
    /// One mutation.
    Mutant(Box<Mutant>),
}

/// The fields of `Mutant` cargo-mutants serializes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mutant {
    name: String,
    package: String,
    #[expect(
        dead_code,
        reason = "deserialized to pin the report schema; the package and name identify the mutant"
    )]
    file: String,
    #[expect(
        dead_code,
        reason = "deserialized to pin the report schema; the package and name identify the mutant"
    )]
    function: Option<Function>,
    #[expect(
        dead_code,
        reason = "deserialized to pin the report schema; the package and name identify the mutant"
    )]
    span: Span,
    #[expect(
        dead_code,
        reason = "deserialized to pin the report schema; the package and name identify the mutant"
    )]
    replacement: String,
    #[expect(
        dead_code,
        reason = "deserialized so an unknown operator (a new tool version) fails closed"
    )]
    genre: Genre,
}

/// The enclosing function, when the mutation is inside one.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "deserialized to pin the report schema; the mutant name carries the location"
)]
#[expect(
    clippy::struct_field_names,
    reason = "the field matches cargo-mutants' JSON key and cannot be renamed"
)]
struct Function {
    function_name: String,
    return_type: String,
    span: Span,
}

/// A source span.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(dead_code, reason = "deserialized to pin the report schema")]
struct Span {
    start: LineColumn,
    end: LineColumn,
}

/// A one-based line and column.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(dead_code, reason = "deserialized to pin the report schema")]
struct LineColumn {
    line: usize,
    column: usize,
}

/// One phase of a scenario.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "deserialized to pin the report schema; the summary already says whether the mutant was caught"
)]
struct PhaseResult {
    phase: Phase,
    duration: f64,
    process_status: serde_json::Value,
    argv: Vec<String>,
}

/// A phase name.
#[derive(Debug, Deserialize)]
enum Phase {
    Check,
    Build,
    Test,
}

/// The precomputed summary cargo-mutants writes for one scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
enum Summary {
    Success,
    CaughtMutant,
    MissedMutant,
    Unviable,
    Failure,
    Timeout,
}

/// The mutation operator categories of cargo-mutants 27.1.0.
///
/// An unknown category means the report came from a different operator set;
/// deserialization fails closed instead of silently scoring a new denominator.
#[derive(Debug, Deserialize)]
enum Genre {
    FnValue,
    BinaryOperator,
    UnaryOperator,
    MatchArm,
    MatchArmGuard,
    StructField,
}

/// One human approval in `mutants/review.json`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewEntry {
    mutant: String,
    reason: String,
    approved_by: String,
}

/// Checks a cargo-mutants report and returns every finding.
///
/// A missing or malformed report is a finding, never a skip. The review file
/// is loaded when present; a malformed review always fails closed. When the
/// file is absent, only a missed `fastform-core` mutant fails.
#[must_use]
pub fn check(report_path: &Path, review_path: &Path) -> Vec<Violation> {
    let report = match load_report(report_path) {
        Ok(report) => report,
        Err(error) => return vec![report_finding(report_path, &error)],
    };

    if report.cargo_mutants_version != EXPECTED_VERSION {
        return vec![Violation {
            path: format!(
                "{}: report version `{}`, expected `{EXPECTED_VERSION}`",
                report_path.display(),
                report.cargo_mutants_version
            )
            .into(),
            line: 0,
            rule: "mutants-version",
        }];
    }

    if let Err(error) = validate_report(&report, report_path) {
        return vec![report_finding(report_path, &error)];
    }

    let review = match load_review(review_path) {
        Ok(review) => review.unwrap_or_default(),
        Err(error) => return vec![review_finding(review_path, &error)],
    };
    let approved = match index_review(&review) {
        Ok(approved) => approved,
        Err(error) => return vec![review_finding(review_path, &error)],
    };

    let mut violations = Vec::new();
    for outcome in &report.outcomes {
        let Scenario::Mutant(mutant) = &outcome.scenario else {
            continue;
        };
        let package = mutant.package.as_str();
        if !GATED_PACKAGES.contains(&package) && package != TRIAGED_PACKAGE {
            continue;
        }
        let finding = format!("{}: {}", mutant.package, mutant.name);
        match outcome.summary {
            Summary::MissedMutant if GATED_PACKAGES.contains(&package) => {
                violations.push(Violation {
                    path: finding.into(),
                    line: 0,
                    rule: "mutants-missed",
                });
            }
            Summary::MissedMutant => {
                if !is_approved(approved.get(&mutant.name)) {
                    violations.push(Violation {
                        path: finding.into(),
                        line: 0,
                        rule: "mutants-unapproved",
                    });
                }
            }
            Summary::Timeout => {
                violations.push(Violation {
                    path: finding.into(),
                    line: 0,
                    rule: "mutants-timeout",
                });
            }
            Summary::Failure => {
                violations.push(Violation {
                    path: finding.into(),
                    line: 0,
                    rule: "mutants-failure",
                });
            }
            Summary::Success | Summary::CaughtMutant | Summary::Unviable => {}
        }
    }
    violations
}

/// True when a review entry carries a real reason and a named approver.
fn is_approved(entry: Option<&&ReviewEntry>) -> bool {
    entry.is_some_and(|entry| {
        !entry.reason.trim().is_empty() && !entry.approved_by.trim().is_empty()
    })
}

/// Reads and deserializes a report.
fn load_report(path: &Path) -> Result<Report> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| {
        format!(
            "failed to parse {} as a cargo-mutants report",
            path.display()
        )
    })
}

/// Reads the review file; `None` when it does not exist.
fn load_review(path: &Path) -> Result<Option<Vec<ReviewEntry>>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", path.display()))
            .map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

/// Validates the report's provenance, baseline, timestamps, and counters.
///
/// A report is a claim about a run, so the gate requires the run's footprint:
/// one successful baseline, ordered timestamps, and the log (and, for tested
/// mutants, diff) file every mutant outcome points at. Counters must match the
/// outcomes. A hand-written report with no artifacts therefore fails closed.
fn validate_report(report: &Report, report_path: &Path) -> Result<()> {
    let baselines = report
        .outcomes
        .iter()
        .filter(|outcome| matches!(&outcome.scenario, Scenario::Baseline))
        .count();
    ensure!(
        baselines == 1,
        "expected exactly one baseline outcome, found {baselines}"
    );
    for outcome in &report.outcomes {
        if matches!(&outcome.scenario, Scenario::Baseline) && outcome.summary != Summary::Success {
            bail!(
                "baseline outcome is {:?}, not Success; the mutants were not measured",
                outcome.summary
            );
        }
    }

    ensure!(
        !report.start_time.trim().is_empty(),
        "report start_time is empty"
    );
    let end_time = report
        .end_time
        .as_deref()
        .filter(|end| !end.trim().is_empty())
        .context("report end_time is empty")?;
    ensure!(
        report.start_time.as_str() <= end_time,
        "report start_time `{}` is after end_time `{end_time}`",
        report.start_time
    );

    let output_dir = report_path.parent().unwrap_or_else(|| Path::new("."));
    for outcome in &report.outcomes {
        if !matches!(&outcome.scenario, Scenario::Mutant(_)) {
            continue;
        }
        match outcome.summary {
            Summary::CaughtMutant | Summary::MissedMutant | Summary::Timeout => {
                require_artifact(output_dir, &outcome.log_path, "log_path")?;
                let diff = outcome
                    .diff_path
                    .as_deref()
                    .with_context(|| format!("{:?} outcome has no diff_path", outcome.summary))?;
                require_artifact(output_dir, diff, "diff_path")?;
            }
            Summary::Unviable | Summary::Failure => {
                require_artifact(output_dir, &outcome.log_path, "log_path")?;
            }
            Summary::Success => {}
        }
    }

    let mutants = report
        .outcomes
        .iter()
        .filter(|outcome| matches!(&outcome.scenario, Scenario::Mutant(_)))
        .collect::<Vec<_>>();
    ensure!(
        mutants.len() == report.total_mutants,
        "total_mutants is {} but the report lists {} mutant outcomes",
        report.total_mutants,
        mutants.len()
    );
    let count = |summary| {
        mutants
            .iter()
            .filter(|outcome| outcome.summary == summary)
            .count()
    };
    for (label, expected, summary) in [
        ("missed", report.missed, Summary::MissedMutant),
        ("caught", report.caught, Summary::CaughtMutant),
        ("timeout", report.timeout, Summary::Timeout),
        ("unviable", report.unviable, Summary::Unviable),
        ("success", report.success, Summary::Success),
    ] {
        ensure!(
            count(summary) == expected,
            "`{label}` is {expected} but the report lists {} such outcomes",
            count(summary)
        );
    }
    Ok(())
}

/// Requires `relative` to name a non-empty file under `output_dir`.
///
/// cargo-mutants writes report paths relative to the `mutants.out` directory.
/// Absolute paths, `.` and `..` are rejected so a fabricated report cannot
/// point the gate at a file outside that directory.
fn require_artifact(output_dir: &Path, relative: &str, label: &str) -> Result<()> {
    ensure!(!relative.trim().is_empty(), "{label} is empty");
    let relative_path = Path::new(relative);
    ensure!(
        !relative_path.is_absolute(),
        "{label} `{relative}` must be relative to mutants.out"
    );
    ensure!(
        relative_path
            .components()
            .all(|component| matches!(component, Component::Normal(_))),
        "{label} `{relative}` must stay inside mutants.out"
    );
    let path = output_dir.join(relative_path);
    let metadata =
        std::fs::metadata(&path).with_context(|| format!("{label} `{relative}` does not exist"))?;
    ensure!(metadata.is_file(), "{label} `{relative}` is not a file");
    ensure!(metadata.len() > 0, "{label} `{relative}` is empty");
    Ok(())
}

/// Builds the mutant-name index, rejecting duplicate approvals.
fn index_review(review: &[ReviewEntry]) -> Result<BTreeMap<String, &ReviewEntry>> {
    let mut approved = BTreeMap::new();
    for entry in review {
        ensure!(
            approved.insert(entry.mutant.clone(), entry).is_none(),
            "duplicate review entry for `{}`",
            entry.mutant
        );
    }
    Ok(approved)
}

/// A report-level finding that keeps the tool's reason visible in the CLI.
fn report_finding(path: &Path, message: impl std::fmt::Display) -> Violation {
    Violation {
        path: format!("{}: {message}", path.display()).into(),
        line: 0,
        rule: "mutants-report",
    }
}

/// A review-level finding that keeps the tool's reason visible in the CLI.
fn review_finding(path: &Path, message: impl std::fmt::Display) -> Violation {
    Violation {
        path: format!("{}: {message}", path.display()).into(),
        line: 0,
        rule: "mutants-review",
    }
}

/// Arguments of `xtask mutants-gate`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// cargo-mutants report to triage.
    #[arg(long, value_name = "PATH", default_value = REPORT_PATH)]
    report: PathBuf,
    /// Human approvals for `fastform-core` survivors.
    #[arg(long, value_name = "PATH", default_value = REVIEW_PATH)]
    review: PathBuf,
}

/// Runs the gate and prints its findings.
///
/// # Errors
///
/// Returns an error for any finding, including a missing report.
pub fn run(args: &Args) -> Result<()> {
    let violations = check(&args.report, &args.review);
    for violation in &violations {
        eprintln!(
            "{}: {} (line {})",
            violation.rule,
            violation.path.display(),
            violation.line
        );
    }
    if violations.is_empty() {
        println!("mutants-gate: ok ({})", args.report.display());
        return Ok(());
    }
    bail!("{} mutants-gate violation(s)", violations.len())
}
