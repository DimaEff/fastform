//! `xtask golden`: the BLAKE3 manifest that pins golden data.
//!
//! A golden file is data, not a snapshot the implementation may refresh on its
//! own: only a human runs `golden bless`. The manifest is
//! `<blake3>  <relative-path>`, one line per file, sorted by path; paths are
//! relative to the golden root and use `/` separators. The manifest never
//! hashes itself.
//!
//! M0 only compares bytes within one checkout. Cross-target comparison
//! (`x86_64`/`aarch64`/`wasm32`) is M2 work and is recorded as a gap in the report,
//! not faked here (controller ruling 17).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use walkdir::WalkDir;

use crate::checks::Violation;

/// Default directory whose files the manifest covers.
pub const DEFAULT_ROOT: &str = "golden";

/// Manifest file name inside the golden root.
pub const MANIFEST_NAME: &str = "manifest.blake3";

/// Documentation at the golden root; it explains the format and is not data.
pub const ROOT_DOC_NAME: &str = "README.md";

/// Result of walking a golden tree: path to BLAKE3, both keyed by the
/// repository-relative path with `/` separators.
type Entries = BTreeMap<String, String>;

/// Writes a manifest for every data file under `root`, excluding `manifest`
/// itself and the golden root's `README.md` documentation.
///
/// Returns the number of hashed files.
///
/// # Errors
///
/// Fails when `root` cannot be walked, a non-regular entry is found, a path is
/// not valid UTF-8, a file cannot be read, or the manifest cannot be written.
pub fn write_manifest(root: &Path, manifest: &Path) -> Result<usize> {
    let root = absolute(root);
    let manifest = absolute(manifest);
    let entries = hash_tree(&root, &manifest)?;

    let mut text = String::new();
    for (path, hash) in &entries {
        text.push_str(hash);
        text.push_str("  ");
        text.push_str(path);
        text.push('\n');
    }
    if let Some(parent) = manifest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    std::fs::write(&manifest, text)
        .with_context(|| format!("failed to write {}", manifest.display()))?;
    Ok(entries.len())
}

/// Compares the files under `root` with the manifest and returns the first
/// mismatch in path order.
///
/// A missing file, an extra file, and a changed file are all mismatches.
///
/// # Errors
///
/// Fails when the manifest or a hashed file cannot be read, the manifest is
/// malformed, or the tree differs from the manifest.
pub fn compare(root: &Path, manifest: &Path) -> Result<()> {
    let root = absolute(root);
    let manifest = absolute(manifest);
    let expected = read_manifest(&manifest)?;
    let current = hash_tree(&root, &manifest)?;

    let paths = expected
        .keys()
        .chain(current.keys())
        .collect::<BTreeSet<&String>>();
    for path in paths {
        match (expected.get(path), current.get(path)) {
            (Some(want), Some(have)) if want != have => {
                bail!("golden mismatch: {path}: changed (manifest {want}, file {have})");
            }
            (Some(_), None) => bail!("golden mismatch: {path}: missing from the working tree"),
            (None, Some(_)) => bail!("golden mismatch: {path}: extra file not in the manifest"),
            (Some(_), Some(_)) | (None, None) => {}
        }
    }
    Ok(())
}

/// L2 registry check: compare `<root>/golden` with its manifest.
///
/// This is intentionally the same code the CLI runs, so the gate and
/// `xtask golden compare` cannot disagree.
#[must_use]
pub fn check(root: &Path) -> Vec<Violation> {
    let golden_root = root.join(DEFAULT_ROOT);
    let manifest = golden_root.join(MANIFEST_NAME);
    match compare(&golden_root, &manifest) {
        Ok(()) => Vec::new(),
        Err(error) => vec![Violation {
            path: error.to_string().into(),
            line: 0,
            rule: "golden",
        }],
    }
}

/// Registry adapter with the uniform check signature.
///
/// # Errors
///
/// Never fails; findings are violations.
pub fn run_check(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root))
}

/// Whether `bless` may rewrite the manifest, using `get` for the environment.
///
/// Blessing is human-only: `CI=true` always refuses, and `GOLDEN_BLESS` must
/// be exactly `human`.
///
/// # Errors
///
/// Fails in CI or when `GOLDEN_BLESS` is not `human`.
pub fn bless_allowed_with(get: impl Fn(&str) -> Option<String>) -> Result<()> {
    if get("CI").is_some_and(|value| value == "true") {
        bail!("golden bless is forbidden in CI (CI=true)");
    }
    if get("GOLDEN_BLESS").as_deref() != Some("human") {
        bail!("golden bless requires GOLDEN_BLESS=human; only a human may bless golden data");
    }
    Ok(())
}

/// [`bless_allowed_with`] over the process environment.
///
/// # Errors
///
/// Fails in CI or when `GOLDEN_BLESS` is not `human`.
pub fn bless_allowed() -> Result<()> {
    bless_allowed_with(|key| std::env::var(key).ok())
}

/// Reads and validates a manifest into a path-to-hash map.
fn read_manifest(path: &Path) -> Result<Entries> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let mut entries = Entries::new();
    let mut previous: Option<&str> = None;
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        ensure!(
            !line.is_empty(),
            "{}: line {number}: empty line",
            path.display()
        );
        let Some((hash, entry)) = line.split_once("  ") else {
            bail!(
                "{}: line {number}: expected `<blake3>  <relative-path>`",
                path.display()
            );
        };
        ensure!(
            is_blake3(hash),
            "{}: line {number}: `{hash}` is not 64 lowercase hex characters",
            path.display()
        );
        ensure!(
            valid_relative_path(entry),
            "{}: line {number}: `{entry}` must be a relative path with `/` separators",
            path.display()
        );
        if let Some(previous) = previous {
            ensure!(
                previous < entry,
                "{}: line {number}: `{entry}` is not sorted after `{previous}`",
                path.display()
            );
        }
        previous = Some(entry);
        ensure!(
            entries.insert(entry.to_owned(), hash.to_owned()).is_none(),
            "{}: line {number}: duplicate path `{entry}`",
            path.display()
        );
    }
    Ok(entries)
}

/// Hashes every regular file under `root`, skipping the manifest itself.
fn hash_tree(root: &Path, manifest: &Path) -> Result<Entries> {
    ensure!(
        root.is_dir(),
        "{}: golden root is not a directory",
        root.display()
    );
    let mut entries = Entries::new();
    for entry in WalkDir::new(root) {
        let entry = entry.with_context(|| format!("failed to walk {}", root.display()))?;
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(
            entry.file_type().is_file(),
            "{}: golden data must be regular files, not symlinks or devices",
            entry.path().display()
        );
        if same_file(entry.path(), manifest) || is_root_doc(root, entry.path()) {
            continue;
        }
        let path = relative_path(root, entry.path())?;
        entries.insert(path, blake3_file(entry.path())?);
    }
    Ok(entries)
}

/// BLAKE3 of a file, lowercase hexadecimal.
fn blake3_file(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// Repository-relative path with `/` separators.
fn relative_path(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is not under {}", path.display(), root.display()))?;
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!("{}: path contains a non-normal component", path.display());
        };
        let part = part
            .to_str()
            .with_context(|| format!("{}: path is not valid UTF-8", path.display()))?;
        parts.push(part);
    }
    ensure!(!parts.is_empty(), "{}: empty relative path", path.display());
    Ok(parts.join("/"))
}

/// True when `text` is exactly 64 lowercase hexadecimal characters.
fn is_blake3(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// True when `path` stays relative, uses `/`, and has no `.`/`..`.
fn valid_relative_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    path.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Makes `path` absolute so walk results and the manifest compare equal.
fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    }
}

/// Whether `path` is the documentation at the golden root.
///
/// Only `<root>/README.md` is exempt. A `README.md` nested in `inputs/`,
/// `documents/`, or `images/` is golden data like any other file.
fn is_root_doc(root: &Path, path: &Path) -> bool {
    path == root.join(ROOT_DOC_NAME)
}

/// Whether two paths name the same file, resolving the manifest when it exists.
fn same_file(candidate: &Path, manifest: &Path) -> bool {
    if candidate == manifest {
        return true;
    }
    std::fs::canonicalize(manifest).is_ok_and(|manifest| {
        std::fs::canonicalize(candidate).is_ok_and(|candidate| candidate == manifest)
    })
}

/// Arguments of `xtask golden`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Directory whose files the manifest covers.
    #[arg(long, global = true, value_name = "PATH", default_value = DEFAULT_ROOT)]
    root: PathBuf,
    /// Manifest path; defaults to `<root>/manifest.blake3`.
    #[arg(long, global = true, value_name = "PATH")]
    manifest: Option<PathBuf>,
    /// Operation to run.
    #[command(subcommand)]
    command: Command,
}

/// `golden` subcommands.
#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Fail when any golden file differs from the manifest.
    Compare,
    /// Rewrite the manifest; allowed only for a human outside CI.
    Bless,
}

impl Args {
    /// The manifest path, resolving the default against `root`.
    fn manifest_path(&self) -> PathBuf {
        self.manifest
            .clone()
            .unwrap_or_else(|| self.root.join(MANIFEST_NAME))
    }
}

/// Runs `golden compare|bless`.
///
/// # Errors
///
/// Returns an error on a mismatch, an unreadable tree, or a refused bless.
pub fn run(args: &Args) -> Result<()> {
    let manifest = args.manifest_path();
    match args.command {
        Command::Compare => {
            compare(&args.root, &manifest)?;
            println!("golden: ok ({})", manifest.display());
            Ok(())
        }
        Command::Bless => {
            bless_allowed()?;
            let count = write_manifest(&args.root, &manifest)?;
            println!(
                "golden: blessed {count} file(s) into {}",
                manifest.display()
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_blake3, valid_relative_path};

    #[test]
    fn blake3_is_64_lowercase_hex_characters() {
        assert!(is_blake3(&blake3::hash(b"").to_hex()));
        assert!(!is_blake3(""));
        assert!(!is_blake3(&"A".repeat(64)));
        assert!(!is_blake3(&"0".repeat(63)));
    }

    #[test]
    fn manifest_paths_stay_relative() {
        assert!(valid_relative_path("inputs/a.txt"));
        for bad in ["", "/abs", "../a", "a/../b", "a//b", "a\\b"] {
            assert!(!valid_relative_path(bad), "`{bad}` must be rejected");
        }
    }
}
