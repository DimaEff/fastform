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
/// The fields are private and there is no public constructor: a caller cannot
/// raise a cap above the contract constants. Test-only builders clamp their
/// argument to the constant, so a test can lower a bound but never raise it.
#[allow(
    clippy::struct_field_names,
    reason = "field names mirror the contract limit names in design/47 §2.3"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    max_artifact_compressed_bytes: u64,
    max_archive_entries: usize,
    max_archive_unpacked_bytes: u64,
    max_archive_file_bytes: u64,
    max_compression_ratio: u64,
    max_zstd_window_bytes: u64,
}

impl Limits {
    /// The contract values from `design/47 §2.3`.
    pub(crate) const fn contract() -> Self {
        Self {
            max_artifact_compressed_bytes: MAX_ARTIFACT_COMPRESSED_BYTES,
            max_archive_entries: MAX_ARCHIVE_ENTRIES,
            max_archive_unpacked_bytes: MAX_ARCHIVE_UNPACKED_BYTES,
            max_archive_file_bytes: MAX_ARCHIVE_FILE_BYTES,
            max_compression_ratio: MAX_COMPRESSION_RATIO,
            max_zstd_window_bytes: MAX_ZSTD_WINDOW_BYTES,
        }
    }

    /// Largest compressed artifact accepted.
    pub(crate) const fn max_artifact_compressed_bytes(&self) -> u64 {
        self.max_artifact_compressed_bytes
    }

    /// Largest number of entries in one archive.
    pub(crate) const fn max_archive_entries(&self) -> usize {
        self.max_archive_entries
    }

    /// Largest unpacked archive.
    pub(crate) const fn max_archive_unpacked_bytes(&self) -> u64 {
        self.max_archive_unpacked_bytes
    }

    /// Largest single file inside an archive.
    pub(crate) const fn max_archive_file_bytes(&self) -> u64 {
        self.max_archive_file_bytes
    }

    /// Largest allowed uncompressed-to-compressed ratio.
    pub(crate) const fn max_compression_ratio(&self) -> u64 {
        self.max_compression_ratio
    }

    /// Largest zstd window declared by a frame header.
    pub(crate) const fn max_zstd_window_bytes(&self) -> u64 {
        self.max_zstd_window_bytes
    }

    /// Lowers the entry cap; never raises it.
    #[allow(
        dead_code,
        reason = "test-only builder; production uses `Limits::default()`"
    )]
    pub(crate) fn with_max_entries(mut self, value: usize) -> Self {
        self.max_archive_entries = value.min(MAX_ARCHIVE_ENTRIES);
        self
    }

    /// Lowers the compressed-artifact cap; never raises it.
    #[allow(
        dead_code,
        reason = "test-only builder; production uses `Limits::default()`"
    )]
    pub(crate) fn with_max_compressed_bytes(mut self, value: u64) -> Self {
        self.max_artifact_compressed_bytes = value.min(MAX_ARTIFACT_COMPRESSED_BYTES);
        self
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::contract()
    }
}
