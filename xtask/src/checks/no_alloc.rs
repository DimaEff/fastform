//! Allocation-free scanner for `fastform-math`.
//!
//! Geometry runs on the bare target, where neither `std` nor an allocator is
//! available. `fastform-math` must therefore avoid `alloc`, `Vec`, `String`,
//! and `Box`. Other crates are not subject to this rule.

use std::path::Path;

use anyhow::Result;

use super::Violation;
use super::walk::{
    contains_word, directory_exists, line_number, mask_code, rs_files, violations_from_errors,
};

/// The crate that must stay allocation-free.
const ALLOC_FREE_CRATE: &str = "fastform-math";

/// Allocation machinery that has no place in the math crate.
const FORBIDDEN_TOKENS: &[&str] = &["Vec", "String", "Box"];

/// Reports allocation use inside `crates/fastform-math/src`.
///
/// A missing crate is an empty result (the repo may not have it yet). A crate
/// that exists without a readable `src` fails closed.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let crates = root.join("crates");
    match directory_exists(&crates) {
        Ok(true) => {}
        Ok(false) => return Vec::new(),
        Err(error) => return violations_from_errors("no_alloc", vec![error]),
    }
    let crate_dir = crates.join(ALLOC_FREE_CRATE);
    match directory_exists(&crate_dir) {
        Ok(true) => {}
        Ok(false) => return Vec::new(),
        Err(error) => return violations_from_errors("no_alloc", vec![error]),
    }
    let src = crate_dir.join("src");
    match directory_exists(&src) {
        Ok(true) => {}
        Ok(false) => {
            return vec![Violation {
                path: src,
                line: 0,
                rule: "no_alloc",
            }];
        }
        Err(error) => return violations_from_errors("no_alloc", vec![error]),
    }

    let mut violations = Vec::new();
    let scan = rs_files(&src);
    violations.extend(violations_from_errors("no_alloc", scan.errors));
    for file in scan.files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            violations.push(Violation {
                path: file,
                line: 0,
                rule: "no_alloc",
            });
            continue;
        };
        for (index, line) in text.lines().enumerate() {
            let code = mask_code(line);
            if uses_alloc(&code) {
                violations.push(Violation {
                    path: file.clone(),
                    line: line_number(index),
                    rule: "no_alloc",
                });
            }
        }
    }
    violations
}

/// True when masked code mentions allocation machinery.
fn uses_alloc(code: &str) -> bool {
    code.contains("extern crate alloc")
        || code.contains("alloc::")
        || FORBIDDEN_TOKENS
            .iter()
            .any(|token| contains_word(code, token))
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
