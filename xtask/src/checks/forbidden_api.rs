//! Path-aware scanner for APIs that product code may not call.
//!
//! `clippy.toml` cannot express "outside `xtask`" or "in geometry crates", so
//! the rule lives here, where the path is known. `xtask` is tooling: printing
//! and spawning processes is its job.

use std::path::Path;

use anyhow::Result;

use super::Violation;
use super::walk::{
    contains_word, directory_exists, is_directory, line_number, mask_code, rs_files,
    violations_from_errors,
};

/// Crates that must stay deterministic and allocation-free: no hash maps.
///
/// Only crates that exist today are listed; a future crate is added when its
/// no-allocation rule is confirmed, not pre-emptively.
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
    match directory_exists(&crates) {
        Ok(true) => {}
        Ok(false) => return Vec::new(),
        Err(error) => return violations_from_errors("forbidden_api", vec![error]),
    }
    let entries = match std::fs::read_dir(&crates) {
        Ok(entries) => entries,
        Err(error) => {
            return violations_from_errors(
                "forbidden_api",
                vec![format!("failed to read {}: {error}", crates.display())],
            );
        }
    };

    let mut violations = Vec::new();
    let mut crate_dirs = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                // Ignore stray files inside `crates/` such as `.DS_Store`.
                if is_directory(&path) {
                    crate_dirs.push(path);
                }
            }
            Err(error) => violations.extend(violations_from_errors(
                "forbidden_api",
                vec![format!("failed to read {}: {error}", crates.display())],
            )),
        }
    }
    crate_dirs.sort();

    for crate_dir in crate_dirs {
        let src = crate_dir.join("src");
        match directory_exists(&src) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) => {
                violations.extend(violations_from_errors("forbidden_api", vec![error]));
                continue;
            }
        }
        let crate_name = crate_dir
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or_default();
        let geometry = GEOMETRY_CRATES.contains(&crate_name);
        let scan = rs_files(&src);
        violations.extend(violations_from_errors("forbidden_api", scan.errors));
        for file in scan.files {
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
