//! Agent document map: every repository path named in `AGENTS.md` must exist.
//!
//! `AGENTS.md` is a map, not a constitution (`design/42 §0`). A map that points
//! at a missing file silently teaches an agent the wrong repository, so L1
//! rejects it. Only inline code spans are inspected; fenced examples and links
//! are documentation, not claims about the tree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::Violation;

/// The agent document at the repository root.
const AGENTS: &str = "AGENTS.md";

/// Scans `<root>/AGENTS.md`.
///
/// A non-git fixture without `AGENTS.md` has nothing to check. A repository
/// without it is a violation.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let agents = root.join(AGENTS);
    if !agents.is_file() {
        return if root.join(".git").exists() {
            vec![violation(PathBuf::from(AGENTS))]
        } else {
            Vec::new()
        };
    }
    let Ok(text) = std::fs::read_to_string(&agents) else {
        return vec![violation(PathBuf::from(AGENTS))];
    };
    check_text(root, &text)
}

/// Registry adapter with the uniform check signature.
///
/// # Errors
///
/// Never fails; findings are violations.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Checks every inline code span outside fenced blocks.
fn check_text(root: &Path, text: &str) -> Vec<Violation> {
    let mut missing: BTreeMap<String, u32> = BTreeMap::new();
    let mut in_fence = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        for span in inline_code(line) {
            if is_path_like(root, span) && !root.join(span).exists() {
                missing.entry(span.to_owned()).or_insert(line_number(index));
            }
        }
    }
    missing
        .into_iter()
        .map(|(path, line)| Violation {
            path: PathBuf::from(path),
            line,
            rule: "agents",
        })
        .collect()
}

/// Code spans delimited by single backticks.
fn inline_code(line: &str) -> impl Iterator<Item = &str> {
    line.split('`')
        .enumerate()
        .filter(|(index, _)| index % 2 == 1)
        .map(|(_, span)| span.trim())
}

/// Whether a span claims to be a repository path.
///
/// Schemes (`https:`, `skill:`) and anchors (`#`) are references, not paths.
/// A span without `/` counts only when it names an entry at the repository
/// root; that keeps commands such as `mise run verify` out of the check.
fn is_path_like(root: &Path, span: &str) -> bool {
    !span.is_empty()
        && !span.contains('#')
        && !has_scheme(span)
        && (span.contains('/') || root.join(span).exists())
}

/// True when the text starts with a URI scheme.
fn has_scheme(span: &str) -> bool {
    span.find(':').is_some_and(|colon| {
        let scheme = &span[..colon];
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "+-.".contains(character))
    })
}

/// One-based line number.
fn line_number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

/// One violation against a path.
fn violation(path: PathBuf) -> Violation {
    Violation {
        path,
        line: 0,
        rule: "agents",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{has_scheme, is_path_like};

    #[test]
    fn schemes_are_not_paths() {
        assert!(has_scheme("https://example.com/a"));
        assert!(has_scheme("skill:foo/bar"));
        assert!(!has_scheme("design/44.md"));
        assert!(!is_path_like(Path::new("."), "https://example.com/a"));
    }

    #[test]
    fn commands_without_a_slash_are_not_paths() {
        assert!(!is_path_like(Path::new("."), "mise run verify"));
    }
}
