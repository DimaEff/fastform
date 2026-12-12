//! Path-aware scanner for APIs that product code may not call.
//!
//! `clippy.toml` cannot express "outside `xtask`" or "in geometry crates", so
//! the rule lives here, where the path is known. `xtask` is tooling: printing
//! and spawning processes is its job.

use std::path::Path;

use anyhow::Result;

use super::Violation;
use super::walk::{contains_word, line_number, mask_code, rs_files};

/// Crates that must stay deterministic and allocation-free: no hash maps.
const GEOMETRY_CRATES: &[&str] = &[
    "fastform-math",
    "fastform-api",
    "fastform-core",
    "fastform-render",
];

/// Scans `<root>/crates/*/src` and reports the forbidden APIs it finds.
///
/// Only product crates are scanned; content under `xtask` is allowed to print
/// and to spawn processes by design.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let crates = root.join("crates");
    let Ok(entries) = std::fs::read_dir(&crates) else {
        return Vec::new();
    };
    let mut crate_dirs: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("src").is_dir())
        .collect();
    crate_dirs.sort();

    let mut violations = Vec::new();
    for crate_dir in crate_dirs {
        let crate_name = crate_dir
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or_default();
        let geometry = GEOMETRY_CRATES.contains(&crate_name);
        for file in rs_files(&crate_dir.join("src")) {
            let Ok(text) = std::fs::read_to_string(&file) else {
                violations.push(Violation {
                    path: file,
                    line: 0,
                    rule: "forbidden_api",
                });
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                let code = mask_code(line);
                let forbidden = contains_macro(&code, "println")
                    || contains_macro(&code, "eprintln")
                    || code.contains("std::process::Command")
                    || (code.contains("std::process::{") && contains_word(&code, "Command"))
                    || (geometry
                        && (contains_word(&code, "HashMap") || contains_word(&code, "HashSet")));
                if forbidden {
                    violations.push(Violation {
                        path: file.clone(),
                        line: line_number(index),
                        rule: "forbidden_api",
                    });
                }
            }
        }
    }
    violations
}

/// True when `code` calls the macro `name`, whether or not `!` is spaced.
fn contains_macro(code: &str, name: &str) -> bool {
    code.match_indices(name).any(|(index, _)| {
        let before = code[..index].chars().next_back();
        let after = code[index + name.len()..].trim_start();
        !before.is_some_and(is_identifier_char) && after.starts_with('!')
    })
}

/// Identifier characters, as Rust accepts them for the purposes of this gate.
fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
