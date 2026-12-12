//! Target-conditional compilation scanner.
//!
//! Product crates must compile for every supported target. A `cfg(target_*)`
//! hides a path from the compiler on the targets that matter, so only the
//! platform crates that must branch on the target may use it.

use std::path::Path;

use anyhow::Result;

use super::Violation;
use super::walk::{line_number, mask_code, rs_files, source_roots};

/// Crates allowed to branch on the compilation target.
const ALLOWED_CRATES: &[&str] = &["fastform-ffi", "fastform-wasm", "fastform-store"];

/// `cfg` predicates that select code by platform rather than by feature.
const TARGET_MARKERS: &[&str] = &[
    "target_os",
    "target_arch",
    "target_feature",
    "target_pointer_width",
];

/// Reports target `cfg` use outside the platform crates.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    for source in source_roots(root) {
        if source
            .crate_name
            .as_deref()
            .is_some_and(|name| ALLOWED_CRATES.contains(&name))
        {
            continue;
        }
        for file in rs_files(&source.dir) {
            let Ok(text) = std::fs::read_to_string(&file) else {
                violations.push(Violation {
                    path: file,
                    line: 0,
                    rule: "cfg",
                });
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                let code = mask_code(line);
                if code.contains("cfg(")
                    && TARGET_MARKERS.iter().any(|marker| code.contains(marker))
                {
                    violations.push(Violation {
                        path: file.clone(),
                        line: line_number(index),
                        rule: "cfg",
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
