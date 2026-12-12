//! Feature policy: direct external dependencies must not enable `default`.
//!
//! `cargo-deny` cannot tell first-party defaults from transitive ones
//! (EmbarkStudios/cargo-deny#699), so the policy uses `cargo tree -e features`
//! and looks only at direct dependencies of workspace members.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use super::{Violation, command_output, supply_chain};

/// Reports direct external packages whose `default` feature is enabled.
///
/// `tree` is the output of `cargo tree -e features --workspace --depth 1`.
/// Workspace members (roots) and transitive packages are ignored; a package
/// listed in `allow_default` is exempt.
#[must_use]
pub fn parse(tree: &str, allow_default: &[&str]) -> Vec<Violation> {
    let roots = workspace_roots(tree);
    if roots.is_empty() {
        return vec![Violation {
            path: "could not find workspace roots in `cargo tree` output".into(),
            line: 0,
            rule: "features",
        }];
    }
    let mut violations = Vec::new();

    for line in tree.lines() {
        let Some(package_line) = direct_child(line) else {
            continue;
        };
        let Some(name) = package_line.split_whitespace().next() else {
            continue;
        };
        // A bare `feature "..."` line belongs to the workspace root above it.
        if name == "feature" || roots.contains(&name) {
            continue;
        }
        if package_line.contains("feature \"default\"") && !allow_default.contains(&name) {
            violations.push(Violation {
                path: name.into(),
                line: 0,
                rule: "external-default-features",
            });
        }
    }

    violations
}

/// Package names that appear as tree roots, i.e. workspace members.
fn workspace_roots(tree: &str) -> Vec<&str> {
    tree.lines()
        .filter(|line| !line.contains("├── ") && !line.contains("└── "))
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?;
            let version = parts.next()?;
            version.starts_with('v').then_some(name)
        })
        .collect()
}

/// Returns the text after the branch glyph when the line is a direct child of
/// a root. Deeper lines carry an indentation prefix and are ignored.
fn direct_child(line: &str) -> Option<&str> {
    let index = line.find("├── ").or_else(|| line.find("└── "))?;
    if !line[..index].is_empty() {
        return None;
    }
    line.get(index + "├── ".len()..)
}

/// Runs the real feature check against the workspace in `root`.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let config = match supply_chain::load(root) {
        Ok(config) => config,
        Err(error) => {
            return vec![Violation {
                path: error.into(),
                line: 0,
                rule: "features",
            }];
        }
    };
    let allow_default: Vec<&str> = config
        .features
        .allow_default
        .iter()
        .map(String::as_str)
        .collect();

    let mut command = Command::new("cargo");
    command.args([
        "tree",
        "-e",
        "features",
        "--workspace",
        "--depth",
        "1",
        "--locked",
        // `CARGO_TERM_COLOR=always` colors the branch glyphs even on a pipe,
        // which used to hide every violation. The parser stays text-based.
        "--color",
        "never",
    ]);
    match command.current_dir(root).output() {
        Ok(output) if output.status.success() => {
            parse(&String::from_utf8_lossy(&output.stdout), &allow_default)
        }
        Ok(output) => vec![Violation {
            path: command_output(&output).into(),
            line: 0,
            rule: "features",
        }],
        Err(error) => vec![Violation {
            path: format!("failed to run `cargo tree`: {error}").into(),
            line: 0,
            rule: "features",
        }],
    }
}

/// Registry adapter: findings are violations, not errors.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
