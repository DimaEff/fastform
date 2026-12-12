//! `xtask verify`: run the registered checks and fail on any violation.

use std::path::PathBuf;

use anyhow::{Result, bail};
use serde::Serialize;

use crate::checks::{CHECKS, Check, Level, Violation};

/// Arguments of `xtask verify`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Highest check level to run; levels are cumulative.
    #[arg(long, value_enum, default_value = "l1")]
    level: Level,
    /// List registered checks and exit without running them.
    #[arg(long)]
    list: bool,
    /// Run exactly one check by name.
    #[arg(long, value_name = "NAME")]
    only: Option<String>,
    /// Print the report as JSON.
    #[arg(long)]
    json: bool,
    /// Repository root every check inspects.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Machine-readable report produced by `--json`.
#[derive(Debug, Serialize)]
struct Report<'a> {
    ok: bool,
    checks: Vec<CheckReport<'a>>,
}

/// One check's result inside a [`Report`].
#[derive(Debug, Serialize)]
struct CheckReport<'a> {
    name: &'a str,
    level: Level,
    violations: &'a [Violation],
}

/// One executed check and its violations.
#[derive(Debug)]
struct Outcome {
    check: &'static Check,
    violations: Vec<Violation>,
}

/// Runs the selected checks, prints the report, and fails on violations.
///
/// # Errors
///
/// Returns an error for an unknown `--only` name and when any check reports a
/// violation, so the process exits non-zero.
pub fn run(args: &Args) -> Result<()> {
    let selected = select(args)?;

    if args.list {
        for check in selected {
            println!("{}", check.name);
        }
        return Ok(());
    }

    let mut outcomes = Vec::with_capacity(selected.len());
    for check in selected {
        outcomes.push(Outcome {
            check,
            violations: (check.run)(&args.root)?,
        });
    }

    let failed = outcomes
        .iter()
        .filter(|outcome| !outcome.violations.is_empty())
        .count();

    if args.json {
        let report = Report {
            ok: failed == 0,
            checks: outcomes
                .iter()
                .map(|outcome| CheckReport {
                    name: outcome.check.name,
                    level: outcome.check.level,
                    violations: &outcome.violations,
                })
                .collect(),
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for outcome in &outcomes {
            if outcome.violations.is_empty() {
                println!("{}: ok", outcome.check.name);
            } else {
                for violation in &outcome.violations {
                    eprintln!(
                        "{}: {} (line {})",
                        violation.rule,
                        violation.path.display(),
                        violation.line
                    );
                }
            }
        }
    }

    if failed > 0 {
        bail!("{failed} check(s) failed");
    }
    Ok(())
}

/// Resolves `--only` or the cumulative `--level` selection.
fn select(args: &Args) -> Result<Vec<&'static Check>> {
    if let Some(name) = &args.only {
        return CHECKS
            .iter()
            .find(|check| check.name == name)
            .map(|check| vec![check])
            .ok_or_else(|| {
                let names = CHECKS
                    .iter()
                    .map(|check| check.name)
                    .collect::<Vec<_>>()
                    .join(", ");
                anyhow::anyhow!("unknown check `{name}`; available: {names}")
            });
    }
    Ok(CHECKS
        .iter()
        .filter(|check| check.level <= args.level)
        .collect())
}
