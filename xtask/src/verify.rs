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
    if args.list {
        if args.json {
            bail!("`--list` and `--json` cannot be combined");
        }
        for check in listed_checks(CHECKS, args.only.as_deref())? {
            println!("{}", check.name);
        }
        return Ok(());
    }

    let selected = selected_checks(CHECKS, args.only.as_deref(), args.level)?;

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

/// Checks shown by `--list`: every registered check, narrowed only by `--only`.
///
/// Listing deliberately ignores `--level`, so a check above the current level
/// is still discoverable.
fn listed_checks<'a>(checks: &'a [Check], only: Option<&str>) -> Result<Vec<&'a Check>> {
    match only {
        Some(name) => find_check(checks, name).map(|check| vec![check]),
        None => Ok(checks.iter().collect()),
    }
}

/// Checks to execute: `--only` wins, otherwise levels up to `level` run.
fn selected_checks<'a>(
    checks: &'a [Check],
    only: Option<&str>,
    level: Level,
) -> Result<Vec<&'a Check>> {
    match only {
        Some(name) => find_check(checks, name).map(|check| vec![check]),
        None => Ok(checks.iter().filter(|check| check.level <= level).collect()),
    }
}

/// Looks a check up by name, listing the available names on failure.
fn find_check<'a>(checks: &'a [Check], name: &str) -> Result<&'a Check> {
    checks
        .iter()
        .find(|check| check.name == name)
        .ok_or_else(|| {
            let names = checks
                .iter()
                .map(|check| check.name)
                .collect::<Vec<_>>()
                .join(", ");
            anyhow::anyhow!("unknown check `{name}`; available: {names}")
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Level, listed_checks, selected_checks};
    use crate::checks::{Check, Violation};

    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature must match `Check::run`"
    )]
    fn no_violations(_root: &Path) -> anyhow::Result<Vec<Violation>> {
        Ok(Vec::new())
    }

    static TEST_CHECKS: [Check; 3] = [
        Check {
            name: "one",
            level: Level::L1,
            run: no_violations,
        },
        Check {
            name: "two",
            level: Level::L2,
            run: no_violations,
        },
        Check {
            name: "three",
            level: Level::L3,
            run: no_violations,
        },
    ];

    fn names(checks: Vec<&Check>) -> Vec<&'static str> {
        checks.into_iter().map(|check| check.name).collect()
    }

    #[test]
    fn level_selection_is_cumulative() {
        assert_eq!(
            names(selected_checks(&TEST_CHECKS, None, Level::L1).unwrap()),
            ["one"]
        );
        assert_eq!(
            names(selected_checks(&TEST_CHECKS, None, Level::L2).unwrap()),
            ["one", "two"]
        );
        assert_eq!(
            names(selected_checks(&TEST_CHECKS, None, Level::L3).unwrap()),
            ["one", "two", "three"]
        );
    }

    #[test]
    fn only_selects_one_check() {
        assert_eq!(
            names(selected_checks(&TEST_CHECKS, Some("two"), Level::L1).unwrap()),
            ["two"]
        );
    }

    #[test]
    fn listing_ignores_level() {
        assert_eq!(
            names(listed_checks(&TEST_CHECKS, None).unwrap()),
            ["one", "two", "three"]
        );
    }

    #[test]
    fn listing_honors_only_and_rejects_unknown() {
        assert_eq!(
            names(listed_checks(&TEST_CHECKS, Some("two")).unwrap()),
            ["two"]
        );
        assert!(listed_checks(&TEST_CHECKS, Some("nope")).is_err());
    }
}
