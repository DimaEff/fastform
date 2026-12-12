//! GitHub Actions workflows: an explicit, minimal top-level permission set,
//! no `pull_request_target`, then the external linters in a repository.
//!
//! The permissions rule is pure YAML and never depends on `actionlint` or
//! `zizmor` being present, so it works in a fixture and cannot be skipped by
//! removing a tool from `PATH`. In a repository the two linters must be
//! installed: a missing tool is a violation, the same policy as clippy, shear,
//! and deny.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde_yaml_ng::Value;

use super::{Violation, tool_violations};

/// Directory that owns the workflows.
const DIR: &str = ".github/workflows";

/// External linters that must run in a repository.
const TOOLS: [&str; 2] = ["actionlint", "zizmor"];

/// Scans every workflow under `<root>/.github/workflows`.
///
/// A non-git fixture without the directory has nothing to check. In a
/// repository the directory must exist. The external linters run only in a
/// repository, so fixtures exercise the pure rule without depending on the
/// host's tool set.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let dir = root.join(DIR);
    if !dir.is_dir() {
        return if root.join(".git").exists() {
            vec![violation(DIR)]
        } else {
            Vec::new()
        };
    }

    let files = match workflow_files(&dir) {
        Ok(files) => files,
        Err(error) => return vec![violation(error)],
    };
    let mut violations = Vec::new();
    for file in &files {
        match std::fs::read_to_string(file) {
            Ok(text) => violations.extend(permission_violations(file, &text)),
            Err(error) => violations.push(violation(format!(
                "failed to read {}: {error}",
                file.display()
            ))),
        }
    }
    violations.extend(external_tools(root, &files));
    violations
}

/// Registry adapter with the uniform check signature.
///
/// # Errors
///
/// Never fails; findings are violations.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Every `*.yml`/`*.yaml` file under `dir`, sorted.
fn workflow_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("failed to read {}: {error}", dir.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("failed to read {}: {error}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let supported = path
            .extension()
            .is_some_and(|extension| extension == "yml" || extension == "yaml");
        if supported {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// The pure permissions rule.
///
/// A workflow must carry a top-level `permissions:` mapping. The mapping may
/// be empty (the documented `permissions: {}` default) or contain explicit
/// scopes, but it may not grant `write-all`, it may not grant `cache: write`,
/// and the workflow may not be triggered by `pull_request_target` (which runs
/// with a write token for the base repository).
#[must_use]
pub fn permission_violations(file: &Path, text: &str) -> Vec<Violation> {
    let document = match serde_yaml_ng::from_str::<Value>(text) {
        Ok(document) => document,
        Err(error) => {
            return vec![violation(format!(
                "{}: invalid YAML: {error}",
                file.display()
            ))];
        }
    };
    let Value::Mapping(map) = document else {
        return vec![workflow_violation(file)];
    };

    let permissions_key = Value::String("permissions".to_owned());
    let mut violations = Vec::new();
    match map.get(&permissions_key) {
        Some(Value::Mapping(scopes)) => {
            for (scope, value) in scopes {
                let (Some(scope), Some(value)) = (scope.as_str(), value.as_str()) else {
                    violations.push(workflow_violation(file));
                    continue;
                };
                if value == "write-all" || (scope == "cache" && value == "write") {
                    violations.push(workflow_violation(file));
                }
            }
        }
        // A missing key, `permissions: write-all`, `permissions: read-all`,
        // and any other scalar/sequence form are not the documented mapping.
        None | Some(_) => violations.push(workflow_violation(file)),
    }
    if triggers_pull_request_target(&map) {
        violations.push(workflow_violation(file));
    }
    violations
}

/// Whether the workflow declares the `pull_request_target` trigger in any of
/// the three YAML forms (a scalar, a sequence, or a mapping key).
fn triggers_pull_request_target(map: &serde_yaml_ng::Mapping) -> bool {
    let on_key = Value::String("on".to_owned());
    let Some(on) = map.get(&on_key) else {
        return false;
    };
    match on {
        Value::String(trigger) => trigger == "pull_request_target",
        Value::Sequence(triggers) => triggers
            .iter()
            .any(|trigger| trigger.as_str() == Some("pull_request_target")),
        Value::Mapping(triggers) => {
            let trigger = Value::String("pull_request_target".to_owned());
            triggers.contains_key(&trigger)
        }
        _ => false,
    }
}

/// Runs `actionlint` and `zizmor` in a repository.
///
/// Both receive the workflow files explicitly. `actionlint` with no arguments
/// looks for a git project and fails in a fixture that is not a repository;
/// the paths are absolute so `current_dir(root)` cannot double-prefix them. A
/// missing tool is a violation, not a skip.
fn external_tools(root: &Path, files: &[PathBuf]) -> Vec<Violation> {
    if files.is_empty() || !root.join(".git").exists() {
        return Vec::new();
    }
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|file| std::path::absolute(file).unwrap_or_else(|_| file.clone()))
        .collect();

    let mut violations = Vec::new();
    for tool in TOOLS {
        if !installed(tool) {
            violations.push(Violation {
                path: PathBuf::from(format!("{tool}: not installed")),
                line: 0,
                rule: "workflows-tool",
            });
            continue;
        }
        let mut command = Command::new(tool);
        command.args(&paths);
        violations.extend(tool_violations("workflows", root, &mut command));
    }
    violations
}

/// Whether a tool can be spawned at all.
///
/// A non-zero `--version` still proves the binary exists; only a spawn error
/// means it is missing.
fn installed(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok()
}

/// One violation carrying a diagnostic in the path field.
fn violation(path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule: "workflows",
    }
}

/// One pure-rule violation pointing at the workflow file.
fn workflow_violation(file: &Path) -> Violation {
    Violation {
        path: file.to_path_buf(),
        line: 0,
        rule: "workflows",
    }
}
