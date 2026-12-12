//! `insta` gate: the `INSTA_UPDATE` default, pending snapshots, and staged
//! accepted snapshots.
//!
//! Three rules keep snapshots reviewable:
//!
//! - `<root>/.cargo/config.toml` must pin `[env] INSTA_UPDATE = { value = "no",
//!   force = false }`, so `cargo test` and `cargo nextest` cannot rewrite a
//!   snapshot by default. `force = false` keeps an explicit human override
//!   possible.
//! - Pending files (`*.snap.new`, `.pending-snap`) are always violations.
//! - In a git checkout, a staged `.snap` requires `SNAPSHOT_BLESS=human`.
//!
//! The walk detects pending snapshots; it cannot undo an already accepted one.
//! Once `cargo insta accept` (or `INSTA_UPDATE=always`) rewrites a `.snap`,
//! the file looks ordinary. The staged rule is the detector: the snapshot only
//! enters the branch through a commit, and that commit must carry the human
//! blessing. Rewriting the committed file later is a diff the guard sees like
//! any other accepted-snapshot change.
//!
//! The check is a plain file walk plus two git queries, which keeps it in L1
//! without compiling anything.

use std::path::{Path, PathBuf};

use anyhow::Result;
use walkdir::WalkDir;

use super::Violation;
use crate::git;

/// Top-level directories skipped by the walk: build output and VCS internals
/// never hold snapshots that belong in the repository.
const SKIPPED: [&str; 2] = [".git", "target"];

/// File suffixes that mean "not accepted by a human yet".
///
/// `insta` writes pending file snapshots as `*.snap.new` and inline snapshots
/// as `.pending-snap`.
const PENDING_SUFFIXES: [&str; 2] = [".snap.new", ".pending-snap"];

/// Environment variable a human exports to bless a staged snapshot.
const BLESS_VARIABLE: &str = "SNAPSHOT_BLESS";

/// The value [`BLESS_VARIABLE`] must have for the staged rule to pass.
const BLESS_VALUE: &str = "human";

/// Collects every snapshot violation under `root`.
///
/// The staged rule reads [`BLESS_VARIABLE`] from the process environment. Tests
/// inject the value through [`check_with_bless`] or a child process instead of
/// mutating the test process environment.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let bless = std::env::var(BLESS_VARIABLE).ok();
    check_with_bless(root, bless.as_deref())
}

/// [`check`] with an explicit blessing value.
#[must_use]
pub fn check_with_bless(root: &Path, bless: Option<&str>) -> Vec<Violation> {
    let mut violations = Vec::new();
    if root.is_dir()
        && let Some(violation) = config_violation(root)
    {
        violations.push(violation);
    }
    violations.extend(pending_violations(root));
    if root.is_dir() {
        violations.extend(staged_violations(root, bless));
    }
    violations.sort_by(|left, right| left.path.cmp(&right.path));
    violations
}

/// Registry adapter: findings are violations, not errors.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Requires the pinned `INSTA_UPDATE` default, fail closed on any deviation.
fn config_violation(root: &Path) -> Option<Violation> {
    let path = root.join(".cargo/config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            return Some(violation(
                "insta-config",
                format!("{}: {error}", path.display()),
            ));
        }
    };
    let document: toml::Value = match toml::from_str(&text) {
        Ok(document) => document,
        Err(error) => {
            return Some(violation(
                "insta-config",
                format!("{}: {error}", path.display()),
            ));
        }
    };
    let table = document
        .get("env")
        .and_then(toml::Value::as_table)
        .and_then(|env| env.get("INSTA_UPDATE"))
        .and_then(toml::Value::as_table);
    let Some(table) = table else {
        return Some(violation(
            "insta-config",
            format!(
                "{}: [env] INSTA_UPDATE must be `{{ value = \"no\", force = false }}`",
                path.display()
            ),
        ));
    };
    let value_ok = table.get("value").and_then(toml::Value::as_str) == Some("no");
    let force_ok = matches!(table.get("force"), Some(toml::Value::Boolean(false)));
    if value_ok && force_ok {
        return None;
    }
    Some(violation(
        "insta-config",
        format!(
            "{}: [env] INSTA_UPDATE must be `{{ value = \"no\", force = false }}`",
            path.display()
        ),
    ))
}

/// One violation per pending snapshot file under `root`.
///
/// Traversal errors and an unwalkable root are violations too, with the
/// distinct `insta-walk` rule: the gate must say it could not prove the tree
/// clean instead of passing silently. Symlinked directories are followed, so a
/// snapshot reachable only through a link is still found.
fn pending_violations(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();

    let entries = WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| !is_skipped(entry));
    for entry in entries {
        match entry {
            Ok(entry) => {
                if entry.file_type().is_file() && is_pending_snapshot(entry.path()) {
                    violations.push(violation("pending-snapshot", entry.into_path()));
                }
            }
            Err(error) => {
                let path = error
                    .path()
                    .map_or_else(|| root.to_path_buf(), Path::to_path_buf);
                violations.push(violation(
                    "insta-walk",
                    format!("failed to walk {}: {error}", path.display()),
                ));
            }
        }
    }

    violations
}

/// Rejects a staged `.snap` unless a human exported [`BLESS_VARIABLE`].
///
/// The rule only applies inside a git checkout; a plain directory has no index
/// to inspect. A git failure is a violation, not a skip.
fn staged_violations(root: &Path, bless: Option<&str>) -> Vec<Violation> {
    let probe = match git::output(root, &["rev-parse", "--git-dir"]) {
        Ok(probe) => probe,
        Err(error) => return vec![violation("insta-git", error.to_string())],
    };
    if !probe.status.success() {
        return Vec::new();
    }
    let listing = match git::text(
        root,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=ACMR",
            "-z",
        ],
    ) {
        Ok(listing) => listing,
        Err(error) => return vec![violation("insta-git", error.to_string())],
    };
    if bless == Some(BLESS_VALUE) {
        return Vec::new();
    }
    listing
        .split('\0')
        .filter(|path| {
            Path::new(path)
                .extension()
                .is_some_and(|extension| extension == "snap")
        })
        .map(|path| violation("snapshot-accept", path))
        .collect()
}

/// Whether this directory entry is a skipped top-level directory.
///
/// Only root-relative depth 1 is pruned. A root that is itself named `target`
/// or `.git` must still be scanned (tests pass such a root explicitly), and a
/// nested directory with one of those names is an ordinary source directory.
fn is_skipped(entry: &walkdir::DirEntry) -> bool {
    entry.depth() == 1
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| SKIPPED.contains(&name))
}

/// Whether `path` is a snapshot a human has not accepted yet.
fn is_pending_snapshot(path: &Path) -> bool {
    path.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| PENDING_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)))
}

/// Violation with no source line.
fn violation(rule: &'static str, path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule,
    }
}
