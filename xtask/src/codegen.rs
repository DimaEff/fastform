//! `xtask codegen`: generated files must match their source.
//!
//! M0 generates only `tasks/index.md`; M1 extends this command to the plugin
//! registry, schemas, and the C header. `--check` regenerates in memory and
//! compares bytes, so a hand edit fails L1.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::checks::Violation;
use crate::tasks;

/// Arguments of `xtask codegen`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Compare generated files with the working tree instead of writing them.
    #[arg(long)]
    check: bool,
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Runs `codegen --check`.
///
/// # Errors
///
/// Returns an error when `--check` is absent (M0 has no writer), when a
/// generated file differs, or when the task ledger cannot be parsed.
pub fn run(args: &Args) -> Result<()> {
    if !args.check {
        bail!("codegen: only `--check` is supported in M0");
    }
    let violations = check(&args.root)?;
    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("{}: {}", violation.rule, violation.path.display());
        }
        bail!(
            "codegen: {} generated file(s) out of date; run `xtask tasks index`",
            violations.len()
        );
    }
    println!("codegen: ok");
    Ok(())
}

/// Registry adapter: compares `<root>/tasks/index.md` with a fresh render.
///
/// A non-git fixture without a task directory has nothing to check. In a
/// repository the input must exist.
///
/// # Errors
///
/// Never fails; unreadable or stale input becomes a violation.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let dir = root.join("tasks");
    if !dir.is_dir() {
        return Ok(if root.join(".git").exists() {
            vec![violation(format!(
                "{}: task directory is missing",
                dir.display()
            ))]
        } else {
            Vec::new()
        });
    }
    let expected = match tasks::index_text(&dir) {
        Ok(expected) => expected,
        Err(error) => return Ok(vec![violation(error.to_string())]),
    };
    let path = dir.join(tasks::INDEX);
    match std::fs::read_to_string(&path) {
        Ok(actual) if actual == expected => Ok(Vec::new()),
        Ok(_) => Ok(vec![violation(path)]),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(vec![violation(path)]),
        Err(error) => Ok(vec![violation(format!(
            "failed to read {}: {error}",
            path.display()
        ))]),
    }
}

/// One codegen violation carrying a diagnostic in the path field.
fn violation(path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule: "codegen",
    }
}
