//! ast-grep defense-in-depth scan.
//!
//! The authoritative `unsafe` and `cfg` scanners are plain text scanners. The
//! ast-grep rules in `.ast-grep/rules` parse the same two hazards with a real
//! syntax tree, so a construct the text scanners miss is still reported. This
//! check is L2 because it starts an external process.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde::Deserialize;

use super::{Violation, command_output};

/// Scans the repository with the rules from `<root>/.ast-grep`.
///
/// Findings are mapped to violations with the file and one-based line. Any
/// other failure — missing binary, bad config, unreadable output — is a
/// violation too, so the gate never passes silently.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let config = root.join(".ast-grep").join("sgconfig.yml");
    if !config.is_file() {
        return vec![Violation {
            path: config,
            line: 0,
            rule: "ast_grep",
        }];
    }

    let mut command = Command::new("ast-grep");
    command
        .arg("scan")
        .arg("--config")
        .arg(&config)
        .arg("--json=compact");
    if root.join("crates").is_dir() {
        command.arg("crates");
    } else {
        command.arg(".");
    }

    let output = match command.current_dir(&root).output() {
        Ok(output) => output,
        Err(error) => {
            return vec![Violation {
                path: PathBuf::from(format!("failed to run `ast-grep`: {error}")),
                line: 0,
                rule: "ast_grep",
            }];
        }
    };

    match parse_findings(&root, &output.stdout) {
        Some(found) => {
            if output.status.success() || !found.is_empty() {
                found
            } else {
                vec![Violation {
                    path: PathBuf::from(command_output(&output)),
                    line: 0,
                    rule: "ast_grep",
                }]
            }
        }
        // Exit 0 with output we cannot read is not proof of a clean tree.
        None => vec![Violation {
            path: PathBuf::from(if output.status.success() {
                format!(
                    "could not parse ast-grep output: {}",
                    String::from_utf8_lossy(&output.stdout).trim()
                )
            } else {
                command_output(&output)
            }),
            line: 0,
            rule: "ast_grep",
        }],
    }
}

/// One match in ast-grep's compact JSON output.
#[derive(Debug, Deserialize)]
struct Finding {
    file: String,
    range: MatchRange,
}

/// Source range of a match; only the start line is needed.
#[derive(Debug, Deserialize)]
struct MatchRange {
    start: Position,
}

/// Zero-based start position of a match.
#[derive(Debug, Deserialize)]
struct Position {
    line: u32,
}

/// Parses ast-grep output; `None` means the output is not the expected JSON
/// and the caller must treat the run as failed.
fn parse_findings(root: &Path, stdout: &[u8]) -> Option<Vec<Violation>> {
    let findings = serde_json::from_slice::<Vec<Finding>>(stdout).ok()?;
    Some(
        findings
            .into_iter()
            .map(|finding| Violation {
                path: root.join(finding.file),
                line: finding.range.start.line.saturating_add(1),
                rule: "ast_grep",
            })
            .collect(),
    )
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
