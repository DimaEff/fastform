//! M5 WIT ↔ Rust contract checks (`design/50 §5.4`).
//!
//! The WIT package is the schema of the plugin contracts; these tests pin the
//! shared `tool-error`, the eraser pixel surface, the selection error use and
//! the M5 package version against the Rust types and the repository files.

use std::fs;
use std::path::{Path, PathBuf};

use fastform_api::ToolError;

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root resolves")
}

fn wit_dir() -> PathBuf {
    repository_root().join("contracts/wit")
}

fn read_wit(name: &str) -> String {
    fs::read_to_string(wit_dir().join(name)).unwrap_or_else(|error| panic!("read {name}: {error}"))
}

fn all_wit_files() -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = fs::read_dir(wit_dir())
        .expect("contracts/wit is readable")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "wit"))
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("utf-8 file name")
                .to_owned();
            let text = fs::read_to_string(&path).expect("wit file reads");
            (name, text)
        })
        .collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

/// Strips `//` and `/* */` comments while keeping newlines.
fn strip_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0_usize;
    let mut in_block = false;
    while index < bytes.len() {
        if in_block {
            if index + 1 < bytes.len() && bytes[index] == b'*' && bytes[index + 1] == b'/' {
                in_block = false;
                index += 2;
            } else {
                if bytes[index] == b'\n' {
                    output.push(b'\n');
                }
                index += 1;
            }
        } else if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
        } else if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'*' {
            in_block = true;
            index += 2;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

/// Removes all whitespace (comments must already be stripped).
fn squash(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// Returns the braced body of `header` in comment-stripped WIT text.
fn body_of(text: &str, header: &str) -> Option<String> {
    let start = text.find(header)?;
    let open = text[start + header.len()..].find('{')? + start + header.len();
    let mut depth = 0_usize;
    for (offset, character) in text[open..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(text[open + 1..open + offset].to_owned());
                }
            }
            _ => {}
        }
    }
    None
}

fn tool_error_wit_names() -> Vec<String> {
    let document = strip_comments(&read_wit("document.wit"));
    let types = body_of(&document, "interface types").expect("document.wit has interface types");
    let body = body_of(&types, "variant tool-error").expect("types has variant tool-error");
    body.split(',')
        .map(str::trim)
        .filter(|case| !case.is_empty())
        .map(str::to_owned)
        .collect()
}

fn rust_tool_error_name(error: ToolError) -> &'static str {
    match error {
        ToolError::InvalidArgument => "invalid-argument",
        ToolError::LimitExceeded => "limit-exceeded",
        ToolError::Unsupported => "unsupported",
        ToolError::Internal => "internal",
    }
}

#[test]
fn tool_error_wit_matches_rust_contract() {
    let expected: Vec<&str> = [
        ToolError::InvalidArgument,
        ToolError::LimitExceeded,
        ToolError::Unsupported,
        ToolError::Internal,
    ]
    .into_iter()
    .map(rust_tool_error_name)
    .collect();
    let names = tool_error_wit_names();
    assert_eq!(names, expected, "tool-error variants match Rust ToolError");
    assert!(
        names.iter().all(|name| !name.contains('(')),
        "tool-error has no payloads"
    );
    let document = strip_comments(&read_wit("document.wit"));
    assert_eq!(
        document.matches("variant tool-error").count(),
        1,
        "the shared error is declared once, in interface types"
    );
    let outside_types = document.replace(
        &body_of(&document, "interface types").expect("types body"),
        "",
    );
    assert!(
        !outside_types.contains("variant tool-error"),
        "tool-error is declared only in types"
    );
    for (name, text) in all_wit_files() {
        if name == "document.wit" {
            continue;
        }
        let cleaned = strip_comments(&text);
        assert!(
            !cleaned.contains("variant tool-error"),
            "{name} must not redeclare tool-error"
        );
    }
    for name in ["selection.wit", "eraser.wit"] {
        let cleaned = strip_comments(&read_wit(name));
        let imports = body_of(
            &cleaned,
            &format!("interface {}", name.trim_end_matches(".wit")),
        )
        .expect("interface body");
        let use_line = imports
            .split(';')
            .find(|statement| statement.contains("use types"))
            .unwrap_or_else(|| panic!("{name} imports from types"));
        assert!(
            use_line.contains("tool-error"),
            "{name} imports the shared tool-error"
        );
    }
}

#[test]
fn eraser_wit_matches_rust_contract() {
    let cleaned = strip_comments(&read_wit("eraser.wit"));
    let squashed = squash(&cleaned);
    for needle in [
        "package fastform:api@1.1.0;",
        "usetypes.{obj-id,sample,tool-error};",
        "usedocument.{document-view};",
        "recordhit{id:obj-id,}",
        "recordcut{t:f32,}",
        "recordrange{start:u32,end:u32,}",
        "supports-pixel:func(mode:erase-mode)->bool",
        "plan-pixel:func(doc:borrow<document-view>,hits:list<hit>,path:list<sample>,mode:erase-mode,radius:f32)->result<edit-plan,tool-error>",
        "plan:func(hits:list<hit>,mode:erase-mode)->edit-plan",
    ] {
        assert!(
            squashed.contains(&squash(needle)),
            "eraser.wit is missing `{needle}`"
        );
    }
    let hit = body_of(&cleaned, "record hit").expect("record hit");
    assert!(!hit.contains("distance"), "hit no longer carries distance");
    let mode = body_of(&cleaned, "variant erase-mode").expect("variant erase-mode");
    for variant in ["delete", "split", "mask(f32)", "object"] {
        assert!(mode.contains(variant), "erase-mode keeps `{variant}`");
    }
    let op = body_of(&cleaned, "variant erase-op").expect("variant erase-op");
    for variant in ["delete(list<obj-id>)", "split(split-op)", "mask(mask-op)"] {
        assert!(op.contains(variant), "erase-op keeps `{variant}`");
    }
    let plan = body_of(&cleaned, "record edit-plan").expect("record edit-plan");
    assert!(plan.contains("ops: list<erase-op>"));
    assert!(plan.contains("confidence: f32"));
}

#[test]
fn selection_wit_uses_shared_tool_error() {
    let cleaned = strip_comments(&read_wit("selection.wit"));
    let squashed = squash(&cleaned);
    assert!(squashed.contains(&squash(
        "use types.{mat2x3, obj-id, rect, sample, tool-error};"
    )));
    assert!(!squashed.contains("varianttool-error"));
    assert!(!squashed.contains("bad-params"));
    assert!(!squashed.contains("internal(u32)"));
    assert!(squashed.contains(&squash("commit: func() -> result<selection, tool-error>;")));
    assert!(squashed.contains(&squash(
        "begin: func(at: sample) -> result<selection-session, tool-error>;"
    )));
}

#[test]
fn wit_package_version_is_1_1_0() {
    let files = all_wit_files();
    assert_eq!(files.len(), 7, "all seven WIT files are present");
    for (name, text) in files {
        let cleaned = strip_comments(&text);
        let packages: Vec<&str> = cleaned
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("package "))
            .collect();
        assert_eq!(packages, vec!["package fastform:api@1.1.0;"], "{name}");
    }
}
