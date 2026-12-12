//! Pending `insta` snapshot guard: `*.snap.new` must never be committed.
//!
//! Accepting a snapshot is a human decision (`cargo insta accept` is forbidden
//! to agents), so a pending snapshot is a violation rather than something the
//! gate silently blesses. The check is a plain file walk, which keeps it in
//! L1 without compiling anything.

use std::path::Path;

use anyhow::Result;
use walkdir::WalkDir;

use super::Violation;

/// Directories skipped by the walk: build output and VCS internals never hold
/// snapshots that belong in the repository.
const SKIPPED: [&str; 2] = [".git", "target"];

/// Collects one violation per `*.snap.new` file under `root`.
///
/// Traversal errors and an unwalkable root are violations too: the gate must
/// say it could not prove the tree clean instead of passing silently.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();

    let entries = WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| !is_skipped(entry.file_name()));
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
                    rule: "pending-snapshot",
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

/// Whether the walk must not descend into this directory name.
fn is_skipped(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|name| SKIPPED.contains(&name))
}

/// Whether `path` is an unaccepted `insta` snapshot.
fn is_pending_snapshot(path: &Path) -> bool {
    path.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| name.ends_with(".snap.new"))
}
