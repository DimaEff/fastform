//! Canonical tree walk (`design/47 §3.2`).
//!
//! The walk uses `symlink_metadata` and never follows a symlink. It accepts
//! only directories and regular files, rejects special modes and hardlinks,
//! and returns entries sorted by the bytes of their relative path. Hashing
//! lives in [`crate::hash::tree_hash`]; this module only produces the canon.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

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

/// Walks `root`, dropping exactly one existing regular file named `exclude`.
///
/// A missing exclude, a directory exclude or any non-regular exclude is an
/// error: the caller must never accidentally hash a tree with the signature
/// file still in it, nor silently drop a subtree.
///
/// # Errors
///
/// [`StoreError::Io`] when the tree cannot be read,
/// [`StoreError::InvalidArgument`] for a missing or directory exclude, and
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
    let mut excluded_seen = false;
    walk_directory(
        root,
        "",
        exclude,
        &mut excluded_seen,
        &mut entries,
        &mut seen,
    )?;
    if exclude.is_some() && !excluded_seen {
        return Err(StoreError::InvalidArgument {
            what: "tree.exclude_missing",
        });
    }
    entries.sort_by(|left, right| left.rel.as_bytes().cmp(right.rel.as_bytes()));
    Ok(entries)
}

fn walk_directory(
    root: &Path,
    prefix: &str,
    exclude: Option<&SafeRelPath>,
    excluded_seen: &mut bool,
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
            *excluded_seen = true;
            if file_type.is_dir() {
                return Err(StoreError::InvalidArgument {
                    what: "tree.exclude_directory",
                });
            }
            if !file_type.is_file() {
                return Err(StoreError::PathEscape {
                    path: "tree.exclude_special",
                });
            }
            ensure_not_hardlink(&metadata)?;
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
            walk_directory(root, &rel, exclude, excluded_seen, entries, seen)?;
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

/// The canonical caseless collision form: `NFD(casefold(NFD(path)))`.
///
/// Paths are never rewritten with this key; it only detects two names that a
/// normalizing or case-insensitive filesystem could map onto one file. Real
/// NFD handles every canonical composition (Cyrillic, Vietnamese, Greek, …);
/// full case folding maps `ς` to `σ` and `ß` to `ss`. Letters without a
/// canonical decomposition, such as `đ`, `ħ` and `ŧ`, stay distinct from
/// `d`, `h` and `t`.
pub(crate) fn collision_key(path: &str) -> String {
    path.nfd().case_fold().nfd().collect()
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
    fn collision_key_is_nfd_plus_full_casefold() {
        assert_eq!(collision_key("A.txt"), collision_key("a.txt"));
        assert_eq!(collision_key("\u{e9}.txt"), collision_key("e\u{301}.txt"));
        // Cyrillic short i versus i + breve.
        assert_eq!(collision_key("\u{439}"), collision_key("\u{438}\u{306}"));
        // Vietnamese e with circumflex and acute.
        assert_eq!(collision_key("\u{1ebf}"), collision_key("e\u{302}\u{301}"));
        // Greek sigma and final sigma.
        assert_eq!(collision_key("\u{3a3}"), collision_key("\u{3c2}"));
        assert_eq!(collision_key("\u{3c2}"), collision_key("\u{3c3}"));
        // Full casefold expands sharp s.
        assert_eq!(collision_key("\u{df}"), collision_key("ss"));
        // Non-decomposable letters do not collapse to ASCII bases.
        assert_ne!(collision_key("\u{111}"), collision_key("d"));
        assert_ne!(collision_key("\u{127}"), collision_key("h"));
        assert_ne!(collision_key("\u{167}"), collision_key("t"));
        assert_ne!(collision_key("ae.txt"), collision_key("\u{e6}.txt"));
        assert_ne!(collision_key("a.txt"), collision_key("a.txt.bak"));
    }
}
