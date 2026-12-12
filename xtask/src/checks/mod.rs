//! Checks run by `xtask verify`.
//!
//! Every check takes the repository root it must inspect, so the same code
//! works on the real tree and on a throwaway tree in tests. A check reports
//! [`Violation`]s instead of failing: only an unreadable check registry is an
//! error.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde::Serialize;

pub mod fmt;
pub mod taplo;
pub mod typos;

/// The gate level a check belongs to.
///
/// `verify --level l2` runs L1 and L2 checks because the ladder is cumulative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Seconds, no compilation: run before every commit.
    L1,
    /// Minutes: run before every push.
    L2,
    /// Heavy analysis: run in CI or on demand.
    L3,
}

/// One registered check.
#[derive(Debug, Clone, Copy)]
pub struct Check {
    /// Stable name used by `--list` and `--only`.
    pub name: &'static str,
    /// Gate level that owns the check.
    pub level: Level,
    /// The check itself, run against a repository root.
    pub run: fn(&Path) -> Result<Vec<Violation>>,
}

/// Every check, in the stable order used for listing and execution.
pub const CHECKS: &[Check] = &[
    Check {
        name: "fmt",
        level: Level::L1,
        run: fmt::check,
    },
    Check {
        name: "taplo",
        level: Level::L1,
        run: taplo::check,
    },
    Check {
        name: "typos",
        level: Level::L1,
        run: typos::check,
    },
];

/// A single problem found by a check.
///
/// `path` normally points at the offending file. When a check's external
/// command fails, the diagnostics themselves are what matters, so `path`
/// carries that text and `line` is zero.
#[derive(Debug, Clone, Serialize)]
pub struct Violation {
    /// File that violates the rule, or the command output when no file applies.
    pub path: PathBuf,
    /// One-based line, or zero when the violation is command-wide.
    pub line: u32,
    /// Name of the check that produced the violation.
    pub rule: &'static str,
}

/// Runs an external command in `root` and maps its outcome to violations.
///
/// A missing tool is a violation rather than an error: the gate must say that
/// it could not run instead of silently passing.
///
/// # Errors
///
/// Never fails today; the `Result` leaves room for checks that must abort the
/// whole run instead of reporting a violation.
pub fn run_tool(rule: &'static str, root: &Path, command: &mut Command) -> Result<Vec<Violation>> {
    let program = command.get_program().to_string_lossy().into_owned();
    match command.current_dir(root).output() {
        Ok(output) if output.status.success() => Ok(Vec::new()),
        Ok(output) => Ok(vec![Violation {
            path: PathBuf::from(command_output(&output)),
            line: 0,
            rule,
        }]),
        Err(error) => Ok(vec![Violation {
            path: PathBuf::from(format!("failed to run `{program}`: {error}")),
            line: 0,
            rule,
        }]),
    }
}

/// Combines the diagnostics of a failed command, stderr first.
///
/// Some tools write findings to stdout, so stdout must not be dropped when a
/// warning arrives on stderr.
fn command_output(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<&str> = [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        format!("command exited with {}", output.status)
    } else {
        parts.join("\n")
    }
}
