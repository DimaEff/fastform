//! `contracts/ui/*`: closed UI descriptor schemas, token generation and panel
//! normalization (`design/48 §2.15`, `§3.2–3.3`, `§3.9`, `§4.2`).
//!
//! The JSON Schemas are the source of truth for the descriptor vocabulary;
//! Swift types conform to them and the generated `UiTokens.swift` must match
//! the token renderer byte-for-byte. `xtask codegen --check` calls these
//! helpers so drift is a gate failure, not a renderer crash.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::schema::validate_instance;

/// Repository-relative directory of the UI contracts.
pub const UI_DIR: &str = "contracts/ui";

/// Repository-relative path of the UI node schema.
pub const UI_NODE_SCHEMA_PATH: &str = "contracts/ui/ui-node.schema.json";

/// Repository-relative path of the panel schema.
pub const PANEL_SCHEMA_PATH: &str = "contracts/ui/panel.schema.json";

/// Repository-relative path of the token source.
pub const TOKENS_PATH: &str = "contracts/ui/tokens.json";

/// Repository-relative path of the panel normalization rules.
pub const PANEL_NORMALIZATION_PATH: &str = "contracts/ui/panel-normalization.json";

/// Repository-relative path of the generated Swift token file.
pub const UI_TOKENS_PATH: &str = "apps/ios/Sources/Shared/UI/Tokens/UiTokens.swift";

/// Panel copy budget in bytes (`design/48 §4.2`).
pub const MAX_PANEL_BYTES: usize = 32 * 1024;

/// Maximum number of panel nodes (`design/48 §4.2`).
pub const MAX_PANEL_NODES: usize = 200;

/// Maximum panel nesting depth (`design/48 §4.2`).
pub const MAX_PANEL_DEPTH: usize = 8;

/// Validates one `UiNode` JSON value against `ui-node.schema.json` and the
/// `(SlotId, SlotContent)` matrix.
///
/// # Errors
///
/// Returns schema, matrix or panel validation errors as text.
pub fn validate_ui_node(root: &Path, value: &Value) -> Result<(), String> {
    validate_instance(root, UI_NODE_SCHEMA_PATH, value)?;
    let mut node_ids = BTreeSet::new();
    let mut a11y_ids = BTreeSet::new();
    validate_ui_matrix(root, value, &mut node_ids, &mut a11y_ids)
}

/// Validates one panel value: copy budgets first, schema, then the panel
/// namespace and field-id invariants (`design/48 §3.7`, `§4.2`).
///
/// # Errors
///
/// Returns a budget, schema or panel invariant error as text.
pub fn validate_panel(root: &Path, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| error.to_string())?
        .len();
    if bytes > MAX_PANEL_BYTES {
        return Err(format!(
            "panel copy budget exceeded: {bytes} > {MAX_PANEL_BYTES} bytes"
        ));
    }
    let mut nodes = 0_usize;
    let panel_root = value.get("root").unwrap_or(value);
    count_panel_nodes(panel_root, 1, &mut nodes)?;
    validate_instance(root, PANEL_SCHEMA_PATH, value)?;
    let mut field_ids = BTreeSet::new();
    validate_panel_invariants(panel_root, &mut field_ids)
}

/// Enforces the panel namespace (`value_ref` starts with `panel.`) and unique
/// field ids across panel nodes, options and menu items.
fn validate_panel_invariants(
    value: &Value,
    field_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Ok(());
    };
    if let Some(id) = object.get("id").and_then(Value::as_str)
        && !field_ids.insert(id.to_owned())
    {
        return Err(format!("duplicate panel field id `{id}`"));
    }
    if let Some(reference) = object.get("value_ref").and_then(Value::as_str)
        && !is_panel_value_ref(reference)
    {
        return Err(format!(
            "panel value_ref `{reference}` must be panel.<plugin_instance>.<field>"
        ));
    }
    for key in ["options", "items"] {
        if let Some(entries) = object.get(key).and_then(Value::as_array) {
            for entry in entries {
                if let Some(id) = entry.get("id").and_then(Value::as_str)
                    && !field_ids.insert(id.to_owned())
                {
                    return Err(format!("duplicate panel field id `{id}`"));
                }
            }
        }
    }
    if let Some(children) = object.get("children").and_then(Value::as_array) {
        for child in children {
            validate_panel_invariants(child, field_ids)?;
        }
    }
    Ok(())
}

/// Returns true for a panel-scoped value reference with a field segment.
fn is_panel_value_ref(reference: &str) -> bool {
    reference
        .strip_prefix("panel.")
        .is_some_and(|rest| rest.contains('.') && !rest.starts_with('.') && !rest.ends_with('.'))
}

/// Walks panel nodes, enforcing the node count and depth limits.
fn count_panel_nodes(value: &Value, depth: usize, nodes: &mut usize) -> Result<(), String> {
    if depth > MAX_PANEL_DEPTH {
        return Err(format!("panel depth exceeded: {depth} > {MAX_PANEL_DEPTH}"));
    }
    let Some(object) = value.as_object() else {
        return Ok(());
    };
    if object.contains_key("kind") {
        *nodes += 1;
        if *nodes > MAX_PANEL_NODES {
            return Err(format!(
                "panel node limit exceeded: > {MAX_PANEL_NODES} nodes"
            ));
        }
        if let Some(children) = object.get("children").and_then(Value::as_array) {
            for child in children {
                count_panel_nodes(child, depth + 1, nodes)?;
            }
        }
    }
    Ok(())
}

/// Enforces the `(SlotId, SlotContent)` matrix, unique node/a11y identities
/// and the panel zone/namespace while walking a node tree.
fn validate_ui_matrix(
    root: &Path,
    value: &Value,
    node_ids: &mut BTreeSet<String>,
    a11y_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let Some(node) = value.as_object() else {
        return Err(String::from("UiNode must be an object"));
    };
    if let Some(id) = node.get("id").and_then(Value::as_str)
        && !node_ids.insert(id.to_owned())
    {
        return Err(format!("duplicate UiNode id `{id}`"));
    }
    if let Some(a11y_id) = node
        .get("a11y")
        .and_then(Value::as_object)
        .and_then(|a11y| a11y.get("a11y_id"))
        .and_then(Value::as_str)
        && !a11y_ids.insert(a11y_id.to_owned())
    {
        return Err(format!("duplicate a11y id `{a11y_id}`"));
    }
    let slot = node
        .get("slot")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("UiNode is missing `slot`"))?;
    let content = node
        .get("content")
        .and_then(Value::as_object)
        .ok_or_else(|| String::from("UiNode is missing `content`"))?;
    let kind = content
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("SlotContent is missing `type`"))?;
    match kind {
        "pluginPanel" => {
            let zone = content
                .get("zone")
                .and_then(Value::as_str)
                .ok_or_else(|| String::from("pluginPanel is missing `zone`"))?;
            let mount = format!("plugin-panel.{zone}");
            if slot != mount {
                return Err(format!(
                    "pluginPanel zone `{zone}` is only mountable under `{mount}`, not `{slot}`"
                ));
            }
            if let Some(panel) = content.get("panel") {
                if panel.get("zone").and_then(Value::as_str) != Some(zone) {
                    return Err(format!(
                        "pluginPanel zone `{zone}` does not match panel zone"
                    ));
                }
                validate_panel(root, panel)?;
            }
        }
        "leaf" => {
            validate_leaf_slot(slot, content.get("leaf"))?;
        }
        "stack" => {
            for child in array(content, "children") {
                validate_ui_matrix(root, child, node_ids, a11y_ids)?;
            }
        }
        "keyed" | "slot" => {
            if let Some(child) = content.get("child") {
                validate_ui_matrix(root, child, node_ids, a11y_ids)?;
            }
        }
        "list" => {
            for child in array(content, "items") {
                validate_ui_matrix(root, child, node_ids, a11y_ids)?;
            }
        }
        "when" => {
            if let Some(then) = content.get("then") {
                validate_ui_matrix(root, then, node_ids, a11y_ids)?;
            }
            if let Some(otherwise) = content.get("else").filter(|value| value.is_object()) {
                validate_ui_matrix(root, otherwise, node_ids, a11y_ids)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Enforces the leaf-kind/slot matrix from `design/48 §3.2`.
fn validate_leaf_slot(slot: &str, leaf: Option<&Value>) -> Result<(), String> {
    let Some(kind) = leaf
        .and_then(Value::as_object)
        .and_then(|object| object.get("kind"))
        .and_then(Value::as_str)
    else {
        return Err(String::from("leaf content is missing `leaf.kind`"));
    };
    let allowed: &[&str] = match kind {
        "canvas-surface" => &["canvas.surface"],
        "poster" | "image-thumb" => &["inspector.properties", "empty-state.recent"],
        "canvas-preview" => &["plugin-panel.tool-options"],
        _ => return Ok(()),
    };
    if allowed.contains(&slot) {
        Ok(())
    } else {
        Err(format!(
            "leaf `{kind}` is not allowed in slot `{slot}` (allowed: {})",
            allowed.join(", ")
        ))
    }
}

/// Borrows the array at `key`, or an empty slice when absent.
fn array<'a>(object: &'a Map<String, Value>, key: &str) -> &'a [Value] {
    object
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Normalizes one `PanelNode` JSON value into `SlotContent` form
/// (`design/48 §3.9`).
///
/// # Errors
///
/// Returns an error for an unknown panel kind or a missing field.
pub fn normalize_panel(value: &Value) -> Result<Value, String> {
    let object = value
        .as_object()
        .ok_or_else(|| String::from("PanelNode must be an object"))?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("PanelNode is missing `kind`"))?;
    match kind {
        "column" | "row" => {
            let axis = if kind == "column" {
                "vertical"
            } else {
                "horizontal"
            };
            let gap = object
                .get("gap")
                .and_then(Value::as_str)
                .unwrap_or("space.2");
            let children = match object.get("children").and_then(Value::as_array) {
                Some(children) => children
                    .iter()
                    .map(normalize_panel)
                    .collect::<Result<Vec<_>, _>>()?,
                None => Vec::new(),
            };
            Ok(json!({
                "type": "stack",
                "axis": axis,
                "gap": gap,
                "children": children
            }))
        }
        "slider" => Ok(leaf(
            "slider",
            &pick(object, &["label_key", "value_ref", "min", "max", "step"]),
        )),
        "color-picker" | "color-swatch" => Ok(leaf(
            "color-swatch",
            &pick(object, &["label_key", "value_ref"]),
        )),
        "button" => Ok(leaf(
            "button",
            &pick(object, &["label_key", "icon_id", "role"]),
        )),
        "text" => Ok(leaf("text", &pick(object, &["text_key", "value_ref"]))),
        "toggle" => Ok(leaf("toggle", &pick(object, &["label_key", "value_ref"]))),
        "segmented" => Ok(leaf("segmented", &pick(object, &["options", "value_ref"]))),
        "menu" => Ok(leaf("menu", &pick(object, &["label_key", "items"]))),
        "canvas-preview" => {
            let preview_ref = object
                .get("preview_ref")
                .cloned()
                .ok_or_else(|| String::from("canvas-preview requires `preview_ref`"))?;
            let preview_size = object
                .get("preview_size")
                .cloned()
                .unwrap_or_else(|| Value::from("m"));
            Ok(leaf(
                "canvas-preview",
                &json!({"preview_ref": preview_ref, "preview_size": preview_size}),
            ))
        }
        "placeholder" => Ok(leaf(
            "placeholder",
            &pick(object, &["reason_key", "detail_key", "icon_id"]),
        )),
        other => Err(format!("unknown panel kind `{other}`")),
    }
}

/// Builds a `SlotContent::leaf` value with an empty style reference.
fn leaf(kind: &str, fields: &Value) -> Value {
    json!({
        "type": "leaf",
        "leaf": {
            "kind": kind,
            "fields": fields,
            "style": {}
        }
    })
}

/// Copies the present keys of `keys` from `source`.
fn pick(source: &Map<String, Value>, keys: &[&str]) -> Value {
    let mut fields = Map::new();
    for key in keys {
        if let Some(value) = source.get(*key) {
            fields.insert((*key).to_owned(), value.clone());
        }
    }
    Value::Object(fields)
}

/// Validates `contracts/ui/panel-normalization.json` against the normalizer.
///
/// # Errors
///
/// Returns a resource, mapping or fixture mismatch error.
pub fn validate_panel_normalization(root: &Path) -> Result<(), String> {
    let path = root.join(PANEL_NORMALIZATION_PATH);
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let contract: Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    validate_normalization_contract(&contract)
}

/// Validates an already parsed panel normalization contract.
///
/// # Errors
///
/// Returns a mapping or fixture mismatch error.
pub fn validate_normalization_contract(contract: &Value) -> Result<(), String> {
    let rules = contract
        .get("rules")
        .and_then(Value::as_object)
        .ok_or_else(|| String::from("panel-normalization is missing `rules`"))?;
    expect_rule(rules, "column", "target", "stack")?;
    expect_rule(rules, "row", "target", "stack")?;
    expect_rule(rules, "color-picker", "kind", "color-swatch")?;
    expect_rule(rules, "canvas-preview", "size_token", "preview.size")?;

    let cases = contract
        .get("cases")
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("panel-normalization is missing `cases`"))?;
    if cases.is_empty() {
        return Err(String::from("panel-normalization has no cases"));
    }
    for case in cases {
        let name = case
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unnamed");
        let input = case
            .get("input")
            .ok_or_else(|| format!("normalization case `{name}` has no input"))?;
        let expected = case
            .get("expected")
            .ok_or_else(|| format!("normalization case `{name}` has no expected"))?;
        let got = normalize_panel(input).map_err(|error| format!("`{name}`: {error}"))?;
        if &got != expected {
            return Err(format!(
                "normalization case `{name}` differs: got {got}, expected {expected}"
            ));
        }
    }
    Ok(())
}

/// Asserts one field of one normalization rule.
fn expect_rule(
    rules: &Map<String, Value>,
    rule: &str,
    field: &str,
    expected: &str,
) -> Result<(), String> {
    let actual = rules
        .get(rule)
        .and_then(Value::as_object)
        .and_then(|object| object.get(field))
        .and_then(Value::as_str);
    if actual == Some(expected) {
        Ok(())
    } else {
        Err(format!(
            "normalization rule `{rule}.{field}`: expected `{expected}`, found {actual:?}"
        ))
    }
}

/// Renders the deterministic `UiTokens.swift` from `tokens.json` text.
///
/// Keys are visited in sorted order; output is UTF-8 with a trailing newline.
///
/// # Errors
///
/// Returns a JSON syntax, missing section or malformed token error.
#[allow(
    clippy::too_many_lines,
    reason = "the generator is one ordered template; splitting it would hide the byte layout"
)]
pub fn render_ui_tokens(tokens_json: &str) -> Result<String, String> {
    let tokens: Value = serde_json::from_str(tokens_json).map_err(|error| error.to_string())?;
    let object = tokens
        .as_object()
        .ok_or_else(|| String::from("tokens root must be an object"))?;
    let schema = object
        .get("schema")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("tokens are missing `schema`"))?;
    if schema != "fastform.ui.tokens/1" {
        return Err(format!("unsupported tokens schema `{schema}`"));
    }

    let mut out = String::from(
        "// Generated by `xtask codegen` from `contracts/ui/tokens.json`; do not edit.\n\
         import SwiftUI\n\
         import UIKit\n\n\
         enum UiTokens {\n",
    );

    let colors = section(object, "color")?;
    out.push_str("    enum Color {\n");
    for (name, value) in sorted(colors) {
        let _ = writeln!(
            out,
            "        static let {}: SwiftUI.Color = {}",
            swift_ident(name)?,
            render_color(value)?
        );
    }
    out.push_str("    }\n\n");

    let presence = section(object, "presence")?;
    let actors = presence
        .get("actor")
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("presence.actor must be an array"))?;
    out.push_str("    enum Presence {\n");
    out.push_str("        static let actors: [SwiftUI.Color] = [\n");
    for value in actors {
        let hex = value
            .as_str()
            .ok_or_else(|| String::from("presence.actor entries must be hex strings"))
            .and_then(parse_hex)?;
        let _ = writeln!(out, "            SwiftUI.Color(hex: 0x{hex:06X}),");
    }
    out.push_str("        ]\n    }\n\n");

    out.push_str("    enum Space {\n");
    for (name, value) in sorted(section(object, "space")?) {
        let number = value
            .as_u64()
            .ok_or_else(|| format!("space.{name} must be an integer"))?;
        let _ = writeln!(
            out,
            "        static let s{}: CGFloat = {number}",
            swift_ident(name)?
        );
    }
    out.push_str("    }\n\n");

    out.push_str("    enum Radius {\n");
    for (name, value) in sorted(section(object, "radius")?) {
        let number = value
            .as_u64()
            .ok_or_else(|| format!("radius.{name} must be an integer"))?;
        let _ = writeln!(
            out,
            "        static let {}: CGFloat = {number}",
            swift_ident(name)?
        );
    }
    out.push_str("    }\n\n");

    out.push_str("    enum Typography {\n");
    for (name, value) in sorted(section(object, "type")?) {
        let font = value
            .as_str()
            .ok_or_else(|| format!("type.{name} must be a string"))?;
        let case = match font {
            "title" => ".title",
            "body" => ".body",
            "caption" => ".caption",
            other => return Err(format!("unknown type token `{other}`")),
        };
        let _ = writeln!(
            out,
            "        static let {}: SwiftUI.Font = {case}",
            swift_ident(name)?
        );
    }
    out.push_str("    }\n\n");

    let motion = section(object, "motion")?;
    let quick = motion
        .get("quick")
        .and_then(Value::as_object)
        .ok_or_else(|| String::from("motion.quick must be an object"))?;
    let millis = quick
        .get("ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| String::from("motion.quick.ms must be an integer"))?;
    let easing = quick
        .get("easing")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("motion.quick.easing must be a string"))?;
    let easing_case = match easing {
        "ease-out" => ".easeOut",
        other => return Err(format!("unknown motion easing `{other}`")),
    };
    out.push_str("    enum Motion {\n");
    let _ = writeln!(
        out,
        "        static let quick: SwiftUI.Animation = {easing_case}(duration: 0.{millis:03})"
    );
    out.push_str("    }\n\n");

    let hit = section(object, "hit")?;
    let min_hit = hit
        .get("min")
        .and_then(Value::as_u64)
        .ok_or_else(|| String::from("hit.min must be an integer"))?;
    out.push_str("    enum Hit {\n");
    let _ = writeln!(out, "        static let min: CGFloat = {min_hit}");
    out.push_str("    }\n\n");

    let preview = section(object, "preview")?;
    let sizes = preview
        .get("size")
        .and_then(Value::as_object)
        .ok_or_else(|| String::from("preview.size must be an object"))?;
    out.push_str("    enum Preview {\n        enum Size {\n");
    for (name, value) in sorted(sizes) {
        let number = value
            .as_u64()
            .ok_or_else(|| format!("preview.size.{name} must be an integer"))?;
        let _ = writeln!(
            out,
            "            static let {}: CGFloat = {number}",
            swift_ident(name)?
        );
    }
    out.push_str(
        "        }\n    }\n}\n\n\
         private func uiColor(hex: UInt32) -> UIColor {\n\
         \x20   UIColor(\n\
         \x20       red: CGFloat((hex >> 16) & 0xFF) / 255.0,\n\
         \x20       green: CGFloat((hex >> 8) & 0xFF) / 255.0,\n\
         \x20       blue: CGFloat(hex & 0xFF) / 255.0,\n\
         \x20       alpha: 1.0\n\
         \x20   )\n\
         }\n\n\
         private extension SwiftUI.Color {\n\
         \x20   init(hex: UInt32) {\n\
         \x20       self.init(uiColor(hex: hex))\n\
         \x20   }\n\n\
         \x20   init(light: UInt32, dark: UInt32) {\n\
         \x20       self.init(UIColor { traits in\n\
         \x20           traits.userInterfaceStyle == .dark ? uiColor(hex: dark) : uiColor(hex: light)\n\
         \x20       })\n\
         \x20   }\n\
         }\n",
    );
    Ok(out)
}

/// Returns a top-level object section or an error.
fn section<'a>(
    object: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a Map<String, Value>, String> {
    object
        .get(name)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("tokens are missing section `{name}`"))
}

/// Returns object entries in sorted key order.
fn sorted(object: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let sorted: BTreeMap<&String, &Value> = object.iter().collect();
    sorted.into_iter().collect()
}

/// Rejects token names that are not a safe Swift identifier suffix.
fn swift_ident(name: &str) -> Result<&str, String> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if valid {
        Ok(name)
    } else {
        Err(format!("token name `{name}` is not a Swift identifier"))
    }
}

/// Parses a `#RRGGBB` color string.
fn parse_hex(text: &str) -> Result<u32, String> {
    let digits = text
        .strip_prefix('#')
        .ok_or_else(|| format!("color `{text}` must start with #"))?;
    if digits.len() != 6 {
        return Err(format!("color `{text}` must be #RRGGBB"));
    }
    u32::from_str_radix(digits, 16).map_err(|_| format!("color `{text}` is not hexadecimal"))
}

/// Renders one color token definition.
fn render_color(value: &Value) -> Result<String, String> {
    let object = value
        .as_object()
        .ok_or_else(|| String::from("color token must be an object"))?;
    if let Some(system) = object.get("system").and_then(Value::as_str) {
        return match system {
            "accent" => Ok(String::from(".accentColor")),
            other => Err(format!("unknown system color `{other}`")),
        };
    }
    let light = object
        .get("light")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("color token is missing `light`"))?;
    let dark = object
        .get("dark")
        .and_then(Value::as_str)
        .ok_or_else(|| String::from("color token is missing `dark`"))?;
    Ok(format!(
        "SwiftUI.Color(light: 0x{:06X}, dark: 0x{:06X})",
        parse_hex(light)?,
        parse_hex(dark)?
    ))
}
