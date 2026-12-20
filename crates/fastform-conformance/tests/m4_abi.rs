//! Task 8 SysV/C ABI cross-check (`plan/59` Task 8, `design/49` §1, §8) and
//! the M5 ABI v3 additions (`design/50` §3.1, §10.5): every function declared
//! by the generated C header must be exported by the Rust `fastform-ffi`
//! sources, every FFI type must round-trip the same way, and the M4/M5 symbols
//! must be additive over the M2 baseline.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const OLD_FUNCTIONS: [&str; 23] = [
    "ff_api_version",
    "ff_status_key",
    "ff_doc_create",
    "ff_doc_save",
    "ff_doc_free",
    "ff_doc_generation",
    "ff_doc_object_count",
    "ff_doc_bounds",
    "ff_doc_apply",
    "ff_doc_undo",
    "ff_doc_redo",
    "ff_doc_new",
    "ff_doc_query",
    "ff_scene_build",
    "ff_scene_invalidate",
    "ff_stroke_begin",
    "ff_stroke_push",
    "ff_stroke_flush",
    "ff_stroke_geometry",
    "ff_stroke_last_push_ns",
    "ff_stroke_finish",
    "ff_stroke_abort",
    "ff_stroke_free",
];

const NEW_FUNCTIONS: [&str; 47] = [
    "ff_brush_list",
    "ff_brush_info",
    "ff_brush_name",
    "ff_brush_icon_png",
    "ff_brush_params_schema",
    "ff_brush_defaults",
    "ff_brush_params_new",
    "ff_brush_params_set_size",
    "ff_brush_params_set_opacity",
    "ff_brush_params_set_color",
    "ff_brush_params_set_f32",
    "ff_brush_params_set_bool",
    "ff_brush_params_set_enum",
    "ff_brush_params_defaults",
    "ff_brush_params_finish",
    "ff_brush_params_free",
    "ff_edit_delete",
    "ff_edit_transform",
    "ff_edit_reorder",
    "ff_edit_group",
    "ff_edit_ungroup",
    "ff_edit_change_set",
    "ff_edit_commit",
    "ff_edit_cancel",
    "ff_doc_history",
    "ff_doc_object_info",
    "ff_doc_object_infos",
    "ff_doc_children",
    "ff_doc_hit_test",
    "ff_doc_selection_bounds",
    "ff_doc_create_ex",
    "ff_doc_replica",
    "ff_doc_clone",
    "ff_resource_meta",
    "ff_resource_read",
    "ff_scene_build_v2",
    "ff_scene_dirty",
    "ff_scene_build_selection",
    "ff_store_open",
    "ff_store_close",
    "ff_boot_report_schema",
    "ff_boot_report",
    "ff_tool_begin",
    "ff_tool_update",
    "ff_tool_end",
    "ff_tool_cancel",
    "ff_tool_geometry",
];

/// The additive M5 symbols (`design/50 §3.1`, §6.3, §8.2, §8.3).
const M5_FUNCTIONS: [&str; 10] = [
    "ff_tool_begin_v2",
    "ff_edit_restyle",
    "ff_doc_stroke_style",
    "ff_brush_params_load",
    "ff_resource_add_begin",
    "ff_resource_add_write",
    "ff_resource_add_finish",
    "ff_resource_add_abort",
    "ff_edit_insert_image",
    "ff_edit_insert_embedded",
];

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root resolves")
}

/// Strips C and line comments while preserving newlines.
fn strip_c_comments(text: &str) -> String {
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

fn header_functions(header: &str) -> BTreeSet<String> {
    let cleaned = strip_c_comments(header);
    let mut without_preprocessor = String::with_capacity(cleaned.len());
    for line in cleaned.lines() {
        if !line.trim_start().starts_with('#') {
            without_preprocessor.push_str(line);
        }
        without_preprocessor.push('\n');
    }
    let mut names = BTreeSet::new();
    for statement in without_preprocessor.split(';') {
        if !statement.contains("ff_") || !statement.contains('(') {
            continue;
        }
        // The prototype name is the identifier immediately before `(`.
        let before = statement.split('(').next().unwrap_or_default();
        if let Some(token) = before.split_whitespace().next_back() {
            let name = token.trim_start_matches('*');
            if name.starts_with("ff_") {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

fn exported_functions(root: &Path) -> BTreeSet<String> {
    let source_dir = root.join("crates/fastform-ffi/src");
    let mut names = BTreeSet::new();
    let mut files: Vec<PathBuf> = fs::read_dir(&source_dir)
        .expect("fastform-ffi/src is readable")
        .map(|entry| entry.expect("readable dir entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect();
    files.sort();
    for file in files {
        let text = fs::read_to_string(&file).expect("Rust source reads");
        let mut armed = false;
        for line in text.lines() {
            if line.contains("no_mangle") {
                armed = true;
                continue;
            }
            if !armed {
                continue;
            }
            if let Some(after) = line.split("fn ").nth(1) {
                let name: String = after
                    .chars()
                    .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
                    .collect();
                if name.starts_with("ff_") {
                    names.insert(name);
                }
                armed = false;
            }
        }
    }
    names
}

fn header_types(header: &str) -> BTreeSet<String> {
    let cleaned = strip_c_comments(header);
    let mut without_preprocessor = String::with_capacity(cleaned.len());
    for line in cleaned.lines() {
        if !line.trim_start().starts_with('#') {
            without_preprocessor.push_str(line);
        }
        without_preprocessor.push('\n');
    }
    let bytes = without_preprocessor.as_bytes();
    let mut names = BTreeSet::new();
    let mut index = 0_usize;
    while index < bytes.len() {
        if bytes[index] == b'}' {
            let mut cursor = index + 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            let start = cursor;
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
            {
                cursor += 1;
            }
            if cursor > start {
                let name = &without_preprocessor[start..cursor];
                if name.starts_with("Ff") {
                    names.insert(name.to_owned());
                }
            }
            index += 1;
        } else {
            index += 1;
        }
    }
    for statement in without_preprocessor.split(';') {
        if !statement.split_whitespace().any(|token| token == "typedef") || statement.contains('{')
        {
            continue;
        }
        if let Some(token) = statement.split_whitespace().next_back() {
            names.insert(token.trim_end_matches(';').to_owned());
        }
    }
    names
}

fn source_ffi_types(root: &Path) -> BTreeSet<String> {
    let source_dir = root.join("crates/fastform-ffi/src");
    let mut names = BTreeSet::new();
    let mut files: Vec<PathBuf> = fs::read_dir(&source_dir)
        .expect("fastform-ffi/src is readable")
        .map(|entry| entry.expect("readable dir entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect();
    files.sort();
    for file in files {
        let text = fs::read_to_string(&file).expect("Rust source reads");
        for line in text.lines() {
            for prefix in ["pub struct ", "pub enum ", "pub type "] {
                if let Some(rest) = line.trim_start().strip_prefix(prefix) {
                    let name: String = rest
                        .chars()
                        .take_while(|character| {
                            character.is_ascii_alphanumeric() || *character == '_'
                        })
                        .collect();
                    if name.starts_with("Ff") {
                        names.insert(name);
                    }
                }
            }
        }
    }
    // `Sample`/`Vertex` are renamed to `FfSample`/`FfVertex` by cbindgen.
    names.insert(String::from("FfSample"));
    names.insert(String::from("FfVertex"));
    names
}

#[test]
fn header_functions_match_exported_ffi_symbols() {
    let root = repository_root();
    let header = fs::read_to_string(root.join("contracts/ffi/fastform.h"))
        .expect("contracts/ffi/fastform.h reads");
    let declared = header_functions(&header);
    let exported = exported_functions(&root);
    assert_eq!(
        declared, exported,
        "every ff_* prototype must have exactly one exported Rust symbol and vice versa"
    );
    assert_eq!(
        declared.len(),
        OLD_FUNCTIONS.len() + NEW_FUNCTIONS.len() + M5_FUNCTIONS.len(),
        "the M5 ABI has 23 M2 + 47 M4 + 10 M5 = 80 exported functions"
    );
}

#[test]
fn m4_symbol_additions_preserve_old_symbols() {
    let root = repository_root();
    let header = fs::read_to_string(root.join("contracts/ffi/fastform.h"))
        .expect("contracts/ffi/fastform.h reads");
    let declared = header_functions(&header);
    let exported = exported_functions(&root);
    for symbol in OLD_FUNCTIONS
        .into_iter()
        .chain(NEW_FUNCTIONS)
        .chain(M5_FUNCTIONS)
    {
        assert!(
            declared.contains(symbol),
            "header is missing the M2/M4/M5 symbol `{symbol}`"
        );
        assert!(
            exported.contains(symbol),
            "fastform-ffi does not export the M2/M4/M5 symbol `{symbol}`"
        );
    }
    let expected: BTreeSet<String> = OLD_FUNCTIONS
        .into_iter()
        .chain(NEW_FUNCTIONS)
        .chain(M5_FUNCTIONS)
        .map(str::to_owned)
        .collect();
    assert_eq!(declared, expected, "unexpected header symbol set");
    assert_eq!(exported, expected, "unexpected exported symbol set");
}

#[test]
fn header_types_match_ffi_pod_definitions() {
    let root = repository_root();
    let header = fs::read_to_string(root.join("contracts/ffi/fastform.h"))
        .expect("contracts/ffi/fastform.h reads");
    let declared = header_types(&header);
    let defined = source_ffi_types(&root);
    let declared_ffi: BTreeSet<String> = declared
        .into_iter()
        .filter(|name| name.starts_with("Ff"))
        .collect();
    assert_eq!(
        declared_ffi, defined,
        "every Ff* header type must have a matching Rust FFI definition"
    );
    for required in [
        "FfDoc",
        "FfEdit",
        "FfTool",
        "FfBrushParamsBuilder",
        "FfStore",
        "FfVersion",
        "FfHistoryView",
        "FfObjInfo",
        "FfTransform",
        "FfReplica",
        "FfToolParams",
        "FfToolPreview",
        "FfSelectionHandle",
        "FfSelection",
        "FfBrushId",
        "FfBrushInfo",
        "FfSceneItem",
        "FfResourceRef",
        "FfSceneView",
        "FfResourceMeta",
        "FfToolParamsV2",
        "FfStrokeStyle",
        "FfStrokeStyleView",
        "FfResourceAdd",
        "FfEmbeddedInsert",
    ] {
        assert!(declared_ffi.contains(required), "missing type {required}");
    }
}
