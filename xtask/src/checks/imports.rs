//! Import-direction scanner for plugin layers.
//!
//! `design/44 §3` fixes the allowed edges between plugin layers. The scanner
//! reads the plugin's `layout.toml`, maps a module stem to its layer, and
//! rejects a `use crate::...` edge the layer may not cross.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use anyhow::Result;
use serde::Deserialize;

use super::Violation;
use super::walk::{line_number, rs_files};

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
    let Ok(entries) = std::fs::read_dir(&plugins) else {
        return Vec::new();
    };
    let mut plugin_dirs: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.join("layout.toml").is_file())
        .collect();
    plugin_dirs.sort();
    plugin_dirs
        .iter()
        .flat_map(|plugin| check_plugin(plugin))
        .collect()
}

/// Checks the edges of a single plugin directory.
fn check_plugin(root: &Path) -> Vec<Violation> {
    let layout_path = root.join("layout.toml");
    let Ok(text) = std::fs::read_to_string(&layout_path) else {
        return vec![Violation {
            path: layout_path,
            line: 0,
            rule: "imports",
        }];
    };
    let Ok(layout) = toml::from_str::<Layout>(&text) else {
        return vec![Violation {
            path: layout_path,
            line: 0,
            rule: "imports",
        }];
    };
    let stems: BTreeMap<&str, &str> = layout
        .layers
        .iter()
        .map(|(layer, stem)| (stem.as_str(), layer.as_str()))
        .collect();

    let src = root.join("src");
    if !src.is_dir() {
        return Vec::new();
    }

    let mut violations = Vec::new();
    for file in rs_files(&src) {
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
        for (index, line) in text.lines().enumerate() {
            let Some(path) = use_crate_path(line) else {
                continue;
            };
            let Some(target_layer) = stems.get(path[0]).copied() else {
                continue;
            };
            if !edge_allowed(source_layer, target_layer, &path) {
                violations.push(Violation {
                    path: file.clone(),
                    line: line_number(index),
                    rule: "imports",
                });
            }
        }
    }
    violations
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

/// Extracts the segments of a `use crate::...` path, ignoring comments.
fn use_crate_path(line: &str) -> Option<Vec<&str>> {
    let code = line.split("//").next().unwrap_or(line).trim();
    let rest = code
        .strip_prefix("pub(crate) use crate::")
        .or_else(|| code.strip_prefix("pub use crate::"))
        .or_else(|| code.strip_prefix("use crate::"))?;
    let rest = rest.trim_start();
    let end = rest.find([';', '{', ' ']).unwrap_or(rest.len());
    let path = rest[..end].trim_end_matches("::").trim();
    if path.is_empty() {
        return None;
    }
    let segments: Vec<&str> = path
        .split("::")
        .filter(|segment| !segment.is_empty() && *segment != "self" && *segment != "super")
        .collect();
    (!segments.is_empty()).then_some(segments)
}

/// Applies the edge table from `design/44 §3`.
///
/// Layers absent from the table are not plugin layers, so their edges are not
/// this check's business. `lib` may import everything and nothing may import
/// `lib`.
fn edge_allowed(source: &str, target: &str, path: &[&str]) -> bool {
    if source == "lib" {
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
        "ui" => (target == "api" && path.get(1) == Some(&"ui")) || target == "tokens",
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
