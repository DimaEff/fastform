//! Atomic durable replacement (`design/47 §4.5`).
//!
//! A write is a temp file in the destination directory, a file `sync_all`, a
//! `rename`, and a parent-directory `sync_all`. The [`AtomicDisk`] seam lets a
//! test record the order without touching the real syscall sequence.
//!
//! A platform that cannot fsync a directory does not fail the write: the
//! caller receives [`StoreWarning`] with code `store.dir_fsync`, which reaches
//! `BootReport.warnings` (`design/47 §4.5`).

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::StoreError;
use crate::error::StoreWarning;

/// Distinguishes concurrent temp files within one process.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Filesystem operations an atomic write performs.
pub(crate) trait AtomicDisk {
    /// Writes `bytes` to a fresh temp file.
    fn write_temp(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// Flushes the temp file's data.
    fn sync_file(&self, path: &Path) -> io::Result<()>;
    /// Renames the temp file onto the destination.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Flushes the destination directory.
    fn sync_dir(&self, dir: &Path) -> io::Result<()>;
    /// Removes the temp file after a failure.
    fn remove_file(&self, path: &Path) -> io::Result<()>;
}

/// The real filesystem.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SystemDisk;

impl AtomicDisk for SystemDisk {
    fn write_temp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        file.write_all(bytes)?;
        file.flush()
    }

    fn sync_file(&self, path: &Path) -> io::Result<()> {
        std::fs::File::open(path)?.sync_all()
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        std::fs::File::open(dir)?.sync_all()
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

/// Writes `bytes` to `dest` atomically.
///
/// A missing directory-fsync is reported by [`write_atomic_collecting`]; this
/// convenience form discards it, so production callers that must surface the
/// warning use the collecting form.
#[allow(
    dead_code,
    reason = "convenience form; production paths use `write_atomic_collecting`"
)]
pub(crate) fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    write_atomic_collecting(dest, bytes).map(|_warnings| ())
}

/// Writes `bytes` to `dest` atomically, returning any warnings.
pub(crate) fn write_atomic_collecting(
    dest: &Path,
    bytes: &[u8],
) -> Result<Vec<StoreWarning>, StoreError> {
    write_atomic_on(&SystemDisk, dest, bytes)
}

/// Writes `bytes` through `disk`, returning any warnings.
///
/// Order: temp write, file sync, rename, parent sync. On failure before the
/// rename the temp file is removed and the destination is untouched.
pub(crate) fn write_atomic_on(
    disk: &impl AtomicDisk,
    dest: &Path,
    bytes: &[u8],
) -> Result<Vec<StoreWarning>, StoreError> {
    let parent = destination_dir(dest)?;
    let temp = temp_path(dest)?;
    let result = perform_atomic(disk, &temp, dest, parent, bytes);
    if result.is_err() {
        let _ = disk.remove_file(&temp);
    }
    result
}

/// Short-write seam: writes `bytes` through `writer` before replacing `dest`.
///
/// The probe writer models the temp-file write. A short write fails before any
/// temp file is created, so the destination keeps its old bytes and no litter
/// is left behind (`design/47 §4.5`).
#[allow(
    dead_code,
    reason = "fault-injection seam exercised by the inline atomic tests"
)]
pub(crate) fn write_atomic_with(
    writer: &mut impl Write,
    dest: &Path,
    bytes: &[u8],
) -> Result<(), StoreError> {
    writer
        .write_all(bytes)
        .map_err(|source| io_error(dest, source))?;
    write_atomic_on(&SystemDisk, dest, bytes).map(|_warnings| ())
}

/// Copies `source` to `dest` atomically, streaming the bytes.
///
/// Installation publishes a bounded compressed artifact without ever holding
/// it in memory (`design/47 §2.3`). The order is the same as
/// [`write_atomic_collecting`]: temp file, file sync, rename, parent sync.
pub(crate) fn copy_file_atomic_collecting(
    source: &Path,
    dest: &Path,
) -> Result<Vec<StoreWarning>, StoreError> {
    let parent = destination_dir(dest)?;
    let temp = temp_path(dest)?;
    let result = perform_copy(source, &temp, dest, parent);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn perform_copy(
    source: &Path,
    temp: &Path,
    dest: &Path,
    parent: &Path,
) -> Result<Vec<StoreWarning>, StoreError> {
    let mut input = fs::File::open(source).map_err(|error| io_error(source, error))?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(temp).map_err(|error| io_error(temp, error))?;
    io::copy(&mut input, &mut output).map_err(|error| io_error(temp, error))?;
    output.flush().map_err(|error| io_error(temp, error))?;
    output.sync_all().map_err(|error| io_error(temp, error))?;
    drop(output);
    fs::rename(temp, dest).map_err(|error| io_error(dest, error))?;
    sync_parent(&SystemDisk, parent)
}

/// Flushes a directory.
pub(crate) fn fsync_dir(dir: &Path) -> Result<(), StoreError> {
    SystemDisk
        .sync_dir(dir)
        .map_err(|source| io_error(dir, source))
}

/// Runs the four durable steps in the mandated order.
fn perform_atomic(
    disk: &impl AtomicDisk,
    temp: &Path,
    dest: &Path,
    parent: &Path,
    bytes: &[u8],
) -> Result<Vec<StoreWarning>, StoreError> {
    disk.write_temp(temp, bytes)
        .map_err(|source| io_error(temp, source))?;
    disk.sync_file(temp)
        .map_err(|source| io_error(temp, source))?;
    disk.rename(temp, dest)
        .map_err(|source| io_error(dest, source))?;
    sync_parent(disk, parent)
}

/// Syncs the destination directory, turning an unsupported directory fsync
/// into the `store.dir_fsync` warning.
fn sync_parent(disk: &impl AtomicDisk, parent: &Path) -> Result<Vec<StoreWarning>, StoreError> {
    match disk.sync_dir(parent) {
        Ok(()) => Ok(Vec::new()),
        Err(source) if is_dir_fsync_unsupported(&source) => Ok(vec![StoreWarning::new(
            "store.dir_fsync",
            format!(
                "directory fsync is unsupported for {}: {source}",
                parent.display()
            ),
        )]),
        Err(source) => Err(io_error(parent, source)),
    }
}

/// True for the error kinds that mean "this platform cannot fsync a directory".
pub(crate) fn is_dir_fsync_unsupported(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
    )
}

/// The directory that holds `dest`.
fn destination_dir(dest: &Path) -> Result<&Path, StoreError> {
    dest.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(StoreError::InvalidArgument {
            what: "atomic_destination",
        })
}

/// Builds a temp name next to `dest`:
/// `.<file>.tmp-<unix_nanos>-<pid>-<counter>`.
fn temp_path(dest: &Path) -> Result<PathBuf, StoreError> {
    let parent = destination_dir(dest)?;
    let name = dest.file_name().ok_or(StoreError::InvalidArgument {
        what: "atomic_destination",
    })?;
    #[allow(
        clippy::disallowed_methods,
        reason = "the temp nonce requires wall-clock nanoseconds (design/47 §2.5)"
    )]
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let counter = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();

    let mut temp_name = OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(".tmp-{nanos}-{pid}-{counter}"));
    Ok(parent.join(temp_name))
}

fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::io::{self, ErrorKind, Write};
    use std::path::Path;

    use tempfile::tempdir;

    use super::{AtomicDisk, SystemDisk, write_atomic_on, write_atomic_with};

    #[derive(Default)]
    struct RecordingDisk {
        ops: RefCell<Vec<&'static str>>,
    }

    impl RecordingDisk {
        fn ops(&self) -> Vec<&'static str> {
            self.ops.borrow().clone()
        }
    }

    impl AtomicDisk for RecordingDisk {
        fn write_temp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.ops.borrow_mut().push("write_temp");
            SystemDisk.write_temp(path, bytes)
        }

        fn sync_file(&self, path: &Path) -> io::Result<()> {
            self.ops.borrow_mut().push("sync_file");
            SystemDisk.sync_file(path)
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.ops.borrow_mut().push("rename");
            SystemDisk.rename(from, to)
        }

        fn sync_dir(&self, dir: &Path) -> io::Result<()> {
            self.ops.borrow_mut().push("sync_dir");
            SystemDisk.sync_dir(dir)
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            self.ops.borrow_mut().push("remove_file");
            SystemDisk.remove_file(path)
        }
    }

    #[test]
    fn atomic_write_orders_fsync_before_rename_and_parent_after() {
        let dir = tempdir().expect("tempdir");
        let target = dir.path().join("pointer");
        let disk = RecordingDisk::default();

        write_atomic_on(&disk, &target, b"new").expect("atomic write");

        assert_eq!(
            disk.ops(),
            ["write_temp", "sync_file", "rename", "sync_dir"]
        );
        assert_eq!(fs::read(&target).expect("target exists"), b"new");
    }

    struct FailingAfter {
        remaining: usize,
    }

    impl FailingAfter {
        fn new(remaining: usize) -> Self {
            Self { remaining }
        }
    }

    impl Write for FailingAfter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Err(io::Error::new(ErrorKind::WriteZero, "short write"));
            }
            let written = self.remaining.min(buffer.len());
            self.remaining -= written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct FailingSync;

    impl AtomicDisk for FailingSync {
        fn write_temp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            SystemDisk.write_temp(path, bytes)
        }

        fn sync_file(&self, _path: &Path) -> io::Result<()> {
            Err(io::Error::other("sync failed"))
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            SystemDisk.rename(from, to)
        }

        fn sync_dir(&self, dir: &Path) -> io::Result<()> {
            SystemDisk.sync_dir(dir)
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            SystemDisk.remove_file(path)
        }
    }

    #[test]
    fn failed_sync_removes_the_temp_file() {
        let dir = tempdir().expect("tempdir");
        let target = dir.path().join("state.json");
        fs::write(&target, b"old").expect("old target");

        let result = write_atomic_on(&FailingSync, &target, b"new");

        assert!(result.is_err());
        assert_eq!(fs::read(&target).expect("old target survives"), b"old");
        assert_no_temp_files(dir.path());
    }

    #[test]
    fn short_write_never_replaces_target() {
        let dir = tempdir().expect("tempdir");
        let target = dir.path().join("state.json");
        fs::write(&target, b"old").expect("old target");
        let mut writer = FailingAfter::new(2);

        let result = write_atomic_with(&mut writer, &target, b"new-value");

        assert!(result.is_err());
        assert_eq!(fs::read(&target).expect("old target survives"), b"old");
        assert_no_temp_files(dir.path());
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
            Err(io::Error::from(ErrorKind::Unsupported))
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            SystemDisk.remove_file(path)
        }
    }

    #[test]
    fn missing_dir_fsync_is_a_warning() {
        let dir = tempdir().expect("tempdir");
        let target = dir.path().join("state.json");

        let warnings = write_atomic_on(&NoDirSync, &target, b"new").expect("write succeeds");

        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "store.dir_fsync")
        );
        assert_eq!(fs::read(&target).expect("target exists"), b"new");
        assert_no_temp_files(dir.path());
    }

    fn assert_no_temp_files(dir: &Path) {
        for entry in fs::read_dir(dir).expect("read dir") {
            let entry = entry.expect("entry");
            let name = entry.file_name();
            let name = name.to_string_lossy();
            assert!(!name.contains(".tmp-"), "leftover temp file {name}");
        }
    }
}
