//! Pending `insta` snapshot guard: `*.snap.new` and `.pending-snap` must never
//! be committed.
//!
//! This walk *detects* pending snapshots; it does not by itself stop a test run
//! from rewriting or accepting one. The other half is the environment default
//! `INSTA_UPDATE=no` from `.cargo/config.toml`, which `cargo test` and
//! `cargo nextest` both inherit because nextest launches the same test
//! binaries through Cargo. An explicit `INSTA_UPDATE=always` or
//! `cargo insta accept` is still a human decision: the guard then reports the
//! pending file, but it cannot undo an already accepted snapshot.
//!
//! The check is a plain file walk, which keeps it in L1 without compiling
//! anything.

use std::path::Path;

use anyhow::Result;
use walkdir::WalkDir;

use super::Violation;

/// Top-level directories skipped by the walk: build output and VCS internals
/// never hold snapshots that belong in the repository.
const SKIPPED: [&str; 2] = [".git", "target"];

/// File suffixes that mean "not accepted by a human yet".
///
/// `insta` writes pending file snapshots as `*.snap.new` and inline snapshots
/// as `.pending-snap`.
const PENDING_SUFFIXES: [&str; 2] = [".snap.new", ".pending-snap"];

/// Collects one violation per pending snapshot file under `root`.
///
/// Traversal errors and an unwalkable root are violations too, with the
/// distinct `insta-walk` rule: the gate must say it could not prove the tree
/// clean instead of passing silently. Symlinked directories are followed, so a
/// snapshot reachable only through a link is still found.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();

    let entries = WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| !is_skipped(entry));
    for entry in entries {
        match entry {
            Ok(entry) => {
                if entry.file_type().is_file() && is_pending_snapshot(entry.path()) {
                    violations.push(Violation {
                        path: entry.into_path(),
                        line: 0,
                        rule: "pending-snapshot",
                    });
                }
            }
            Err(error) => {
                let path = error
                    .path()
                    .map_or_else(|| root.to_path_buf(), Path::to_path_buf);
                violations.push(Violation {
                    path: format!("failed to walk {}: {error}", path.display()).into(),
                    line: 0,
                    rule: "insta-walk",
                });
            }
        }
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
