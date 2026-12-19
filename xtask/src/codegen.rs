//! `xtask codegen`: generated files must match their source.
//!
//! M0 generated only `tasks/index.md`; M1 adds the JSON Schemas and their
//! registry plus the cbindgen C header. `--check` regenerates in memory or in
//! a temporary file and compares bytes, so a hand edit fails L1. The command
//! never writes into the repository: regeneration of the schemas is an
//! explicit `fastform_compose::generate_all` call, and the header is rendered
//! by the external `cbindgen` binary into a temporary directory.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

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
    let files = match fastform_compose::generated_files(root) {
        Ok(files) => files,
        Err(error) => {
            return vec![violation(format!(
                "cannot read the handwritten CDDL oracles: {error}"
            ))];
        }
    };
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
