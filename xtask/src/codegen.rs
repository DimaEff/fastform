//! `xtask codegen`: generated files must match their source.
//!
//! M0 generated only `tasks/index.md`; M1 adds the JSON Schemas and their
//! registry. `--check` regenerates in memory and compares bytes, so a hand
//! edit fails L1. The command never writes: regeneration is an explicit
//! `fastform_compose::generate_all` call.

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
/// Returns an error when `--check` is absent (regeneration is an explicit
/// `generate_all` call, not a codegen mode), when a generated file differs,
/// or when the task ledger cannot be parsed.
pub fn run(args: &Args) -> Result<()> {
    if !args.check {
        bail!(
            "codegen: only `--check` is supported; regenerate with \
             `cargo run -p fastform-compose --example generate_schemas`"
        );
    }
    let violations = check(&args.root)?;
    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("{}: {}", violation.rule, violation.path.display());
        }
        bail!(
            "codegen: {} generated file(s) out of date; run `xtask tasks index` for the \
             task ledger or `cargo run -p fastform-compose --example generate_schemas` for \
             the schemas",
            violations.len()
        );
    }
    println!("codegen: ok");
    Ok(())
}

/// Registry adapter: compares every generated file with a fresh render.
///
/// A non-git fixture without a task directory or a `contracts/` tree has
/// nothing to check. In a repository the inputs must exist.
///
/// # Errors
///
/// Never fails; unreadable or stale input becomes a violation.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut violations = check_tasks(root);
    violations.extend(check_contracts(root));
    Ok(violations)
}

/// Compares `<root>/tasks/index.md` with a fresh render.
fn check_tasks(root: &Path) -> Vec<Violation> {
    let dir = root.join("tasks");
    if !dir.is_dir() {
        return if root.join(".git").exists() {
            vec![violation(format!(
                "{}: task directory is missing",
                dir.display()
            ))]
        } else {
            Vec::new()
        };
    }
    let expected = match tasks::index_text(&dir) {
        Ok(expected) => expected,
        Err(error) => return vec![violation(error.to_string())],
    };
    let path = dir.join(tasks::INDEX);
    match std::fs::read_to_string(&path) {
        Ok(actual) if actual == expected => Vec::new(),
        Ok(_) => vec![violation(path)],
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![violation(path)],
        Err(error) => vec![violation(format!(
            "failed to read {}: {error}",
            path.display()
        ))],
    }
}

/// Compares the generated JSON Schemas and their registry with a fresh render.
///
/// The schemas are rendered into memory by `fastform-compose`; this function
/// only reads the committed bytes, so `--check` never rewrites a file.
fn check_contracts(root: &Path) -> Vec<Violation> {
    let schema_dir = root.join(fastform_compose::SCHEMA_DIR);
    if !schema_dir.is_dir() && !root.join(".git").exists() {
        return Vec::new();
    }
    let files = match fastform_compose::generated_files(root) {
        Ok(files) => files,
        Err(error) => {
            return vec![violation(format!(
                "cannot read the handwritten CDDL oracles: {error}"
            ))];
        }
    };
    let mut violations = Vec::new();
    for (relative, expected) in files {
        let path = root.join(relative);
        match std::fs::read(&path) {
            Ok(actual) if actual == expected.as_bytes() => {}
            Ok(_) => violations.push(violation(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                violations.push(violation(path));
            }
            Err(error) => violations.push(violation(format!(
                "failed to read {}: {error}",
                path.display()
            ))),
        }
    }
    violations
}

/// One codegen violation carrying a diagnostic in the path field.
fn violation(path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule: "codegen",
    }
}
