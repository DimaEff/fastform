//! The gate's own configuration is pinned by a BLAKE3 digest.
//!
//! Exactly these policy and tooling inputs are protected:
//!
//! - `Cargo.toml`
//! - `clippy.toml`
//! - `deny.toml`
//! - `rust-toolchain.toml`
//! - `mise.toml`
//! - `.config/supply-chain.toml`
//! - `.config/nextest.toml`
//! - `.config/tool-versions.toml`
//! - `.cargo/**`
//! - `.ast-grep/**`
//! - `.github/workflows/**`
//! - `.githooks/**`
//! - `xtask/**`
//!
//! Editing any of them without re-pinning `.config/policy.blake3` is a
//! violation, and the commit that re-pins the digest must say `gate-change` in
//! its message. Otherwise an agent could quietly weaken a gate and pass
//! `verify`.
//!
//! Mutable artifacts that change on ordinary reviewed work are deliberately
//! outside the set: `.config/test-manifest.toml` (written by
//! `xtask test-manifest`), `golden/manifest.blake3` (written by `golden bless`
//! and `golden compare`), `tasks/index.md` (written by `xtask tasks index`),
//! and `.config/policy.blake3` itself (self-reference is impossible). They are
//! protected by their own checks; including them would force `gate-change` on
//! every recorded test, blessed golden, or regenerated index.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use walkdir::WalkDir;

use super::Violation;
use crate::git;

/// File that stores the pinned digest.
pub const POLICY_FILE: &str = ".config/policy.blake3";

/// Files and directories covered by the digest; the module doc is the
/// authoritative list.
pub const PROTECTED: [&str; 13] = [
    "Cargo.toml",
    "clippy.toml",
    "deny.toml",
    "rust-toolchain.toml",
    "mise.toml",
    ".config/supply-chain.toml",
    ".config/nextest.toml",
    ".config/tool-versions.toml",
    ".cargo",
    ".ast-grep",
    ".github/workflows",
    ".githooks",
    "xtask",
];

/// Marker that must appear in the commit which re-pins the digest.
pub const GATE_CHANGE_MARKER: &str = "gate-change";

/// Compares the working tree with the pinned digest and checks the commit.
///
/// # Errors
///
/// Never fails; every failure is a violation so the L2 registry can report it.
pub fn run(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Returns every policy-digest violation.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();

    let pinned = match std::fs::read_to_string(root.join(POLICY_FILE)) {
        Ok(text) => text.trim().to_owned(),
        Err(error) => {
            violations.push(violation(format!("cannot read {POLICY_FILE}: {error}")));
            return violations;
        }
    };
    let current = match current_digest(root) {
        Ok(digest) => digest,
        Err(error) => {
            violations.push(violation(error.to_string()));
            return violations;
        }
    };
    if pinned != current {
        violations.push(violation(format!(
            "protected files changed: pinned {pinned}, current {current}; \
             run `xtask doctor --write-policy` and commit with `{GATE_CHANGE_MARKER}`"
        )));
    }

    match digest_changed_in_head(root) {
        Ok(false) => {}
        Ok(true) => match head_message(root) {
            Ok(message) if message.contains(GATE_CHANGE_MARKER) => {}
            Ok(_) => violations.push(violation(format!(
                "{POLICY_FILE} changed in HEAD without `{GATE_CHANGE_MARKER}` in the commit message"
            ))),
            Err(error) => violations.push(violation(error.to_string())),
        },
        Err(error) => violations.push(violation(error.to_string())),
    }

    violations
}

/// Computes the BLAKE3 digest of every protected file in the working tree.
///
/// Each file contributes its `/`-separated repository-relative path followed
/// by its bytes, both NUL-terminated, so a file rename changes the digest and
/// no two file sequences can collide without hashing the same input.
///
/// # Errors
///
/// Fails when a protected file cannot be read or walked.
pub fn current_digest(root: &Path) -> Result<String> {
    let mut files = Vec::new();
    for protected in PROTECTED {
        let path = root.join(protected);
        if path.is_file() {
            files.push(relative_path(root, &path)?);
        } else if path.is_dir() {
            for entry in WalkDir::new(&path) {
                let entry = entry.with_context(|| format!("failed to walk {}", path.display()))?;
                if entry.file_type().is_file() {
                    files.push(relative_path(root, entry.path())?);
                }
            }
        }
    }
    files.sort();

    let mut hasher = blake3::Hasher::new();
    for relative in files {
        let bytes = std::fs::read(root.join(&relative))
            .with_context(|| format!("failed to read protected file {relative}"))?;
        hasher.update(relative.as_bytes());
        hasher.update(&[0]);
        hasher.update(&bytes);
        hasher.update(&[0]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Writes the digest of the current protected files.
///
/// # Errors
///
/// Refuses while `CI=true` and fails when the digest cannot be computed or the
/// file cannot be written.
pub fn write(root: &Path, ci: bool) -> Result<()> {
    anyhow::ensure!(
        !ci,
        "refusing to rewrite {POLICY_FILE} with CI=true: the digest is a human decision"
    );
    let digest = current_digest(root)?;
    let path = root.join(POLICY_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    std::fs::write(&path, format!("{digest}\n"))
        .with_context(|| format!("failed to write {}", path.display()))
}

/// Whether HEAD changed the digest file relative to its parent (or is the
/// root commit that introduced it).
fn digest_changed_in_head(root: &Path) -> Result<bool> {
    let listing = git::text(
        root,
        &[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-only",
            "-r",
            "HEAD",
            "--",
            POLICY_FILE,
        ],
    )?;
    Ok(!listing.is_empty())
}

/// The full message of HEAD.
fn head_message(root: &Path) -> Result<String> {
    git::text(root, &["log", "-1", "--format=%B"])
}

/// Repository-relative path with `/` separators.
fn relative_path(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is outside {}", path.display(), root.display()))?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

/// One policy-digest violation.
fn violation(message: impl Into<PathBuf>) -> Violation {
    Violation {
        path: message.into(),
        line: 0,
        rule: "policy-digest",
    }
}
