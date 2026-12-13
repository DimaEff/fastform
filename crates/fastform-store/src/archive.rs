//! Archive extraction with the store's exact rejection set and bounds
//! (`design/47 §2.3`, §9.3–9.4).
//!
//! The compressed stream is a single zstd frame wrapping a raw tar archive.
//! The zstd frame header is parsed before decoding so a hostile window or a
//! declared unpacked size is rejected without allocating. Tar headers are
//! inspected in raw form before any path normalization, and members are
//! copied through a counting writer; `read_to_end` is never used.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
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
pub struct ExtractedTree {
    /// Number of tar headers accepted (directories and files).
    pub entries: usize,
    /// Total bytes of regular-file contents written.
    pub bytes: u64,
}

/// Extracts a zstd-compressed tar archive into `dest`.
///
/// Public because the archive contract is exercised from `tests/corrupt.rs`
/// and `tests/path.rs`; installation is the production caller.
///
/// # Errors
///
/// [`StoreError::InvalidArchive`] for any forbidden tar or zstd form, and
/// [`StoreError::LimitExceeded`] when a bound is crossed. I/O failures while
/// creating the staging tree are [`StoreError::Io`].
#[allow(
    clippy::too_many_lines,
    reason = "one ordered pass over the archive keeps the rejection order visible"
)]
pub fn extract_archive(
    reader: impl Read,
    dest: &Path,
    limits: &Limits,
) -> Result<ExtractedTree, StoreError> {
    fs::create_dir_all(dest).map_err(|source| StoreError::Io {
        path: dest.to_path_buf(),
        source,
    })?;

    let compressed = Rc::new(Cell::new(0u64));
    let counting = CountingReader {
        inner: reader,
        bytes: Rc::clone(&compressed),
    };
    let prefixed = prefix_reader(counting, limits)?;
    // The header check above is the contract; the decoder limit is defense in
    // depth against a frame that grows past what the header declared.
    let decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
        prefixed,
        limits.max_zstd_window_bytes,
    )
    .map_err(|_| StoreError::InvalidArchive { what: "zstd" })?;
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|_| StoreError::InvalidArchive { what: "tar" })?
        .raw(true);

    let mut seen = BTreeMap::new();
    let mut extracted = ExtractedTree {
        entries: 0,
        bytes: 0,
    };

    for entry in entries {
        let mut entry = entry.map_err(|_| StoreError::InvalidArchive { what: "tar" })?;
        extracted.entries += 1;
        if extracted.entries > limits.max_archive_entries {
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
                let path = dest.join(safe.as_str());
                fs::create_dir_all(&path).map_err(|source| StoreError::Io {
                    path: path.clone(),
                    source,
                })?;
                set_mode(&path, 0o755)?;
            }
            // `Continuous` is the implementation-defined "high-performance"
            // regular-file type; the tar crate treats it as a regular file.
            EntryType::Regular | EntryType::Continuous => {
                if entry.size() > limits.max_archive_file_bytes {
                    return Err(StoreError::LimitExceeded {
                        limit: "archive.file",
                    });
                }
                let name_bytes = entry.header().path_bytes();
                let name = decode_name(&name_bytes)?;
                let safe = archive_path(name)?;
                record(&mut seen, safe.as_str())?;
                let path = dest.join(safe.as_str());
                ensure_parents(dest, &path)?;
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
                )?;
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

    check_ratio(extracted.bytes, compressed.get(), limits)?;
    Ok(extracted)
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
        if member > limits.max_archive_file_bytes {
            return Err(StoreError::LimitExceeded {
                limit: "archive.file",
            });
        }
        *total = total
            .checked_add(read_u64)
            .ok_or(StoreError::LimitExceeded {
                limit: "archive.unpacked",
            })?;
        if *total > limits.max_archive_unpacked_bytes {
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
    let allowed = compressed.saturating_mul(limits.max_compression_ratio);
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

fn ensure_parents(dest: &Path, path: &Path) -> Result<(), StoreError> {
    let mut missing = Vec::new();
    let mut current = path.parent();
    while let Some(directory) = current {
        if directory == dest {
            break;
        }
        missing.push(directory.to_path_buf());
        current = directory.parent();
    }
    for directory in missing.into_iter().rev() {
        if !directory.exists() {
            fs::create_dir(&directory).map_err(|source| StoreError::Io {
                path: directory.clone(),
                source,
            })?;
        }
        set_mode(&directory, 0o755)?;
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

    if window.is_some_and(|window| window > limits.max_zstd_window_bytes) {
        return Err(StoreError::InvalidArchive {
            what: "zstd.window",
        });
    }
    if declared.is_some_and(|declared| declared > limits.max_archive_unpacked_bytes) {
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
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.bytes.set(self.bytes.get().saturating_add(read as u64));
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
    use super::{content_size_value, window_size};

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
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for name in [
            "zstd_bomb.tar.zst",
            "window_9mib.zst",
            "single_file_256mib.tar.zst",
        ] {
            let size = std::fs::metadata(fixtures.join(name))
                .expect("fixture")
                .len();
            assert!(size < 4096, "{name} is synthesized, got {size} bytes");
        }
    }
}
