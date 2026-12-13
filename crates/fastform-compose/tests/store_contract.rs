//! The compose side of the two fixtures shared with the store
//! (`design/47 §9.3`, §9.6).
//!
//! Compose writes the lock and validates the manifest at its own boundary; the
//! store checks the same things independently. Both sides run the identical
//! TSV corpus, so a divergence fails a test instead of drifting silently.

use std::path::{Path, PathBuf};

use fastform_compose::{SafeRelPath as ComposeSafeRelPath, project_capabilities};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate lives under crates/")
        .to_path_buf()
}

/// Decodes the documented TSV escapes: `\\`, `\0`, `\t`, `\n`, `\r`.
fn unescape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('0') => out.push('\0'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') | None => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

fn read_safe_rel_path() -> Vec<(String, bool, String)> {
    let path = workspace_root().join("contracts/fixtures/store/safe_rel_path.tsv");
    let text = std::fs::read_to_string(&path).expect("shared fixture must be committed");
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.splitn(3, '\t');
        let input = unescape(fields.next().expect("input column"));
        let accept = fields.next().expect("accept column") == "1";
        let normalized = unescape(fields.next().expect("normalized column"));
        rows.push((input, accept, normalized));
    }
    assert!(!rows.is_empty(), "fixture has no vectors");
    rows
}

#[test]
fn safe_rel_path_vectors() {
    for (input, accept, normalized) in read_safe_rel_path() {
        let got = ComposeSafeRelPath::parse(&input);
        assert_eq!(got.is_ok(), accept, "input {input:?}");
        if let Ok(path) = got {
            assert_eq!(path.as_str(), normalized, "input {input:?}");
        }
    }
}

#[derive(Debug)]
struct ProjectionRow {
    name: String,
    toml: String,
    expected: Vec<String>,
    error: String,
}

fn read_capability_projection() -> Vec<ProjectionRow> {
    let path = workspace_root().join("contracts/fixtures/store/capability_projection.tsv");
    let text = std::fs::read_to_string(&path).expect("shared fixture must be committed");
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut columns = line.split('\t');
        let name = columns.next().expect("name column").to_owned();
        let toml = unescape(columns.next().expect("toml column"));
        let expected_text = columns.next().expect("expected column");
        let error = columns.next().unwrap_or("").to_owned();
        assert!(columns.next().is_none(), "{name}: extra column");

        let expected = if expected_text.is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(expected_text).expect("expected column is a JSON string array")
        };
        rows.push(ProjectionRow {
            name,
            toml,
            expected,
            error,
        });
    }
    assert!(!rows.is_empty(), "fixture has no vectors");
    rows
}

#[test]
fn capability_projection_vectors() {
    for row in read_capability_projection() {
        match project_capabilities(&row.toml) {
            Ok(projected) => {
                assert!(row.error.is_empty(), "{}: unexpected success", row.name);
                assert_eq!(projected, row.expected, "{}", row.name);
            }
            Err(error) => {
                assert_eq!(
                    format!("manifest_mismatch:{}", error.field),
                    row.error,
                    "{}",
                    row.name
                );
            }
        }
    }
}
