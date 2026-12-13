//! Report, safe-mode and quarantine vocabulary (`design/47 §5.4`).
//!
//! Forms only: no state-machine logic lives here. `boot`, `safe_mode` and
//! `quarantine` produce these values; rendering and persistence consume them.
//! Activation tokens are in-memory capabilities and are never serialized.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use fastform_api::{PluginId, PluginRef, PrefixVersion};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::{SafeModeReason, StoreWarning};
use crate::limits::MAX_DETAIL_BYTES;
use crate::{GenerationId, Hash};

/// Process-wide source of token values; `0` is reserved for the sentinel.
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

/// An opaque capability minted when a trial starts.
///
/// The value lives only in memory: serializing an [`Activation`] skips it and
/// deserializing restores the sentinel `0`, which [`Self::mint`] never returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TrialToken(u64);

impl TrialToken {
    /// Mints a fresh, nonzero token.
    pub(crate) fn mint() -> Self {
        Self(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed))
    }
}

/// An opaque capability minted when a failed activation becomes a retry.
///
/// Like [`TrialToken`], it is never serialized and the sentinel is `0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RetryToken(u64);

impl RetryToken {
    /// Mints a fresh, nonzero token.
    pub(crate) fn mint() -> Self {
        Self(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed))
    }
}

/// The activation token the store minted last and still expects back.
///
/// Tokens are in-memory capabilities: only the exact activation the store
/// returned is accepted by `commit`/`abort`; a repeated or forged activation
/// is a stale no-op or an invariant violation (`design/47 §4.3–4.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActivationToken {
    /// A token returned with [`Activation::Trial`].
    Trial(TrialToken),
    /// A token returned with [`Activation::Retry`].
    Retry(RetryToken),
}

/// The activation state machine's last answer (`design/47 §4.4`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    /// No profile state exists yet.
    FirstRun,
    /// A generation is committed and active.
    Normal {
        /// The active generation.
        generation: GenerationId,
    },
    /// A generation is on trial.
    Trial {
        /// The generation under trial.
        generation: GenerationId,
        /// Failed activations so far, starting at zero.
        attempt: u8,
        /// The configured threshold.
        max_attempts: u8,
        /// In-memory capability; never serialized.
        #[serde(skip)]
        token: TrialToken,
    },
    /// The trial failed and the caller may retry.
    Retry {
        /// The generation that failed.
        generation: GenerationId,
        /// Failed activations so far.
        attempt: u8,
        /// The configured threshold.
        max_attempts: u8,
        /// In-memory capability; never serialized.
        #[serde(skip)]
        token: RetryToken,
    },
    /// The store is in safe mode.
    SafeMode(SafeMode),
}

/// The read-only safe-mode view of `boot` and the safe-mode actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafeMode {
    /// Why the store is in safe mode.
    pub reason: SafeModeReason,
    /// The generation that failed to activate, when there is one.
    pub failed_generation: Option<GenerationId>,
    /// The last generation known to work.
    pub last_good: Option<GenerationId>,
    /// Plugins disabled for this boot.
    pub disabled: Vec<DisabledPlugin>,
    /// Failed activations that led here.
    pub attempts: u8,
    /// Recovery actions and their availability.
    pub available_actions: Vec<AvailableAction>,
}

/// A safe-mode recovery action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeAction {
    /// Disable every non-bundled plugin.
    DisableThirdParty,
    /// Roll back to the last good generation.
    RollbackLastGood,
    /// Export the diagnostics bundle.
    ExportDiagnostics,
}

/// A recovery action together with whether it can run right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableAction {
    /// The action.
    pub action: SafeAction,
    /// Whether the action is available.
    pub available: bool,
    /// Why the action is unavailable.
    pub unavailable_reason: Option<ActionUnavailable>,
}

/// Why a recovery action is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionUnavailable {
    /// There is no third-party plugin to disable.
    NoThirdParty,
    /// There is no last-good generation.
    NoLastGood,
    /// There are no generations at all.
    NoGenerations,
    /// Diagnostics cannot be written.
    DiagnosticsUnavailable,
}

/// A plugin that was skipped during activation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedPlugin {
    /// The skipped plugin.
    #[serde(with = "plugin_ref_serde")]
    pub plugin: PluginRef,
    /// Why it was skipped.
    pub reason: SkipReason,
}

/// The result of a journaled quarantine action (`design/47 §1.3`, §5.3).
///
/// `activation` names the activation the action changed (for example a trial it
/// cancelled), or `None` when the action did not move the activation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOutcome {
    /// The activation the action changed, if any.
    pub activation: Option<Activation>,
    /// Optional plugins the quarantine disabled.
    pub skipped: Vec<SkippedPlugin>,
    /// Warnings collected while writing the decision.
    pub warnings: Vec<StoreWarning>,
}

/// Why a plugin was skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Its artifact or tree is unavailable.
    Unavailable,
    /// It is quarantined.
    Quarantined,
    /// A required dependency is disabled.
    DependencyDisabled,
    /// It is a declarative-only plugin.
    Declarative,
    /// It is not part of the host bundle.
    NotInBundle,
}

/// A plugin that is disabled for the current boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisabledPlugin {
    /// Plugin id.
    #[serde(with = "plugin_id_serde")]
    pub id: PluginId,
    /// Exact plugin version.
    #[serde(with = "prefix_version_serde")]
    pub version: PrefixVersion,
    /// Why it is disabled.
    pub reason: DisabledReason,
}

/// Why a plugin is disabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisabledReason {
    /// It is not part of the host bundle.
    NotBundled,
    /// It is quarantined.
    Quarantined,
    /// Its configuration is invalid.
    ConfigInvalid,
    /// Its artifact is unavailable.
    NoArtifact,
    /// A required dependency is disabled.
    DependencyDisabled,
}

/// One entry of `quarantine.json` (`design/47 §9.8`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineEntry {
    /// Plugin id.
    #[serde(with = "plugin_id_serde")]
    pub id: PluginId,
    /// Exact plugin version.
    #[serde(with = "prefix_version_serde")]
    pub version: PrefixVersion,
    /// Why the plugin was quarantined.
    pub reason: QuarantineReason,
    /// When the entry was first seen, in Unix seconds.
    pub first_seen_at_unix: u64,
    /// How many activations have failed since.
    pub failures: u32,
}

/// Why a plugin was quarantined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuarantineReason {
    /// Activation failed.
    ActivationFailed,
    /// A health check failed.
    HealthFailed,
    /// The user disabled all third-party plugins.
    UserSafeMode,
    /// A user quarantined it explicitly.
    Manual,
}

/// A recorded activation failure (`design/47 §5.4`).
///
/// `code` is a static `store.*` string. The manual [`Deserialize`] impl below
/// interns the bounded code read from `boot.json` in a process-wide set, so
/// repeated reads share one `&'static str` instead of leaking a copy each time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FailureRecord {
    /// Stable `store.*` failure code.
    pub code: &'static str,
    /// The plugin the failure is attributed to, if any.
    #[serde(default, with = "optional_plugin_ref_serde")]
    pub plugin: Option<PluginRef>,
    /// The generation being activated.
    pub generation: Option<GenerationId>,
    /// Failed activations so far.
    pub attempts: u8,
    /// Bounded human-readable detail.
    pub detail: String,
    /// Unix seconds of the failure.
    pub at_unix: u64,
    /// RFC 3339 timestamp for rendering.
    pub at: String,
}

impl<'de> Deserialize<'de> for FailureRecord {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            code: String,
            #[serde(default, with = "optional_plugin_ref_serde")]
            plugin: Option<PluginRef>,
            generation: Option<GenerationId>,
            attempts: u8,
            detail: String,
            at_unix: u64,
            at: String,
        }

        let repr = Repr::deserialize(deserializer)?;
        if repr.code.len() > MAX_DETAIL_BYTES {
            return Err(D::Error::custom("failure code is longer than 512 bytes"));
        }
        if repr.detail.len() > MAX_DETAIL_BYTES {
            return Err(D::Error::custom("failure detail is longer than 512 bytes"));
        }
        let code = intern_code(&repr.code)
            .ok_or_else(|| D::Error::custom("failure code intern table is full"))?;
        Ok(Self {
            code,
            plugin: repr.plugin,
            generation: repr.generation,
            attempts: repr.attempts,
            detail: repr.detail,
            at_unix: repr.at_unix,
            at: repr.at,
        })
    }
}

/// Upper bound on distinct interned failure codes.
///
/// The documented vocabulary is closed and small; the cap keeps a hostile
/// `boot.json` from growing the intern set without limit.
const MAX_INTERNED_CODES: usize = 4096;

/// Returns one process-wide `&'static str` per distinct `store.*` code.
///
/// Failure records and warnings both read a bounded code from durable JSON, so
/// they share one intern table. The code is capped at [`MAX_DETAIL_BYTES`] by
/// the caller before interning. Interning makes repeated reads share the same
/// allocation; the set itself is capped at [`MAX_INTERNED_CODES`] distinct
/// values.
pub(crate) fn intern_code(code: &str) -> Option<&'static str> {
    static INTERNED: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
    let mut interned = INTERNED
        .get_or_init(|| Mutex::new(BTreeSet::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = interned.get(code) {
        return Some(*existing);
    }
    if interned.len() >= MAX_INTERNED_CODES {
        return None;
    }
    let leaked: &'static str = Box::leak(code.to_owned().into_boxed_str());
    interned.insert(leaked);
    Some(leaked)
}

/// One recovery the store performed during boot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    /// What happened.
    pub kind: RecoveryKind,
    /// The generation involved, if any.
    pub generation: Option<GenerationId>,
    /// The plugin involved, if any.
    #[serde(default, with = "optional_plugin_ref_serde")]
    pub plugin: Option<PluginRef>,
    /// Bounded human-readable detail.
    pub detail: String,
}

/// The closed recovery vocabulary (`design/47 §5.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryKind {
    /// A trial was retried.
    TrialRetried,
    /// A trial expired and was abandoned.
    TrialExpired,
    /// The store fell back to the last good generation.
    FellBackToLastGood,
    /// A generation was structurally broken.
    BrokenGeneration,
    /// The last-good pointer was demoted.
    LastGoodDemoted,
    /// `boot.json` was corrupt.
    CorruptBootMarker,
    /// A pointer was reconciled with the marker.
    PointerReconciled,
    /// A quarantine was applied to the target set.
    QuarantineApplied,
    /// Staging litter was removed.
    StagingCleaned,
    /// An uncommitted `current` pointer was handled.
    UncommittedCurrent,
    /// Safe mode was reconfigured.
    SafeModeReconfigured,
    /// A tree was restored from its artifact.
    ArtifactFallback,
    /// A pending journal was completed.
    JournalCompleted,
    /// Litter was cleaned.
    LitterCleaned,
}

/// The report of a completed rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackReport {
    /// The generation rolled back from.
    pub from: GenerationId,
    /// The generation rolled back to.
    pub to: GenerationId,
    /// Whether `config.toml` changed.
    pub config_changed: bool,
    /// Plugins whose version went down.
    pub downgraded: Vec<DowngradedPlugin>,
    /// Whether the config and lock snapshots were restored.
    pub restored: bool,
}

/// A plugin downgraded by a rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DowngradedPlugin {
    /// Plugin id.
    #[serde(with = "plugin_id_serde")]
    pub id: PluginId,
    /// Version before the rollback.
    pub from_version: String,
    /// Version after the rollback.
    pub to_version: String,
}

/// The durable safe-mode latch stored in `boot.json` (`design/47 §5.1`).
#[allow(
    dead_code,
    reason = "`since_unix` is durable for diagnostics; M3 boot never reads it back"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SafeModeRecord {
    /// Why the latch was written.
    pub reason: SafeModeReason,
    /// Unix seconds when it was written.
    pub since_unix: u64,
    /// Who wrote it.
    pub source: SafeModeSource,
    /// The identity that failed, when the latch is sticky.
    pub failed_identity: Option<GenerationIdentity>,
    /// Failed activations that led here.
    pub attempts: u8,
}

/// Who wrote a [`SafeModeRecord`].
#[allow(
    dead_code,
    reason = "`Journal` is constructed by the Task 9 journal recovery"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SafeModeSource {
    /// Boot detected a crash loop or corrupt state.
    Automatic,
    /// A user action requested safe mode.
    Explicit,
    /// Journal recovery completed into safe mode.
    Journal,
}

/// The four hashes compared when a generation is reused (`design/47 §3.4`).
///
/// Task 3 consumes this form in `manifest.rs`; it must not be redefined.
#[allow(
    clippy::struct_field_names,
    reason = "`design/47 §3.4` names all four identity fields with a `hash` suffix"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerationIdentity {
    /// Semantic config hash.
    pub config_hash: Hash,
    /// Semantic lock hash.
    pub lock_hash: Hash,
    /// Target-set hash.
    pub target_set_hash: Hash,
    /// Quarantine hash.
    pub quarantine_hash: Hash,
}

/// Serde for [`PluginId`] as its string form.
pub(crate) mod plugin_id_serde {
    use fastform_api::PluginId;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S>(value: &PluginId, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(value.as_str())
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<PluginId, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        PluginId::new(&text).ok_or_else(|| D::Error::custom("invalid plugin id"))
    }
}

/// Serde for [`PrefixVersion`] as `major.minor.patch`.
pub(crate) mod prefix_version_serde {
    use fastform_api::PrefixVersion;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde's `with` contract passes the field by reference"
    )]
    pub(crate) fn serialize<S>(value: &PrefixVersion, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&format!("{}.{}.{}", value.major, value.minor, value.patch))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<PrefixVersion, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        let mut parts = text.split('.');
        let major = parts.next().and_then(parse_component);
        let minor = parts.next().and_then(parse_component);
        let patch = parts.next().and_then(parse_component);
        match (major, minor, patch, parts.next()) {
            (Some(major), Some(minor), Some(patch), None) => {
                Ok(PrefixVersion::new(major, minor, patch))
            }
            _ => Err(D::Error::custom("invalid prefix version")),
        }
    }

    /// Parses one canonical decimal component: digits only, no leading zero
    /// unless the component is exactly `"0"`.
    fn parse_component(text: &str) -> Option<u16> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if text.len() > 1 && text.starts_with('0') {
            return None;
        }
        text.parse().ok()
    }
}

/// Serde for [`PluginRef`] as `{ id, version }`.
pub(crate) mod plugin_ref_serde {
    use fastform_api::{PluginId, PluginRef, PrefixVersion};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{plugin_id_serde, prefix_version_serde};

    #[derive(Serialize, Deserialize)]
    pub(super) struct Repr {
        #[serde(with = "plugin_id_serde")]
        pub(super) id: PluginId,
        #[serde(with = "prefix_version_serde")]
        pub(super) version: PrefixVersion,
    }

    impl From<Repr> for PluginRef {
        fn from(repr: Repr) -> Self {
            Self {
                id: repr.id,
                version: repr.version,
            }
        }
    }

    pub(crate) fn serialize<S>(value: &PluginRef, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Repr {
            id: value.id.clone(),
            version: value.version,
        }
        .serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<PluginRef, D::Error>
    where
        D: Deserializer<'de>,
    {
        Repr::deserialize(deserializer).map(Into::into)
    }
}

/// Serde for an optional [`PluginRef`].
pub(crate) mod optional_plugin_ref_serde {
    use fastform_api::PluginRef;
    use serde::{Deserialize, Deserializer, Serializer};

    use super::plugin_ref_serde::{self, Repr};

    #[allow(
        clippy::ref_option,
        reason = "serde's `with` contract passes the field by reference"
    )]
    pub(crate) fn serialize<S>(value: &Option<PluginRef>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(plugin) => plugin_ref_serde::serialize(plugin, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Option<PluginRef>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::<Repr>::deserialize(deserializer)?.map(Into::into))
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;

    use fastform_api::{PluginId, PluginRef, PrefixVersion};
    use serde::Serialize;
    use serde::de::DeserializeOwned;

    use super::*;

    fn plugin_id(text: &str) -> PluginId {
        PluginId::new(text).expect("valid plugin id")
    }

    fn version() -> PrefixVersion {
        PrefixVersion::new(1, 2, 3)
    }

    fn plugin_ref(text: &str) -> PluginRef {
        PluginRef {
            id: plugin_id(text),
            version: version(),
        }
    }

    fn generation(value: u32) -> GenerationId {
        GenerationId::new(value).expect("valid generation")
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Wrapper<T> {
        value: T,
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct VersionWrapper {
        #[serde(with = "super::prefix_version_serde")]
        version: PrefixVersion,
    }

    fn json_roundtrip<T>(value: &T)
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        let text = serde_json::to_string(value).expect("serialize json");
        let back: T = serde_json::from_str(&text).expect("deserialize json");
        assert_eq!(&back, value);
    }

    fn toml_roundtrip<T>(value: &T)
    where
        T: Serialize + DeserializeOwned + PartialEq + Debug + Clone,
    {
        let wrapper = Wrapper {
            value: value.clone(),
        };
        let text = toml::to_string(&wrapper).expect("serialize toml");
        let back: Wrapper<T> = toml::from_str(&text).expect("deserialize toml");
        assert_eq!(&back.value, value);
    }

    fn safe_mode() -> SafeMode {
        SafeMode {
            reason: SafeModeReason::CrashLoop,
            failed_generation: Some(generation(7)),
            last_good: Some(generation(6)),
            disabled: vec![DisabledPlugin {
                id: plugin_id("com.example.brush"),
                version: version(),
                reason: DisabledReason::Quarantined,
            }],
            attempts: 2,
            available_actions: vec![
                AvailableAction {
                    action: SafeAction::RollbackLastGood,
                    available: true,
                    unavailable_reason: None,
                },
                AvailableAction {
                    action: SafeAction::DisableThirdParty,
                    available: false,
                    unavailable_reason: Some(ActionUnavailable::NoThirdParty),
                },
            ],
        }
    }

    fn activations() -> Vec<Activation> {
        vec![
            Activation::FirstRun,
            Activation::Normal {
                generation: generation(3),
            },
            Activation::Trial {
                generation: generation(3),
                attempt: 0,
                max_attempts: 2,
                token: TrialToken::default(),
            },
            Activation::Retry {
                generation: generation(3),
                attempt: 1,
                max_attempts: 2,
                token: RetryToken::default(),
            },
            Activation::SafeMode(safe_mode()),
        ]
    }

    #[test]
    fn activation_tokens_are_never_serialized() {
        let trial = Activation::Trial {
            generation: generation(7),
            attempt: 1,
            max_attempts: 2,
            token: TrialToken(42),
        };
        let text = serde_json::to_string(&trial).expect("serialize trial");
        assert!(!text.contains("token"), "{text}");

        let retry = Activation::Retry {
            generation: generation(7),
            attempt: 1,
            max_attempts: 2,
            token: RetryToken(9),
        };
        let text = serde_json::to_string(&retry).expect("serialize retry");
        assert!(!text.contains("token"), "{text}");

        let back: Activation = serde_json::from_str(&text).expect("deserialize retry");
        assert_eq!(
            back,
            Activation::Retry {
                generation: generation(7),
                attempt: 1,
                max_attempts: 2,
                token: RetryToken::default(),
            }
        );
    }

    #[test]
    fn token_mint_is_nonzero_unique_and_default_is_sentinel() {
        let first = TrialToken::mint();
        let second = TrialToken::mint();
        let retry = RetryToken::mint();

        assert_ne!(first.0, 0);
        assert_ne!(second.0, 0);
        assert_ne!(retry.0, 0);
        assert_ne!(first.0, second.0);
        assert_ne!(first.0, retry.0);
        assert_ne!(second.0, retry.0);
        assert_eq!(TrialToken::default().0, 0);
        assert_eq!(RetryToken::default().0, 0);
    }

    #[test]
    fn deserialized_activation_carries_the_sentinel_token() {
        let forged = r#"{"retry":{"generation":7,"attempt":1,"max_attempts":2,"token":123}}"#;
        let activation: Activation = serde_json::from_str(forged).expect("deserialize retry");
        match activation {
            Activation::Retry { token, .. } => assert_eq!(token.0, 0),
            other => panic!("unexpected activation: {other:?}"),
        }
    }

    #[test]
    fn prefix_version_serde_is_canonical() {
        let wrapper = VersionWrapper {
            version: PrefixVersion::new(0, 1, 2),
        };
        assert_eq!(
            serde_json::to_string(&wrapper).expect("serialize version"),
            r#"{"version":"0.1.2"}"#
        );

        let parse = |text: &str| {
            serde_json::from_str::<VersionWrapper>(&format!(r#"{{"version":"{text}"}}"#))
                .map(|parsed| parsed.version)
        };
        assert_eq!(parse("0.0.0").expect("zero"), PrefixVersion::new(0, 0, 0));
        assert_eq!(parse("1.2.3").expect("exact"), PrefixVersion::new(1, 2, 3));
        assert_eq!(
            parse("65535.65535.65535").expect("max"),
            PrefixVersion::new(65_535, 65_535, 65_535)
        );

        for text in [
            "01.2.3", "1.02.3", "1.2.03", "+1.2.3", "1.2", "1.2.3.4", "1.2.x", "",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn activation_json_roundtrip() {
        for value in activations() {
            json_roundtrip(&value);
        }
    }

    #[test]
    fn activation_toml_roundtrip() {
        for value in activations() {
            toml_roundtrip(&value);
        }
    }

    const RECOVERY_KINDS: [RecoveryKind; 14] = [
        RecoveryKind::TrialRetried,
        RecoveryKind::TrialExpired,
        RecoveryKind::FellBackToLastGood,
        RecoveryKind::BrokenGeneration,
        RecoveryKind::LastGoodDemoted,
        RecoveryKind::CorruptBootMarker,
        RecoveryKind::PointerReconciled,
        RecoveryKind::QuarantineApplied,
        RecoveryKind::StagingCleaned,
        RecoveryKind::UncommittedCurrent,
        RecoveryKind::SafeModeReconfigured,
        RecoveryKind::ArtifactFallback,
        RecoveryKind::JournalCompleted,
        RecoveryKind::LitterCleaned,
    ];

    const SKIP_REASONS: [SkipReason; 5] = [
        SkipReason::Unavailable,
        SkipReason::Quarantined,
        SkipReason::DependencyDisabled,
        SkipReason::Declarative,
        SkipReason::NotInBundle,
    ];

    const DISABLED_REASONS: [DisabledReason; 5] = [
        DisabledReason::NotBundled,
        DisabledReason::Quarantined,
        DisabledReason::ConfigInvalid,
        DisabledReason::NoArtifact,
        DisabledReason::DependencyDisabled,
    ];

    const QUARANTINE_REASONS: [QuarantineReason; 4] = [
        QuarantineReason::ActivationFailed,
        QuarantineReason::HealthFailed,
        QuarantineReason::UserSafeMode,
        QuarantineReason::Manual,
    ];

    const SAFE_ACTIONS: [SafeAction; 3] = [
        SafeAction::DisableThirdParty,
        SafeAction::RollbackLastGood,
        SafeAction::ExportDiagnostics,
    ];

    const ACTION_UNAVAILABLE: [ActionUnavailable; 4] = [
        ActionUnavailable::NoThirdParty,
        ActionUnavailable::NoLastGood,
        ActionUnavailable::NoGenerations,
        ActionUnavailable::DiagnosticsUnavailable,
    ];

    const SAFE_MODE_SOURCES: [SafeModeSource; 3] = [
        SafeModeSource::Automatic,
        SafeModeSource::Explicit,
        SafeModeSource::Journal,
    ];

    const SAFE_MODE_REASONS: [SafeModeReason; 12] = [
        SafeModeReason::Explicit,
        SafeModeReason::CrashLoop,
        SafeModeReason::CorruptBootMarker,
        SafeModeReason::CorruptConfig,
        SafeModeReason::ConfigInvalid,
        SafeModeReason::LockMissing,
        SafeModeReason::ArtifactUnavailable,
        SafeModeReason::NoUsableGeneration,
        SafeModeReason::CorruptJournal,
        SafeModeReason::CorruptQuarantine,
        SafeModeReason::QuarantineConflict,
        SafeModeReason::VersionTooNew,
    ];

    #[test]
    fn report_enums_roundtrip_json_and_toml() {
        for value in RECOVERY_KINDS {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in SKIP_REASONS {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in DISABLED_REASONS {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in QUARANTINE_REASONS {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in SAFE_ACTIONS {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in ACTION_UNAVAILABLE {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in SAFE_MODE_SOURCES {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
        for value in SAFE_MODE_REASONS {
            json_roundtrip(&value);
            toml_roundtrip(&value);
        }
    }

    #[test]
    fn failure_record_roundtrip() {
        let value = FailureRecord {
            code: "store.activation.health",
            plugin: Some(plugin_ref("com.example.brush")),
            generation: Some(generation(7)),
            attempts: 2,
            detail: String::from("health check failed"),
            at_unix: 1_790_000_000,
            at: String::from("2026-09-21T00:00:00Z"),
        };
        json_roundtrip(&value);
        toml_roundtrip(&value);
    }

    #[test]
    fn failure_record_rejects_oversized_code_and_detail() {
        let base = serde_json::json!({
            "code": "store.activation.health",
            "plugin": null,
            "generation": null,
            "attempts": 0,
            "detail": "",
            "at_unix": 0,
            "at": ""
        });
        let too_long = "x".repeat(MAX_DETAIL_BYTES + 1);

        let mut oversized_code = base.clone();
        oversized_code["code"] = serde_json::Value::String(too_long.clone());
        assert!(serde_json::from_value::<FailureRecord>(oversized_code).is_err());

        let mut oversized_detail = base;
        oversized_detail["detail"] = serde_json::Value::String(too_long);
        assert!(serde_json::from_value::<FailureRecord>(oversized_detail).is_err());
    }

    #[test]
    fn failure_code_is_interned_across_records() {
        let record = serde_json::json!({
            "code": "store.activation.health",
            "plugin": null,
            "generation": null,
            "attempts": 0,
            "detail": "",
            "at_unix": 0,
            "at": ""
        });
        let first: FailureRecord = serde_json::from_value(record.clone()).expect("first record");
        let second: FailureRecord = serde_json::from_value(record).expect("second record");

        assert_eq!(first.code, second.code);
        assert_eq!(first.code.as_ptr(), second.code.as_ptr());
    }

    #[test]
    fn recovery_roundtrip() {
        let value = Recovery {
            kind: RecoveryKind::FellBackToLastGood,
            generation: Some(generation(6)),
            plugin: None,
            detail: String::from("fallback"),
        };
        json_roundtrip(&value);
        toml_roundtrip(&value);
    }

    #[test]
    fn skipped_and_disabled_plugins_roundtrip() {
        let skipped = SkippedPlugin {
            plugin: plugin_ref("com.example.brush"),
            reason: SkipReason::Quarantined,
        };
        json_roundtrip(&skipped);

        let disabled = DisabledPlugin {
            id: plugin_id("com.example.brush"),
            version: version(),
            reason: DisabledReason::NotBundled,
        };
        json_roundtrip(&disabled);
    }

    #[test]
    fn quarantine_entry_roundtrip() {
        let value = QuarantineEntry {
            id: plugin_id("com.example.brush"),
            version: version(),
            reason: QuarantineReason::HealthFailed,
            first_seen_at_unix: 1_790_000_000,
            failures: 3,
        };
        json_roundtrip(&value);
        toml_roundtrip(&value);
    }

    #[test]
    fn safe_mode_roundtrip() {
        let value = safe_mode();
        json_roundtrip(&value);
        toml_roundtrip(&value);
    }

    #[test]
    fn rollback_report_roundtrip() {
        let value = RollbackReport {
            from: generation(7),
            to: generation(6),
            config_changed: true,
            downgraded: vec![DowngradedPlugin {
                id: plugin_id("com.example.brush"),
                from_version: String::from("1.3.0"),
                to_version: String::from("1.2.0"),
            }],
            restored: true,
        };
        json_roundtrip(&value);
        toml_roundtrip(&value);
    }

    #[test]
    fn safe_mode_record_roundtrip() {
        let value = SafeModeRecord {
            reason: SafeModeReason::CrashLoop,
            since_unix: 1_790_000_000,
            source: SafeModeSource::Automatic,
            failed_identity: Some(GenerationIdentity {
                config_hash: Hash::from_bytes([1; 32]),
                lock_hash: Hash::from_bytes([2; 32]),
                target_set_hash: Hash::from_bytes([3; 32]),
                quarantine_hash: Hash::from_bytes([4; 32]),
            }),
            attempts: 2,
        };
        json_roundtrip(&value);
    }
}
