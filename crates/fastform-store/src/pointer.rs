//! Generation pointers and their reconciliation with `boot.json`
//! (`design/47 §2.1`, §4.2).
//!
//! `current` and `last-good` are cache files holding exactly six ASCII digits
//! and a newline. The durable boot marker wins over them; a mismatch is
//! rewritten atomically. Nothing here touches generation directories except
//! to check that a pointer names an existing one.

use std::fs;
use std::io;
use std::path::Path;

use crate::StoreError;
use crate::atomic::{AtomicDisk, SystemDisk, is_dir_fsync_unsupported, write_atomic_on};
use crate::error::StoreWarning;
use crate::id::GenerationId;
use crate::report::{Recovery, RecoveryKind};

/// File name of the current-generation pointer.
pub(crate) const CURRENT: &str = "current";
/// File name of the last-good-generation pointer.
pub(crate) const LAST_GOOD: &str = "last-good";

/// Reads a pointer, returning `None` when it is absent or invalid.
///
/// Callers that render diagnostics use [`read_pointer_reported`] to also get
/// the `store.pointer_corrupt` warning.
pub(crate) fn read_pointer(path: &Path) -> Result<Option<GenerationId>, StoreError> {
    read_pointer_reported(path, "pointer").map(|(pointer, _warning)| pointer)
}

/// Reads a pointer, reporting an invalid one as a warning.
///
/// A symlink, a non-file or content outside `^[0-9]{6}\n$` yields `None` plus
/// a warning; a missing file yields `None` without one. Nothing is followed
/// (`design/47 §2.1` invariant 8).
pub(crate) fn read_pointer_reported(
    path: &Path,
    role: &'static str,
) -> Result<(Option<GenerationId>, Option<StoreWarning>), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Ok((None, Some(corrupt_warning(role))))
        }
        Ok(_) => {
            let bytes = fs::read(path).map_err(|source| io_error(path, source))?;
            match parse_pointer(&bytes) {
                Some(id) => Ok((Some(id), None)),
                None => Ok((None, Some(corrupt_warning(role)))),
            }
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok((None, None)),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Writes a pointer durably in the six-digit form.
pub(crate) fn write_pointer(
    path: &Path,
    id: GenerationId,
) -> Result<Vec<StoreWarning>, StoreError> {
    write_pointer_on(&SystemDisk, path, id)
}

/// Writes a pointer through `disk`, returning write warnings.
pub(crate) fn write_pointer_on(
    disk: &impl AtomicDisk,
    path: &Path,
    id: GenerationId,
) -> Result<Vec<StoreWarning>, StoreError> {
    write_atomic_on(disk, path, format!("{id}\n").as_bytes())
}

/// Removes a pointer and flushes its directory, returning fsync warnings.
///
/// `quarantine` and `disable_third_party` use this when the journal says
/// `current_after = null`: the pointer is deleted durably, not left behind
/// (`design/47 §6.2–6.3`).
pub(crate) fn clear(path: &Path) -> Result<Vec<StoreWarning>, StoreError> {
    remove_pointer(path)?;
    let Some(parent) = path.parent() else {
        return Ok(Vec::new());
    };
    match crate::atomic::fsync_dir(parent) {
        Ok(()) => Ok(Vec::new()),
        Err(StoreError::Io { source, .. }) if is_dir_fsync_unsupported(&source) => {
            Ok(vec![StoreWarning::new(
                "store.dir_fsync",
                format!(
                    "directory fsync is unsupported for {}: {source}",
                    parent.display()
                ),
            )])
        }
        Err(error) => Err(error),
    }
}

/// Lists generation directories whose names match `^[0-9]{6}$`.
///
/// Non-matching names, symlinks and non-directories are ignored; `0` is not a
/// generation.
pub(crate) fn scan_generation_ids(generations: &Path) -> Result<Vec<GenerationId>, StoreError> {
    let entries = match fs::read_dir(generations) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error(generations, source)),
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| io_error(generations, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&entry.path(), source))?;
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(id) = name.parse::<GenerationId>() else {
            continue;
        };
        ids.push(id);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Reconciles `current`/`last-good` with the durable boot marker.
///
/// The marker is authoritative for `last-good`; the pointer is rewritten when
/// it differs. A marker or pointer that names no existing generation is
/// ignored. A `current` that does not parse or names no existing generation
/// falls back to `last-good`, or is removed when there is no fallback. The
/// function is idempotent: a second call after reconciliation returns no
/// recoveries. Directory-fsync warnings from the repairs are returned for
/// `BootReport.warnings`.
pub(crate) fn reconcile_pointers(
    profile: &Path,
    marker_last_good: Option<GenerationId>,
) -> Result<(Vec<Recovery>, Vec<StoreWarning>), StoreError> {
    let generations = profile.join("generations");
    let current_path = profile.join(CURRENT);
    let last_good_path = profile.join(LAST_GOOD);
    let (current, current_warning) = read_pointer_reported(&current_path, CURRENT)?;
    let (pointer_last_good, last_good_warning) = read_pointer_reported(&last_good_path, LAST_GOOD)?;
    let mut recovered = Vec::new();
    let mut warnings: Vec<StoreWarning> = [current_warning, last_good_warning]
        .into_iter()
        .flatten()
        .collect();

    let pointer_last_good = match pointer_last_good {
        Some(id) if generation_present(&generations, id)? => Some(id),
        _ => None,
    };
    let marker_last_good = match marker_last_good {
        Some(id) if generation_present(&generations, id)? => Some(id),
        Some(_) => {
            recovered.push(recovery(
                None,
                "boot marker names a missing generation; ignored",
            ));
            None
        }
        None => None,
    };

    let effective_last_good = if let Some(marker) = marker_last_good {
        if pointer_last_good != Some(marker) {
            remove_obstruction(&last_good_path)?;
            warnings.extend(write_pointer(&last_good_path, marker)?);
            recovered.push(recovery(
                Some(marker),
                "last-good pointer rewritten from boot marker",
            ));
        }
        Some(marker)
    } else {
        if pointer_last_good.is_none() && path_present(&last_good_path)? {
            remove_pointer(&last_good_path)?;
            recovered.push(recovery(None, "invalid last-good pointer removed"));
        }
        pointer_last_good
    };

    let current_valid = match current {
        Some(id) => generation_present(&generations, id)?,
        None => false,
    };
    if !current_valid {
        match effective_last_good {
            Some(good) => {
                remove_obstruction(&current_path)?;
                warnings.extend(write_pointer(&current_path, good)?);
                recovered.push(recovery(
                    Some(good),
                    "current pointer reconciled with last-good",
                ));
            }
            None => {
                if path_present(&current_path)? {
                    remove_pointer(&current_path)?;
                    recovered.push(recovery(None, "invalid current pointer removed"));
                }
            }
        }
    }

    Ok((recovered, warnings))
}

/// Parses exactly six ASCII digits followed by one newline.
fn parse_pointer(bytes: &[u8]) -> Option<GenerationId> {
    if bytes.len() != 7 || bytes[6] != b'\n' {
        return None;
    }
    let text = std::str::from_utf8(bytes.get(..6)?).ok()?;
    text.parse().ok()
}

/// Whether a generation directory with this id exists and is not a symlink.
fn generation_present(generations: &Path, id: GenerationId) -> Result<bool, StoreError> {
    let path = generations.join(id.to_string());
    match fs::symlink_metadata(&path) {
        Ok(metadata) => Ok(metadata.is_dir() && !metadata.file_type().is_symlink()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error(&path, source)),
    }
}

/// Whether any directory entry (including a dangling symlink) exists.
fn path_present(path: &Path) -> Result<bool, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Removes a symlink or directory occupying a pointer path so a repair can be
/// written; a regular file is left for the atomic rename to replace.
fn remove_obstruction(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            remove_pointer(path)
        }
        _ => Ok(()),
    }
}

/// Removes an invalid pointer file, symlink or directory without following it.
fn remove_pointer(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir_all(path).map_err(|source| io_error(path, source))
        }
        Ok(_) => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(path, source)),
        },
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

fn corrupt_warning(role: &'static str) -> StoreWarning {
    StoreWarning::new(
        "store.pointer_corrupt",
        format!("{role} pointer is not a regular file with six digits and a newline"),
    )
}

fn recovery(generation: Option<GenerationId>, detail: &str) -> Recovery {
    Recovery {
        kind: RecoveryKind::PointerReconciled,
        generation,
        plugin: None,
        detail: detail.to_owned(),
    }
}

fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::Path;

    use tempfile::tempdir;

    use super::{
        LAST_GOOD, read_pointer, reconcile_pointers, scan_generation_ids, write_pointer,
        write_pointer_on,
    };
    use crate::GenerationId;
    use crate::atomic::{AtomicDisk, SystemDisk};
    use crate::report::RecoveryKind;

    fn generation(value: u32) -> GenerationId {
        GenerationId::new(value).expect("valid generation")
    }

    fn profile_dir(root: &Path) -> std::path::PathBuf {
        root.join("profiles").join("default")
    }

    fn seed_generation_dirs(root: &Path, names: &[&str]) {
        let generations = profile_dir(root).join("generations");
        fs::create_dir_all(&generations).expect("generations dir");
        for name in names {
            fs::create_dir(generations.join(name)).expect("generation dir");
        }
    }

    #[test]
    fn pointer_grammar_is_exactly_six_digits_and_newline() {
        let root = tempdir().expect("tempdir");
        let path = root.path().join("pointer");

        for (bytes, expected) in [
            (&b"000001\n"[..], Some(1)),
            (b"000002", None),
            (b"00002\n", None),
            (b"0000002\n", None),
            (b"junk\n", None),
            (b"000003\r\n", None),
            (b"", None),
        ] {
            fs::write(&path, bytes).expect("write pointer");
            assert_eq!(
                read_pointer(&path).expect("read pointer"),
                expected.map(generation),
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn write_pointer_uses_the_canonical_form() {
        let root = tempdir().expect("tempdir");
        let path = root.path().join("current");

        write_pointer(&path, generation(7)).expect("write pointer");

        assert_eq!(fs::read(&path).expect("pointer"), b"000007\n");
        assert_eq!(
            read_pointer(&path).expect("read pointer"),
            Some(generation(7))
        );
    }

    struct NoDirSync;

    impl AtomicDisk for NoDirSync {
        fn write_temp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            SystemDisk.write_temp(path, bytes)
        }

        fn sync_file(&self, path: &Path) -> io::Result<()> {
            SystemDisk.sync_file(path)
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            SystemDisk.rename(from, to)
        }

        fn sync_dir(&self, _dir: &Path) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::Unsupported))
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            SystemDisk.remove_file(path)
        }
    }

    #[test]
    fn pointer_write_reports_missing_dir_fsync() {
        let root = tempdir().expect("tempdir");
        let path = root.path().join("current");

        let warnings = write_pointer_on(&NoDirSync, &path, generation(1)).expect("write");

        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "store.dir_fsync")
        );
        assert_eq!(fs::read(&path).expect("pointer"), b"000001\n");
    }

    #[test]
    fn generation_scan_six_digits_only() {
        let root = tempdir().expect("tempdir");
        seed_generation_dirs(
            root.path(),
            &["000001", "000002", ".tmp-9-1-1", "3", "0000003"],
        );
        let generations = profile_dir(root.path()).join("generations");

        assert_eq!(
            scan_generation_ids(&generations).expect("scan"),
            vec![generation(1), generation(2)]
        );
    }

    #[test]
    fn garbage_current_falls_back_to_last_good() {
        let root = tempdir().expect("tempdir");
        let profile = profile_dir(root.path());
        seed_generation_dirs(root.path(), &["000002"]);
        fs::write(profile.join("current"), b"junk\n").expect("current");
        fs::write(profile.join(LAST_GOOD), b"000002\n").expect("last-good");

        let (recovered, warnings) =
            reconcile_pointers(&profile, Some(generation(2))).expect("reconcile");

        assert!(
            recovered
                .iter()
                .any(|recovery| recovery.kind == RecoveryKind::PointerReconciled)
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "store.pointer_corrupt")
        );
        assert_eq!(
            read_pointer(&profile.join("current")).expect("current"),
            Some(generation(2))
        );
    }

    #[test]
    fn boot_marker_wins_over_last_good_pointer() {
        let root = tempdir().expect("tempdir");
        let profile = profile_dir(root.path());
        seed_generation_dirs(root.path(), &["000001", "000002"]);
        fs::write(profile.join("current"), b"000002\n").expect("current");
        fs::write(profile.join(LAST_GOOD), b"000001\n").expect("last-good");

        let (recovered, _warnings) =
            reconcile_pointers(&profile, Some(generation(2))).expect("reconcile");

        assert!(
            recovered
                .iter()
                .any(|recovery| recovery.kind == RecoveryKind::PointerReconciled)
        );
        assert_eq!(
            read_pointer(&profile.join(LAST_GOOD)).expect("last-good"),
            Some(generation(2))
        );
        assert_eq!(
            read_pointer(&profile.join("current")).expect("current"),
            Some(generation(2))
        );
    }

    #[test]
    fn marker_naming_a_missing_generation_is_ignored() {
        let root = tempdir().expect("tempdir");
        let profile = profile_dir(root.path());
        seed_generation_dirs(root.path(), &["000002"]);
        fs::write(profile.join("current"), b"000002\n").expect("current");
        fs::write(profile.join(LAST_GOOD), b"000002\n").expect("last-good");

        let (recovered, _warnings) =
            reconcile_pointers(&profile, Some(generation(9))).expect("reconcile");

        assert!(
            recovered
                .iter()
                .any(|recovery| recovery.detail.contains("missing generation"))
        );
        assert_eq!(
            read_pointer(&profile.join(LAST_GOOD)).expect("last-good"),
            Some(generation(2))
        );
        assert_eq!(
            read_pointer(&profile.join("current")).expect("current"),
            Some(generation(2))
        );
    }

    #[test]
    fn directory_valued_pointer_is_a_recovery_not_an_error() {
        let root = tempdir().expect("tempdir");
        let profile = profile_dir(root.path());
        seed_generation_dirs(root.path(), &["000002"]);
        fs::create_dir(profile.join("current")).expect("directory current");
        fs::write(profile.join(LAST_GOOD), b"000002\n").expect("last-good");

        let (recovered, warnings) =
            reconcile_pointers(&profile, Some(generation(2))).expect("reconcile");

        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "store.pointer_corrupt")
        );
        assert!(
            recovered
                .iter()
                .any(|recovery| recovery.kind == RecoveryKind::PointerReconciled)
        );
        assert_eq!(
            read_pointer(&profile.join("current")).expect("current"),
            Some(generation(2))
        );
    }

    #[test]
    fn reconcile_is_idempotent() {
        let root = tempdir().expect("tempdir");
        let profile = profile_dir(root.path());
        seed_generation_dirs(root.path(), &["000002"]);
        fs::write(profile.join("current"), b"junk\n").expect("current");
        fs::write(profile.join(LAST_GOOD), b"000002\n").expect("last-good");

        reconcile_pointers(&profile, Some(generation(2))).expect("first reconcile");
        let (second, _warnings) =
            reconcile_pointers(&profile, Some(generation(2))).expect("second reconcile");

        assert!(second.is_empty(), "{second:?}");
    }
}
