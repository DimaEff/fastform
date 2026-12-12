//! Filesystem helpers shared by the boundary scanners.
//!
//! Product code lives in `crates/<name>/src`. The scanners also have to work
//! on a tiny fixture tree whose root *is* a single source directory, so the
//! helpers resolve both shapes from the root they receive.

use std::path::{Path, PathBuf};

/// One source directory and, when known, the crate that owns it.
#[derive(Debug)]
pub(crate) struct SourceRoot {
    /// Crate directory name such as `fastform-api`, or `None` for a bare tree.
    pub(crate) crate_name: Option<String>,
    /// Directory whose `.rs` files belong to this source root.
    pub(crate) dir: PathBuf,
}

/// Resolves the source roots a boundary scanner must visit.
///
/// A workspace root (`<root>/crates`) yields one root per crate. A fixture
/// root with a single `src` yields that directory. Anything else is walked as
/// a whole, which keeps fixture trees without a `src` directory honest.
pub(crate) fn source_roots(root: &Path) -> Vec<SourceRoot> {
    let crates = root.join("crates");
    if crates.is_dir() {
        let mut roots = Vec::new();
        let Ok(entries) = std::fs::read_dir(&crates) else {
            return roots;
        };
        for entry in entries.flatten() {
            let crate_dir = entry.path();
            let src = crate_dir.join("src");
            if src.is_dir() {
                roots.push(SourceRoot {
                    crate_name: crate_dir
                        .file_name()
                        .and_then(std::ffi::OsStr::to_str)
                        .map(str::to_owned),
                    dir: src,
                });
            }
        }
        roots.sort_by(|left, right| left.dir.cmp(&right.dir));
        roots
    } else if root.join("src").is_dir() {
        vec![SourceRoot {
            crate_name: root
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .map(str::to_owned),
            dir: root.join("src"),
        }]
    } else {
        vec![SourceRoot {
            crate_name: None,
            dir: root.to_path_buf(),
        }]
    }
}

/// Every Rust source file under `dir`, sorted so violations are stable.
pub(crate) fn rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(walkdir::DirEntry::into_path)
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect();
    files.sort();
    files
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

/// True when a path lives inside a directory named `name`.
pub(crate) fn path_contains(path: &Path, name: &str) -> bool {
    path.components()
        .any(|component| component.as_os_str() == name)
}

/// Identifier characters, as Rust accepts them for the purposes of this gate.
fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}
