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

/// The three fabricated community plugins installed by the seed.
const COMMUNITY: [(&str, (u16, u16, u16)); 3] = [
    ("com.example.alpha", (1, 0, 0)),
    ("com.example.beta", (1, 0, 0)),
    ("com.example.gamma", (2, 1, 0)),
];

/// Fixture component payload shared by the fabricated archives.
const CRASH_COMPONENT: &[u8] = b"fastform-crash-component-v1";
/// A syntactically valid minisign public key; `AcceptAll` never decodes it.
const FIXTURE_PUBLIC_KEY: &str = "RWQ13st7ZpTznYbwmdpIq/txh3ac71IfCpjBEWhAqsoYX4TfP6j3vCjA";

/// The host resolutions and installed target set a seed established.
#[derive(Clone, Debug)]
pub struct Seed {
    /// Baseline resolution (identical snapshot bytes, baseline semantics).
    pub old: GenerationSpec,
    /// Semantic re-resolution with the same snapshot bytes.
    pub new: GenerationSpec,
    /// Third resolution used by GC.
    pub third: GenerationSpec,
}

fn generation_plugin(
    artifact: &crate::Artifact,
    source: SourceClass,
    tier: &str,
    required: bool,
    settings: u8,
) -> GenerationPlugin {
    GenerationPlugin {
        id: artifact.id.clone(),
        version: artifact.version,
        source,
        tier_label: tier.to_owned(),
        required,
        enabled: true,
        api_level: 1,
        artifact_hash: artifact.artifact_hash,
        tree_hash: artifact.tree_hash,
        interfaces: Vec::new(),
        capabilities: vec![
            String::from("permissions.filesystem=none"),
            String::from("storage.own"),
        ],
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: hash(settings),
    }
}

fn target_plugins(installed: &[(crate::Artifact, bool)]) -> Vec<GenerationPlugin> {
    installed
        .iter()
        .enumerate()
        .map(|(index, (artifact, required))| {
            let source = if matches!(artifact.source, SourceClass::Builtin) {
                SourceClass::Builtin
            } else {
                SourceClass::File
            };
            let tier = if matches!(source, SourceClass::Builtin) {
                "core"
            } else {
                "local"
            };
            let settings = u8::try_from(index).unwrap_or(0).saturating_add(0x40);
            generation_plugin(artifact, source, tier, *required, settings)
        })
        .collect()
}

fn spec_with(
    config: &[u8],
    lock: &[u8],
    config_hash: Hash,
    lock_hash: Hash,
    plugins: &[GenerationPlugin],
) -> GenerationSpec {
    GenerationSpec {
        host_api: 1,
        config_hash,
        lock_hash,
        reason: Reason::Boot,
        target: TargetSet::new(plugins.to_vec()).expect("valid target set"),
        snapshot: LockSnapshot {
            config_toml: config.to_vec(),
            lock_toml: lock.to_vec(),
        },
    }
}

fn with_semantics(spec: &GenerationSpec, config_hash: Hash, lock_hash: Hash) -> GenerationSpec {
    GenerationSpec {
        config_hash,
        lock_hash,
        ..spec.clone()
    }
}

/// The semantic re-resolution applied on top of a baseline spec.
#[must_use]
pub fn new_spec_like(spec: &GenerationSpec) -> GenerationSpec {
    with_semantics(
        spec,
        bytes_hash(b"fastform-crash:new-config"),
        bytes_hash(b"fastform-crash:new-lock"),
    )
}

/// The third semantic resolution applied on top of a baseline spec.
#[must_use]
pub fn third_spec_like(spec: &GenerationSpec) -> GenerationSpec {
    with_semantics(
        spec,
        bytes_hash(b"fastform-crash:third-config"),
        bytes_hash(b"fastform-crash:third-lock"),
    )
}

/// The community plugin released by the release scenario.
#[must_use]
pub fn release_target() -> PluginRef {
    plugin_ref("com.example.alpha", 1, 0, 0)
}

/// The community plugin added by the quarantine scenario.
#[must_use]
pub fn quarantine_target() -> PluginRef {
    plugin_ref("com.example.beta", 1, 0, 0)
}

/// Two other community plugins a single release must leave in place.
#[must_use]
pub fn retained_quarantine() -> Vec<PluginRef> {
    vec![
        plugin_ref("com.example.beta", 1, 0, 0),
        plugin_ref("com.example.gamma", 2, 1, 0),
    ]
}

/// Every installed community plugin.
#[must_use]
pub fn community_refs() -> Vec<PluginRef> {
    COMMUNITY
        .iter()
        .map(|(id, (major, minor, patch))| plugin_ref(id, *major, *minor, *patch))
        .collect()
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

/// Re-resolves the host input for the durable `current` generation.
///
/// The resolution names the plugins and the semantic hashes the durable
/// generation recorded, with its snapshot bytes; that is exactly what a host
/// reading the profile would pass back to the store.
///
/// # Errors
///
/// [`StoreError::NoUsableGeneration`] when no pointer resolves, and the
/// generation-loading errors of [`Store::load_generation`].
pub fn recovery_spec(store: &Store) -> Result<GenerationSpec, StoreError> {
    let id = match store.current()? {
        Some(id) => id,
        None => store.last_good()?.ok_or(StoreError::NoUsableGeneration)?,
    };
    let manifest = store.load_generation(id)?;
    let dir = store.profile_dir().join("generations").join(id.to_string());
    let config = fs::read(dir.join("config.toml")).map_err(|source| StoreError::Io {
        path: dir.join("config.toml"),
        source,
    })?;
    let lock = fs::read(dir.join("lock.toml")).map_err(|source| StoreError::Io {
        path: dir.join("lock.toml"),
        source,
    })?;
    let plugins: Vec<GenerationPlugin> = manifest
        .plugins
        .iter()
        .map(GenerationPlugin::from)
        .collect();
    Ok(GenerationSpec {
        host_api: manifest.host_api,
        config_hash: manifest.config_hash,
        lock_hash: manifest.lock_hash,
        reason: Reason::Boot,
        target: TargetSet::new(plugins)?,
        snapshot: LockSnapshot {
            config_toml: config,
            lock_toml: lock,
        },
    })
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
pub fn seed(root: &Path, scenario: Scenario) -> Result<Seed, StoreError> {
    let mut store = Store::open_harness(
        root,
        ProfileName::new("default").expect("valid profile"),
        bundle(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )?;
    seed_trust(&store)?;
    let descriptor = install(&mut store, "descriptor.tar.zst", SourceClass::Builtin)?;
    let demo = install(&mut store, "plugin.tar.zst", SourceClass::File)?;
    let mut installed = vec![(demo, false)];
    for (id, version) in COMMUNITY {
        let artifact = install_fabricated(&mut store, root, id, version)?;
        installed.push((artifact, false));
    }
    let mut plugins = vec![generation_plugin(
        &descriptor,
        SourceClass::Builtin,
        "core",
        true,
        0x45,
    )];
    plugins.extend(target_plugins(&installed));
    if scenario == Scenario::Release {
        // The generations record the post-release effective set: `alpha` is
        // enabled, the retained `beta`/`gamma` are quarantined and therefore
        // disabled, and the manifest carries the matching quarantine hash.
        let retained = retained_quarantine();
        for plugin in &mut plugins {
            if retained
                .iter()
                .any(|key| key.id == plugin.id && key.version == plugin.version)
            {
                plugin.enabled = false;
            }
        }
    }

    let old = spec_with(
        OLD_CONFIG,
        OLD_LOCK,
        bytes_hash(OLD_CONFIG),
        bytes_hash(OLD_LOCK),
        &plugins,
    );
    let new = new_spec_like(&old);
    let third = third_spec_like(&old);
    let seed = Seed { old, new, third };

    // A generation records the quarantine identity it was built under. The
    // rollback scenario removes the demo plugin from quarantine, and the
    // release scenario removes `alpha`; record the *post-action* set so the
    // boot after `commit` is the same generation, not a fresh one
    // (`design/47 §10.4.7`).
    let empty = Vec::new();
    let (entries, manifest_quarantine) = match scenario {
        Scenario::Rollback => {
            let actual = vec![quarantine_entry(&demo_ref())];
            (actual, quarantine_hash(&empty))
        }
        Scenario::Release => {
            let base: Vec<QuarantineEntry> =
                community_refs().iter().map(quarantine_entry).collect();
            let released = release_target();
            let after = quarantine::without(base.clone(), &released.id, released.version);
            (base, quarantine_hash(&after))
        }
        _ => (empty.clone(), quarantine_hash(&empty)),
    };
    quarantine::write(&store.state_dir(), &entries)?;

    write_generation(&store, generation(1), None, &seed.old, manifest_quarantine)?;
    match scenario {
        Scenario::Default => {}
        Scenario::TrialOne => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &seed.new,
                manifest_quarantine,
            )?;
            write_live(&store, &seed.new)?;
            write_trial_marker(&store, 1, Some((2, 0)))?;
        }
        Scenario::Rollback => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &seed.new,
                manifest_quarantine,
            )?;
            write_live(&store, &seed.new)?;
            write_marker(&store, &marker(1, None, None))?;
        }
        Scenario::Quarantine | Scenario::Disable => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &seed.new,
                manifest_quarantine,
            )?;
            write_live(&store, &seed.old)?;
            write_trial_marker(&store, 1, Some((2, 0)))?;
        }
        Scenario::Release => {
            write_generation(
                &store,
                generation(2),
                Some(1),
                &seed.new,
                manifest_quarantine,
            )?;
            write_live(&store, &seed.new)?;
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
                &seed.new,
                manifest_quarantine,
            )?;
            write_generation(
                &store,
                generation(3),
                Some(2),
                &seed.third,
                manifest_quarantine,
            )?;
            write_live(&store, &seed.old)?;
            write_marker(&store, &marker(1, None, None))?;
        }
    }

    if scenario == Scenario::Default {
        write_live(&store, &seed.old)?;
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
    Ok(seed)
}

fn install(
    store: &mut Store,
    name: &str,
    source: SourceClass,
) -> Result<crate::Artifact, StoreError> {
    let path = fixture(name);
    store.install_artifact(crate::install::ArtifactInput {
        path: &path,
        source,
    })
}

/// Installs a fabricated per-id community archive.
///
/// The archive carries a valid `plugin.toml`, component and signature file; the
/// harness store's [`crate::SignaturePolicy::AcceptAll`] skips the signature
/// math that a repository without a private key cannot produce.
fn install_fabricated(
    store: &mut Store,
    root: &Path,
    id: &str,
    version: (u16, u16, u16),
) -> Result<crate::Artifact, StoreError> {
    let archive = community_archive(id, version)?;
    let directory = root.join(".kill9");
    fs::create_dir_all(&directory).map_err(|source| StoreError::Io {
        path: directory.clone(),
        source,
    })?;
    let path = directory.join(format!("{id}.tar.zst"));
    fs::write(&path, &archive).map_err(|source| StoreError::Io {
        path: path.clone(),
        source,
    })?;
    store
        .install_artifact(crate::install::ArtifactInput {
            path: &path,
            source: SourceClass::File,
        })
        .inspect(|_artifact| {
            let _ = fs::remove_file(&path);
        })
}

/// Builds one deterministic fabricated community archive.
fn community_archive(id: &str, version: (u16, u16, u16)) -> Result<Vec<u8>, StoreError> {
    let component = bytes_hash(CRASH_COMPONENT);
    let (major, minor, patch) = version;
    let toml = format!(
        "schema = 1\n\n[plugin]\nid = \"{id}\"\nversion = \"{major}.{minor}.{patch}\"\n\
         api_level = 1\ntier = \"local\"\n\n[entry]\nkind = \"wasm-component\"\n\
         path = \"plugin.wasm\"\ncomponent_hash = \"{component}\"\n\n[interfaces]\n\
         provides = []\n\n[capabilities]\nstorage.own = true\n\n[permissions]\n\
         filesystem = \"none\"\n\n[dependencies]\n\n[optional_dependencies]\n\n\
         [signature]\nscheme = \"minisign\"\npublic_key = \"{FIXTURE_PUBLIC_KEY}\"\n\
         file = \"plugin.minisig\"\n"
    );
    let signature = b"untrusted comment: crash harness fixture\n";
    let mut builder = tar::Builder::new(Vec::new());
    append_tar(&mut builder, "plugin.toml", toml.as_bytes())?;
    append_tar(&mut builder, "plugin.wasm", CRASH_COMPONENT)?;
    append_tar(&mut builder, "plugin.minisig", signature)?;
    builder.finish().map_err(|_| StoreError::Invariant {
        check: "fixture_archive",
    })?;
    let tar = builder.into_inner().map_err(|_| StoreError::Invariant {
        check: "fixture_archive",
    })?;
    Ok(zstd_store(&tar))
}

fn append_tar(
    builder: &mut tar::Builder<Vec<u8>>,
    name: &str,
    data: &[u8],
) -> Result<(), StoreError> {
    let mut header = tar::Header::new_gnu();
    header.set_path(name).map_err(|_| StoreError::Invariant {
        check: "fixture_archive",
    })?;
    header.set_size(u64::try_from(data.len()).unwrap_or(u64::MAX));
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    builder
        .append(&header, data)
        .map_err(|_| StoreError::Invariant {
            check: "fixture_archive",
        })
}

/// Wraps `data` in a valid zstd frame with raw (uncompressed) blocks.
///
/// The store only decompresses; an uncompressed frame keeps the fixture free
/// of a compression dependency and stays far below the ratio and window limits.
fn zstd_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x28, 0xb5, 0x2f, 0xfd];
    // Single segment, 4-byte frame content size.
    out.push(0xa0);
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_le_bytes());
    let chunks: Vec<&[u8]> = data.chunks(128 * 1024).collect();
    if chunks.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00]);
        return out;
    }
    for (index, chunk) in chunks.iter().enumerate() {
        let last = u32::from(index + 1 == chunks.len());
        let header = (u32::try_from(chunk.len()).unwrap_or(0) << 3) | last;
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend_from_slice(chunk);
    }
    out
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
