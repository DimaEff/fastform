//! Archive extraction with the store's exact rejection set and bounds
//! (`design/47 §2.3`, §9.3–9.4).
//!
//! The compressed stream is a single zstd frame wrapping a raw tar archive.
//! The destination must be a fresh, empty directory; every parent component is
//! checked with `symlink_metadata` and created one at a time, so a symlink in
//! the staging tree can never redirect a write outside it. The zstd frame
//! header is parsed before decoding so a hostile window, a declared unpacked
//! size or an oversized compressed stream is rejected without allocating. Tar
//! headers are inspected in raw form before any path normalization, and
//! members are copied through a counting writer; `read_to_end` is never used.

#![allow(
    dead_code,
    reason = "install_artifact (Task 5) is the first production caller"
)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use tar::EntryType;

use crate::StoreError;
use crate::limits::Limits;
use crate::safepath::SafeRelPath;
use crate::tree::collision_key;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// What one extraction produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExtractedTree {
    /// Number of tar headers accepted (directories and files).
    pub(crate) entries: usize,
    /// Total bytes of regular-file contents written.
    pub(crate) bytes: u64,
}

/// Extracts a zstd-compressed tar archive into a fresh `dest`.
///
/// The caller owns the staging directory and passes it empty; extraction
/// refuses a non-empty or symlinked destination. Installation is the only
/// production caller.
///
/// # Errors
///
/// [`StoreError::InvalidArchive`] for any forbidden tar or zstd form or an
/// unsafe destination, and [`StoreError::LimitExceeded`] when a bound is
/// crossed. I/O failures while creating the staging tree are
/// [`StoreError::Io`].
#[allow(
    clippy::too_many_lines,
    reason = "one ordered pass over the archive keeps the rejection order visible"
)]
pub(crate) fn extract_archive(
    reader: impl Read,
    dest: &Path,
    limits: &Limits,
) -> Result<ExtractedTree, StoreError> {
    prepare_destination(dest)?;

    let compressed = Rc::new(Cell::new(0u64));
    let exceeded = Rc::new(Cell::new(false));
    let counting = CountingReader {
        inner: reader,
        bytes: Rc::clone(&compressed),
        exceeded: Rc::clone(&exceeded),
        limit: limits.max_artifact_compressed_bytes(),
    };
    let prefixed =
        prefix_reader(counting, limits).map_err(|error| compressed_or(error, &exceeded))?;
    // The header check above is the contract; the decoder limit is defense in
    // depth against a frame that grows past what the header declared.
    let decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
        prefixed,
        limits.max_zstd_window_bytes(),
    )
    .map_err(|_| compressed_or(StoreError::InvalidArchive { what: "zstd" }, &exceeded))?;
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|_| compressed_or(StoreError::InvalidArchive { what: "tar" }, &exceeded))?
        .raw(true);

    let mut seen = BTreeMap::new();
    let mut extracted = ExtractedTree {
        entries: 0,
        bytes: 0,
    };

    for entry in entries {
        let Ok(mut entry) = entry else {
            return Err(compressed_or(
                StoreError::InvalidArchive { what: "tar" },
                &exceeded,
            ));
        };
        extracted.entries += 1;
        if extracted.entries > limits.max_archive_entries() {
            return Err(StoreError::LimitExceeded {
                limit: "archive.entries",
            });
        }

        let entry_type = entry.header().entry_type();
        let mode = entry
            .header()
            .mode()
            .map_err(|_| StoreError::InvalidArchive { what: "tar.mode" })?;
        if mode & 0o7000 != 0 {
            return Err(StoreError::InvalidArchive { what: "tar.mode" });
        }

        match entry_type {
            EntryType::Directory => {
                if entry.size() != 0 {
                    return Err(StoreError::InvalidArchive {
                        what: "tar.directory_data",
                    });
                }
                let name_bytes = entry.header().path_bytes();
                let name = decode_name(&name_bytes)?;
                let name = name.strip_suffix('/').unwrap_or(name);
                let safe = archive_path(name)?;
                record(&mut seen, safe.as_str())?;
                create_member_path(dest, &safe, MemberKind::Directory)?;
            }
            // `Continuous` is the implementation-defined "high-performance"
            // regular-file type; the tar crate treats it as a regular file.
            EntryType::Regular | EntryType::Continuous => {
                if entry.size() > limits.max_archive_file_bytes() {
                    return Err(StoreError::LimitExceeded {
                        limit: "archive.file",
                    });
                }
                let name_bytes = entry.header().path_bytes();
                let name = decode_name(&name_bytes)?;
                let safe = archive_path(name)?;
                record(&mut seen, safe.as_str())?;
                let path = create_member_path(dest, &safe, MemberKind::File)?;
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(|source| StoreError::Io {
                        path: path.clone(),
                        source,
                    })?;
                let expected = entry.size();
                copy_member(
                    &mut entry,
                    &mut file,
                    &path,
                    expected,
                    &mut extracted.bytes,
                    limits,
                    &compressed,
                )
                .map_err(|error| compressed_or(error, &exceeded))?;
                let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                set_mode(&path, mode)?;
            }
            EntryType::Link => {
                return Err(StoreError::InvalidArchive {
                    what: "tar.hardlink",
                });
            }
            EntryType::Symlink => {
                return Err(StoreError::InvalidArchive {
                    what: "tar.symlink",
                });
            }
            EntryType::Fifo => {
                return Err(StoreError::InvalidArchive { what: "tar.fifo" });
            }
            EntryType::Char | EntryType::Block => {
                return Err(StoreError::InvalidArchive { what: "tar.device" });
            }
            EntryType::XHeader | EntryType::XGlobalHeader => {
                return Err(StoreError::InvalidArchive { what: "tar.pax" });
            }
            EntryType::GNULongName | EntryType::GNULongLink => {
                return Err(StoreError::InvalidArchive {
                    what: "tar.gnu_extension",
                });
            }
            EntryType::GNUSparse => {
                return Err(StoreError::InvalidArchive { what: "tar.sparse" });
            }
            _ => {
                return Err(StoreError::InvalidArchive { what: "tar.type" });
            }
        }
    }

    if exceeded.get() {
        return Err(StoreError::LimitExceeded {
            limit: "archive.compressed",
        });
    }
    check_ratio(extracted.bytes, compressed.get(), limits)?;
    Ok(extracted)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemberKind {
    Directory,
    File,
}

/// Creates or validates the destination and requires it to be empty.
fn prepare_destination(dest: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(dest) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(StoreError::InvalidArchive {
                    what: "archive.dest_symlink",
                });
            }
            if !metadata.is_dir() {
                return Err(StoreError::InvalidArchive {
                    what: "archive.dest_not_directory",
                });
            }
            let mut entries = fs::read_dir(dest).map_err(|source| StoreError::Io {
                path: dest.to_path_buf(),
                source,
            })?;
            if entries.next().is_some() {
                return Err(StoreError::InvalidArchive {
                    what: "archive.dest_not_empty",
                });
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(dest).map_err(|source| StoreError::Io {
                path: dest.to_path_buf(),
                source,
            })?;
        }
        Err(source) => {
            return Err(StoreError::Io {
                path: dest.to_path_buf(),
                source,
            });
        }
    }
    Ok(())
}

/// Walks the validated relative path one component at a time.
///
/// Every existing component is checked with `symlink_metadata`; a symlink or a
/// non-directory parent is rejected. Missing parents are created one by one
/// with `create_dir`, never `create_dir_all`, and only newly created
/// directories get `0755`. The destination itself is never chmodded.
fn create_member_path(
    dest: &Path,
    safe: &SafeRelPath,
    kind: MemberKind,
) -> Result<PathBuf, StoreError> {
    let components: Vec<&str> = safe.as_str().split('/').collect();
    let mut current = dest.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        let last = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(StoreError::InvalidArchive {
                        what: "archive.path_symlink",
                    });
                }
                if last {
                    let matches_kind = match kind {
                        MemberKind::Directory => metadata.is_dir(),
                        MemberKind::File => metadata.is_file(),
                    };
                    if !matches_kind {
                        return Err(StoreError::InvalidArchive {
                            what: "archive.path_type",
                        });
                    }
                } else if !metadata.is_dir() {
                    return Err(StoreError::InvalidArchive {
                        what: "archive.path_type",
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !last || matches!(kind, MemberKind::Directory) {
                    fs::create_dir(&current).map_err(|source| StoreError::Io {
                        path: current.clone(),
                        source,
                    })?;
                    set_mode(&current, 0o755)?;
                }
            }
            Err(source) => {
                return Err(StoreError::Io {
                    path: current.clone(),
                    source,
                });
            }
        }
    }
    Ok(current)
}

fn compressed_or(error: StoreError, exceeded: &Rc<Cell<bool>>) -> StoreError {
    if exceeded.get() {
        StoreError::LimitExceeded {
            limit: "archive.compressed",
        }
    } else {
        error
    }
}

fn copy_member<R: Read>(
    entry: &mut R,
    output: &mut File,
    path: &Path,
    expected: u64,
    total: &mut u64,
    limits: &Limits,
    compressed: &Rc<Cell<u64>>,
) -> Result<(), StoreError> {
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    let mut member = 0u64;
    loop {
        let read = entry
            .read(&mut buffer)
            .map_err(|_| StoreError::InvalidArchive { what: "tar.data" })?;
        if read == 0 {
            break;
        }
        let read_u64 = u64::try_from(read).map_err(|_| StoreError::Invariant {
            check: "archive.read_length",
        })?;
        member = member
            .checked_add(read_u64)
            .ok_or(StoreError::LimitExceeded {
                limit: "archive.file",
            })?;
        if member > limits.max_archive_file_bytes() {
            return Err(StoreError::LimitExceeded {
                limit: "archive.file",
            });
        }
        *total = total
            .checked_add(read_u64)
            .ok_or(StoreError::LimitExceeded {
                limit: "archive.unpacked",
            })?;
        if *total > limits.max_archive_unpacked_bytes() {
            return Err(StoreError::LimitExceeded {
                limit: "archive.unpacked",
            });
        }
        check_ratio(*total, compressed.get(), limits)?;
        output
            .write_all(&buffer[..read])
            .map_err(|source| StoreError::Io {
                path: path.to_path_buf(),
                source,
            })?;
    }
    if member != expected {
        return Err(StoreError::InvalidArchive {
            what: "tar.truncated",
        });
    }
    Ok(())
}

fn check_ratio(unpacked: u64, compressed: u64, limits: &Limits) -> Result<(), StoreError> {
    let allowed = compressed.saturating_mul(limits.max_compression_ratio());
    if unpacked > allowed {
        return Err(StoreError::LimitExceeded {
            limit: "archive.ratio",
        });
    }
    Ok(())
}

fn decode_name(bytes: &[u8]) -> Result<&str, StoreError> {
    std::str::from_utf8(bytes).map_err(|_| StoreError::InvalidArchive {
        what: "tar.path_utf8",
    })
}

fn archive_path(name: &str) -> Result<SafeRelPath, StoreError> {
    SafeRelPath::parse(name).map_err(|error| match error {
        StoreError::LimitExceeded { limit } => StoreError::LimitExceeded { limit },
        _ => StoreError::InvalidArchive { what: "tar.path" },
    })
}

fn record(seen: &mut BTreeMap<String, String>, rel: &str) -> Result<(), StoreError> {
    let key = collision_key(rel);
    if let Some(previous) = seen.insert(key, rel.to_owned()) {
        if previous != rel {
            return Err(StoreError::InvalidArchive {
                what: "tar.path_collision",
            });
        }
        return Err(StoreError::InvalidArchive {
            what: "tar.duplicate_path",
        });
    }
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|source| {
            StoreError::Io {
                path: path.to_path_buf(),
                source,
            }
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// Reads and validates the zstd frame header, then replays it to the decoder.
fn prefix_reader<R: Read>(mut reader: R, limits: &Limits) -> Result<PrefixReader<R>, StoreError> {
    let mut header = Vec::with_capacity(18);
    read_exact(&mut reader, &mut header, ZSTD_MAGIC.len())?;
    if header.as_slice() != ZSTD_MAGIC {
        return Err(StoreError::InvalidArchive { what: "zstd.magic" });
    }

    read_exact(&mut reader, &mut header, 1)?;
    let descriptor = header[4];
    if descriptor & 0x08 != 0 {
        return Err(StoreError::InvalidArchive {
            what: "zstd.reserved",
        });
    }
    let fcs_flag = descriptor >> 6;
    let single_segment = descriptor & 0x20 != 0;
    let dictionary_flag = descriptor & 0x03;

    let mut window = None;
    if !single_segment {
        read_exact(&mut reader, &mut header, 1)?;
        window = Some(window_size(header[5]));
    }

    let dictionary_size = match dictionary_flag {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    if dictionary_size > 0 {
        read_exact(&mut reader, &mut header, dictionary_size)?;
    }

    let content_size = match (fcs_flag, single_segment) {
        (0, true) => 1,
        (0, false) => 0,
        (1, _) => 2,
        (2, _) => 4,
        _ => 8,
    };
    let mut declared = None;
    if content_size > 0 {
        let start = header.len();
        read_exact(&mut reader, &mut header, content_size)?;
        declared = Some(content_size_value(&header[start..]));
    }
    if single_segment {
        window = declared;
    }

    if window.is_some_and(|window| window > limits.max_zstd_window_bytes()) {
        return Err(StoreError::InvalidArchive {
            what: "zstd.window",
        });
    }
    if declared.is_some_and(|declared| declared > limits.max_archive_unpacked_bytes()) {
        return Err(StoreError::LimitExceeded {
            limit: "archive.unpacked",
        });
    }

    Ok(PrefixReader {
        prefix: io::Cursor::new(header),
        rest: reader,
    })
}

fn read_exact<R: Read>(
    reader: &mut R,
    header: &mut Vec<u8>,
    count: usize,
) -> Result<(), StoreError> {
    let start = header.len();
    header.resize(start + count, 0);
    reader
        .read_exact(&mut header[start..])
        .map_err(|_| StoreError::InvalidArchive {
            what: "zstd.header",
        })
}

fn window_size(descriptor: u8) -> u64 {
    let exponent = u64::from(descriptor >> 3);
    let mantissa = u64::from(descriptor & 0x07);
    let base = 1u64 << (10 + exponent);
    base + (base / 8) * mantissa
}

fn content_size_value(bytes: &[u8]) -> u64 {
    match bytes.len() {
        1 => u64::from(bytes[0]),
        2 => u64::from(u16::from_le_bytes([bytes[0], bytes[1]])) + 256,
        4 => u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        _ => u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]),
    }
}

struct CountingReader<R> {
    inner: R,
    bytes: Rc<Cell<u64>>,
    exceeded: Rc<Cell<bool>>,
    limit: u64,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        let next = self.bytes.get().saturating_add(read as u64);
        if next > self.limit {
            self.exceeded.set(true);
            return Err(io::Error::other("compressed artifact limit"));
        }
        self.bytes.set(next);
        Ok(read)
    }
}

struct PrefixReader<R> {
    prefix: io::Cursor<Vec<u8>>,
    rest: R,
}

impl<R: Read> Read for PrefixReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.prefix.read(buffer)?;
        if read > 0 {
            return Ok(read);
        }
        self.rest.read(buffer)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{ExtractedTree, content_size_value, extract_archive, window_size};
    use crate::StoreError;
    use crate::limits::Limits;
    use crate::safepath::SafeRelPath;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    fn extract_into(name: &str, dest: &Path, limits: &Limits) -> Result<ExtractedTree, StoreError> {
        let file = fs::File::open(fixture(name)).expect("fixture exists");
        extract_archive(file, dest, limits)
    }

    fn extract_fixture(name: &str) -> Result<ExtractedTree, StoreError> {
        let dest = tempfile::tempdir().expect("temp dir");
        extract_into(name, dest.path(), &Limits::default())
    }

    fn assert_invalid_archive(name: &str) {
        let error = extract_fixture(name).expect_err(name);
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{name}: {error:?}"
        );
    }

    fn assert_limit_exceeded(name: &str) {
        let error = extract_fixture(name).expect_err(name);
        assert!(
            matches!(error, StoreError::LimitExceeded { .. }),
            "{name}: {error:?}"
        );
    }

    #[test]
    fn valid_archive_extracts_entries_files_and_modes() {
        let dest = tempfile::tempdir().expect("temp dir");
        let extracted =
            extract_into("valid.tar.zst", dest.path(), &Limits::default()).expect("extract");

        assert_eq!(extracted.entries, 4);
        assert_eq!(
            fs::read(dest.path().join("plugin.toml")).expect("plugin.toml"),
            b"[plugin]\nid = \"com.example.demo\"\nversion = \"1.0.0\"\napi_level = 1\n"
        );
        assert_eq!(
            fs::read(dest.path().join("assets/icon.bin")).expect("icon"),
            b"\x89PNG\r\n\x1a\nfixture"
        );
        assert!(dest.path().join("assets").is_dir());
        assert_eq!(
            extracted.bytes,
            fs::metadata(dest.path().join("plugin.toml"))
                .expect("metadata")
                .len()
                + fs::metadata(dest.path().join("assets/icon.bin"))
                    .expect("metadata")
                    .len()
                + fs::metadata(dest.path().join("run"))
                    .expect("metadata")
                    .len()
        );
        assert_mode(&dest.path().join("plugin.toml"), 0o644);
        assert_mode(&dest.path().join("run"), 0o755);
        assert_mode(&dest.path().join("assets"), 0o755);
    }

    #[test]
    fn non_empty_destination_is_rejected() {
        let dest = tempfile::tempdir().expect("temp dir");
        fs::write(dest.path().join("existing"), b"x").expect("existing file");
        let error = extract_into("valid.tar.zst", dest.path(), &Limits::default())
            .expect_err("non-empty destination");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_inside_destination_cannot_escape() {
        let outside = tempfile::tempdir().expect("outside dir");
        let dest = tempfile::tempdir().expect("temp dir");
        std::os::unix::fs::symlink(outside.path(), dest.path().join("escape")).expect("symlink");
        let error = extract_into("valid.tar.zst", dest.path(), &Limits::default())
            .expect_err("symlink inside destination");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
        assert!(!outside.path().join("plugin.toml").exists());
        assert!(!outside.path().join("assets").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_destination_is_rejected() {
        let outside = tempfile::tempdir().expect("outside dir");
        let parent = tempfile::tempdir().expect("parent dir");
        let link = parent.path().join("staging");
        std::os::unix::fs::symlink(outside.path(), &link).expect("symlink");
        let error = extract_into("valid.tar.zst", &link, &Limits::default())
            .expect_err("symlink destination");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
        assert!(!outside.path().join("plugin.toml").exists());
    }

    #[cfg(unix)]
    #[test]
    fn member_path_refuses_a_symlinked_parent() {
        let outside = tempfile::tempdir().expect("outside dir");
        let dest = tempfile::tempdir().expect("temp dir");
        std::os::unix::fs::symlink(outside.path(), dest.path().join("link")).expect("symlink");
        let safe = SafeRelPath::parse("link/escape").expect("path");
        let error = super::create_member_path(dest.path(), &safe, super::MemberKind::File)
            .expect_err("symlinked parent");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn member_path_refuses_a_file_parent() {
        let dest = tempfile::tempdir().expect("temp dir");
        fs::write(dest.path().join("link"), b"file").expect("file");
        let safe = SafeRelPath::parse("link/escape").expect("path");
        let error = super::create_member_path(dest.path(), &safe, super::MemberKind::File)
            .expect_err("file parent");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn destination_mode_is_not_changed() {
        use std::os::unix::fs::PermissionsExt;

        let dest = tempfile::tempdir().expect("temp dir");
        fs::set_permissions(dest.path(), fs::Permissions::from_mode(0o700))
            .expect("set destination mode");
        extract_into("valid.tar.zst", dest.path(), &Limits::default()).expect("extract");
        let mode = fs::metadata(dest.path())
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn symlink_in_archive_is_rejected() {
        assert_invalid_archive("symlink.tar.zst");
    }

    #[test]
    fn hardlink_in_archive_is_rejected() {
        assert_invalid_archive("hardlink.tar.zst");
    }

    #[test]
    fn pax_xattr_in_archive_is_rejected() {
        assert_invalid_archive("pax_xattr.tar.zst");
    }

    #[test]
    fn case_collision_in_archive_is_rejected() {
        assert_invalid_archive("case_collision.tar.zst");
    }

    #[test]
    fn nfc_nfd_collision_in_archive_is_rejected() {
        assert_invalid_archive("nfc_nfd_collision.tar.zst");
    }

    #[test]
    fn duplicate_path_in_archive_is_rejected() {
        assert_invalid_archive("duplicate_path.tar.zst");
    }

    #[test]
    fn setuid_in_archive_is_rejected() {
        assert_invalid_archive("setuid.tar.zst");
    }

    #[test]
    fn setgid_in_archive_is_rejected() {
        assert_invalid_archive("setgid.tar.zst");
    }

    #[test]
    fn sticky_in_archive_is_rejected() {
        assert_invalid_archive("sticky.tar.zst");
    }

    #[test]
    fn fifo_in_archive_is_rejected() {
        assert_invalid_archive("fifo.tar.zst");
    }

    #[test]
    fn socket_in_archive_is_rejected() {
        assert_invalid_archive("socket.tar.zst");
    }

    #[test]
    fn character_device_in_archive_is_rejected() {
        assert_invalid_archive("char_device.tar.zst");
    }

    #[test]
    fn block_device_in_archive_is_rejected() {
        assert_invalid_archive("block_device.tar.zst");
    }

    #[test]
    fn gnu_long_name_in_archive_is_rejected() {
        assert_invalid_archive("gnu_long_name.tar.zst");
    }

    #[test]
    fn gnu_sparse_in_archive_is_rejected() {
        assert_invalid_archive("gnu_sparse.tar.zst");
    }

    #[test]
    fn directory_with_data_is_rejected() {
        assert_invalid_archive("directory_data.tar.zst");
    }

    #[test]
    fn absolute_path_in_archive_is_rejected() {
        assert_invalid_archive("absolute_path.tar.zst");
    }

    #[test]
    fn dotdot_path_in_archive_is_rejected() {
        assert_invalid_archive("dotdot.tar.zst");
    }

    #[test]
    fn backslash_path_in_archive_is_rejected() {
        assert_invalid_archive("backslash.tar.zst");
    }

    #[test]
    fn non_utf8_path_in_archive_is_rejected() {
        assert_invalid_archive("non_utf8.tar.zst");
    }

    #[test]
    fn zstd_bomb_rejected() {
        assert_limit_exceeded("zstd_bomb.tar.zst");
    }

    #[test]
    fn entry_count_limit() {
        assert_limit_exceeded("entry_count_10001.tar.zst");
    }

    #[test]
    fn single_file_limit() {
        assert_limit_exceeded("single_file_256mib.tar.zst");
    }

    #[test]
    fn compression_ratio_limit() {
        assert_limit_exceeded("ratio_101.tar.zst");
    }

    #[test]
    fn zstd_window_limit() {
        let error = extract_fixture("window_9mib.zst").expect_err("window");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn truncated_archive_is_rejected() {
        let bytes = fs::read(fixture("valid.tar.zst")).expect("fixture");
        let truncated = &bytes[..bytes.len() / 2];
        let dest = tempfile::tempdir().expect("temp dir");
        let error =
            extract_archive(truncated, dest.path(), &Limits::default()).expect_err("truncated");
        assert!(
            matches!(error, StoreError::InvalidArchive { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn lowered_entry_limit_is_enforced() {
        let dest = tempfile::tempdir().expect("temp dir");
        let limits = Limits::default().with_max_entries(1);
        let error = extract_into("valid.tar.zst", dest.path(), &limits).expect_err("limit");
        assert!(
            matches!(error, StoreError::LimitExceeded { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn compressed_artifact_limit_is_enforced() {
        let dest = tempfile::tempdir().expect("temp dir");
        let limits = Limits::default().with_max_compressed_bytes(10);
        let error = extract_into("valid.tar.zst", dest.path(), &limits).expect_err("limit");
        assert!(
            matches!(
                error,
                StoreError::LimitExceeded {
                    limit: "archive.compressed"
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn window_descriptor_matches_the_zstd_formula() {
        assert_eq!(window_size((13 << 3) | 1), 9 * 1024 * 1024);
        assert_eq!(window_size(0), 1024);
        assert_eq!(window_size(13 << 3), 8 * 1024 * 1024);
    }

    #[test]
    fn two_byte_content_size_is_offset_by_256() {
        assert_eq!(content_size_value(&[0x00, 0x00]), 256);
        assert_eq!(content_size_value(&[0x01, 0x00]), 257);
        assert_eq!(content_size_value(&[0xff, 0xff]), 65_791);
        assert_eq!(content_size_value(&[7]), 7);
    }

    #[test]
    fn limit_fixtures_are_small_headers() {
        for name in [
            "zstd_bomb.tar.zst",
            "window_9mib.zst",
            "single_file_256mib.tar.zst",
        ] {
            let size = fs::metadata(fixture(name)).expect("fixture").len();
            assert!(size < 4096, "{name} is synthesized, got {size} bytes");
        }
    }

    fn assert_mode(path: &Path, expected: u32) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode, expected, "{}", path.display());
        }
        #[cfg(not(unix))]
        {
            let _ = (path, expected);
        }
    }
}
