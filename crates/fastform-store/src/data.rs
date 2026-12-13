//! Plugin data directories and the recovered identities cache
//! (`design/47 §2.1`, §3.5, §7.4).
//!
//! `data/<plugin_id>/` belongs to the plugin and is never removed in M3. GC
//! never visits `data/`; `--purge` and `--restore-data` are M6 and have no API
//! in M3 (`design/47 §7.4`). The identities cache is a rebuildable cache of
//! `(id, version) -> tree_hash`; a lost or corrupt file is recomputed from
//! generation manifests.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use fastform_api::{PluginId, PrefixVersion};
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic_collecting;
use crate::error::StoreWarning;
use crate::id::GenerationId;
use crate::limits::{MAX_GENERATION_TOML_BYTES, MAX_STATE_FILE_BYTES};
use crate::manifest::{GenerationManifest, parse_generation_toml};
use crate::pointer::scan_generation_ids;
use crate::{Hash, StoreError};

/// Name of the identities cache inside `store/`.
pub(crate) const IDENTITIES_FILE: &str = "identities.json";
/// Version of the cache form written by this build.
const IDENTITIES_VERSION: u32 = 1;

/// Returns the data directory of a plugin, creating it in write mode.
///
/// In report mode the path is returned without creating anything. A symlink
/// where the plugin directory belongs is rejected, never followed.
pub(crate) fn data_dir(root: &Path, id: &PluginId, read_only: bool) -> Result<PathBuf, StoreError> {
    let path = root.join("data").join(id.as_str());
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(StoreError::PathEscape { path: "data" })
        }
        Ok(metadata) if metadata.is_dir() => Ok(path),
        Ok(_) => Err(StoreError::Invariant { check: "data_dir" }),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            if read_only {
                Ok(path)
            } else {
                create_dir_mode(&path, 0o700)?;
                Ok(path)
            }
        }
        Err(source) => Err(io_error(&path, source)),
    }
}

/// Rebuilds `store/identities.json` from generation manifests.
///
/// Broken generations are skipped with a warning: they contribute no
/// activatable identity. A `(id, version)` mapped to two tree hashes is
/// [`StoreError::DuplicateTreeIdentity`].
pub(crate) fn rebuild_identities(
    profile: &Path,
    store: &Path,
) -> Result<Vec<StoreWarning>, StoreError> {
    let generations = profile.join("generations");
    let mut identities: BTreeMap<(String, String), Hash> = BTreeMap::new();
    let mut warnings = Vec::new();

    for id in scan_generation_ids(&generations)? {
        let Ok(manifest) = read_generation_manifest(&generations.join(id.to_string()), id) else {
            warnings.push(StoreWarning::new(
                "store.identities_skipped_generation",
                format!("generation {id} is unreadable; the identities cache skips it"),
            ));
            continue;
        };
        for plugin in &manifest.plugins {
            let version = version_text(plugin.version);
            let key = (plugin.id.as_str().to_owned(), version.clone());
            if let Some(existing) = identities.get(&key) {
                if *existing != plugin.tree_hash {
                    return Err(StoreError::DuplicateTreeIdentity { id: key.0, version });
                }
            } else {
                identities.insert(key, plugin.tree_hash);
            }
        }
    }

    let cache = IdentitiesCache {
        identities_version: IDENTITIES_VERSION,
        entries: identities
            .into_iter()
            .map(|((id, version), tree_hash)| IdentityEntry {
                id,
                version,
                tree_hash,
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&cache).map_err(|_| StoreError::Invariant {
        check: "identities_serialize",
    })?;
    warnings.extend(write_atomic_collecting(
        &store.join(IDENTITIES_FILE),
        &bytes,
    )?);
    Ok(warnings)
}

/// Rejects a `(id, version)` that already maps to a different tree.
///
/// Installation calls this before publishing so a conflicting reinstall does
/// not leave a verified but unreferenced tree and artifact in the cache
/// (`design/47 §3.5` step 9, §9.6).
pub(crate) fn check_identity(
    store: &Path,
    id: &PluginId,
    version: PrefixVersion,
    tree_hash: Hash,
) -> Result<(), StoreError> {
    let cache = read_identities_cache(&store.join(IDENTITIES_FILE))?;
    let version = version_text(version);
    if let Some(existing) = cache
        .entries
        .iter()
        .find(|entry| entry.id == id.as_str() && entry.version == version)
        && existing.tree_hash != tree_hash
    {
        return Err(StoreError::DuplicateTreeIdentity {
            id: id.as_str().to_owned(),
            version,
        });
    }
    Ok(())
}

/// Records `(id, version) -> tree_hash` in the identities cache.
///
/// The pair maps to exactly one tree: recording a second, different tree for
/// it is [`StoreError::DuplicateTreeIdentity`] (`design/47 §9.6`). A missing
/// cache is an empty one; a corrupt one is rejected rather than silently
/// rebuilt, because a rebuild could drop the uniqueness evidence.
pub(crate) fn register_identity(
    store: &Path,
    id: &PluginId,
    version: PrefixVersion,
    tree_hash: Hash,
) -> Result<Vec<StoreWarning>, StoreError> {
    let path = store.join(IDENTITIES_FILE);
    let mut cache = read_identities_cache(&path)?;
    let version = version_text(version);

    if let Some(existing) = cache
        .entries
        .iter()
        .find(|entry| entry.id == id.as_str() && entry.version == version)
    {
        if existing.tree_hash != tree_hash {
            return Err(StoreError::DuplicateTreeIdentity {
                id: id.as_str().to_owned(),
                version,
            });
        }
        return Ok(Vec::new());
    }

    cache.entries.push(IdentityEntry {
        id: id.as_str().to_owned(),
        version,
        tree_hash,
    });
    cache
        .entries
        .sort_by(|left, right| (&left.id, &left.version).cmp(&(&right.id, &right.version)));
    let bytes = serde_json::to_vec(&cache).map_err(|_| StoreError::Invariant {
        check: "identities_serialize",
    })?;
    write_atomic_collecting(&path, &bytes)
}

/// Reports whether `store/identities.json` exists but is not a valid cache.
///
/// GC fails closed on a corrupt cache (`design/47 §7.2`): the pass still
/// returns a report, but it removes nothing. A missing file is not corruption;
/// the cache is rebuilt from manifests.
pub(crate) fn identities_cache_corrupt(store: &Path) -> Result<bool, StoreError> {
    match read_identities_cache(&store.join(IDENTITIES_FILE)) {
        Ok(_) => Ok(false),
        Err(
            StoreError::CorruptState { .. }
            | StoreError::FormatTooNew { .. }
            | StoreError::LimitExceeded { .. }
            | StoreError::Parse { .. },
        ) => Ok(true),
        Err(error) => Err(error),
    }
}

/// Reads the identities cache, treating a missing file as empty.
fn read_identities_cache(path: &Path) -> Result<IdentitiesCache, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            let bytes = read_bounded(path, MAX_STATE_FILE_BYTES, "identities.json")?;
            let cache: IdentitiesCache =
                serde_json::from_slice(&bytes).map_err(|_| StoreError::CorruptState {
                    file: "identities.json",
                })?;
            if cache.identities_version > IDENTITIES_VERSION {
                return Err(StoreError::FormatTooNew {
                    file: "identities.json",
                    version: cache.identities_version,
                });
            }
            Ok(cache)
        }
        Ok(_) => Err(StoreError::CorruptState {
            file: "identities.json",
        }),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(IdentitiesCache {
            identities_version: IDENTITIES_VERSION,
            entries: Vec::new(),
        }),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Creates a directory and its missing parents with `mode` on Unix.
pub(crate) fn create_dir_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(mode);
        builder
            .create(path)
            .map_err(|source| io_error(path, source))
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        fs::create_dir_all(path).map_err(|source| io_error(path, source))
    }
}

/// Reads a file only when it is a regular non-symlink of at most `limit`
/// bytes. `file` names the contract limit in errors.
pub(crate) fn read_bounded(
    path: &Path,
    limit: u64,
    file: &'static str,
) -> Result<Vec<u8>, StoreError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(StoreError::Parse { file });
    }
    if metadata.len() > limit {
        return Err(StoreError::LimitExceeded { limit: file });
    }
    fs::read(path).map_err(|source| io_error(path, source))
}

/// The persisted identities cache. Task 5 extends it from artifact metadata.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentitiesCache {
    identities_version: u32,
    entries: Vec<IdentityEntry>,
}

/// One `(id, version) -> tree_hash` record.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityEntry {
    id: String,
    version: String,
    tree_hash: Hash,
}

/// Reads and structurally validates one generation for the cache.
fn read_generation_manifest(
    dir: &Path,
    id: GenerationId,
) -> Result<GenerationManifest, StoreError> {
    let bytes = read_bounded(
        &dir.join("generation.toml"),
        MAX_GENERATION_TOML_BYTES,
        "generation.toml",
    )?;
    let text = std::str::from_utf8(&bytes).map_err(|_| StoreError::Parse {
        file: "generation.toml",
    })?;
    let manifest = parse_generation_toml(text, id)?;
    manifest.validate_structure()?;
    Ok(manifest)
}

fn version_text(version: PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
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
    use std::path::Path;

    use fastform_api::{PluginId, PrefixVersion};
    use tempfile::tempdir;

    use super::rebuild_identities;
    use crate::manifest::GenerationManifest;
    use crate::{
        GenerationId, GenerationPlugin, Hash, ManifestPlugin, Reason, SourceClass, StoreError,
        TargetSet, bytes_hash, target_set_hash,
    };

    fn generation(value: u32) -> GenerationId {
        GenerationId::new(value).expect("valid generation")
    }

    fn manifest(value: u32, tree_byte: u8) -> GenerationManifest {
        let plugin = GenerationPlugin {
            id: PluginId::new("com.example.a").expect("plugin id"),
            version: PrefixVersion::new(1, 0, 0),
            source: SourceClass::Builtin,
            tier_label: String::from("core"),
            required: true,
            enabled: true,
            api_level: 1,
            artifact_hash: Hash::from_bytes([1; 32]),
            tree_hash: Hash::from_bytes([tree_byte; 32]),
            interfaces: Vec::new(),
            capabilities: Vec::new(),
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: Hash::from_bytes([2; 32]),
        };
        let target = TargetSet::new(vec![plugin]).expect("target set");
        GenerationManifest {
            gen_version: 1,
            r#gen: generation(value),
            parent_gen: None,
            created_at: String::from("2026-12-13T00:00:00Z"),
            host_api: 1,
            config_hash: Hash::from_bytes([3; 32]),
            lock_hash: Hash::from_bytes([4; 32]),
            config_bytes_hash: bytes_hash(b""),
            lock_bytes_hash: bytes_hash(b""),
            quarantine_hash: Hash::from_bytes([5; 32]),
            target_set_hash: target_set_hash(target.plugins()),
            reason: Reason::Boot,
            plugins: target.plugins().iter().map(ManifestPlugin::from).collect(),
        }
    }

    fn seed_generation(profile: &Path, manifest: &GenerationManifest) {
        let dir = profile.join("generations").join(manifest.r#gen.to_string());
        fs::create_dir_all(&dir).expect("generation dir");
        fs::write(
            dir.join("generation.toml"),
            manifest.to_toml().expect("generation toml"),
        )
        .expect("write generation.toml");
        fs::write(dir.join("config.toml"), b"").expect("config");
        fs::write(dir.join("lock.toml"), b"").expect("lock");
    }

    #[test]
    fn identities_cache_rebuilt_from_generations() {
        let root = tempdir().expect("tempdir");
        let profile = root.path().join("profiles").join("default");
        seed_generation(&profile, &manifest(1, 0x11));
        let store = root.path().join("store");
        fs::create_dir_all(&store).expect("store dir");
        fs::write(store.join("identities.json"), b"junk").expect("corrupt cache");

        rebuild_identities(&profile, &store).expect("rebuild");

        let bytes = fs::read(store.join("identities.json")).expect("cache");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(value["identities_version"], 1);
        assert_eq!(value["entries"][0]["id"], "com.example.a");
        assert_eq!(value["entries"][0]["version"], "1.0.0");
    }

    #[test]
    fn conflicting_tree_identity_is_rejected() {
        let root = tempdir().expect("tempdir");
        let profile = root.path().join("profiles").join("default");
        seed_generation(&profile, &manifest(1, 0x11));
        seed_generation(&profile, &manifest(2, 0x22));
        let store = root.path().join("store");
        fs::create_dir_all(&store).expect("store dir");

        assert_eq!(
            rebuild_identities(&profile, &store),
            Err(StoreError::DuplicateTreeIdentity {
                id: String::from("com.example.a"),
                version: String::from("1.0.0"),
            })
        );
    }
}
