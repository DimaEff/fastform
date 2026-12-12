//! Filesystem helpers shared by the boundary scanners.
//!
//! Product code lives in `crates/<name>/src`. The scanners also have to work
//! on a tiny fixture tree whose root *is* a single source directory, so the
//! helpers resolve both shapes from the root they receive.
//!
//! Traversal never fails silently: an unreadable directory becomes an error
//! string that the caller turns into a violation.

use std::path::{Path, PathBuf};

use super::Violation;

/// One source directory and, when known, the crate that owns it.
#[derive(Debug)]
pub(crate) struct SourceRoot {
    /// Crate directory name such as `fastform-api`, or `None` for a bare tree.
    pub(crate) crate_name: Option<String>,
    /// Directory whose `.rs` files belong to this source root.
    pub(crate) dir: PathBuf,
}

/// Result of walking a directory: the files that could be read and the
/// traversal errors that must be reported.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// Rust files found under the walked directory.
    pub(crate) files: Vec<PathBuf>,
    /// Human-readable traversal failures.
    pub(crate) errors: Vec<String>,
}

/// Resolves the source roots a boundary scanner must visit.
///
/// A workspace root (`<root>/crates`) yields one root per crate. A fixture
/// root with a single `src` yields that directory. Anything else is walked as
/// a whole, which keeps fixture trees without a `src` directory honest.
///
/// Returns the roots together with any directory that could not be inspected.
pub(crate) fn source_roots(root: &Path) -> (Vec<SourceRoot>, Vec<String>) {
    let mut errors = Vec::new();
    let crates = root.join("crates");
    match directory_exists(&crates) {
        Ok(true) => (crate_roots(&crates, &mut errors), errors),
        Ok(false) => match directory_exists(&root.join("src")) {
            Ok(true) => (
                vec![SourceRoot {
                    crate_name: root
                        .file_name()
                        .and_then(std::ffi::OsStr::to_str)
                        .map(str::to_owned),
                    dir: root.join("src"),
                }],
                errors,
            ),
            Ok(false) => (
                vec![SourceRoot {
                    crate_name: None,
                    dir: root.to_path_buf(),
                }],
                errors,
            ),
            Err(error) => {
                errors.push(error);
                (Vec::new(), errors)
            }
        },
        Err(error) => {
            errors.push(error);
            (Vec::new(), errors)
        }
    }
}

/// Collects one source root per crate directory under `crates`.
fn crate_roots(crates: &Path, errors: &mut Vec<String>) -> Vec<SourceRoot> {
    let mut roots = Vec::new();
    let entries = match std::fs::read_dir(crates) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!("failed to read {}: {error}", crates.display()));
            return roots;
        }
    };
    for entry in entries {
        match entry {
            Ok(entry) => {
                let crate_dir = entry.path();
                // Entries inside `crates/` are not expected roots: ignore a
                // stray file such as `.DS_Store` instead of failing on it.
                if !is_directory(&crate_dir) {
                    continue;
                }
                let src = crate_dir.join("src");
                match directory_exists(&src) {
                    Ok(true) => roots.push(SourceRoot {
                        crate_name: crate_dir
                            .file_name()
                            .and_then(std::ffi::OsStr::to_str)
                            .map(str::to_owned),
                        dir: src,
                    }),
                    Ok(false) => {}
                    Err(error) => errors.push(error),
                }
            }
            Err(error) => errors.push(format!("failed to read {}: {error}", crates.display())),
        }
    }
    roots.sort_by(|left, right| left.dir.cmp(&right.dir));
    roots
}

/// True when `path` is a directory, treating any error as "no".
///
/// Use this only for entries enumerated *inside* an expected root: a stray
/// file must be skipped there, not reported. Expected roots themselves go
/// through [`directory_exists`], which fails closed.
pub(crate) fn is_directory(path: &Path) -> bool {
    path.is_dir()
}

/// Tells whether `path` is a directory, distinguishing "absent" from
/// "unreadable or not a directory".
///
/// A path that exists but is not a directory is an error: a layout or a crate
/// source root replaced by a file must fail closed rather than scan nothing.
pub(crate) fn directory_exists(path: &Path) -> Result<bool, String> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(format!("{} is not a directory", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("failed to inspect {}: {error}", path.display())),
    }
}

/// Every Rust source file under `dir`, sorted so violations are stable.
pub(crate) fn rs_files(dir: &Path) -> Scan {
    let mut scan = Scan::default();
    for entry in walkdir::WalkDir::new(dir) {
        match entry {
            Ok(entry) => {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.into_path();
                if path.extension().is_some_and(|extension| extension == "rs") {
                    scan.files.push(path);
                }
            }
            Err(error) => {
                let path = error
                    .path()
                    .map_or_else(|| dir.to_path_buf(), Path::to_path_buf);
                scan.errors
                    .push(format!("failed to walk {}: {error}", path.display()));
            }
        }
    }
    scan.files.sort();
    scan
}

/// Turns traversal errors into command-wide violations.
pub(crate) fn violations_from_errors(rule: &'static str, errors: Vec<String>) -> Vec<Violation> {
    errors
        .into_iter()
        .map(|error| Violation {
            path: PathBuf::from(error),
            line: 0,
            rule,
        })
        .collect()
}

/// One-based line number for a zero-based iterator index.
pub(crate) fn line_number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

/// Replaces comments and string literals with spaces, keeping the code.
///
/// The scanners look for tokens such as `unsafe`; a mention in a comment or a
/// string is not code and must not be reported. Character literals are left
/// alone because they hold a single character and cannot spell a keyword.
///
/// Only line comments and ordinary string literals are understood. Block
/// comments and raw strings are a known residual gap; see the task report.
pub(crate) fn mask_code(line: &str) -> String {
    let mut masked = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_string = false;
    while let Some(current) = chars.next() {
        if in_string {
            if current == '\\' {
                chars.next();
            } else if current == '"' {
                in_string = false;
            }
            masked.push(' ');
            continue;
        }
        match current {
            '"' => {
                in_string = true;
                masked.push(' ');
            }
            '/' if chars.peek() == Some(&'/') => break,
            _ => masked.push(current),
        }
    }
    masked
}

/// True when `word` appears in `text` as a whole identifier.
pub(crate) fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(index, _)| {
        let before = text[..index].chars().next_back();
        let after = text[index + word.len()..].chars().next();
        !before.is_some_and(is_identifier_char) && !after.is_some_and(is_identifier_char)
    })
}

/// Identifier characters, as Rust accepts them for the purposes of this gate.
fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}
