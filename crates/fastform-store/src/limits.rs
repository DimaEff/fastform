//! Limits that are part of the store contract (`design/47 §2.3`).
//!
//! Every value is checked before allocating memory; exceeding a limit is an
//! error, not a panic or an OOM.

/// Largest compressed artifact accepted by installation.
pub const MAX_ARTIFACT_COMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
/// Largest unpacked archive accepted by installation.
pub const MAX_ARCHIVE_UNPACKED_BYTES: u64 = 1024 * 1024 * 1024;
/// Largest number of entries in one archive.
pub const MAX_ARCHIVE_ENTRIES: usize = 10_000;
/// Largest single file inside an archive.
pub const MAX_ARCHIVE_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Largest allowed uncompressed-to-compressed ratio.
pub const MAX_COMPRESSION_RATIO: u64 = 100;
/// Largest zstd window declared by a frame header.
pub const MAX_ZSTD_WINDOW_BYTES: u64 = 8 * 1024 * 1024;
/// Longest path in an archive or a manifest.
pub const MAX_PATH_BYTES: usize = 4096;
/// Longest single path component.
pub const MAX_PATH_COMPONENT_BYTES: usize = 255;
/// Largest `config.toml` snapshot.
pub const MAX_CONFIG_TOML_BYTES: u64 = 1024 * 1024;
/// Largest `lock.toml` snapshot.
pub const MAX_LOCK_TOML_BYTES: u64 = 4 * 1024 * 1024;
/// Largest `generation.toml`.
pub const MAX_GENERATION_TOML_BYTES: u64 = 1024 * 1024;
/// Largest `boot.json`.
pub const MAX_BOOT_JSON_BYTES: u64 = 64 * 1024;
/// Largest other state file (`quarantine`, `pins`, `pending-change`, `gc`, `broken`).
pub const MAX_STATE_FILE_BYTES: u64 = 1024 * 1024;
/// Largest number of plugins in a target set or a generation.
pub const MAX_PLUGINS: usize = 4096;
/// Largest number of `interfaces` entries declared by one plugin.
pub const MAX_INTERFACES_PER_PLUGIN: usize = 256;
/// Largest number of `capabilities` entries declared by one plugin.
pub const MAX_CAPABILITIES_PER_PLUGIN: usize = 256;
/// Longest free-form detail in a report or an error message.
pub const MAX_DETAIL_BYTES: usize = 512;

/// Archive bounds used by one extraction.
///
/// The defaults are the contract values above. A host may lower them for a
/// particular installation, but it can never raise them past the constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest number of entries in one archive.
    pub max_archive_entries: usize,
    /// Largest unpacked archive.
    pub max_archive_unpacked_bytes: u64,
    /// Largest single file inside an archive.
    pub max_archive_file_bytes: u64,
    /// Largest allowed uncompressed-to-compressed ratio.
    pub max_compression_ratio: u64,
    /// Largest zstd window declared by a frame header.
    pub max_zstd_window_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_archive_entries: MAX_ARCHIVE_ENTRIES,
            max_archive_unpacked_bytes: MAX_ARCHIVE_UNPACKED_BYTES,
            max_archive_file_bytes: MAX_ARCHIVE_FILE_BYTES,
            max_compression_ratio: MAX_COMPRESSION_RATIO,
            max_zstd_window_bytes: MAX_ZSTD_WINDOW_BYTES,
        }
    }
}
