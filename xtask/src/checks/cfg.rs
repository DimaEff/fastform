//! Target-conditional compilation scanner.
//!
//! Product crates must compile for every supported target. A `cfg(target_*)`
//! hides a path from the compiler on the targets that matter, so only the
//! platform crates that must branch on the target may use it.

use std::path::Path;

use anyhow::Result;

use super::Violation;
use super::walk::{line_number, mask_code, rs_files, source_roots, violations_from_errors};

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
///
/// Line-scoped scan: it covers `cfg(...)`, `cfg!(...)`, and `cfg_attr(...)` on
/// one line. A `#[cfg(...)]` wrapped over several lines is caught by the
/// ast-grep rule at L2, not here.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    let (sources, errors) = source_roots(root);
    violations.extend(violations_from_errors("cfg", errors));
    for source in sources {
        if source
            .crate_name
            .as_deref()
            .is_some_and(|name| ALLOWED_CRATES.contains(&name))
        {
            continue;
        }
        let scan = rs_files(&source.dir);
        violations.extend(violations_from_errors("cfg", scan.errors));
        for file in scan.files {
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
                let selects_by_target =
                    code.contains("cfg(") || code.contains("cfg!(") || code.contains("cfg_attr(");
                if selects_by_target && TARGET_MARKERS.iter().any(|marker| code.contains(marker)) {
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
