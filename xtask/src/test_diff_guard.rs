//! `xtask test-diff-guard`: reviewed tests may not change silently.
//!
//! The guard compares the manifest in the working tree with the manifest at
//! `--base`. Deletions and modifications of entries present at the base fail
//! unless the head commit message contains `test-change`; new test files are
//! allowed once they are recorded in the current manifest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::checks::Violation;
use crate::git;
use crate::manifest::{self, MANIFEST_PATH, Manifest, is_commit_sha, sha256_file};

/// Base revision used by the L2 registry check.
pub const BASE_REVISION: &str = "main";

/// Arguments of `xtask test-diff-guard`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Revision whose manifest is the reviewed baseline.
    #[arg(long)]
    base: String,
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Runs the guard and prints its violations.
///
/// # Errors
///
/// Returns an error when the base manifest cannot be read or any violation is
/// found.
pub fn run(args: &Args) -> Result<()> {
    let violations = check(&args.root, &args.base);
    for violation in &violations {
        eprintln!(
            "{}: {} (line {})",
            violation.rule,
            violation.path.display(),
            violation.line
        );
    }
    if violations.is_empty() {
        println!("test-diff-guard: ok (base {})", args.base);
        return Ok(());
    }
    bail!("{} test-diff-guard violation(s)", violations.len())
}

/// Registry adapter for the L2 check against `main`.
///
/// # Errors
///
/// Never fails; findings are violations, including an unavailable base.
pub fn run_main(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root, BASE_REVISION))
}

/// Compares the current manifest and files with the manifest at `base`.
///
/// A base revision that does not resolve is a violation: the gate must fail
/// closed instead of silently skipping the comparison. A resolvable base that
/// predates the manifest file is the bootstrap baseline: there is nothing to
/// compare against yet, so recording is not required for that comparison
/// (controller ruling 5 keeps M0's manifest empty).
#[must_use]
pub fn check(root: &Path, base: &str) -> Vec<Violation> {
    let mut violations = Vec::new();

    let base_sha = match git::text(
        root,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    ) {
        Ok(sha) if is_commit_sha(&sha) => sha,
        _ => {
            return vec![violation(
                "test-diff-guard",
                format!("base revision `{base}` is unavailable"),
            )];
        }
    };

    let (base_manifest, bootstrap) =
        match git::output(root, &["show", &format!("{base_sha}:{MANIFEST_PATH}")]) {
            Ok(output) if output.status.success() => {
                match toml::from_str::<Manifest>(&String::from_utf8_lossy(&output.stdout)) {
                    Ok(manifest) => (manifest, false),
                    Err(error) => {
                        return vec![violation(
                            "test-manifest-base",
                            format!("failed to parse {MANIFEST_PATH} at {base}: {error}"),
                        )];
                    }
                }
            }
            Ok(_) => (Manifest::empty(), true),
            Err(error) => {
                return vec![violation("test-diff-guard", error.to_string())];
            }
        };

    let current = match Manifest::load(root) {
        Ok(manifest) => manifest,
        Err(error) => {
            return vec![violation(
                "test-manifest-current",
                format!("failed to read the current manifest: {error}"),
            )];
        }
    };
    let discovered = match manifest::discover(root) {
        Ok(discovered) => discovered,
        Err(error) => {
            return vec![violation("test-diff-guard", error.to_string())];
        }
    };
    let test_change = match git::text(root, &["log", "-1", "--format=%B"]) {
        Ok(message) => message.contains("test-change"),
        Err(error) => {
            return vec![violation("test-diff-guard", error.to_string())];
        }
    };

    violations.extend(changed_entries(root, &base_manifest, &current, test_change));
    violations.extend(new_tests(
        root,
        &base_sha,
        &base_manifest,
        &current,
        &discovered,
        bootstrap,
    ));
    violations
}

/// Checks entries that existed at the base revision.
fn changed_entries(
    root: &Path,
    base: &Manifest,
    current: &Manifest,
    test_change: bool,
) -> Vec<Violation> {
    let mut violations = Vec::new();
    for reviewed in &base.tests {
        let path = &reviewed.path;
        let Some(recorded) = current.tests.iter().find(|entry| &entry.path == path) else {
            if !test_change {
                violations.push(violation(
                    "test-deleted",
                    format!("{path}: removed from the manifest"),
                ));
            }
            continue;
        };
        let file = root.join(path);
        if !file.is_file() {
            if !test_change {
                violations.push(violation(
                    "test-deleted",
                    format!("{path}: file was deleted"),
                ));
            }
            continue;
        }
        let actual = match sha256_file(&file) {
            Ok(actual) => actual,
            Err(error) => {
                violations.push(violation("test-diff-guard", error.to_string()));
                continue;
            }
        };
        if (actual != reviewed.sha256 || recorded.sha256 != reviewed.sha256) && !test_change {
            violations.push(violation(
                "test-modified",
                format!("{path}: reviewed test changed; use a `test-change` commit"),
            ));
        }
    }
    violations
}

/// New test files must be recorded with their current hash.
///
/// A file that already existed at the base revision is a legacy test if the
/// base manifest did not cover it: M0 does not invent red evidence for tests
/// written before the mechanism. Only a file genuinely added since a base
/// that has a manifest must be recorded.
fn new_tests(
    root: &Path,
    base_sha: &str,
    base: &Manifest,
    current: &Manifest,
    discovered: &BTreeMap<String, manifest::Kind>,
    bootstrap: bool,
) -> Vec<Violation> {
    let mut violations = Vec::new();
    let base_files = if bootstrap {
        BTreeSet::new()
    } else {
        match git::text(
            root,
            &["ls-tree", "-r", "--name-only", base_sha, "--", "crates"],
        ) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) => {
                violations.push(violation("test-diff-guard", error.to_string()));
                return violations;
            }
        }
    };

    for path in discovered.keys() {
        if base.tests.iter().any(|entry| &entry.path == path) {
            continue;
        }
        let Some(recorded) = current.tests.iter().find(|entry| &entry.path == path) else {
            if !bootstrap && !base_files.contains(path) {
                violations.push(violation(
                    "test-unrecorded",
                    format!("{path}: new test is missing from the current manifest"),
                ));
            }
            continue;
        };
        match sha256_file(&root.join(path)) {
            Ok(actual) if actual != recorded.sha256 => violations.push(violation(
                "test-manifest-drift",
                format!("{path}: manifest hash does not match the file"),
            )),
            Ok(_) => {}
            Err(error) => violations.push(violation("test-diff-guard", error.to_string())),
        }
    }

    for recorded in &current.tests {
        if discovered.contains_key(&recorded.path) {
            continue;
        }
        if base.tests.iter().any(|entry| entry.path == recorded.path) {
            // Already reported as a deletion above.
            continue;
        }
        violations.push(violation(
            "test-stale",
            format!(
                "{}: manifest entry is not a current test file",
                recorded.path
            ),
        ));
    }

    violations
}

/// Violation with no source line.
fn violation(rule: &'static str, path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule,
    }
}
