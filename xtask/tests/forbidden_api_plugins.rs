//! The forbidden-API scanner must reach `plugins/*/src`, not only `crates/*`.
//!
//! Plugins are geometry code (`design/42 §2.4`, `design/46 §3.4`), so a hash
//! map or a print in plugin source is a violation just like in `api`.

use std::path::Path;

use xtask::checks::forbidden_api;

/// Writes `contents` to `path`, creating the parent directories.
fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("fixture directory is writable");
    }
    std::fs::write(path, contents).expect("fixture file is writable");
}

/// Returns the violations whose path ends with `needle`.
fn violations_at<'a>(
    violations: &'a [xtask::checks::Violation],
    needle: &str,
) -> Vec<&'a xtask::checks::Violation> {
    violations
        .iter()
        .filter(|violation| violation.path.ends_with(needle))
        .collect()
}

#[test]
fn a_hash_map_in_a_plugin_is_a_violation() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    write(
        &directory.path().join("plugins/brush-pencil/src/lib.rs"),
        "pub type Cache = std::collections::HashMap<u32, u32>;\n",
    );

    let violations = forbidden_api::check(directory.path());
    let at_plugin = violations_at(&violations, "plugins/brush-pencil/src/lib.rs");
    assert_eq!(
        at_plugin.len(),
        1,
        "a hash map in a plugin must be reported: {violations:?}"
    );
    assert_eq!(at_plugin[0].rule, "forbidden_api");
    assert_eq!(at_plugin[0].line, 1);
}

#[test]
fn printing_in_a_plugin_is_a_violation() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    write(
        &directory.path().join("plugins/eraser/src/lib.rs"),
        "fn debug() { println!(\"stroke\"); }\n",
    );

    let violations = forbidden_api::check(directory.path());
    let at_plugin = violations_at(&violations, "plugins/eraser/src/lib.rs");
    assert_eq!(
        at_plugin.len(),
        1,
        "a print in a plugin must be reported: {violations:?}"
    );
    assert_eq!(at_plugin[0].line, 1);
}

#[test]
fn a_clean_plugin_passes() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    write(
        &directory.path().join("plugins/brush-pencil/src/lib.rs"),
        "pub fn width(size: f32) -> f32 { size }\n",
    );

    let violations = forbidden_api::check(directory.path());
    assert!(
        violations_at(&violations, "plugins/brush-pencil/src/lib.rs").is_empty(),
        "clean plugin code must pass: {violations:?}"
    );
}
