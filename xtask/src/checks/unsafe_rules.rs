//! Unsafe-code scanner: `unsafe` is allowed only inside `fastform-ffi`.
//!
//! The workspace lint denies `unsafe_code`; this check exists so a crate that
//! silences that lint cannot land unsafe code elsewhere. The FFI crate is the
//! single place where raw pointers cross the C boundary. The exemption is the
//! owning crate name, so a nested directory called `fastform-ffi` cannot hide
//! unsafe code.

use std::path::Path;

use anyhow::Result;

use super::Violation;
use super::walk::{
    contains_word, line_number, mask_code, rs_files, source_roots, violations_from_errors,
};

/// The only crate allowed to contain `unsafe`.
const FFI_CRATE: &str = "fastform-ffi";

/// Reports every `unsafe` token outside `fastform-ffi`.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    let (sources, errors) = source_roots(root);
    violations.extend(violations_from_errors("unsafe", errors));
    for source in sources {
        if source.crate_name.as_deref() == Some(FFI_CRATE) {
            continue;
        }
        let scan = rs_files(&source.dir);
        violations.extend(violations_from_errors("unsafe", scan.errors));
        for file in scan.files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                violations.push(Violation {
                    path: file,
                    line: 0,
                    rule: "unsafe",
                });
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                if contains_word(&mask_code(line), "unsafe") {
                    violations.push(Violation {
                        path: file.clone(),
                        line: line_number(index),
                        rule: "unsafe",
                    });
                }
            }
        }
    }
    violations
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
