//! Import-direction scanner for plugin layers.
//!
//! `design/44 §3` fixes the allowed edges between plugin layers. The scanner
//! reads the plugin's `layout.toml`, maps a module stem to its layer, and
//! rejects a `use crate::...` edge the layer may not cross. A layout that
//! cannot describe the tree (empty, typo'd, or without `src`) fails closed.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::Result;
use serde::Deserialize;

use super::Violation;
use super::walk::{directory_exists, is_directory, line_number, rs_files, violations_from_errors};

/// Parsed `layout.toml`: layer name to the module stem that implements it.
#[derive(Debug, Deserialize)]
struct Layout {
    /// `[layers] domain = "domain"` and so on.
    layers: BTreeMap<String, String>,
}

/// Scans one plugin root, or every plugin under `<root>/plugins`.
///
/// A tree without a `layout.toml` and without a `plugins/` directory has no
/// plugins to check, which is an empty result rather than a violation.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    if root.join("layout.toml").is_file() {
        return check_plugin(root);
    }
    let plugins = root.join("plugins");
    match directory_exists(&plugins) {
        Ok(true) => {}
        Ok(false) => return Vec::new(),
        Err(error) => return violations_from_errors("imports", vec![error]),
    }
    let entries = match std::fs::read_dir(&plugins) {
        Ok(entries) => entries,
        Err(error) => {
            return violations_from_errors(
                "imports",
                vec![format!("failed to read {}: {error}", plugins.display())],
            );
        }
    };

    let mut violations = Vec::new();
    let mut plugin_dirs = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                // A stray file inside `plugins/` (README.md, .DS_Store) is not
                // a plugin; only real directories can declare a layout.
                if is_directory(&path) && path.join("layout.toml").is_file() {
                    plugin_dirs.push(path);
                }
            }
            Err(error) => violations.extend(violations_from_errors(
                "imports",
                vec![format!("failed to read {}: {error}", plugins.display())],
            )),
        }
    }
    plugin_dirs.sort();
    for plugin in plugin_dirs {
        violations.extend(check_plugin(&plugin));
    }
    violations
}

/// Checks the edges of a single plugin directory.
fn check_plugin(root: &Path) -> Vec<Violation> {
    let layout_path = root.join("layout.toml");
    let Ok(text) = std::fs::read_to_string(&layout_path) else {
        return vec![layout_violation(layout_path)];
    };
    let Ok(layout) = toml::from_str::<Layout>(&text) else {
        return vec![layout_violation(layout_path)];
    };

    if layout.layers.is_empty() {
        return vec![layout_violation(layout_path)];
    }
    let src = root.join("src");
    match directory_exists(&src) {
        Ok(true) => {}
        Ok(false) => return vec![layout_violation(layout_path)],
        Err(error) => return violations_from_errors("imports", vec![error]),
    }

    let mut violations = Vec::new();
    for stem in layout.layers.values() {
        let file = src.join(format!("{stem}.rs"));
        let directory = src.join(stem);
        if stem.is_empty() || (!file.is_file() && !directory.is_dir()) {
            violations.push(layout_violation(layout_path.clone()));
        }
    }
    if !violations.is_empty() {
        return violations;
    }

    let stems: BTreeMap<&str, &str> = layout
        .layers
        .iter()
        .map(|(layer, stem)| (stem.as_str(), layer.as_str()))
        .collect();

    let scan = rs_files(&src);
    violations.extend(violations_from_errors("imports", scan.errors));
    for file in scan.files {
        let Some(source_layer) = layer_of(&file, &src, &stems) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&file) else {
            violations.push(Violation {
                path: file,
                line: 0,
                rule: "imports",
            });
            continue;
        };
        for (line, paths) in use_statements(&text) {
            let crosses_a_forbidden_edge = paths.iter().any(|path| {
                stems
                    .get(path[0].as_str())
                    .copied()
                    .is_some_and(|target_layer| !edge_allowed(source_layer, target_layer, path))
            });
            if crosses_a_forbidden_edge {
                violations.push(Violation {
                    path: file.clone(),
                    line,
                    rule: "imports",
                });
            }
        }
    }
    violations
}

/// A layout problem is reported against the layout file itself.
fn layout_violation(path: PathBuf) -> Violation {
    Violation {
        path,
        line: 0,
        rule: "imports",
    }
}

/// Finds the layer that owns `file` by mapping its first path component.
fn layer_of<'a>(file: &Path, src: &Path, stems: &'a BTreeMap<&str, &'a str>) -> Option<&'a str> {
    let relative = file.strip_prefix(src).ok()?;
    let mut components = relative.components();
    let first = components.next()?;
    let Component::Normal(name) = first else {
        return None;
    };
    let stem = if components.next().is_none() {
        Path::new(name).file_stem()?.to_str()?
    } else {
        name.to_str()?
    };
    stems.get(stem).copied()
}

/// Collects every `use crate::...` statement with its one-based start line.
///
/// A statement may span several lines, so accumulation runs until the
/// terminating `;` at brace/paren depth zero. `use crate::{host::Service,
/// domain::Engine};` yields two paths, so a reverse edge cannot hide inside a
/// brace group.
fn use_statements(text: &str) -> Vec<(u32, Vec<Vec<String>>)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut statements = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if !is_use_crate_start(lines[index]) {
            index += 1;
            continue;
        }
        let start = index;
        let mut statement = String::new();
        loop {
            statement.push_str(strip_line_comment(lines[index]));
            statement.push('\n');
            if statement_complete(&statement) {
                break;
            }
            index += 1;
            if index >= lines.len() {
                break;
            }
        }
        let paths = parse_use_statement(&statement);
        if !paths.is_empty() {
            statements.push((line_number(start), paths));
        }
        index += 1;
    }
    statements
}

/// True when the line opens a `use crate::...` statement.
fn is_use_crate_start(line: &str) -> bool {
    let line = strip_line_comment(line).trim_start();
    line.starts_with("use crate::")
        || line.starts_with("pub use crate::")
        || line.starts_with("pub(crate) use crate::")
}

/// True once a `;` appears outside any brace or paren group.
fn statement_complete(statement: &str) -> bool {
    let mut depth = 0_i32;
    for character in statement.chars() {
        match character {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ';' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Drops a trailing `//` comment. A `//` inside a string is not handled; see
/// the residual gap documented in the task report.
fn strip_line_comment(line: &str) -> &str {
    line.split("//").next().unwrap_or(line)
}

/// Expands the paths of one complete `use crate::...;` statement.
fn parse_use_statement(statement: &str) -> Vec<Vec<String>> {
    let statement = statement.trim();
    let Some(rest) = statement
        .strip_prefix("pub(crate) use crate::")
        .or_else(|| statement.strip_prefix("pub use crate::"))
        .or_else(|| statement.strip_prefix("use crate::"))
    else {
        return Vec::new();
    };
    let rest = rest.trim().trim_end_matches(';').trim();
    parse_items(&[], rest)
}

/// Recursively expands one use-tree item into concrete crate paths.
fn parse_items(prefix: &[String], text: &str) -> Vec<Vec<String>> {
    let text = text.split(" as ").next().unwrap_or(text).trim();
    if text.is_empty() {
        return Vec::new();
    }
    if let Some(open) = text.find('{').filter(|_| text.ends_with('}')) {
        let head = text[..open].trim().trim_end_matches("::").trim();
        let mut next_prefix = prefix.to_vec();
        next_prefix.extend(segments(head));
        let inner = &text[open + 1..text.len() - 1];
        return split_top_level(inner)
            .into_iter()
            .flat_map(|item| parse_items(&next_prefix, item))
            .collect();
    }
    let mut path = prefix.to_vec();
    path.extend(segments(text));
    if path.is_empty() {
        Vec::new()
    } else {
        vec![path]
    }
}

/// Splits a brace group on commas that are not nested inside another group.
fn split_top_level(text: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        match character {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                items.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    items.push(&text[start..]);
    items
}

/// Splits a path into segments, dropping `self`/`super` and empty pieces.
fn segments(text: &str) -> Vec<String> {
    text.split("::")
        .map(str::trim)
        .filter(|segment| !segment.is_empty() && *segment != "self" && *segment != "super")
        .map(ToString::to_string)
        .collect()
}

/// Applies the edge table from `design/44 §3`.
///
/// Layers absent from the table are not plugin layers, so their edges are not
/// this check's business. A layer always may import itself: modules inside one
/// layer reference siblings through `crate::<layer>::...`. `lib` may import
/// everything and nothing may import `lib`.
fn edge_allowed(source: &str, target: &str, path: &[String]) -> bool {
    if source == target || source == "lib" {
        return true;
    }
    if target == "lib" {
        return false;
    }
    match source {
        "contract" => matches!(target, "api" | "domain"),
        "domain" => matches!(target, "api" | "math"),
        "state" => matches!(target, "api" | "domain"),
        "host" => matches!(target, "api" | "domain" | "state"),
        "ui" => {
            (target == "api" && path.get(1).is_some_and(|segment| segment == "ui"))
                || target == "tokens"
        }
        _ => true,
    }
}

/// Registry adapter: the scan itself cannot fail.
///
/// # Errors
///
/// Never fails; the `Result` matches the uniform check signature.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}
