//! GitHub Actions workflows: an explicit top-level permission set, then the
//! external linters when they are installed.
//!
//! The permissions rule is the self-test all the way down: it is pure YAML and
//! never depends on `actionlint` or `zizmor` being present. The linters add
//! depth on machines that have them, but a missing tool is not a pass or a
//! failure of this check.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde_yaml_ng::Value;

use super::{Violation, tool_violations};

/// Directory that owns the workflows.
const DIR: &str = ".github/workflows";

/// Scans every workflow under `<root>/.github/workflows`.
///
/// A non-git fixture without the directory has nothing to check. In a
/// repository the directory must exist.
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

/// Requires a top-level `permissions:` mapping key.
fn permission_violations(file: &Path, text: &str) -> Vec<Violation> {
    match serde_yaml_ng::from_str::<Value>(text) {
        Ok(Value::Mapping(map)) => {
            let key = Value::String("permissions".to_owned());
            if map.contains_key(&key) {
                Vec::new()
            } else {
                vec![Violation {
                    path: file.to_path_buf(),
                    line: 0,
                    rule: "workflows",
                }]
            }
        }
        Ok(_) => vec![Violation {
            path: file.to_path_buf(),
            line: 0,
            rule: "workflows",
        }],
        Err(error) => vec![violation(format!(
            "{}: invalid YAML: {error}",
            file.display()
        ))],
    }
}

/// Runs `actionlint` and `zizmor` when they exist on `PATH`.
///
/// Both receive the workflow files explicitly. `actionlint` with no arguments
/// looks for a git project and fails in a fixture that is not a repository;
/// the paths are absolute so `current_dir(root)` cannot double-prefix them.
fn external_tools(root: &Path, files: &[PathBuf]) -> Vec<Violation> {
    if files.is_empty() {
        return Vec::new();
    }
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|file| std::path::absolute(file).unwrap_or_else(|_| file.clone()))
        .collect();

    let mut violations = Vec::new();
    if installed("actionlint") {
        let mut command = Command::new("actionlint");
        command.args(&paths);
        violations.extend(tool_violations("workflows", root, &mut command));
    }
    if installed("zizmor") {
        let mut command = Command::new("zizmor");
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
