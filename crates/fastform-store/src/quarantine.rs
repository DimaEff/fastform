//! The durable quarantine decision and its application to a target set
//! (`design/47 §9.8`).
//!
//! `quarantine.json` is the user's decision, not a cache: a corrupt or
//! unreadable file is not "empty", it fails closed. [`read`] distinguishes a
//! missing file from a corrupt one; the caller turns the latter into
//! `SafeMode(CorruptQuarantine)` and a synthetic set that quarantines every
//! non-bundled plugin.
//!
//! [`apply`] runs before `target_set_hash` is computed, so a quarantined
//! plugin changes the generation identity. A quarantined plugin is disabled;
//! plugins with a required dependency on a disabled plugin are disabled too.
//! A *required* plugin that becomes disabled is a conflict, not a silent
//! omission (`design/47 §4.2` steps 6a2 and 7.1).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use fastform_api::PrefixVersion;

use crate::atomic::write_atomic_collecting;
use crate::error::{StoreError, StoreWarning};
use crate::limits::{MAX_PLUGINS, MAX_STATE_FILE_BYTES};
use crate::manifest::GenerationPlugin;
use crate::report::{
    DisabledPlugin, DisabledReason, QuarantineEntry, QuarantineReason, SkipReason, SkippedPlugin,
};

/// File name of the durable quarantine decision.
pub(crate) const QUARANTINE_FILE: &str = "quarantine.json";

/// Reads `quarantine.json`.
///
/// A missing file is an empty set. A symlink, a non-file, an oversized or
/// malformed file and a duplicate `(id, version)` are all
/// [`StoreError::CorruptState`] with `file = "quarantine.json"`: the caller
/// must fail closed rather than treat the decision as empty.
///
/// # Errors
///
/// [`StoreError::CorruptState`] for the fail-closed cases and
/// [`StoreError::Io`] when the file cannot be read.
pub(crate) fn read(state: &Path) -> Result<Vec<QuarantineEntry>, StoreError> {
    let path = state.join(QUARANTINE_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            if metadata.len() > MAX_STATE_FILE_BYTES {
                return Err(corrupt());
            }
            let bytes = fs::read(&path).map_err(|source| io_error(&path, source))?;
            let entries: Vec<QuarantineEntry> =
                serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
            if entries.len() > MAX_PLUGINS {
                return Err(corrupt());
            }
            let mut seen = BTreeSet::new();
            for entry in &entries {
                let key = (entry.id.as_str().to_owned(), version_text(entry.version));
                if !seen.insert(key) {
                    return Err(corrupt());
                }
            }
            Ok(entries)
        }
        Ok(_) => Err(corrupt()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(io_error(&path, source)),
    }
}

/// Writes `quarantine.json` durably, returning directory-fsync warnings.
///
/// The set is bounded like [`read`]; serialization cannot fail for the concrete
/// entry type.
///
/// # Errors
///
/// [`StoreError::LimitExceeded`] above [`MAX_PLUGINS`] and [`StoreError::Io`]
/// when the file cannot be replaced.
pub(crate) fn write(
    state: &Path,
    entries: &[QuarantineEntry],
) -> Result<Vec<StoreWarning>, StoreError> {
    if entries.len() > MAX_PLUGINS {
        return Err(StoreError::LimitExceeded {
            limit: "quarantine",
        });
    }
    let bytes = serde_json::to_vec(entries).map_err(|_| StoreError::Invariant {
        check: "quarantine_serialize",
    })?;
    write_atomic_collecting(&state.join(QUARANTINE_FILE), &bytes)
}

/// Adds `entry` unless an `(id, version)` record already exists.
///
/// Auto-quarantine is a union: existing user decisions are never overwritten
/// (`design/47 §4.4` step 5a).
#[must_use]
pub(crate) fn with_entry(
    mut entries: Vec<QuarantineEntry>,
    entry: QuarantineEntry,
) -> Vec<QuarantineEntry> {
    let exists = entries
        .iter()
        .any(|existing| existing.id == entry.id && existing.version == entry.version);
    if !exists {
        entries.push(entry);
    }
    entries
}

/// Unions `additions` into `base`, keeping every existing `(id, version)`.
///
/// `disable_third_party` uses this so a manual builtin decision is never
/// dropped and the action remains idempotent (`design/47 §5.3`, §9.8).
#[must_use]
pub(crate) fn union(
    mut base: Vec<QuarantineEntry>,
    additions: Vec<QuarantineEntry>,
) -> Vec<QuarantineEntry> {
    for entry in additions {
        base = with_entry(base, entry);
    }
    base
}

/// Removes exactly the `(id, version)` record from `entries`.
///
/// `release` is an exact decision: another version of the same plugin stays
/// quarantined (`design/47 §9.8`).
#[must_use]
pub(crate) fn without(
    entries: Vec<QuarantineEntry>,
    id: &fastform_api::PluginId,
    version: PrefixVersion,
) -> Vec<QuarantineEntry> {
    entries
        .into_iter()
        .filter(|entry| !(entry.id == *id && entry.version == version))
        .collect()
}

/// Builds the fail-closed set: every non-bundled plugin of `plugins` quarantined.
///
/// `now` stamps the synthetic entries; the resulting hash is the identity of
/// the state that is actually applied (`design/47 §9.8`).
#[must_use]
pub(crate) fn fail_closed(plugins: &[GenerationPlugin], now: u64) -> Vec<QuarantineEntry> {
    plugins
        .iter()
        .filter(|plugin| !plugin.bundled())
        .map(|plugin| QuarantineEntry {
            id: plugin.id.clone(),
            version: plugin.version,
            reason: QuarantineReason::UserSafeMode,
            first_seen_at_unix: now,
            failures: 0,
        })
        .collect()
}

/// A target set after the current quarantine decision is applied.
#[derive(Clone, Debug)]
pub(crate) struct Effective {
    /// Plugins in input order with quarantine-driven `enabled` changes.
    pub(crate) plugins: Vec<GenerationPlugin>,
    /// Plugins excluded from this activation.
    pub(crate) skipped: Vec<SkippedPlugin>,
    /// Disabled plugins for a safe-mode report.
    pub(crate) disabled: Vec<DisabledPlugin>,
    /// True when a required plugin was disabled by the decision.
    pub(crate) conflict: bool,
}

/// Applies `entries` to `plugins` before `target_set_hash`.
///
/// Dependencies precede dependents in a validated [`crate::TargetSet`], so a
/// single forward pass propagates `DependencyDisabled` correctly.
#[must_use]
pub(crate) fn apply(plugins: &[GenerationPlugin], entries: &[QuarantineEntry]) -> Effective {
    let quarantined: BTreeMap<(String, String), &QuarantineEntry> = entries
        .iter()
        .map(|entry| {
            (
                (entry.id.as_str().to_owned(), version_text(entry.version)),
                entry,
            )
        })
        .collect();

    let mut effective = Effective {
        plugins: plugins.to_vec(),
        skipped: Vec::new(),
        disabled: Vec::new(),
        conflict: false,
    };
    let mut disabled: BTreeSet<String> = BTreeSet::new();

    for plugin in &mut effective.plugins {
        let key = (plugin.id.as_str().to_owned(), version_text(plugin.version));
        if quarantined.contains_key(&key) {
            if plugin.enabled && plugin.required {
                effective.conflict = true;
            }
            let was_enabled = plugin.enabled;
            plugin.enabled = false;
            disabled.insert(plugin.id.as_str().to_owned());
            effective.disabled.push(DisabledPlugin {
                id: plugin.id.clone(),
                version: plugin.version,
                reason: DisabledReason::Quarantined,
            });
            if was_enabled {
                effective.skipped.push(SkippedPlugin {
                    plugin: plugin_ref(plugin),
                    reason: SkipReason::Quarantined,
                });
            }
        }
    }

    for plugin in &mut effective.plugins {
        if !plugin.enabled {
            continue;
        }
        let dependency_disabled = plugin
            .dependencies
            .iter()
            .any(|dependency| disabled.contains(dependency.id.as_str()));
        if dependency_disabled {
            if plugin.required {
                effective.conflict = true;
            }
            plugin.enabled = false;
            disabled.insert(plugin.id.as_str().to_owned());
            effective.disabled.push(DisabledPlugin {
                id: plugin.id.clone(),
                version: plugin.version,
                reason: DisabledReason::DependencyDisabled,
            });
            effective.skipped.push(SkippedPlugin {
                plugin: plugin_ref(plugin),
                reason: SkipReason::DependencyDisabled,
            });
        }
    }

    effective
}

fn plugin_ref(plugin: &GenerationPlugin) -> fastform_api::PluginRef {
    fastform_api::PluginRef {
        id: plugin.id.clone(),
        version: plugin.version,
    }
}

fn version_text(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

fn corrupt() -> StoreError {
    StoreError::CorruptState {
        file: "quarantine.json",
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

    use fastform_api::{PluginId, PrefixVersion};
    use tempfile::tempdir;

    use super::{apply, fail_closed, read};
    use crate::manifest::{GenerationPlugin, SourceClass};
    use crate::report::{QuarantineEntry, QuarantineReason};
    use crate::{Hash, StoreError};

    fn id(text: &str) -> PluginId {
        PluginId::new(text).expect("plugin id")
    }

    fn plugin(
        text: &str,
        source: SourceClass,
        required: bool,
        dependencies: &[&str],
    ) -> GenerationPlugin {
        GenerationPlugin {
            id: id(text),
            version: PrefixVersion::new(1, 0, 0),
            source,
            tier_label: String::from("local"),
            required,
            enabled: true,
            api_level: 1,
            artifact_hash: Hash::from_bytes([1; 32]),
            tree_hash: Hash::from_bytes([2; 32]),
            interfaces: Vec::new(),
            capabilities: Vec::new(),
            dependencies: dependencies
                .iter()
                .map(|text| fastform_api::PluginRef {
                    id: id(text),
                    version: PrefixVersion::new(1, 0, 0),
                })
                .collect(),
            optional_dependencies: Vec::new(),
            settings_hash: Hash::from_bytes([3; 32]),
        }
    }

    fn entry(text: &str) -> QuarantineEntry {
        QuarantineEntry {
            id: id(text),
            version: PrefixVersion::new(1, 0, 0),
            reason: QuarantineReason::Manual,
            first_seen_at_unix: 0,
            failures: 0,
        }
    }

    #[test]
    fn missing_file_is_an_empty_set() {
        let dir = tempdir().expect("tempdir");
        assert_eq!(read(dir.path()).expect("read"), Vec::new());
    }

    #[test]
    fn duplicate_records_are_corrupt() {
        let dir = tempdir().expect("tempdir");
        let bytes = serde_json::to_vec(&[entry("com.example.a"), entry("com.example.a")])
            .expect("serialize");
        fs::write(dir.path().join("quarantine.json"), bytes).expect("write");

        assert_eq!(
            read(dir.path()),
            Err(StoreError::CorruptState {
                file: "quarantine.json"
            })
        );
    }

    #[test]
    fn malformed_and_symlinked_files_are_corrupt() {
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("quarantine.json"), b"not json").expect("write");
        assert!(matches!(
            read(dir.path()),
            Err(StoreError::CorruptState { .. })
        ));
    }

    #[test]
    fn fail_closed_covers_only_non_bundled_plugins() {
        let plugins = [
            plugin("com.example.builtin", SourceClass::Builtin, true, &[]),
            plugin("com.example.file", SourceClass::File, false, &[]),
        ];
        let entries = fail_closed(&plugins, 7);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id.as_str(), "com.example.file");
        assert_eq!(entries[0].first_seen_at_unix, 7);
    }

    #[test]
    fn quarantine_disables_a_dependent_with_a_required_edge() {
        let plugins = [
            plugin("com.example.a", SourceClass::File, false, &[]),
            plugin(
                "com.example.b",
                SourceClass::File,
                false,
                &["com.example.a"],
            ),
        ];
        let effective = apply(&plugins, &[entry("com.example.a")]);

        assert!(!effective.plugins[0].enabled);
        assert!(!effective.plugins[1].enabled);
        assert!(!effective.conflict);
        assert!(
            effective
                .skipped
                .iter()
                .any(|skipped| { skipped.reason == crate::report::SkipReason::DependencyDisabled })
        );
    }

    #[test]
    fn required_quarantined_plugin_is_a_conflict() {
        let plugins = [plugin("com.example.a", SourceClass::File, true, &[])];
        let effective = apply(&plugins, &[entry("com.example.a")]);

        assert!(effective.conflict);
    }

    #[test]
    fn already_disabled_quarantined_plugin_is_not_a_conflict() {
        let mut plugin = plugin("com.example.a", SourceClass::File, true, &[]);
        plugin.enabled = false;
        let effective = apply(&[plugin], &[entry("com.example.a")]);

        assert!(!effective.conflict);
    }
}
