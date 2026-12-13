//! Canonical tree walk (`design/47 §3.2`).
//!
//! The walk uses `symlink_metadata` and never follows a symlink. It accepts
//! only directories and regular files, rejects special modes and hardlinks,
//! and returns entries sorted by the bytes of their relative path. Hashing
//! lives in [`crate::hash::tree_hash`]; this module only produces the canon.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::StoreError;
use crate::safepath::SafeRelPath;

/// Whether a canonical entry is a directory or a regular file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeKind {
    /// A directory; its canonical mode is always `0755`.
    Directory,
    /// A regular file; its canonical mode is `0755` when any executable bit
    /// is set, otherwise `0644`.
    File,
}

/// One entry of the canonical tree.
#[derive(Clone, Debug)]
pub(crate) struct TreeEntry {
    /// Relative path with `/` separators.
    pub(crate) rel: String,
    /// Directory or file.
    pub(crate) kind: TreeKind,
    /// Canonical mode, `0755` or `0644`.
    pub(crate) mode: u16,
    /// File length in bytes; zero for a directory.
    pub(crate) len: u64,
    /// Absolute path used to stream file data.
    pub(crate) path: PathBuf,
}

/// Walks `root`, dropping exactly the `exclude` path when it is present.
///
/// # Errors
///
/// [`StoreError::Io`] when the tree cannot be read, and
/// [`StoreError::PathEscape`] for a symlink, hardlink, special file, special
/// mode, non-UTF-8 name or duplicate/case/Unicode-normalization collision.
pub(crate) fn walk(
    root: &Path,
    exclude: Option<&SafeRelPath>,
) -> Result<Vec<TreeEntry>, StoreError> {
    let metadata = fs::symlink_metadata(root).map_err(|source| StoreError::Io {
        path: root.to_path_buf(),
        source,
    })?;
    if !metadata.is_dir() {
        return Err(StoreError::InvalidArgument { what: "tree.root" });
    }

    let mut entries = Vec::new();
    let mut seen = BTreeMap::new();
    walk_directory(root, "", exclude, &mut entries, &mut seen)?;
    entries.sort_by(|left, right| left.rel.as_bytes().cmp(right.rel.as_bytes()));
    Ok(entries)
}

fn walk_directory(
    root: &Path,
    prefix: &str,
    exclude: Option<&SafeRelPath>,
    entries: &mut Vec<TreeEntry>,
    seen: &mut BTreeMap<String, String>,
) -> Result<(), StoreError> {
    let directory = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let read_dir = fs::read_dir(&directory).map_err(|source| StoreError::Io {
        path: directory.clone(),
        source,
    })?;

    for item in read_dir {
        let item = item.map_err(|source| StoreError::Io {
            path: directory.clone(),
            source,
        })?;
        let name = item.file_name();
        let name = name.to_str().ok_or(StoreError::PathEscape {
            path: "tree.non_utf8",
        })?;
        let rel = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let rel = SafeRelPath::parse(&rel)?.as_str().to_owned();
        let path = item.path();
        let metadata = fs::symlink_metadata(&path).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        let file_type = metadata.file_type();

        if file_type.is_symlink() {
            return Err(StoreError::PathEscape {
                path: "tree.symlink",
            });
        }
        ensure_no_special_mode(&metadata)?;

        if exclude.is_some_and(|exclude| exclude.as_str() == rel) {
            continue;
        }

        if file_type.is_dir() {
            record(seen, &rel)?;
            entries.push(TreeEntry {
                rel: rel.clone(),
                kind: TreeKind::Directory,
                mode: 0o755,
                len: 0,
                path: path.clone(),
            });
            walk_directory(root, &rel, exclude, entries, seen)?;
        } else if file_type.is_file() {
            ensure_not_hardlink(&metadata)?;
            record(seen, &rel)?;
            entries.push(TreeEntry {
                rel,
                kind: TreeKind::File,
                mode: file_mode(&metadata),
                len: metadata.len(),
                path,
            });
        } else {
            return Err(StoreError::PathEscape {
                path: "tree.special",
            });
        }
    }

    Ok(())
}

fn record(seen: &mut BTreeMap<String, String>, rel: &str) -> Result<(), StoreError> {
    let key = collision_key(rel);
    if let Some(previous) = seen.insert(key, rel.to_owned()) {
        if previous != rel {
            return Err(StoreError::PathEscape {
                path: "tree.collision",
            });
        }
        return Err(StoreError::PathEscape {
            path: "tree.duplicate",
        });
    }
    Ok(())
}

/// A collision key that folds case and the common Unicode composition forms.
///
/// Paths are never rewritten with this key; it only detects two names that a
/// normalizing or case-insensitive filesystem could map onto one file. It
/// strips combining marks and maps Latin-1/Latin Extended-A precomposed
/// letters to their base letter before lowercasing.
pub(crate) fn collision_key(path: &str) -> String {
    let mut key = String::with_capacity(path.len());
    for character in path.chars() {
        if is_combining_mark(character) {
            continue;
        }
        let base = decomposable_base(character).unwrap_or(character);
        for lower in base.to_lowercase() {
            key.push(lower);
        }
    }
    key
}

fn is_combining_mark(character: char) -> bool {
    matches!(
        character as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
    )
}

/// The base letter of a precomposed Latin character with a canonical
/// decomposition. Non-decomposable letters (for example `Æ` and `Ø`) are
/// deliberately absent, so they never collide with a different spelling.
fn decomposable_base(character: char) -> Option<char> {
    let code = character as u32;
    let even_upper = |upper: char, lower: char| {
        if code.is_multiple_of(2) { upper } else { lower }
    };
    let odd_upper = |upper: char, lower: char| {
        if code.is_multiple_of(2) { lower } else { upper }
    };
    Some(match code {
        0x00C0..=0x00C5 => 'A',
        0x00C7 => 'C',
        0x00C8..=0x00CB => 'E',
        0x00CC..=0x00CF => 'I',
        0x00D1 => 'N',
        0x00D2..=0x00D6 => 'O',
        0x00D9..=0x00DC => 'U',
        0x00DD | 0x0178 => 'Y',
        0x00E0..=0x00E5 => 'a',
        0x00E7 => 'c',
        0x00E8..=0x00EB => 'e',
        0x00EC..=0x00EF => 'i',
        0x00F1 => 'n',
        0x00F2..=0x00F6 => 'o',
        0x00F9..=0x00FC => 'u',
        0x00FD | 0x00FF => 'y',
        0x0100..=0x0105 => even_upper('A', 'a'),
        0x0106..=0x010D => even_upper('C', 'c'),
        0x010E..=0x0111 => even_upper('D', 'd'),
        0x0112..=0x011B => even_upper('E', 'e'),
        0x011C..=0x0123 => even_upper('G', 'g'),
        0x0124..=0x0127 => even_upper('H', 'h'),
        0x0128..=0x0130 => even_upper('I', 'i'),
        0x0134..=0x0135 => even_upper('J', 'j'),
        0x0136..=0x0137 => even_upper('K', 'k'),
        0x0139..=0x013E => odd_upper('L', 'l'),
        0x0143..=0x0148 => odd_upper('N', 'n'),
        0x014C..=0x0151 => even_upper('O', 'o'),
        0x0154..=0x0159 => even_upper('R', 'r'),
        0x015A..=0x0161 => even_upper('S', 's'),
        0x0162..=0x0167 => even_upper('T', 't'),
        0x0168..=0x0173 => even_upper('U', 'u'),
        0x0174..=0x0177 => even_upper('W', 'w'),
        0x0179 | 0x017B | 0x017D => 'Z',
        0x017A | 0x017C | 0x017E => 'z',
        _ => return None,
    })
}

fn ensure_no_special_mode(metadata: &fs::Metadata) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o7000 != 0 {
            return Err(StoreError::PathEscape { path: "tree.mode" });
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    Ok(())
}

fn ensure_not_hardlink(metadata: &fs::Metadata) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() > 1 {
            return Err(StoreError::PathEscape {
                path: "tree.hardlink",
            });
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    Ok(())
}

fn file_mode(metadata: &fs::Metadata) -> u16 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 != 0 {
            return 0o755;
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    0o644
}

#[cfg(test)]
mod tests {
    use super::collision_key;

    #[test]
    fn collision_key_folds_case_and_composition_but_not_distinct_letters() {
        assert_eq!(collision_key("A.txt"), collision_key("a.txt"));
        assert_eq!(collision_key("\u{e9}.txt"), collision_key("e\u{301}.txt"));
        assert_ne!(collision_key("ae.txt"), collision_key("\u{e6}.txt"));
        assert_ne!(collision_key("a.txt"), collision_key("a.txt.bak"));
        assert_eq!(collision_key("\u{c5}.txt"), collision_key("a\u{30a}.txt"));
    }
}
