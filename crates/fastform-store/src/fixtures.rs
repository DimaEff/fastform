//! Deterministic worlds for the crash harness (`design/47 §10.2`).
//!
//! Available under `cfg(any(test, feature = "crash-harness"))`: the seed
//! installs the bundled descriptor and one signed community plugin, writes a
//! baseline generation with byte-fixed snapshots, and prepares the state a
//! given operation needs. No private key is needed: the fixture public key is
//! copied into the TOFU trust store and `plugin.tar.zst`/`plugin.minisig` are
//! committed bytes.
//!
//! The parent process and the crash binary both rebuild the same
//! [`GenerationSpec`] from these pure functions, so a recovery boot sees
//! exactly the host resolution the crashed child had.

use std::fs;
use std::path::{Path, PathBuf};

use fastform_api::{PluginId, PluginRef, PrefixVersion};

use crate::boot::{BootMarker, Trial};
use crate::bundle::{BundleEntry, BundleInventory};
use crate::hash::{Hash, bytes_hash, quarantine_hash, target_set_hash};
use crate::id::{GenerationId, ProfileName};
use crate::manifest::{
    GenerationManifest, GenerationPlugin, GenerationSpec, LockSnapshot, ManifestPlugin, Reason,
    SourceClass, TargetSet, TrialCause,
};
use crate::quarantine;
use crate::report::{QuarantineEntry, QuarantineReason, SafeModeRecord, SafeModeSource};
use crate::store::{OpenOptions, Store};
use crate::{StoreError, error::SafeModeReason, pointer};

/// Trust-store name of the fixture signing key.
const DEV_KEY_ID: &str = "4d7c4eb09dc066f2747be1d3faaf1a8d";
/// Canonical tree hash of the signed demo plugin.
const PLUGIN_TREE_HASH: &str = "59455c2f689143545809d06b479a85eb30e4263c8d24625a072eab0b9fede2f8";
/// Content address of the signed demo plugin.
const PLUGIN_ARTIFACT_HASH: &str =
    "804492da8e9af8624c59c9225664cba16f2b09e3a9044c2da93eccaca11d4277";
/// Canonical tree hash of the bundled descriptor.
const DESCRIPTOR_TREE_HASH: &str =
    "6de1899089b8023543b741092350c2ed0bd947e450a24e1ec753568e2d7d6220";
/// Content address of the bundled descriptor.
const DESCRIPTOR_ARTIFACT_HASH: &str =
    "77f9ff5db5f61da46ea26ec47ff8c5c2f005801c884b800e1ed1efedbf030da5";
/// Fixed Unix time for the synthetic state.
const NOW: u64 = 1_790_000_000;

/// Live config bytes of the baseline profile.
pub const OLD_CONFIG: &[u8] = b"[general]\n";
/// Live lock bytes of the baseline profile.
pub const OLD_LOCK: &[u8] = b"[lock]\n";
/// The "new configuration" keeps the same durable snapshot bytes.
///
/// A recovery boot compares the live snapshots byte-for-byte with the trial's
/// generation (`design/47 §4.2` step 6b). Keeping the bytes identical lets the
/// harness model a semantic re-resolution (a lock-derived target change) and
/// still exercise the trial path while the pre-change host input (`old_spec`)
/// remains the on-disk resolution.
pub(crate) const NEW_CONFIG: &[u8] = OLD_CONFIG;
/// See [`NEW_CONFIG`].
pub(crate) const NEW_LOCK: &[u8] = OLD_LOCK;
/// Snapshot bytes of the third generation, used by GC.
pub(crate) const THIRD_CONFIG: &[u8] = OLD_CONFIG;
/// See [`THIRD_CONFIG`].
pub(crate) const THIRD_LOCK: &[u8] = OLD_LOCK;

/// The seeded state a crash operation starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Generation 1 is `current` and `last-good`; live profile is the old one.
    Default,
    /// Trial of generation 2 with `current = 1`, as point 11's re-run needs.
    TrialOne,
    /// Generation 2 is `current`, generation 1 is `last-good`.
    Rollback,
    /// Generation 2 is under trial and the live profile is the old one.
    Quarantine,
    /// Generation 2 is under trial, with a sticky safe-mode latch.
    Release,
    /// Generation 2 is under trial; the live profile is the old one.
    Disable,
    /// Three generations; the middle one is unreachable.
    Gc,
}

/// The bundled descriptor id.
fn descriptor_id() -> PluginId {
    PluginId::new("com.fastform.descriptor").expect("valid fixture id")
}

/// The signed demo plugin id.
fn demo_id() -> PluginId {
    PluginId::new("com.example.demo").expect("valid fixture id")
}

/// Version of the fixture descriptor.
fn descriptor_version() -> PrefixVersion {
    PrefixVersion::new(0, 1, 0)
}

fn fixture_hash(text: &str) -> Hash {
    format!("blake3:{text}")
        .parse()
        .expect("valid fixture hash")
}

fn hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}

fn generation(value: u32) -> GenerationId {
    GenerationId::new(value).expect("valid generation")
}

/// The host bundle inventory: the pinned descriptor only.
#[must_use]
pub fn bundle() -> BundleInventory {
    BundleInventory::new([(
        descriptor_id(),
        BundleEntry {
            version: descriptor_version(),
            api_level: 1,
            tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
            artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        },
    )])
}

/// The bundled descriptor plugin as a generation member.
#[must_use]
pub fn descriptor_plugin() -> GenerationPlugin {
    GenerationPlugin {
        id: descriptor_id(),
        version: descriptor_version(),
        source: SourceClass::Builtin,
        tier_label: String::from("core"),
        required: true,
        enabled: true,
        api_level: 1,
        artifact_hash: fixture_hash(DESCRIPTOR_ARTIFACT_HASH),
        tree_hash: fixture_hash(DESCRIPTOR_TREE_HASH),
        interfaces: Vec::new(),
        capabilities: vec![
            String::from("permissions.filesystem=none"),
            String::from("storage.own"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0x45),
    }
}

/// The signed demo plugin as a generation member.
///
/// It is deliberately optional: the disable action quarantines every
/// non-bundled plugin, and a required plugin would turn that legal action into
/// a `QuarantineConflict` on the recovery boot.
#[must_use]
pub fn demo_plugin() -> GenerationPlugin {
    GenerationPlugin {
        id: demo_id(),
        version: PrefixVersion::new(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required: false,
        enabled: true,
        api_level: 1,
        artifact_hash: fixture_hash(PLUGIN_ARTIFACT_HASH),
        tree_hash: fixture_hash(PLUGIN_TREE_HASH),
        interfaces: Vec::new(),
        capabilities: vec![
            String::from("permissions.filesystem=none"),
            String::from("storage.own"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(0x44),
    }
}

fn plugins() -> Vec<GenerationPlugin> {
    vec![descriptor_plugin(), demo_plugin()]
}

fn spec_with_hashes(
    config: &[u8],
    lock: &[u8],
    config_hash: Hash,
    lock_hash: Hash,
) -> GenerationSpec {
    GenerationSpec {
        host_api: 1,
        config_hash,
        lock_hash,
        reason: Reason::Boot,
        target: TargetSet::new(plugins()).expect("valid target set"),
        snapshot: LockSnapshot {
            config_toml: config.to_vec(),
            lock_toml: lock.to_vec(),
        },
    }
}

/// Host resolution of the baseline `config.toml`.
#[must_use]
pub fn old_spec() -> GenerationSpec {
    spec_with_hashes(
        OLD_CONFIG,
        OLD_LOCK,
        bytes_hash(OLD_CONFIG),
        bytes_hash(OLD_LOCK),
    )
}

/// Host resolution after a semantic re-resolution with the same snapshot
/// bytes.
#[must_use]
pub fn new_spec() -> GenerationSpec {
    spec_with_hashes(
        NEW_CONFIG,
        NEW_LOCK,
        bytes_hash(b"fastform-crash:new-config"),
        bytes_hash(b"fastform-crash:new-lock"),
    )
}

/// Host resolution of the third configuration, used by GC.
#[must_use]
pub fn third_spec() -> GenerationSpec {
    spec_with_hashes(
        THIRD_CONFIG,
        THIRD_LOCK,
        bytes_hash(b"fastform-crash:third-config"),
        bytes_hash(b"fastform-crash:third-lock"),
    )
}

/// The community plugin released by the release scenario.
#[must_use]
pub fn release_target() -> PluginRef {
    plugin_ref("com.example.alpha", 1, 0, 0)
}

/// The community plugin quarantined by the quarantine scenario.
#[must_use]
pub fn quarantine_target() -> PluginRef {
    plugin_ref("com.example.delta", 1, 0, 0)
}

/// Two other quarantined plugins that a single release must leave in place.
#[must_use]
pub fn retained_quarantine() -> Vec<PluginRef> {
    vec![
        plugin_ref("com.example.beta", 1, 0, 0),
        plugin_ref("com.example.gamma", 2, 1, 0),
    ]
}

fn plugin_ref(id: &str, major: u16, minor: u16, patch: u16) -> PluginRef {
    PluginRef {
        id: PluginId::new(id).expect("valid fixture plugin id"),
        version: PrefixVersion::new(major, minor, patch),
    }
}

fn quarantine_entry(plugin: &PluginRef) -> QuarantineEntry {
    QuarantineEntry {
        id: plugin.id.clone(),
        version: plugin.version,
        reason: QuarantineReason::Manual,
        first_seen_at_unix: NOW,
        failures: 0,
    }
}

/// The baseline quarantine set: three community records, none in the target.
#[must_use]
pub fn base_quarantine() -> Vec<QuarantineEntry> {
    let mut entries = vec![quarantine_entry(&release_target())];
    entries.extend(retained_quarantine().iter().map(quarantine_entry));
    entries
}

/// Re-resolves the host input for the durable `current` generation.
///
/// The snapshot bytes of all three fixture profiles are identical, so the
/// semantic `config_hash` recorded in the generation manifest is what tells a
/// recovery host which resolution produced it.
///
/// # Errors
///
/// [`StoreError::Io`] when the pointer or the generation cannot be read.
pub fn recovery_spec(store: &Store) -> Result<GenerationSpec, StoreError> {
    let id = match store.current()? {
        Some(id) => Some(id),
        None => store.last_good()?,
    };
    if let Some(id) = id
        && let Ok(manifest) = store.load_generation(id)
    {
        if manifest.config_hash == new_spec().config_hash {
            return Ok(new_spec());
        }
        if manifest.config_hash == third_spec().config_hash {
            return Ok(third_spec());
        }
    }
    Ok(old_spec())
}

/// Builds the whole deterministic world at `root`.
///
/// # Errors
///
/// Propagates [`StoreError`] from layout creation, installation or a state
/// write.
#[allow(
    clippy::missing_panics_doc,
    clippy::too_many_lines,
    reason = "the seed is one linear scenario table; `default` is a valid literal profile"
)]
pub fn seed(root: &Path, scenario: Scenario) -> Result<(), StoreError> {
    let mut store = Store::open(
        root,
        ProfileName::new("default").expect("valid profile"),
        bundle(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )?;
    seed_trust(&store)?;
    install(&mut store, "descriptor.tar.zst", SourceClass::Builtin)?;
    install(&mut store, "plugin.tar.zst", SourceClass::File)?;

    let base = base_quarantine();
    // A generation records the quarantine identity it was built under. The
    // rollback scenario removes the demo plugin from quarantine, and the
    // release scenario removes `alpha`; record the *post-action* set so the
    // boot after `commit` is the same generation, not a fresh one
    // (`design/47 §10.4.7`).
    let demo_entry = quarantine_entry(&demo_ref());
    let (entries, manifest_quarantine) = match scenario {
        Scenario::Rollback => {
            let mut actual = base.clone();
            actual.push(demo_entry);
            (actual, quarantine_hash(&base))
        }
        Scenario::Release => {
            let released = release_target();
            let after = quarantine::without(base.clone(), &released.id, released.version);
            (base, quarantine_hash(&after))
        }
        _ => {
            let hash = quarantine_hash(&base);
            (base, hash)
        }
    };
    quarantine::write(&store.state_dir(), &entries)?;

    write_generation(
        &store,
        generation(1),
        None,
        &old_spec(),
        manifest_quarantine,
    )?;
    match scenario {
        Scenario::Default => {}
        Scenario::TrialOne => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &new_spec(),
                manifest_quarantine,
            )?;
            write_live(&store, &new_spec())?;
            write_trial_marker(&store, 1, Some((2, 0)))?;
        }
        Scenario::Rollback => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &new_spec(),
                manifest_quarantine,
            )?;
            write_live(&store, &new_spec())?;
            write_marker(&store, &marker(1, None, None))?;
        }
        Scenario::Quarantine | Scenario::Disable => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &new_spec(),
                manifest_quarantine,
            )?;
            write_live(&store, &old_spec())?;
            write_trial_marker(&store, 1, Some((2, 0)))?;
        }
        Scenario::Release => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &new_spec(),
                manifest_quarantine,
            )?;
            write_live(&store, &new_spec())?;
            let latch = SafeModeRecord {
                reason: SafeModeReason::CrashLoop,
                since_unix: NOW,
                source: SafeModeSource::Automatic,
                failed_identity: None,
                attempts: 2,
            };
            write_marker(&store, &marker(1, Some((2, 0)), Some(latch)))?;
        }
        Scenario::Gc => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &new_spec(),
                manifest_quarantine,
            )?;
            write_generation(
                &store,
                generation(3),
                Some(2),
                &third_spec(),
                manifest_quarantine,
            )?;
            write_live(&store, &old_spec())?;
            write_marker(&store, &marker(1, None, None))?;
        }
    }

    if scenario == Scenario::Default {
        write_live(&store, &old_spec())?;
        write_marker(&store, &marker(1, None, None))?;
    }

    pointer::write_pointer(
        &store.profile_dir().join(pointer::CURRENT),
        match scenario {
            Scenario::Rollback | Scenario::Quarantine | Scenario::Release | Scenario::Disable => {
                generation(2)
            }
            _ => generation(1),
        },
    )?;
    pointer::write_pointer(&store.profile_dir().join(pointer::LAST_GOOD), generation(1))?;
    Ok(())
}

fn install(store: &mut Store, name: &str, source: SourceClass) -> Result<(), StoreError> {
    let path = fixture(name);
    store
        .install_artifact(crate::install::ArtifactInput {
            path: &path,
            source,
        })
        .map(|_artifact| ())
}

/// Makes the committed public key trusted for the signed demo plugin.
fn seed_trust(store: &Store) -> Result<(), StoreError> {
    let keys = store.trust_keys_dir();
    fs::create_dir_all(&keys).map_err(|source| StoreError::Io {
        path: keys.clone(),
        source,
    })?;
    let target = keys.join(format!("{DEV_KEY_ID}.pub"));
    fs::copy(fixture("dev.pub"), &target).map_err(|source| StoreError::Io {
        path: target,
        source,
    })?;
    Ok(())
}

/// Absolute path of the signed demo artifact.
#[must_use]
pub fn community_artifact() -> PathBuf {
    fixture("plugin.tar.zst")
}

/// Absolute path of the bundled descriptor artifact.
#[must_use]
pub fn descriptor_artifact() -> PathBuf {
    fixture("descriptor.tar.zst")
}

/// The signed demo plugin's `(id, version)`.
#[must_use]
pub fn demo_ref() -> PluginRef {
    PluginRef {
        id: demo_id(),
        version: PrefixVersion::new(1, 0, 0),
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn write_generation(
    store: &Store,
    id: GenerationId,
    parent: Option<u32>,
    spec: &GenerationSpec,
    manifest_quarantine: Hash,
) -> Result<(), StoreError> {
    let dir = store.profile_dir().join("generations").join(id.to_string());
    fs::create_dir_all(&dir).map_err(|source| StoreError::Io {
        path: dir.clone(),
        source,
    })?;
    let plugins = spec.target.plugins();
    let manifest = GenerationManifest {
        gen_version: crate::STORE_GEN_VERSION,
        r#gen: id,
        parent_gen: parent.map(generation),
        created_at: String::from("2026-12-13T00:00:00Z"),
        host_api: spec.host_api,
        config_hash: spec.config_hash,
        lock_hash: spec.lock_hash,
        config_bytes_hash: bytes_hash(&spec.snapshot.config_toml),
        lock_bytes_hash: bytes_hash(&spec.snapshot.lock_toml),
        quarantine_hash: manifest_quarantine,
        target_set_hash: target_set_hash(plugins),
        reason: Reason::Boot,
        plugins: plugins
            .iter()
            .map(|plugin| {
                let mut persisted = ManifestPlugin::from(plugin);
                if !plugin.bundled() {
                    persisted.signature_key_id = Some(String::from(DEV_KEY_ID));
                    persisted.signature_hash = Some(hash(0x99));
                }
                persisted
            })
            .collect(),
    };
    write_file(&dir.join("generation.toml"), manifest.to_toml()?.as_bytes())?;
    write_file(&dir.join("config.toml"), &spec.snapshot.config_toml)?;
    write_file(&dir.join("lock.toml"), &spec.snapshot.lock_toml)
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    fs::write(path, bytes).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn write_live(store: &Store, spec: &GenerationSpec) -> Result<(), StoreError> {
    write_file(
        &store.profile_dir().join("config.toml"),
        &spec.snapshot.config_toml,
    )?;
    write_file(
        &store.profile_dir().join("lock.toml"),
        &spec.snapshot.lock_toml,
    )
}

fn marker(
    last_good: u32,
    trial: Option<(u32, u8)>,
    safe_mode: Option<SafeModeRecord>,
) -> BootMarker {
    BootMarker {
        boot_version: crate::STORE_BOOT_VERSION,
        trial: trial.map(|(target, attempt)| Trial {
            target_gen: generation(target),
            attempt,
            max_attempts: crate::MAX_ATTEMPTS,
            started_at_unix: NOW,
            cause: TrialCause::Boot,
            boot_nonce: 1,
        }),
        last_good: Some(generation(last_good)),
        safe_mode,
        last_failure: None,
    }
}

fn write_marker(store: &Store, marker: &BootMarker) -> Result<(), StoreError> {
    // The store's own durable writer keeps the seeded schema byte-identical to
    // what a production boot writes.
    crate::boot::write_marker(store, marker)
}

fn write_trial_marker(
    store: &Store,
    last_good: u32,
    trial: Option<(u32, u8)>,
) -> Result<(), StoreError> {
    write_marker(store, &marker(last_good, trial, None))
}
