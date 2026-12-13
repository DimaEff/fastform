//! The persistent state machine of `FastForm`: generations, activation
//! trials, durable safe mode, the crash journal, quarantine and GC.
//!
//! The crate owns the on-disk store under `$APP_DATA` and depends only on the
//! frozen [`fastform_api`] vocabulary; the host parses configuration and
//! resolves plugin sets before calling in. The authoritative description is
//! `design/47-store-generations.md`.

#![forbid(unsafe_code)]

mod archive;
mod atomic;
mod boot;
mod bundle;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Clock` trait; the name is the contract"
)]
mod clock;
#[allow(dead_code, reason = "Task 6 rebuilds the identities cache during boot")]
mod data;
mod error;
mod failpoint;
#[cfg(any(test, feature = "crash-harness"))]
pub mod fixtures;
mod gc;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Hash` type; the name is the contract"
)]
mod hash;
mod host_adapter;
mod id;
mod install;
mod journal;
mod limits;
mod manifest;
#[allow(
    dead_code,
    reason = "Task 6 reconciles pointers during boot; the readers are live now"
)]
mod pointer;
mod quarantine;
mod report;
mod safe_mode;
mod safepath;
mod signature;
mod store;
mod tree;

pub use boot::{ActivationFault, BootInput, BootOptions, BootReport, Unresolved, render_report};
pub use bundle::{BundleEntry, BundleInventory};
pub use clock::{Clock, FixedClock, SystemClock};
pub use error::{SafeModeReason, SignatureFault, StoreError, StoreWarning};
pub use gc::{GcError, GcKind, GcOptions, GcReport, KeepEntry, KeepReason, PendingDeletion};
pub use hash::{
    Hash, HashParseError, QUARANTINE_DOMAIN, SIGNATURE_DOMAIN, TARGET_DOMAIN, TREE_DOMAIN,
    artifact_hash, bytes_hash, quarantine_hash, target_set_hash, tree_hash,
};
pub use host_adapter::{parse_interface_ref, parse_plugin_ref};
pub use id::{GenerationId, ProfileName};
pub use install::{Artifact, ArtifactInput};
pub use journal::{RollbackPlan, RollbackTarget};
pub use limits::{
    MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_FILE_BYTES, MAX_ARCHIVE_UNPACKED_BYTES,
    MAX_ARTIFACT_COMPRESSED_BYTES, MAX_BOOT_JSON_BYTES, MAX_CAPABILITIES_PER_PLUGIN,
    MAX_COMPRESSION_RATIO, MAX_CONFIG_TOML_BYTES, MAX_DETAIL_BYTES, MAX_GENERATION_TOML_BYTES,
    MAX_INTERFACES_PER_PLUGIN, MAX_LOCK_TOML_BYTES, MAX_PATH_BYTES, MAX_PATH_COMPONENT_BYTES,
    MAX_PLUGINS, MAX_STATE_FILE_BYTES, MAX_ZSTD_WINDOW_BYTES,
};
pub use manifest::{
    GenerationManifest, GenerationPlugin, GenerationSpec, LockSnapshot, ManifestEntry,
    ManifestPlugin, PluginIdentity, PluginManifest, Reason, SourceClass, TargetSet, TrialCause,
    UserVerb, parse_generation_toml, parse_manifest, project_capabilities,
    validate_lock_against_manifest, validate_snapshot,
};
pub use report::{
    ActionOutcome, ActionUnavailable, Activation, AvailableAction, DisabledPlugin, DisabledReason,
    DowngradedPlugin, FailureRecord, GenerationIdentity, QuarantineEntry, QuarantineReason,
    Recovery, RecoveryKind, RetryToken, RollbackReport, SafeAction, SafeMode, SkipReason,
    SkippedPlugin, TrialToken,
};
pub use safepath::SafeRelPath;
pub use store::{OpenOptions, Store};

/// Version of `generation.toml` written by this build.
pub const STORE_GEN_VERSION: u32 = 1;
/// Version of `boot.json` written by this build.
pub const STORE_BOOT_VERSION: u32 = 1;
/// Manifest schema this build understands (`design/45 §8`).
pub const STORE_SUPPORTED_MANIFEST_SCHEMA: u32 = 1;
/// Host API that the store understands; the same contract as `config.host_api`.
pub const SUPPORTED_HOST_API: u32 = 1;
/// Failed activations of one trial before the store enters safe mode.
pub const MAX_ATTEMPTS: u8 = 2;

/// Arms one crash-harness failpoint by its declared name.
///
/// Returns `false` for an unknown name. Only a `crash-harness` build exports
/// this; the production surface never names a failpoint.
#[cfg(feature = "crash-harness")]
#[must_use]
pub fn arm_failpoint(name: &str) -> bool {
    failpoint::FailPoint::from_name(name).is_some_and(|point| {
        failpoint::arm(point);
        true
    })
}

/// Whether the named failpoint was reached in this process.
#[cfg(feature = "crash-harness")]
#[must_use]
pub fn failpoint_was_hit(name: &str) -> bool {
    failpoint::FailPoint::from_name(name).is_some_and(failpoint::was_hit)
}
