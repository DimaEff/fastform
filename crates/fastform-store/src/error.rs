//! The store's error vocabulary and its mapping to the frozen API codes
//! (`design/47 §1.4`).

use std::fmt;
use std::path::PathBuf;

use fastform_api::ErrorCode;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::id::GenerationId;
use crate::limits::MAX_DETAIL_BYTES;

/// Why a signature was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureFault {
    /// The signature file or its container is malformed.
    Malformed,
    /// The signature does not verify against the public key.
    BadSignature,
    /// The key id does not match the trusted key.
    KeyMismatch,
    /// The manifest declares a signature but the file is absent.
    MissingSignature,
}

/// A non-fatal condition the store surfaced during an operation
/// (`design/47 §5.4`).
///
/// The code is a stable `store.*` identifier. `detail` is rendered for humans
/// and capped at [`MAX_DETAIL_BYTES`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoreWarning {
    /// Stable code, for example `store.dir_fsync`.
    pub code: &'static str,
    /// Bounded human-readable detail.
    pub detail: String,
}

impl<'de> Deserialize<'de> for StoreWarning {
    /// Deserializes a warning whose code is interned, not duplicated.
    ///
    /// `BootReport` must roundtrip through JSON for the report binary and the
    /// diagnostics export. `code` is typed `&'static str`, so the manual impl
    /// interns the bounded value exactly like [`crate::FailureRecord`] does;
    /// an oversized code or detail is rejected instead of truncated.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            code: String,
            detail: String,
        }

        let repr = Repr::deserialize(deserializer)?;
        if repr.code.len() > MAX_DETAIL_BYTES {
            return Err(D::Error::custom("warning code is longer than 512 bytes"));
        }
        if repr.detail.len() > MAX_DETAIL_BYTES {
            return Err(D::Error::custom("warning detail is longer than 512 bytes"));
        }
        let code = crate::report::intern_code(&repr.code)
            .ok_or_else(|| D::Error::custom("warning code intern table is full"))?;
        Ok(Self {
            code,
            detail: repr.detail,
        })
    }
}

impl StoreWarning {
    /// Builds a warning, capping the detail at [`MAX_DETAIL_BYTES`].
    #[must_use]
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self {
            code,
            detail: truncate_utf8(&detail, MAX_DETAIL_BYTES).to_owned(),
        }
    }

    /// The i18n key of this warning, always `warning.` plus [`Self::code`].
    #[must_use]
    pub fn i18n_key(&self) -> String {
        format!("warning.{}", self.code)
    }
}

/// Why the store is in safe mode (`design/47 §5.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeModeReason {
    /// The host asked for safe mode explicitly.
    Explicit,
    /// Activations failed `MAX_ATTEMPTS` times.
    CrashLoop,
    /// `boot.json` could not be read.
    CorruptBootMarker,
    /// `config.toml` could not be parsed.
    CorruptConfig,
    /// `config.toml` parsed but violates the contract.
    ConfigInvalid,
    /// `lock.toml` is missing.
    LockMissing,
    /// A required artifact is unavailable.
    ArtifactUnavailable,
    /// No generation can be activated.
    NoUsableGeneration,
    /// `pending-change.json` is corrupt.
    CorruptJournal,
    /// `quarantine.json` is corrupt.
    CorruptQuarantine,
    /// The remaining set conflicts with the quarantine.
    QuarantineConflict,
    /// A durable file has a version newer than this build.
    VersionTooNew,
}

/// A failure of the store.
///
/// Every variant maps to one of the frozen [`ErrorCode`] numbers and carries a
/// stable `store.*` code plus the matching `error.store.*` i18n key.
#[derive(Debug)]
pub enum StoreError {
    /// An I/O operation failed.
    Io {
        /// Path being accessed.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// A durable file could not be parsed.
    Parse {
        /// File name, never a free-form path.
        file: &'static str,
    },
    /// An internal invariant failed.
    Invariant {
        /// Invariant name.
        check: &'static str,
    },
    /// The input asks for an unsupported capability or version.
    Unsupported {
        /// What is unsupported.
        what: &'static str,
    },
    /// A documented limit was exceeded.
    LimitExceeded {
        /// Limit name.
        limit: &'static str,
    },
    /// Another writer already holds the store lock.
    AlreadyOpen,
    /// A caller argument is outside its documented range.
    InvalidArgument {
        /// Argument name.
        what: &'static str,
    },
    /// A path would escape the store root.
    PathEscape {
        /// Path role, never the escaping value.
        path: &'static str,
    },
    /// An archive violates the installation contract.
    InvalidArchive {
        /// What is invalid.
        what: &'static str,
    },
    /// The requested generation does not exist.
    GenerationNotFound(GenerationId),
    /// No generation can be activated.
    NoUsableGeneration,
    /// A required artifact is absent from the cache and the source.
    ArtifactUnavailable {
        /// Plugin id.
        id: String,
        /// Plugin version.
        version: String,
    },
    /// A compressed artifact does not hash to its declared address.
    ArtifactHashMismatch {
        /// Declared hash.
        expected: crate::Hash,
        /// Actual hash.
        actual: crate::Hash,
    },
    /// An unpacked tree does not hash to its declared identity.
    TreeHashMismatch {
        /// Declared hash.
        expected: crate::Hash,
        /// Actual hash.
        actual: crate::Hash,
    },
    /// A signature is malformed or does not verify.
    SignatureInvalid {
        /// Specific fault.
        fault: SignatureFault,
    },
    /// The signing key is not in the trust store.
    UnknownSigningKey,
    /// The claimed tier contradicts the source provenance.
    TierMismatch {
        /// Plugin id.
        id: String,
        /// Claimed tier.
        claimed: String,
        /// Provenance class.
        source: &'static str,
    },
    /// The source class is not allowed on this platform.
    SourceNotAllowed {
        /// Source class.
        source: &'static str,
    },
    /// A manifest field disagrees with the rest of the generation.
    ManifestMismatch {
        /// Field name.
        field: &'static str,
    },
    /// The rollback plan no longer matches the current state.
    RollbackPlanStale,
    /// The caller's inventory is incomplete for the requested action.
    IncompleteInventory,
    /// Two plugins claim the same tree identity.
    DuplicateTreeIdentity {
        /// Plugin id.
        id: String,
        /// Plugin version.
        version: String,
    },
    /// The generation number space is exhausted.
    GenerationExhausted,
    /// A durable file is newer than this build.
    FormatTooNew {
        /// File name.
        file: &'static str,
        /// Found version.
        version: u32,
    },
    /// A state file is corrupt.
    CorruptState {
        /// File name.
        file: &'static str,
    },
    /// `quarantine.json` is corrupt.
    QuarantineCorrupt,
    /// `pending-change.json` is corrupt.
    PendingChangeCorrupt,
    /// A generation is structurally broken.
    BrokenGeneration(GenerationId),
    /// The action needs explicit confirmation.
    ConfirmationRequired {
        /// i18n key of the confirmation message.
        message_key: &'static str,
    },
    /// The store must enter safe mode.
    SafeModeRequired {
        /// Why.
        reason: SafeModeReason,
    },
    /// Garbage collection could not remove everything it intended to.
    GcIncomplete {
        /// Objects kept for safety.
        kept: usize,
    },
    /// Diagnostics export refused to write into the store root.
    DiagnosticsRefused,
}

impl StoreError {
    /// The stable `store.*` code of this error.
    #[must_use]
    pub fn store_code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "store.io",
            Self::Parse { .. } => "store.parse",
            Self::Invariant { .. } => "store.invariant",
            Self::Unsupported { .. } => "store.unsupported",
            Self::LimitExceeded { .. } => "store.limit_exceeded",
            Self::AlreadyOpen => "store.already_open",
            Self::InvalidArgument { .. } => "store.invalid_argument",
            Self::PathEscape { .. } => "store.path_escape",
            Self::InvalidArchive { .. } => "store.invalid_archive",
            Self::GenerationNotFound(_) => "store.generation_not_found",
            Self::NoUsableGeneration => "store.no_usable_generation",
            Self::ArtifactUnavailable { .. } => "store.artifact_unavailable",
            Self::ArtifactHashMismatch { .. } => "store.artifact_hash_mismatch",
            Self::TreeHashMismatch { .. } => "store.tree_hash_mismatch",
            Self::SignatureInvalid { .. } => "store.signature_invalid",
            Self::UnknownSigningKey => "store.unknown_signing_key",
            Self::TierMismatch { .. } => "store.tier_mismatch",
            Self::SourceNotAllowed { .. } => "store.source_not_allowed",
            Self::ManifestMismatch { .. } => "store.manifest_mismatch",
            Self::RollbackPlanStale => "store.rollback_plan_stale",
            Self::IncompleteInventory => "store.incomplete_inventory",
            Self::DuplicateTreeIdentity { .. } => "store.duplicate_tree_identity",
            Self::GenerationExhausted => "store.generation_exhausted",
            Self::FormatTooNew { .. } => "store.format_too_new",
            Self::CorruptState { .. } => "store.corrupt_state",
            Self::QuarantineCorrupt => "store.quarantine_corrupt",
            Self::PendingChangeCorrupt => "store.pending_change_corrupt",
            Self::BrokenGeneration(_) => "store.broken_generation",
            Self::ConfirmationRequired { .. } => "store.confirmation_required",
            Self::SafeModeRequired { .. } => "store.safe_mode_required",
            Self::GcIncomplete { .. } => "store.gc_incomplete",
            Self::DiagnosticsRefused => "store.diagnostics_refused",
        }
    }

    /// The i18n key of this error, always `error.` plus [`Self::store_code`].
    #[must_use]
    pub fn i18n_key(&self) -> &'static str {
        match self {
            Self::Io { .. } => "error.store.io",
            Self::Parse { .. } => "error.store.parse",
            Self::Invariant { .. } => "error.store.invariant",
            Self::Unsupported { .. } => "error.store.unsupported",
            Self::LimitExceeded { .. } => "error.store.limit_exceeded",
            Self::AlreadyOpen => "error.store.already_open",
            Self::InvalidArgument { .. } => "error.store.invalid_argument",
            Self::PathEscape { .. } => "error.store.path_escape",
            Self::InvalidArchive { .. } => "error.store.invalid_archive",
            Self::GenerationNotFound(_) => "error.store.generation_not_found",
            Self::NoUsableGeneration => "error.store.no_usable_generation",
            Self::ArtifactUnavailable { .. } => "error.store.artifact_unavailable",
            Self::ArtifactHashMismatch { .. } => "error.store.artifact_hash_mismatch",
            Self::TreeHashMismatch { .. } => "error.store.tree_hash_mismatch",
            Self::SignatureInvalid { .. } => "error.store.signature_invalid",
            Self::UnknownSigningKey => "error.store.unknown_signing_key",
            Self::TierMismatch { .. } => "error.store.tier_mismatch",
            Self::SourceNotAllowed { .. } => "error.store.source_not_allowed",
            Self::ManifestMismatch { .. } => "error.store.manifest_mismatch",
            Self::RollbackPlanStale => "error.store.rollback_plan_stale",
            Self::IncompleteInventory => "error.store.incomplete_inventory",
            Self::DuplicateTreeIdentity { .. } => "error.store.duplicate_tree_identity",
            Self::GenerationExhausted => "error.store.generation_exhausted",
            Self::FormatTooNew { .. } => "error.store.format_too_new",
            Self::CorruptState { .. } => "error.store.corrupt_state",
            Self::QuarantineCorrupt => "error.store.quarantine_corrupt",
            Self::PendingChangeCorrupt => "error.store.pending_change_corrupt",
            Self::BrokenGeneration(_) => "error.store.broken_generation",
            Self::ConfirmationRequired { .. } => "error.store.confirmation_required",
            Self::SafeModeRequired { .. } => "error.store.safe_mode_required",
            Self::GcIncomplete { .. } => "error.store.gc_incomplete",
            Self::DiagnosticsRefused => "error.store.diagnostics_refused",
        }
    }

    /// The frozen API code this error maps to (`design/47 §1.4`).
    #[must_use]
    pub fn error_code(&self) -> ErrorCode {
        match self {
            Self::Io { .. } | Self::Invariant { .. } | Self::GcIncomplete { .. } => {
                ErrorCode::Internal
            }
            Self::Parse { .. }
            | Self::InvalidArchive { .. }
            | Self::CorruptState { .. }
            | Self::QuarantineCorrupt
            | Self::PendingChangeCorrupt
            | Self::ArtifactHashMismatch { .. }
            | Self::TreeHashMismatch { .. } => ErrorCode::Malformed,
            Self::Unsupported { .. } => ErrorCode::Unsupported,
            Self::FormatTooNew { .. } => ErrorCode::FormatTooNew,
            Self::LimitExceeded { .. } | Self::GenerationExhausted => ErrorCode::LimitExceeded,
            Self::AlreadyOpen
            | Self::BrokenGeneration(_)
            | Self::ManifestMismatch { .. }
            | Self::RollbackPlanStale
            | Self::IncompleteInventory
            | Self::DuplicateTreeIdentity { .. }
            | Self::ConfirmationRequired { .. }
            | Self::SafeModeRequired { .. } => ErrorCode::Conflict,
            Self::InvalidArgument { .. } | Self::PathEscape { .. } | Self::DiagnosticsRefused => {
                ErrorCode::InvalidArgument
            }
            Self::GenerationNotFound(_)
            | Self::NoUsableGeneration
            | Self::ArtifactUnavailable { .. } => ErrorCode::NotFound,
            Self::SignatureInvalid { .. }
            | Self::UnknownSigningKey
            | Self::TierMismatch { .. }
            | Self::SourceNotAllowed { .. } => ErrorCode::Denied,
        }
    }

    /// Every variant with placeholder data, for the exhaustive mapping test.
    ///
    /// The exhaustive matches above, not this list, are what make a new
    /// variant fail to compile until it is mapped.
    #[cfg(test)]
    fn all_variants() -> Vec<Self> {
        vec![
            Self::Io {
                path: PathBuf::from("store.lock"),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            },
            Self::Parse { file: "boot.json" },
            Self::Invariant { check: "check" },
            Self::Unsupported { what: "what" },
            Self::LimitExceeded { limit: "limit" },
            Self::AlreadyOpen,
            Self::InvalidArgument { what: "what" },
            Self::PathEscape { path: "path" },
            Self::InvalidArchive { what: "what" },
            Self::GenerationNotFound(GenerationId::new(1).expect("one is valid")),
            Self::NoUsableGeneration,
            Self::ArtifactUnavailable {
                id: String::from("com.example.plugin"),
                version: String::from("1.0.0"),
            },
            Self::ArtifactHashMismatch {
                expected: crate::Hash::from_bytes([0; 32]),
                actual: crate::Hash::from_bytes([1; 32]),
            },
            Self::TreeHashMismatch {
                expected: crate::Hash::from_bytes([0; 32]),
                actual: crate::Hash::from_bytes([1; 32]),
            },
            Self::SignatureInvalid {
                fault: SignatureFault::BadSignature,
            },
            Self::UnknownSigningKey,
            Self::TierMismatch {
                id: String::from("com.example.plugin"),
                claimed: String::from("core"),
                source: "local",
            },
            Self::SourceNotAllowed { source: "file" },
            Self::ManifestMismatch { field: "field" },
            Self::RollbackPlanStale,
            Self::IncompleteInventory,
            Self::DuplicateTreeIdentity {
                id: String::from("com.example.plugin"),
                version: String::from("1.0.0"),
            },
            Self::GenerationExhausted,
            Self::FormatTooNew {
                file: "generation.toml",
                version: 2,
            },
            Self::CorruptState { file: "gc.json" },
            Self::QuarantineCorrupt,
            Self::PendingChangeCorrupt,
            Self::BrokenGeneration(GenerationId::new(1).expect("one is valid")),
            Self::ConfirmationRequired {
                message_key: "confirm.rollback",
            },
            Self::SafeModeRequired {
                reason: SafeModeReason::CrashLoop,
            },
            Self::GcIncomplete { kept: 1 },
            Self::DiagnosticsRefused,
        ]
    }

    /// The full human-readable detail, before the 512-byte cap.
    fn detail(&self) -> String {
        match self {
            Self::Io { path, source } => format!("io error at {}: {source}", path.display()),
            Self::Parse { file } => format!("cannot parse {file}"),
            Self::Invariant { check } => format!("invariant failed: {check}"),
            Self::Unsupported { what } => format!("unsupported: {what}"),
            Self::LimitExceeded { limit } => format!("limit exceeded: {limit}"),
            Self::AlreadyOpen => String::from("store is already open"),
            Self::InvalidArgument { what } => format!("invalid argument: {what}"),
            Self::PathEscape { path } => format!("path escapes its root: {path}"),
            Self::InvalidArchive { what } => format!("invalid archive: {what}"),
            Self::GenerationNotFound(id) => format!("generation {id} not found"),
            Self::NoUsableGeneration => String::from("no usable generation"),
            Self::ArtifactUnavailable { id, version } => {
                format!("artifact {id} {version} is unavailable")
            }
            Self::ArtifactHashMismatch { expected, actual } => {
                format!("artifact hash mismatch: expected {expected}, got {actual}")
            }
            Self::TreeHashMismatch { expected, actual } => {
                format!("tree hash mismatch: expected {expected}, got {actual}")
            }
            Self::SignatureInvalid { fault } => format!("invalid signature: {fault:?}"),
            Self::UnknownSigningKey => String::from("unknown signing key"),
            Self::TierMismatch {
                id,
                claimed,
                source,
            } => format!("tier mismatch for {id}: claimed {claimed}, source {source}"),
            Self::SourceNotAllowed { source } => format!("source not allowed: {source}"),
            Self::ManifestMismatch { field } => format!("manifest mismatch in {field}"),
            Self::RollbackPlanStale => String::from("rollback plan is stale"),
            Self::IncompleteInventory => String::from("inventory is incomplete"),
            Self::DuplicateTreeIdentity { id, version } => {
                format!("duplicate tree identity for {id} {version}")
            }
            Self::GenerationExhausted => String::from("generation id space is exhausted"),
            Self::FormatTooNew { file, version } => {
                format!("{file} format version {version} is too new")
            }
            Self::CorruptState { file } => format!("corrupt state file {file}"),
            Self::QuarantineCorrupt => String::from("quarantine is corrupt"),
            Self::PendingChangeCorrupt => String::from("pending change journal is corrupt"),
            Self::BrokenGeneration(id) => format!("generation {id} is broken"),
            Self::ConfirmationRequired { message_key } => {
                format!("confirmation required: {message_key}")
            }
            Self::SafeModeRequired { reason } => format!("safe mode required: {reason:?}"),
            Self::GcIncomplete { kept } => format!("gc incomplete: {kept} objects kept"),
            Self::DiagnosticsRefused => String::from("diagnostics export refused"),
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(truncate_utf8(&self.detail(), MAX_DETAIL_BYTES))
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl PartialEq for StoreError {
    /// Compares the variant and its payload.
    ///
    /// `io::Error` is not `PartialEq`, so the `Io` arm compares the path and
    /// the error kind; every other variant is fully described by its `Debug`
    /// form. Production code never compares errors; tests assert exact
    /// variants.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Io {
                    path: left_path,
                    source: left_source,
                },
                Self::Io {
                    path: right_path,
                    source: right_source,
                },
            ) => left_path == right_path && left_source.kind() == right_source.kind(),
            (Self::Io { .. }, _) | (_, Self::Io { .. }) => false,
            _ => format!("{self:?}") == format!("{other:?}"),
        }
    }
}

/// The longest prefix of `text` that is at most `max` bytes and ends on a
/// character boundary.
fn truncate_utf8(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use fastform_api::ErrorCode;

    use super::{MAX_DETAIL_BYTES, StoreError, StoreWarning};

    #[test]
    fn every_variant_maps_to_a_frozen_error_code() {
        for error in StoreError::all_variants() {
            let code = error.error_code();
            assert!(ErrorCode::ALL.contains(&code), "{error:?}");
            assert!(error.store_code().starts_with("store."), "{error:?}");
            assert_eq!(error.i18n_key(), format!("error.{}", error.store_code()));
        }
    }

    #[test]
    fn store_codes_and_i18n_keys_are_unique() {
        let mut seen = BTreeSet::new();
        for error in StoreError::all_variants() {
            assert!(
                seen.insert(error.store_code()),
                "duplicate {}",
                error.store_code()
            );
            assert!(
                seen.insert(error.i18n_key()),
                "duplicate {}",
                error.i18n_key()
            );
        }
    }

    #[test]
    fn every_store_code_is_exportable_by_diagnostics() {
        for error in StoreError::all_variants() {
            assert!(
                crate::safe_mode::DIAGNOSTICS_CODES.contains(&error.store_code()),
                "{} is missing from DIAGNOSTICS_CODES",
                error.store_code()
            );
        }
    }

    #[test]
    fn warning_roundtrips_with_an_interned_code() {
        let warning = StoreWarning::new("store.dir_fsync", "directory fsync is unsupported");
        let text = serde_json::to_string(&warning).expect("serialize warning");
        let back: StoreWarning = serde_json::from_str(&text).expect("deserialize warning");
        assert_eq!(back, warning);

        let second: StoreWarning = serde_json::from_str(&text).expect("deserialize warning");
        assert_eq!(second.code.as_ptr(), back.code.as_ptr());
    }

    #[test]
    fn warning_rejects_oversized_fields() {
        let too_long = "x".repeat(MAX_DETAIL_BYTES + 1);
        let oversized_code = serde_json::json!({ "code": too_long, "detail": "" });
        assert!(serde_json::from_value::<StoreWarning>(oversized_code).is_err());

        let oversized_detail = serde_json::json!({ "code": "store.dir_fsync", "detail": too_long });
        assert!(serde_json::from_value::<StoreWarning>(oversized_detail).is_err());
    }
}
