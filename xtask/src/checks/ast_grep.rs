//! ast-grep defense-in-depth scan.
//!
//! The authoritative `unsafe` and `cfg` scanners are plain text scanners. The
//! ast-grep rules in `.ast-grep/rules` parse the same two hazards with a real
//! syntax tree, so a construct the text scanners miss is still reported. This
//! check is L2 because it starts an external process. It also enforces the
//! Swift guard: sources under `apps/ios/Sources/**` must not build CBOR or
//! `ChangeSet`/`OrderKey` values (`design/48 §1.11`, `§7.3` item 12).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde::Deserialize;

use super::{Violation, command_output};

/// The Swift source tree checked by the `ChangeSet` guard.
const SWIFT_SOURCES_DIR: &str = "apps/ios/Sources";

/// Exact identifiers that must never appear in Swift code.
const FORBIDDEN_SWIFT_IDENTIFIERS: [&str; 4] = [
    "encode_change_set",
    "decode_change_set",
    "ChangeSet",
    "FieldPatch",
];

/// Identifiers that are forbidden only when followed by `::` (`Op::`,
/// `OrderKey::`); a longer identifier such as `EraseOp` is not a match.
const FORBIDDEN_SWIFT_COLON_ROOTS: [&str; 2] = ["Op", "OrderKey"];

/// Scans the repository with the rules from `<root>/.ast-grep` and the Swift
/// `ChangeSet` guard.
///
/// Findings are mapped to violations with the file and one-based line. Any
/// other failure — missing binary, bad config, unreadable output — is a
/// violation too, so the gate never passes silently.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let mut violations = check_ast_grep_tree(&root);
    violations.extend(check_swift_sources(&root));
    violations
}

/// Runs the external ast-grep rules over the Rust tree.
fn check_ast_grep_tree(root: &Path) -> Vec<Violation> {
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

    let output = match command.current_dir(root).output() {
        Ok(output) => output,
        Err(error) => {
            return vec![Violation {
                path: PathBuf::from(format!("failed to run `ast-grep`: {error}")),
                line: 0,
                rule: "ast_grep",
            }];
        }
    };

    match parse_findings(root, &output.stdout) {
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

/// Scans Swift sources for forbidden ChangeSet/OrderKey/CBOR symbols.
///
/// Comments and string literals are not compiled into document mutations and
/// are skipped by a small Swift tokenizer; longer identifiers such as
/// `ChangeSetProposal`, `Opacity` or `EraseOp` are not matches.
#[must_use]
pub fn check_swift_sources(root: &Path) -> Vec<Violation> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let sources = root.join(SWIFT_SOURCES_DIR);
    if !sources.is_dir() {
        return Vec::new();
    }
    let mut files = Vec::new();
    if let Err(error) = collect_swift_files(&sources, &mut files) {
        return vec![Violation {
            path: PathBuf::from(format!(
                "failed to read Swift sources {}: {error}",
                sources.display()
            )),
            line: 0,
            rule: "ast_grep",
        }];
    }
    files.sort();
    let mut violations = Vec::new();
    for file in files {
        match fs::read_to_string(&file) {
            Ok(text) => {
                for line in scan_swift_source(&text) {
                    violations.push(Violation {
                        path: file.clone(),
                        line,
                        rule: "ast_grep",
                    });
                }
            }
            Err(error) => violations.push(Violation {
                path: PathBuf::from(format!(
                    "failed to read Swift source {}: {error}",
                    file.display()
                )),
                line: 0,
                rule: "ast_grep",
            }),
        }
    }
    violations
}

/// Recursively collects `.swift` files under `directory`.
fn collect_swift_files(directory: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_swift_files(&path, out)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "swift")
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Returns the one-based lines of forbidden symbols in one Swift source.
fn scan_swift_source(source: &str) -> Vec<u32> {
    let bytes = source.as_bytes();
    let mut hits = Vec::new();
    let mut index = 0_usize;
    let mut line = 1_u32;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            line = line.saturating_add(1);
            index += 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() {
            if bytes[index + 1] == b'/' {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
                continue;
            }
            if bytes[index + 1] == b'*' {
                index = skip_block_comment(bytes, index + 2, &mut line);
                continue;
            }
        }
        if byte == b'#' {
            let mut hashes = 0_usize;
            while index + hashes < bytes.len() && bytes[index + hashes] == b'#' {
                hashes += 1;
            }
            if index + hashes < bytes.len() && bytes[index + hashes] == b'"' {
                index = skip_raw_string(bytes, index + hashes, hashes, &mut line);
                continue;
            }
        }
        if byte == b'"' {
            index = skip_string(bytes, index, &mut line);
            continue;
        }
        if byte == b'`' {
            let start = index + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'`' && bytes[end] != b'\n' {
                end += 1;
            }
            let token = &source[start..end];
            let forbidden_identifier = FORBIDDEN_SWIFT_IDENTIFIERS.contains(&token);
            let forbidden_colon = FORBIDDEN_SWIFT_COLON_ROOTS.contains(&token)
                && end + 2 < bytes.len()
                && bytes[end] == b'`'
                && bytes[end + 1] == b':'
                && bytes[end + 2] == b':';
            if forbidden_identifier || forbidden_colon {
                hits.push(line);
            }
            index = if end < bytes.len() && bytes[end] == b'`' {
                end + 1
            } else {
                end
            };
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            let mut end = index + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let token = &source[start..end];
            let forbidden_identifier = FORBIDDEN_SWIFT_IDENTIFIERS.contains(&token);
            let forbidden_colon = FORBIDDEN_SWIFT_COLON_ROOTS.contains(&token)
                && end + 1 < bytes.len()
                && bytes[end] == b':'
                && bytes[end + 1] == b':';
            if forbidden_identifier || forbidden_colon {
                hits.push(line);
            }
            index = end;
            continue;
        }
        index += 1;
    }
    hits
}

/// Skips a nested Swift block comment, counting newlines.
fn skip_block_comment(bytes: &[u8], mut index: usize, line: &mut u32) -> usize {
    let mut depth = 1_usize;
    while index < bytes.len() && depth > 0 {
        if bytes[index] == b'\n' {
            *line = line.saturating_add(1);
            index += 1;
        } else if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            depth += 1;
            index += 2;
        } else if bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/') {
            depth -= 1;
            index += 2;
        } else {
            index += 1;
        }
    }
    index
}

/// Skips a Swift string literal (single-line or triple-quoted), counting
/// newlines.
fn skip_string(bytes: &[u8], start: usize, line: &mut u32) -> usize {
    let triple = start + 2 < bytes.len() && bytes[start + 1] == b'"' && bytes[start + 2] == b'"';
    let mut index = if triple { start + 3 } else { start + 1 };
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            *line = line.saturating_add(1);
            index += 1;
            if !triple {
                return index;
            }
            escaped = false;
            continue;
        }
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if byte == b'\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if triple {
            if byte == b'"'
                && bytes.get(index + 1) == Some(&b'"')
                && bytes.get(index + 2) == Some(&b'"')
            {
                return index + 3;
            }
        } else if byte == b'"' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// Skips a Swift raw string literal with `hashes` leading `#` characters.
fn skip_raw_string(bytes: &[u8], quote: usize, hashes: usize, line: &mut u32) -> usize {
    let triple = quote + 2 < bytes.len() && bytes[quote + 1] == b'"' && bytes[quote + 2] == b'"';
    let mut index = quote + if triple { 3 } else { 1 };
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            *line = line.saturating_add(1);
            index += 1;
            continue;
        }
        let closing_quotes = if triple { 3 } else { 1 };
        if bytes[index] == b'"'
            && index + closing_quotes + hashes <= bytes.len()
            && bytes[index..index + closing_quotes]
                .iter()
                .all(|byte| *byte == b'"')
            && bytes[index + closing_quotes..index + closing_quotes + hashes]
                .iter()
                .all(|byte| *byte == b'#')
        {
            return index + closing_quotes + hashes;
        }
        index += 1;
    }
    index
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
