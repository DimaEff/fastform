//! `xtask codegen`: generated files must match their source.
//!
//! M0 generated only `tasks/index.md`; M1 adds the JSON Schemas and their
//! registry plus the cbindgen C header. `--check` regenerates in memory or in
//! a temporary file and compares bytes, so a hand edit fails L1. The command
//! never writes into the repository: regeneration of the schemas is an
//! explicit `fastform_compose::generate_all` call, and the header is rendered
//! by the external `cbindgen` binary into a temporary directory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::checks::Violation;
use crate::tasks;

/// Repository-relative path of the cbindgen configuration.
const FFI_CONFIG: &str = "cbindgen.toml";

/// Repository-relative path of the generated C header.
const FFI_HEADER: &str = "contracts/ffi/fastform.h";

/// Arguments of `xtask codegen`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Compare generated files with the working tree instead of writing them.
    #[arg(long)]
    check: bool,
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Runs `codegen --check`.
///
/// # Errors
///
/// Returns an error when `--check` is absent (regeneration is an explicit
/// `generate_all` call, not a codegen mode), when a generated file differs,
/// or when the task ledger cannot be parsed.
pub fn run(args: &Args) -> Result<()> {
    if !args.check {
        bail!(
            "codegen: only `--check` is supported; regenerate with \
             `cargo run -p fastform-compose --example generate_schemas`"
        );
    }
    let violations = check(&args.root)?;
    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("{}: {}", violation.rule, violation.path.display());
        }
        bail!(
            "codegen: {} generated file(s) out of date; run `xtask tasks index` for the \
             task ledger or `cargo run -p fastform-compose --example generate_schemas` for \
             the schemas",
            violations.len()
        );
    }
    println!("codegen: ok");
    Ok(())
}

/// Registry adapter: compares every generated file with a fresh render.
///
/// A non-git fixture without a task directory or a `contracts/` tree has
/// nothing to check. In a repository the inputs must exist.
///
/// # Errors
///
/// Never fails; unreadable or stale input becomes a violation.
pub fn check(root: &Path) -> Result<Vec<Violation>> {
    let mut violations = check_tasks(root);
    violations.extend(check_contracts(root));
    violations.extend(check_ui_contracts(root));
    violations.extend(check_ffi_header(root));
    Ok(violations)
}

/// Compares `contracts/ffi/fastform.h` with a fresh cbindgen render.
///
/// The header is regenerated into a temporary file, so `--check` never writes
/// into the tree. A tree without `contracts/ffi` (a throwaway fixture) has
/// nothing to compare; a repository must ship the header, and a missing
/// cbindgen binary is a violation rather than a silent pass.
fn check_ffi_header(root: &Path) -> Vec<Violation> {
    let directory = root.join("contracts/ffi");
    if !directory.is_dir() && !root.join(".git").exists() {
        return Vec::new();
    }
    let header = root.join(FFI_HEADER);
    let committed = match std::fs::read(&header) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return vec![violation(header)];
        }
        Err(error) => {
            return vec![violation(format!(
                "failed to read {}: {error}",
                header.display()
            ))];
        }
    };
    let rendered = match render_ffi_header(root) {
        Ok(bytes) => bytes,
        Err(error) => {
            return vec![violation(format!(
                "cannot regenerate {FFI_HEADER}: {error}"
            ))];
        }
    };
    if committed == rendered {
        Vec::new()
    } else {
        vec![violation(header)]
    }
}

/// Renders the C header with the external `cbindgen` binary.
///
/// cbindgen is deliberately not a Cargo dependency (MPL-2.0); the binary is
/// pinned in `.config/tool-versions.toml` and checked by `xtask doctor`.
///
/// # Errors
///
/// Fails when the temporary directory cannot be created, when `cbindgen`
/// cannot run or exits non-zero, or when its output cannot be read.
pub fn render_ffi_header(root: &Path) -> Result<Vec<u8>> {
    let directory = tempfile::tempdir().context("failed to create a temporary directory")?;
    let output = directory.path().join("fastform.h");
    let result = Command::new("cbindgen")
        .arg("--config")
        .arg(root.join(FFI_CONFIG))
        .arg("--crate")
        .arg("fastform-ffi")
        .arg("--output")
        .arg(&output)
        .arg(root)
        .current_dir(root)
        .output()
        .context("failed to run `cbindgen`; install the pinned version")?;
    if !result.status.success() {
        bail!(
            "cbindgen failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    std::fs::read(&output).context("failed to read the generated header")
}

/// Compares `<root>/tasks/index.md` with a fresh render.
fn check_tasks(root: &Path) -> Vec<Violation> {
    let dir = root.join("tasks");
    if !dir.is_dir() {
        return if root.join(".git").exists() {
            vec![violation(format!(
                "{}: task directory is missing",
                dir.display()
            ))]
        } else {
            Vec::new()
        };
    }
    let expected = match tasks::index_text(&dir) {
        Ok(expected) => expected,
        Err(error) => return vec![violation(error.to_string())],
    };
    let path = dir.join(tasks::INDEX);
    match std::fs::read_to_string(&path) {
        Ok(actual) if actual == expected => Vec::new(),
        Ok(_) => vec![violation(path)],
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![violation(path)],
        Err(error) => vec![violation(format!(
            "failed to read {}: {error}",
            path.display()
        ))],
    }
}

/// Compares the generated JSON Schemas and their registry with a fresh render.
///
/// The schemas are rendered into memory by `fastform-compose`; this function
/// only reads the committed bytes, so `--check` never rewrites a file.
fn check_contracts(root: &Path) -> Vec<Violation> {
    let schema_dir = root.join(fastform_compose::SCHEMA_DIR);
    if !schema_dir.is_dir() && !root.join(".git").exists() {
        return Vec::new();
    }
    let mut files = match fastform_compose::generated_files(root) {
        Ok(files) => files,
        Err(error) => {
            return vec![violation(format!(
                "cannot read the handwritten CDDL oracles: {error}"
            ))];
        }
    };
    files.push((
        PathBuf::from(fastform_diagnostics::CRASH_SCHEMA_PATH),
        fastform_diagnostics::crash_schema(),
    ));
    let mut violations = Vec::new();
    for (relative, expected) in files {
        let path = root.join(relative);
        match std::fs::read(&path) {
            Ok(actual) if actual == expected.as_bytes() => {}
            Ok(_) => violations.push(violation(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                violations.push(violation(path));
            }
            Err(error) => violations.push(violation(format!(
                "failed to read {}: {error}",
                path.display()
            ))),
        }
    }
    violations
}

/// Checks `contracts/ui/*`, the panel normalization table, the UI descriptor
/// fixtures and the generated `UiTokens.swift` against `tokens.json`.
///
/// A throwaway fixture tree without `contracts/ui` and without `.git` has
/// nothing to check. In a repository the directory is required, and every
/// hand edit of `UiTokens.swift` fails the byte comparison.
#[allow(
    clippy::too_many_lines,
    reason = "the UI contract check walks four schema files, tokens and fixtures in one diagnostic pass"
)]
fn check_ui_contracts(root: &Path) -> Vec<Violation> {
    let directory = root.join(fastform_compose::ui::UI_DIR);
    if !directory.is_dir() {
        return if root.join(".git").exists() {
            vec![violation(directory)]
        } else {
            Vec::new()
        };
    }

    let mut violations = Vec::new();
    let schema_files = [
        ("contracts/ui/ui-node.schema.json", true),
        ("contracts/ui/panel.schema.json", true),
        (SLOT_CONTRACT_SCHEMA_PATH, true),
        ("contracts/ui/tokens.json", false),
        ("contracts/ui/panel-normalization.json", false),
    ];
    for (relative, is_schema) in schema_files {
        let path = root.join(relative);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                violations.push(violation(path));
                continue;
            }
            Err(error) => {
                violations.push(violation(format!(
                    "failed to read {}: {error}",
                    path.display()
                )));
                continue;
            }
        };
        let value: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => {
                violations.push(violation(format!(
                    "failed to parse {}: {error}",
                    path.display()
                )));
                continue;
            }
        };
        if is_schema && let Err(error) = fastform_compose::schema::json_schema_validator(&value) {
            violations.push(violation(format!(
                "invalid JSON Schema {}: {error}",
                path.display()
            )));
        }
        if relative == fastform_compose::ui::TOKENS_PATH {
            match fastform_compose::ui::render_ui_tokens(&text) {
                Ok(rendered) => {
                    let tokens_path = root.join(fastform_compose::ui::UI_TOKENS_PATH);
                    match std::fs::read(&tokens_path) {
                        Ok(actual) if actual == rendered.as_bytes() => {}
                        Ok(_) => violations.push(violation(tokens_path)),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            violations.push(violation(tokens_path));
                        }
                        Err(error) => violations.push(violation(format!(
                            "failed to read {}: {error}",
                            tokens_path.display()
                        ))),
                    }
                }
                Err(error) => {
                    violations.push(violation(format!("cannot render UiTokens.swift: {error}")));
                }
            }
        }
    }

    if let Err(error) = fastform_compose::ui::validate_panel_normalization(root) {
        violations.push(violation(format!(
            "{}: {error}",
            root.join(fastform_compose::ui::PANEL_NORMALIZATION_PATH)
                .display()
        )));
    }

    let fixtures = directory.join("fixtures");
    if let Ok(entries) = std::fs::read_dir(&fixtures) {
        let mut paths = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect::<Vec<_>>();
        paths.sort();
        for path in paths {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    violations.push(violation(format!(
                        "failed to read {}: {error}",
                        path.display()
                    )));
                    continue;
                }
            };
            let value: serde_json::Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(error) => {
                    violations.push(violation(format!(
                        "failed to parse {}: {error}",
                        path.display()
                    )));
                    continue;
                }
            };
            if let Err(error) = fastform_compose::ui::validate_ui_node(root, &value) {
                violations.push(violation(format!("{}: {error}", path.display())));
            }
        }
    }

    let invalid = fixtures.join("invalid");
    if let Ok(entries) = std::fs::read_dir(&invalid) {
        let mut paths = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect::<Vec<_>>();
        paths.sort();
        for path in paths {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    violations.push(violation(format!(
                        "failed to read {}: {error}",
                        path.display()
                    )));
                    continue;
                }
            };
            let value: serde_json::Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(error) => {
                    violations.push(violation(format!(
                        "failed to parse {}: {error}",
                        path.display()
                    )));
                    continue;
                }
            };
            if fastform_compose::ui::validate_ui_node(root, &value).is_ok() {
                violations.push(violation(format!(
                    "{}: seeded invalid fixture passed validation",
                    path.display()
                )));
            }
        }
    }

    check_slot_fixtures(root, &mut violations);

    violations
}

/// One codegen violation carrying a diagnostic in the path field.
fn violation(path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule: "codegen",
    }
}

// MARK: - Slot contract fixtures (`design/48 §3.10`, `§4.7`)

/// Repository-relative path of the hand-written slot contract schema.
const SLOT_CONTRACT_SCHEMA_PATH: &str = "contracts/ui/slot-contract.schema.json";

/// Telemetry fields pinned by the slot contract and ring spans.
const TELEMETRY_FIELDS: [&str; 18] = [
    "trace_id",
    "span_id",
    "slot",
    "node",
    "kind",
    "origin",
    "plugin_id",
    "version",
    "cap_slot",
    "cap_generation",
    "deadline",
    "outcome",
    "duration_us",
    "error_code",
    "input_bytes",
    "output_bytes",
    "effect_count",
    "sampled",
];

/// Closed telemetry outcomes.
const SLOT_OUTCOMES: [&str; 10] = [
    "ok",
    "invalid_input",
    "invalid_output",
    "invalid_effect",
    "denied",
    "deadline_exceeded",
    "unresponsive",
    "trap",
    "limit",
    "internal",
];

/// Diagnostic keys the host owns; a diagnostic field may not carry them.
const RESERVED_DIAGNOSTIC_KEYS: [&str; 21] = [
    "trace_id",
    "span_id",
    "slot",
    "node",
    "kind",
    "origin",
    "plugin_id",
    "version",
    "plugin_version",
    "cap_slot",
    "cap_generation",
    "deadline",
    "outcome",
    "duration_us",
    "error_code",
    "input_bytes",
    "output_bytes",
    "effect_count",
    "sampled",
    "payload",
    "pii",
];

/// Validates one slot contract fixture against the schema and its closed
/// semantic invariants.
///
/// # Errors
///
/// Returns the schema or semantic error as text.
pub fn validate_slot_contract(root: &Path, value: &Value) -> Result<(), String> {
    fastform_compose::schema::validate_instance(root, SLOT_CONTRACT_SCHEMA_PATH, value)?;
    if value.get("schema").and_then(Value::as_str) != Some("fastform.slot-contract/1") {
        return Err(String::from("unsupported slot-contract schema version"));
    }
    match value.get("kind").and_then(Value::as_str) {
        Some("invocation") => validate_invocation(root, value),
        Some("command_route_registry") => validate_command_routes(root, value),
        Some("telemetry_matrix") => validate_telemetry_matrix(value),
        other => Err(format!("unknown slot-contract fixture kind {other:?}")),
    }
}

/// Compares the committed slot fixtures against the schema and rejects any
/// seeded invalid fixture that passes validation.
fn check_slot_fixtures(root: &Path, violations: &mut Vec<Violation>) {
    let directory = root
        .join(fastform_compose::ui::UI_DIR)
        .join("fixtures/slot");
    if !directory.is_dir() {
        violations.push(violation(format!(
            "{}: slot fixture directory is missing",
            directory.display()
        )));
        return;
    }
    let mut positives = json_paths(&directory);
    positives.sort();
    if positives.is_empty() {
        violations.push(violation(format!(
            "{}: slot fixture matrix is empty",
            directory.display()
        )));
    }
    for path in positives {
        match read_json_value(&path) {
            Ok(value) => {
                if let Err(error) = validate_slot_contract(root, &value) {
                    violations.push(violation(format!("{}: {error}", path.display())));
                }
            }
            Err(error) => violations.push(violation(error)),
        }
    }

    let invalid_dir = directory.join("invalid");
    if !invalid_dir.is_dir() {
        violations.push(violation(format!(
            "{}: seeded invalid slot fixtures are missing",
            invalid_dir.display()
        )));
        return;
    }
    let mut invalids = json_paths(&invalid_dir);
    invalids.sort();
    for path in invalids {
        match read_json_value(&path) {
            Ok(value) => {
                if validate_slot_contract(root, &value).is_ok() {
                    violations.push(violation(format!(
                        "{}: seeded invalid slot fixture passed validation",
                        path.display()
                    )));
                }
            }
            Err(error) => violations.push(violation(error)),
        }
    }
}

/// `.json` files directly inside `directory`.
fn json_paths(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "json"))
        .collect()
}

/// Reads and parses one JSON file, turning errors into diagnostics.
fn read_json_value(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("failed to parse {}: {error}", path.display()))
}

/// One string field of an object.
fn str_field<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field `{key}`"))
}

/// One array field of an object.
fn arr_field<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing array field `{key}`"))
}

/// One unsigned integer field of an object.
fn u64_field(value: &Value, key: &str) -> Result<u64, String> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing integer field `{key}`"))
}

/// One boolean field of an object.
fn bool_field(value: &Value, key: &str) -> Result<bool, String> {
    value
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing boolean field `{key}`"))
}

/// The closed `(SlotId, SlotKind)` pair table.
fn slot_kind_accepts(slot: Option<&str>, kind: &str) -> bool {
    match kind {
        "render" => slot.is_some_and(|slot| !slot.starts_with("plugin-panel")),
        "command" => slot.is_none_or(|slot| slot == "toolbar" || slot.starts_with("toolbar.")),
        "tool" => slot == Some("canvas"),
        "query" => slot.is_none(),
        "panel" => slot.is_some_and(|slot| {
            matches!(
                slot,
                "plugin-panel.tool-options"
                    | "plugin-panel.inspector"
                    | "plugin-panel.contextual"
                    | "plugin-panel.status"
            )
        }),
        _ => false,
    }
}

/// Expected input contract of a slot kind.
fn expected_input_contract(kind: &str) -> Option<&'static str> {
    match kind {
        "render" => Some("renderInput"),
        "command" => Some("commandInput"),
        "tool" => Some("toolInput"),
        "query" => Some("queryInput"),
        "panel" => Some("panelInput"),
        _ => None,
    }
}

/// Expected output contract of a slot kind.
fn expected_output_contract(kind: &str) -> Option<&'static str> {
    match kind {
        "render" => Some("renderTree"),
        "command" => Some("commandResult"),
        "tool" => Some("toolResult"),
        "query" => Some("queryValue"),
        "panel" => Some("panelTree"),
        _ => None,
    }
}

/// The required capability for `(slot, kind, effect)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CapRequirement {
    Denied,
    Allowed {
        need: Option<&'static str>,
        host_only: bool,
    },
}

/// Mirrors `RequiredCapTable.requiredCap(slot, kind, effect)`.
fn required_cap(slot: Option<&str>, kind: &str, effect: &str) -> CapRequirement {
    if !slot_kind_accepts(slot, kind) {
        return CapRequirement::Denied;
    }
    match kind {
        "panel" => match effect {
            "requestRender" => CapRequirement::Allowed {
                need: Some("ui.panel"),
                host_only: false,
            },
            _ => CapRequirement::Denied,
        },
        "command" => match effect {
            "applyEdit" => CapRequirement::Allowed {
                need: Some("document.write"),
                host_only: false,
            },
            "select" => CapRequirement::Allowed {
                need: Some("document.read = selection"),
                host_only: false,
            },
            "setCamera" | "openDialog" | "focus" | "haptic" | "announce" => {
                CapRequirement::Allowed {
                    need: Some("host.ui"),
                    host_only: true,
                }
            }
            "persistPreference" => CapRequirement::Allowed {
                need: Some("storage.own"),
                host_only: false,
            },
            "requestRender" => CapRequirement::Allowed {
                need: None,
                host_only: false,
            },
            _ => CapRequirement::Denied,
        },
        "tool" => match effect {
            "applyEdit" | "beginTool" | "commitTool" | "cancelTool" => CapRequirement::Allowed {
                need: Some("document.write"),
                host_only: true,
            },
            "select" => CapRequirement::Allowed {
                need: Some("document.read = selection"),
                host_only: true,
            },
            "haptic" => CapRequirement::Allowed {
                need: Some("host.ui"),
                host_only: true,
            },
            "requestRender" => CapRequirement::Allowed {
                need: None,
                host_only: true,
            },
            _ => CapRequirement::Denied,
        },
        _ => CapRequirement::Denied,
    }
}

/// Allowed effect maximum for a pair and origin, mirroring Swift.
fn allowed_effect_maximum(slot: Option<&str>, kind: &str, is_host: bool) -> BTreeSet<&'static str> {
    let mut maximum = BTreeSet::new();
    for effect in [
        "applyEdit",
        "beginTool",
        "commitTool",
        "cancelTool",
        "select",
        "setCamera",
        "openDialog",
        "focus",
        "haptic",
        "announce",
        "persistPreference",
        "requestRender",
    ] {
        if let CapRequirement::Allowed { host_only, .. } = required_cap(slot, kind, effect) {
            if !is_host && host_only {
                continue;
            }
            maximum.insert(effect);
        }
    }
    maximum
}

/// True for a valid i18n key token.
fn is_i18n_key(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (1..=128).contains(&value.len())
        && first.is_ascii_lowercase()
        && characters.all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
}

/// True for a valid stable id token.
fn is_stable_id(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (1..=128).contains(&value.len())
        && (first.is_ascii_alphanumeric())
        && characters.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-'))
}

/// True for a safe diagnostic scalar code token.
fn is_safe_scalar_text(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':' | '+'))
}

/// True for a valid diagnostic field key token.
fn is_diagnostic_key(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (1..=32).contains(&value.len())
        && first.is_ascii_lowercase()
        && characters
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '_' | '.'))
        && !RESERVED_DIAGNOSTIC_KEYS.contains(&value)
}

/// True for a valid diagnostic scalar value.
fn is_diagnostic_scalar(value: &Value) -> bool {
    match value {
        Value::String(text) => is_safe_scalar_text(text),
        Value::Number(number) => number.as_f64().is_some_and(f64::is_finite),
        Value::Bool(_) => true,
        _ => false,
    }
}

/// True for a bounded, PII-free diagnostic or null.
fn is_valid_diagnostic(value: Option<&Value>) -> bool {
    let Some(value) = value else {
        return true;
    };
    if value.is_null() {
        return true;
    }
    let Some(code) = value.get("code").and_then(Value::as_str) else {
        return false;
    };
    if !matches!(
        code,
        "invalid_argument"
            | "limit"
            | "denied"
            | "conflict"
            | "malformed"
            | "unsupported"
            | "internal"
    ) {
        return false;
    }
    let Some(severity) = value.get("severity").and_then(Value::as_str) else {
        return false;
    };
    if !matches!(severity, "info" | "warning" | "error") {
        return false;
    }
    if let Some(key) = value.get("message_key").filter(|key| !key.is_null()) {
        let Some(key) = key.as_str() else {
            return false;
        };
        if !is_i18n_key(key) {
            return false;
        }
    }
    let Some(fields) = value.get("fields").and_then(Value::as_array) else {
        return false;
    };
    if fields.len() > 32 {
        return false;
    }
    fields.iter().all(|field| {
        field
            .get("key")
            .and_then(Value::as_str)
            .is_some_and(is_diagnostic_key)
            && field.get("value").is_some_and(is_diagnostic_scalar)
    })
}

/// True when an edit intent has valid bounded arguments.
fn is_valid_edit_intent(intent: &Value) -> bool {
    let Some(kind) = intent.get("type").and_then(Value::as_str) else {
        return false;
    };
    let ids_valid = |key: &str| {
        intent
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|ids| !ids.is_empty() && ids.len() <= 4096)
    };
    match kind {
        "delete" | "group" => ids_valid("ids"),
        "reorder" => {
            ids_valid("ids")
                && intent
                    .get("arrange")
                    .and_then(Value::as_str)
                    .is_some_and(|arrange| {
                        matches!(arrange, "forward" | "backward" | "front" | "back")
                    })
        }
        "transform" => {
            let finite = |key: &str| {
                intent
                    .get(key)
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite)
            };
            ids_valid("ids")
                && ["dx", "dy", "sx", "sy", "scale", "angle"]
                    .iter()
                    .all(|key| finite(key))
                && intent.get("pivot").is_none_or(|pivot| {
                    pivot.is_null()
                        || (pivot
                            .get("x")
                            .and_then(Value::as_f64)
                            .is_some_and(f64::is_finite)
                            && pivot
                                .get("y")
                                .and_then(Value::as_f64)
                                .is_some_and(f64::is_finite))
                })
        }
        "ungroup" => intent.get("id").is_some_and(is_object),
        _ => false,
    }
}

/// True for a JSON object.
fn is_object(value: &Value) -> bool {
    value.is_object()
}

/// True when effect arguments are valid; mirrors `EffectApplier`.
fn is_valid_effect(effect: &Value) -> bool {
    let Some(kind) = effect.get("kind").and_then(Value::as_str) else {
        return false;
    };
    match kind {
        "applyEdit" => effect.get("intent").is_some_and(is_valid_edit_intent),
        "select" => effect.get("selection").is_some_and(|selection| {
            selection
                .get("ids")
                .and_then(Value::as_array)
                .is_some_and(|ids| ids.len() <= 4096)
                && selection.get("bounds").is_none_or(|bounds| {
                    bounds.is_null()
                        || ["x", "y", "w", "h"].iter().all(|key| {
                            bounds
                                .get(key)
                                .and_then(Value::as_f64)
                                .is_some_and(f64::is_finite)
                        })
                })
        }),
        "setCamera" => effect.get("camera").is_some_and(|camera| {
            let center_ok = camera.get("center").is_some_and(|center| {
                center
                    .get("x")
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite)
                    && center
                        .get("y")
                        .and_then(Value::as_f64)
                        .is_some_and(f64::is_finite)
            });
            let zoom_ok = camera
                .get("zoom")
                .and_then(Value::as_f64)
                .is_some_and(|zoom| zoom.is_finite() && (0.1..=8.0).contains(&zoom));
            center_ok && zoom_ok
        }),
        "focus" => effect
            .get("node")
            .and_then(Value::as_str)
            .is_some_and(is_stable_id),
        "persistPreference" => effect.get("value").is_some_and(|value| {
            match value.get("type").and_then(Value::as_str) {
                Some("flag") => value.get("value").is_some_and(Value::is_boolean),
                Some("number") => value
                    .get("value")
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite),
                Some("text") => value
                    .get("value")
                    .and_then(Value::as_str)
                    .is_some_and(is_safe_scalar_text),
                _ => false,
            }
        }),
        "beginTool" | "commitTool" | "cancelTool" | "haptic" | "announce" | "openDialog"
        | "requestRender" => true,
        _ => false,
    }
}

/// Parsed origin and authority for one invocation fixture.
struct OriginView<'a> {
    is_host: bool,
    plugin_id: Option<&'a str>,
    has_cap: bool,
    cap_slot: Option<u64>,
    cap_generation: Option<u64>,
    token_valid: bool,
    grants: BTreeSet<&'a str>,
}

impl<'a> OriginView<'a> {
    fn parse(call: &'a Value, authority: &'a Value) -> Result<Self, String> {
        let origin = call
            .get("origin")
            .ok_or_else(|| String::from("missing call origin"))?;
        let is_host = str_field(origin, "kind")? == "host";
        let plugin_id = if is_host {
            None
        } else {
            Some(str_field(origin, "plugin_id")?)
        };
        let cap = origin.get("cap").filter(|cap| !cap.is_null());
        let (has_cap, cap_slot, cap_generation) = match cap {
            Some(cap) => (
                true,
                Some(u64_field(cap, "slot")?),
                Some(u64_field(cap, "generation")?),
            ),
            None => (false, None, None),
        };
        let grants = arr_field(authority, "grants")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        Ok(Self {
            is_host,
            plugin_id,
            has_cap,
            cap_slot,
            cap_generation,
            token_valid: bool_field(authority, "token_valid")?,
            grants,
        })
    }
}

/// Authorizes one effect; returns the failing outcome name.
fn authorize_effect(
    effect: &Value,
    call: &Value,
    origin: &OriginView<'_>,
) -> Result<(), &'static str> {
    let kind = str_field(effect, "kind").map_err(|_| "invalid_effect")?;
    let slot = call.get("slot").and_then(Value::as_str);
    let call_kind = str_field(call, "kind").map_err(|_| "invalid_input")?;
    match required_cap(slot, call_kind, kind) {
        CapRequirement::Denied => Err("denied"),
        CapRequirement::Allowed { need, host_only } => {
            if !origin.is_host {
                if origin.has_cap && !origin.token_valid {
                    return Err("denied");
                }
                if host_only {
                    return Err("denied");
                }
                if let Some(need) = need
                    && (!origin.has_cap || !origin.token_valid || !origin.grants.contains(need))
                {
                    return Err("denied");
                }
                if kind == "persistPreference" {
                    let key = effect
                        .get("key")
                        .and_then(Value::as_str)
                        .ok_or("invalid_effect")?;
                    let namespace = key
                        .strip_prefix("plugin.")
                        .and_then(|rest| rest.rsplit_once('.'))
                        .map(|(namespace, _)| namespace);
                    if namespace != origin.plugin_id {
                        return Err("denied");
                    }
                }
            }
            let allowed = arr_field(call, "allowed_effects")
                .map_err(|_| "invalid_input")?
                .iter()
                .filter_map(Value::as_str)
                .collect::<BTreeSet<_>>();
            if !allowed.contains(kind) {
                return Err("invalid_effect");
            }
            Ok(())
        }
    }
}

/// Simulates `SlotRuntime.invoke` + `EffectApplier` for one fixture.
///
/// Returns `(outcome, applied_effects, document_mutated)`.
#[allow(
    clippy::too_many_lines,
    reason = "the fixture simulator mirrors the invoke validation, authorization and atomic apply order in one linear pass"
)]
fn simulate_invocation(value: &Value) -> Result<(String, usize, bool), String> {
    let call = value
        .get("call")
        .ok_or_else(|| String::from("missing call"))?;
    let handler = value
        .get("handler")
        .ok_or_else(|| String::from("missing handler"))?;
    let authority = value
        .get("authority")
        .ok_or_else(|| String::from("missing authority"))?;
    let origin = OriginView::parse(call, authority)?;

    let slot = call.get("slot").and_then(Value::as_str);
    let kind = str_field(call, "kind")?;
    let input_contract = str_field(call, "input_contract")?;
    let output_contract = str_field(call, "output_contract")?;
    let deadline_us = u64_field(call, "deadline_us")?;
    let node = str_field(call, "node")?;
    let allowed_values = arr_field(call, "allowed_effects")?;
    let allowed: Vec<&str> = allowed_values.iter().filter_map(Value::as_str).collect();
    let unique_allowed = allowed.iter().collect::<BTreeSet<_>>().len() == allowed.len();
    let maximum = allowed_effect_maximum(slot, kind, origin.is_host);
    let allowed_valid = allowed.iter().all(|effect| maximum.contains(effect));
    let pair_valid = slot_kind_accepts(slot, kind);
    let contracts_valid = expected_input_contract(kind) == Some(input_contract)
        && expected_output_contract(kind) == Some(output_contract);
    let diagnostic_valid = is_valid_diagnostic(call.get("diagnostic"));
    let call_valid = pair_valid
        && contracts_valid
        && deadline_us > 0
        && is_stable_id(node)
        && unique_allowed
        && allowed_valid
        && diagnostic_valid;

    if !call_valid {
        return Ok((String::from("invalid_input"), 0, false));
    }
    if !origin.is_host && origin.has_cap && !origin.token_valid {
        return Ok((String::from("denied"), 0, false));
    }
    if bool_field(handler, "watchdog_fires")? {
        return Ok((String::from("unresponsive"), 0, false));
    }
    if u64_field(handler, "delay_us")? > deadline_us {
        return Ok((String::from("deadline_exceeded"), 0, false));
    }
    if str_field(handler, "result")? == "failure" {
        let error = handler
            .get("error")
            .and_then(Value::as_str)
            .ok_or_else(|| String::from("failure handler without error"))?;
        return Ok((error.to_owned(), 0, false));
    }

    let output = handler
        .get("output")
        .filter(|output| output.is_object())
        .ok_or_else(|| String::from("ok handler without output"))?;
    if str_field(output, "contract")? != output_contract {
        return Ok((String::from("invalid_output"), 0, false));
    }
    if u64_field(output, "byte_count")? > 1_048_576 {
        return Ok((String::from("invalid_output"), 0, false));
    }
    if !is_valid_diagnostic(output.get("diagnostic")) {
        return Ok((String::from("invalid_output"), 0, false));
    }
    let effects = arr_field(output, "effects")?;
    if effects
        .iter()
        .filter(|effect| effect.get("kind").and_then(Value::as_str) == Some("applyEdit"))
        .count()
        > 1
    {
        return Ok((String::from("invalid_effect"), 0, false));
    }
    for effect in effects {
        if let Err(outcome) = authorize_effect(effect, call, &origin) {
            return Ok((outcome.to_owned(), 0, false));
        }
        if !is_valid_effect(effect) {
            return Ok((String::from("invalid_effect"), 0, false));
        }
    }
    let mutated = effects
        .iter()
        .any(|effect| effect.get("kind").and_then(Value::as_str) == Some("applyEdit"));
    Ok((String::from("ok"), effects.len(), mutated))
}

/// Validates one invocation fixture against the runtime invariants.
#[allow(
    clippy::too_many_lines,
    reason = "the invocation fixture check validates call, handler, expectation and telemetry in one readable pass"
)]
fn validate_invocation(root: &Path, value: &Value) -> Result<(), String> {
    let call = value
        .get("call")
        .ok_or_else(|| String::from("missing call"))?;
    let expectation = value
        .get("expectation")
        .ok_or_else(|| String::from("missing expectation"))?;
    let telemetry = value
        .get("telemetry")
        .ok_or_else(|| String::from("missing telemetry"))?;
    let authority = value
        .get("authority")
        .ok_or_else(|| String::from("missing authority"))?;
    let origin = OriginView::parse(call, authority)?;
    let slot = call.get("slot").and_then(Value::as_str);
    let kind = str_field(call, "kind")?;
    let expected_result = str_field(expectation, "result")?;
    let expected_applied = usize::try_from(u64_field(expectation, "applied_effects")?)
        .map_err(|_| String::from("applied_effects overflow"))?;
    let expected_mutated = bool_field(expectation, "document_mutated")?;

    let (actual, applied, mutated) = simulate_invocation(value)?;
    if actual != expected_result {
        return Err(format!(
            "expectation result `{expected_result}` disagrees with simulated `{actual}`"
        ));
    }
    if applied != expected_applied {
        return Err(format!(
            "expectation applied_effects {expected_applied} disagrees with simulated {applied}"
        ));
    }
    if mutated != expected_mutated {
        return Err(format!(
            "expectation document_mutated {expected_mutated} disagrees with simulated {mutated}"
        ));
    }

    if u64_field(telemetry, "spans")? != 1 {
        return Err(String::from("every invoke emits exactly one span"));
    }
    if str_field(telemetry, "outcome")? != expected_result {
        return Err(String::from("telemetry outcome disagrees with expectation"));
    }
    if str_field(telemetry, "kind")? != kind {
        return Err(String::from("telemetry kind disagrees with call kind"));
    }
    let expected_slot = slot.unwrap_or("none");
    if str_field(telemetry, "slot")? != expected_slot {
        return Err(String::from("telemetry slot disagrees with call slot"));
    }
    let expected_origin = if origin.is_host { "host" } else { "plugin" };
    if str_field(telemetry, "origin")? != expected_origin {
        return Err(String::from("telemetry origin disagrees with call origin"));
    }
    let telemetry_plugin = telemetry.get("plugin_id").and_then(Value::as_str);
    if telemetry_plugin != origin.plugin_id {
        return Err(String::from(
            "telemetry plugin_id must come from the host registry",
        ));
    }
    let telemetry_cap_slot = telemetry.get("cap_slot").and_then(Value::as_u64);
    let telemetry_cap_generation = telemetry.get("cap_generation").and_then(Value::as_u64);
    if telemetry_cap_slot != origin.cap_slot || telemetry_cap_generation != origin.cap_generation {
        return Err(String::from(
            "telemetry capability fields disagree with origin token",
        ));
    }
    let expected_error = if expected_result == "ok" {
        None
    } else {
        Some(expected_result)
    };
    if telemetry.get("error_code").and_then(Value::as_str) != expected_error {
        return Err(String::from("telemetry error_code disagrees with outcome"));
    }
    if !origin.is_host && telemetry.get("version").is_none_or(Value::is_null) {
        return Err(String::from("plugin telemetry requires the host version"));
    }
    let _ = root;
    Ok(())
}

/// Built-in command ids from the committed UI schema.
fn builtin_command_ids(root: &Path) -> Result<Vec<String>, String> {
    let path = root.join("contracts/ui/ui-node.schema.json");
    let value = read_json_value(&path)?;
    let ids = value
        .pointer("/$defs/CommandId/enum")
        .and_then(Value::as_array)
        .ok_or_else(|| String::from("ui-node.schema.json has no CommandId enum"))?;
    let commands: Vec<String> = ids
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if commands.len() != 48 {
        return Err(format!(
            "ui-node.schema.json CommandId enum has {} entries, expected 48",
            commands.len()
        ));
    }
    Ok(commands)
}

/// Validates the command-route registry fixture.
fn validate_command_routes(root: &Path, value: &Value) -> Result<(), String> {
    let builtins = builtin_command_ids(root)?;
    let builtin_set: BTreeSet<&str> = builtins.iter().map(String::as_str).collect();
    let host: Vec<&str> = arr_field(value, "host_commands")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let host_set: BTreeSet<&str> = host.iter().copied().collect();
    if host.len() != builtins.len() || host_set.len() != host.len() || host_set != builtin_set {
        return Err(String::from(
            "host_commands must list every built-in CommandId exactly once",
        ));
    }
    let mut plugin_commands = BTreeSet::new();
    for entry in arr_field(value, "plugin_commands")? {
        let command = str_field(entry, "command")?;
        if !command.starts_with("plugin.") || builtin_set.contains(command) {
            return Err(format!("plugin route `{command}` must be a plugin command"));
        }
        if !plugin_commands.insert(command) {
            return Err(format!("duplicate plugin route `{command}`"));
        }
        if str_field(entry, "route")? != "slot.command" {
            return Err(format!(
                "plugin command `{command}` must route to slot.command"
            ));
        }
    }
    for unknown in arr_field(value, "unknown_commands")? {
        let command = unknown
            .as_str()
            .ok_or_else(|| String::from("unknown command must be a string"))?;
        if builtin_set.contains(command) || plugin_commands.contains(command) {
            return Err(format!(
                "unknown command `{command}` is actually registered"
            ));
        }
    }
    let expect = value
        .get("expect")
        .ok_or_else(|| String::from("missing expect"))?;
    if !bool_field(expect, "unknown_rejected")? || !bool_field(expect, "duplicates_rejected")? {
        return Err(String::from(
            "command-route expectations must reject unknown/duplicates",
        ));
    }
    Ok(())
}

/// Validates the telemetry matrix fixture against the host bounds.
fn validate_telemetry_matrix(value: &Value) -> Result<(), String> {
    let outcomes: Vec<&str> = arr_field(value, "outcomes")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let expected_outcomes: BTreeSet<&str> = SLOT_OUTCOMES.into_iter().collect();
    let outcome_set: BTreeSet<&str> = outcomes.iter().copied().collect();
    if outcomes.len() != SLOT_OUTCOMES.len() || outcome_set != expected_outcomes {
        return Err(String::from("telemetry matrix must cover every outcome"));
    }
    let fields: Vec<&str> = arr_field(value, "fields")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if fields != TELEMETRY_FIELDS {
        return Err(String::from(
            "telemetry fields drift from the host span schema",
        ));
    }
    let forbidden: BTreeSet<&str> = arr_field(value, "forbidden")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for required in ["payload", "pii", "strings", "obj_ids", "paths", "network"] {
        if !forbidden.contains(required) {
            return Err(format!("telemetry forbidden list must name `{required}`"));
        }
    }
    if fields.iter().any(|field| forbidden.contains(field)) {
        return Err(String::from(
            "telemetry cannot both require and forbid a field",
        ));
    }
    let sampling = value
        .get("sampling")
        .ok_or_else(|| String::from("missing sampling"))?;
    if u64_field(sampling, "errors_percent")? != 100
        || u64_field(sampling, "ok_percent_release")? != 1
        || u64_field(sampling, "ok_percent_debug")? != 100
    {
        return Err(String::from("telemetry sampling policy drift"));
    }
    let ring = value
        .get("ring")
        .ok_or_else(|| String::from("missing ring"))?;
    if u64_field(ring, "max_spans")? != 1024
        || u64_field(ring, "max_bytes")? != 262_144
        || str_field(ring, "drop_policy")? != "oldest"
        || bool_field(ring, "network")?
    {
        return Err(String::from("telemetry ring policy drift"));
    }
    if !bool_field(value, "span_on_every_path")? {
        return Err(String::from("span_on_every_path must hold"));
    }
    let redaction = value
        .get("redaction")
        .ok_or_else(|| String::from("missing redaction"))?;
    if !bool_field(redaction, "host_authoritative")?
        || !bool_field(redaction, "plugin_cannot_disable_or_spoof")?
        || !bool_field(redaction, "fields_are_codes_counts_sizes_only")?
    {
        return Err(String::from("telemetry redaction invariants must hold"));
    }
    Ok(())
}
