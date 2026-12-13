//! Artifact installation: bounded extraction, signature or bundle-pin checks,
//! and content-addressed publication (`design/47 §3.3`, §3.5, §9.1–9.2, §9.6).
//!
//! The order is fixed. A compressed artifact is size-checked, extracted into a
//! fresh staging directory, hashed with exactly `[signature].file` excluded,
//! then verified against the trust store (or the bundle pins for `Builtin`),
//! component-hashed, fsynced and renamed into `store/trees`. The artifact and
//! its metadata follow, and `identities.json` records `(id, version) ->
//! tree_hash` only after everything else succeeded.
//!
//! Nothing is published under `store/trees` before the signature check: the
//! tree stays in `store/staging` until it is either verified or removed.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fastform_api::{PluginId, PrefixVersion};
use serde::{Deserialize, Serialize};

use crate::StoreError;
use crate::archive::extract_archive;
use crate::atomic::{self, write_atomic_collecting};
use crate::bundle::BundleEntry;
use crate::data::{check_identity, create_dir_mode, read_bounded, register_identity};
use crate::error::{SignatureFault, StoreWarning};
use crate::failpoint::{self, FailPoint};
use crate::hash::{Hash, tree_hash};
use crate::limits::{Limits, MAX_ARCHIVE_FILE_BYTES, MAX_ARTIFACT_COMPRESSED_BYTES};
use crate::manifest::{
    ManifestEntry, PluginIdentity, PluginManifest, SourceClass, check_source_tier, parse_manifest,
};
use crate::safepath::SafeRelPath;
use crate::signature::{SignaturePolicy, TrustStore};
use crate::store::Store;

/// Largest `plugin.toml` accepted from a tree.
const MAX_PLUGIN_TOML_BYTES: u64 = 1024 * 1024;
/// Largest signature file accepted from a tree.
const MAX_SIGNATURE_BYTES: u64 = 16 * 1024;
/// Distinguishes concurrent staging directories within one process.
static NEXT_STAGING: AtomicU64 = AtomicU64::new(0);

/// What to install and where it came from (`design/47 §1.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtifactInput<'a> {
    /// Compressed `plugin.tar.zst`.
    pub path: &'a Path,
    /// Provenance; the only trust bit.
    pub source: SourceClass,
}

/// The installed content-addressed identity (`design/47 §1.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    /// Reverse-DNS identifier from the signed manifest.
    pub id: PluginId,
    /// Exact plugin version.
    pub version: PrefixVersion,
    /// Raw `BLAKE3` of the compressed file.
    pub artifact_hash: Hash,
    /// Canonical tree hash with the signature file excluded.
    pub tree_hash: Hash,
    /// Compressed size in bytes.
    pub size_bytes: u64,
    /// Provenance class the caller supplied.
    pub source: SourceClass,
}

impl Store {
    /// Installs a compressed plugin artifact (`design/47 §3.5`).
    ///
    /// # Errors
    ///
    /// [`StoreError::SourceNotAllowed`] for `Channel` or a local source on a
    /// platform that forbids it, [`StoreError::LimitExceeded`] for an
    /// oversized compressed artifact, the archive errors of
    /// [`extract_archive`], [`StoreError::TierMismatch`] for a source/tier or
    /// bundle-membership violation, [`StoreError::Unsupported`] for a
    /// forbidden `entry.kind`, [`StoreError::SignatureInvalid`] and
    /// [`StoreError::UnknownSigningKey`] for a bad or untrusted signature,
    /// [`StoreError::ArtifactHashMismatch`]/[`StoreError::TreeHashMismatch`]
    /// for a bundle pin mismatch, and [`StoreError::DuplicateTreeIdentity`]
    /// when `(id, version)` already maps to another tree.
    pub fn install_artifact(&mut self, input: ArtifactInput<'_>) -> Result<Artifact, StoreError> {
        install(self, input)
    }

    /// Re-hashes an installed tree and checks it against `hash`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the tree is missing or unreadable,
    /// [`StoreError::PathEscape`] for a symlink or special file, and
    /// [`StoreError::TreeHashMismatch`] when the canonical hash differs.
    pub fn verify_tree(&self, hash: Hash) -> Result<(), StoreError> {
        verify_tree_at(&self.tree_path(hash)?, hash)
    }

    /// Returns the content-addressed path of a tree.
    ///
    /// The path is returned even when the tree is absent; existence is the
    /// caller's cache-miss signal.
    ///
    /// # Errors
    ///
    /// Currently infallible; the `Result` keeps the signature stable for a
    /// future root check.
    pub fn tree_path(&self, hash: Hash) -> Result<PathBuf, StoreError> {
        Ok(self
            .store_cache_dir()
            .join("trees")
            .join("blake3")
            .join(hex(hash)))
    }
}

/// Runs the ordered installation steps.
fn install(store: &mut Store, input: ArtifactInput<'_>) -> Result<Artifact, StoreError> {
    store.require_writable()?;

    let metadata = fs::symlink_metadata(input.path).map_err(|source| StoreError::Io {
        path: input.path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(StoreError::InvalidArchive { what: "artifact" });
    }
    let size_bytes = metadata.len();
    if size_bytes > MAX_ARTIFACT_COMPRESSED_BYTES {
        return Err(StoreError::LimitExceeded { limit: "artifact" });
    }
    check_source_allowed(store, input.source)?;

    let artifact_hash = hash_artifact(input.path)?;

    let staging = create_staging(store)?;
    let result = stage_and_publish(
        store,
        &staging,
        input.path,
        artifact_hash,
        size_bytes,
        input.source,
    );
    // On success the tree either moved out of staging or a valid existing
    // content address made the staging copy redundant; on failure nothing may
    // be left behind.
    remove_dir_best_effort(&staging);
    result
}

/// Streams a bounded file through BLAKE3 without buffering it.
///
/// The cap is enforced while reading, not only from the metadata, so a file
/// that grows after the size check still cannot exceed the contract limit.
fn hash_file(path: &Path, limit: u64, limit_name: &'static str) -> Result<Hash, StoreError> {
    let mut file = File::open(path).map_err(|source| io_error(path, source))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|source| io_error(path, source))?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or(StoreError::LimitExceeded { limit: limit_name })?;
        if total > limit {
            return Err(StoreError::LimitExceeded { limit: limit_name });
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Hash::from_bytes(*hasher.finalize().as_bytes()))
}

/// Streams the compressed artifact through BLAKE3 without buffering it.
fn hash_artifact(path: &Path) -> Result<Hash, StoreError> {
    hash_file(path, MAX_ARTIFACT_COMPRESSED_BYTES, "artifact")
}

/// Enforces the source policy of `design/47 §9.1`.
fn check_source_allowed(store: &Store, source: SourceClass) -> Result<(), StoreError> {
    match source {
        SourceClass::Channel => Err(StoreError::SourceNotAllowed { source: "channel" }),
        SourceClass::Local | SourceClass::File if !store.allow_local_sources() => {
            Err(StoreError::SourceNotAllowed {
                source: source.as_str(),
            })
        }
        SourceClass::Local | SourceClass::File | SourceClass::Builtin => Ok(()),
    }
}

/// Extracts, verifies and publishes one artifact from `staging`.
#[allow(
    clippy::too_many_lines,
    reason = "one linear §3.5 checklist; splitting it would hide a reordered check"
)]
fn stage_and_publish(
    store: &mut Store,
    staging: &Path,
    artifact_path: &Path,
    artifact_hash: Hash,
    size_bytes: u64,
    source: SourceClass,
) -> Result<Artifact, StoreError> {
    let artifact = File::open(artifact_path).map_err(|source| io_error(artifact_path, source))?;
    failpoint::hit(FailPoint::BeforeStagingExtract);
    extract_archive(artifact, staging, &Limits::default())?;

    let toml_bytes = read_bounded(
        &staging.join("plugin.toml"),
        MAX_PLUGIN_TOML_BYTES,
        "plugin.toml",
    )?;
    let text = std::str::from_utf8(&toml_bytes).map_err(|_| StoreError::Parse {
        file: "plugin.toml",
    })?;
    let manifest = parse_manifest(text)?;
    let identity = manifest
        .plugin
        .as_ref()
        .ok_or(StoreError::ManifestMismatch { field: "plugin" })?;
    let bundled = matches!(source, SourceClass::Builtin);
    let inventory = store.bundle_inventory().get(&identity.id);
    if bundled != inventory.is_some() {
        return Err(StoreError::TierMismatch {
            id: identity.id.as_str().to_owned(),
            claimed: identity.tier.clone(),
            source: source.as_str(),
        });
    }
    check_source_tier(source, &identity.id, &identity.tier)?;

    let entry = manifest
        .entry
        .as_ref()
        .ok_or(StoreError::ManifestMismatch { field: "entry" })?;
    check_entry_kind(entry, bundled)?;

    if !bundled {
        ensure_signature_present(staging, &manifest)?;
    }
    let tree = tree_hash(staging, manifest.signature_file.as_ref())?;

    if let Some(pin) = inventory {
        check_bundle_pins(pin, identity, artifact_hash, tree)?;
    } else {
        verify_signature(store, staging, &manifest, &toml_bytes, tree)?;
    }

    check_component(staging, entry)?;

    // Fail before any cache write: a conflicting identity must not leave a
    // verified tree/artifact that no generation can reference.
    check_identity(
        &store.store_cache_dir(),
        &identity.id,
        identity.version,
        tree,
    )?;

    let mut warnings = sync_tree(staging)?;
    failpoint::hit(FailPoint::AfterStagingExtractFsync);
    failpoint::hit(FailPoint::BeforeTreePublish);
    warnings.extend(publish_tree(store, staging, tree, source)?);
    failpoint::hit(FailPoint::AfterTreePublish);
    warnings.extend(publish_artifact(
        store,
        artifact_path,
        artifact_hash,
        tree,
        size_bytes,
        source,
    )?);
    failpoint::hit(FailPoint::AfterArtifactPublish);
    store.record_warnings(warnings);

    let identity_warnings = register_identity(
        &store.store_cache_dir(),
        &identity.id,
        identity.version,
        tree,
    )?;
    store.record_warnings(identity_warnings);

    Ok(Artifact {
        id: identity.id.clone(),
        version: identity.version,
        artifact_hash,
        tree_hash: tree,
        size_bytes,
        source,
    })
}

/// Applies the `entry.kind` policy of `design/47 §3.2`.
fn check_entry_kind(entry: &ManifestEntry, bundled: bool) -> Result<(), StoreError> {
    match entry.kind.as_str() {
        "wasm-component" => {
            if entry.path.is_none() {
                return Err(StoreError::ManifestMismatch {
                    field: "entry.path",
                });
            }
            Ok(())
        }
        "static-rust" | "core" if bundled => Ok(()),
        "declarative" => Err(StoreError::Unsupported {
            what: "entry.kind=declarative",
        }),
        "static-rust" => Err(StoreError::Unsupported {
            what: "entry.kind=static-rust",
        }),
        "core" => Err(StoreError::Unsupported {
            what: "entry.kind=core",
        }),
        _ => Err(StoreError::Unsupported { what: "entry.kind" }),
    }
}

/// Checks the four bundle pins of `design/47 §3.5` step 5.
fn check_bundle_pins(
    pin: &BundleEntry,
    identity: &PluginIdentity,
    artifact_hash: Hash,
    tree: Hash,
) -> Result<(), StoreError> {
    let tier_mismatch = || StoreError::TierMismatch {
        id: identity.id.as_str().to_owned(),
        claimed: identity.tier.clone(),
        source: SourceClass::Builtin.as_str(),
    };
    if pin.version != identity.version || pin.api_level != identity.api_level {
        return Err(tier_mismatch());
    }
    if pin.artifact_hash != artifact_hash {
        return Err(StoreError::ArtifactHashMismatch {
            expected: pin.artifact_hash,
            actual: artifact_hash,
        });
    }
    if pin.tree_hash != tree {
        return Err(StoreError::TreeHashMismatch {
            expected: pin.tree_hash,
            actual: tree,
        });
    }
    Ok(())
}

/// Rejects a non-bundled manifest without a signature declaration or file.
///
/// The check runs before `tree_hash`: a declared-but-absent exclude would
/// otherwise surface as a generic argument error instead of
/// [`SignatureFault::MissingSignature`].
fn ensure_signature_present(staging: &Path, manifest: &PluginManifest) -> Result<(), StoreError> {
    let missing = || StoreError::SignatureInvalid {
        fault: SignatureFault::MissingSignature,
    };
    let file = manifest.signature_file.as_ref().ok_or_else(missing)?;
    if manifest.signature_public_key.is_none() {
        return Err(missing());
    }
    let path = staging.join(file.as_str());
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(missing()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Err(missing()),
        Err(source) => Err(io_error(&path, source)),
    }
}

/// Verifies the minisign signature against the TOFU trust store.
fn verify_signature(
    store: &Store,
    staging: &Path,
    manifest: &PluginManifest,
    plugin_toml: &[u8],
    tree: Hash,
) -> Result<(), StoreError> {
    if manifest.signature_public_key.is_none() || manifest.signature_file.is_none() {
        return Err(StoreError::SignatureInvalid {
            fault: SignatureFault::MissingSignature,
        });
    }
    if manifest.signature_scheme.as_deref() != Some("minisign") {
        return Err(StoreError::Unsupported {
            what: "signature.scheme",
        });
    }
    let signature_file = manifest
        .signature_file
        .as_ref()
        .ok_or(StoreError::SignatureInvalid {
            fault: SignatureFault::MissingSignature,
        })?;
    let signature_bytes = read_bounded(
        &staging.join(signature_file.as_str()),
        MAX_SIGNATURE_BYTES,
        "plugin.minisig",
    )
    .map_err(|error| match error {
        StoreError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound => {
            StoreError::SignatureInvalid {
                fault: SignatureFault::MissingSignature,
            }
        }
        other => other,
    })?;
    let trust = TrustStore::new(store.trust_keys_dir());
    trust
        .verify(
            &SignaturePolicy::TrustStore,
            manifest,
            plugin_toml,
            tree,
            &signature_bytes,
        )
        .map(|_signature| ())
}

/// Checks `entry.component_hash` against the extracted file.
pub(crate) fn check_component(staging: &Path, entry: &ManifestEntry) -> Result<(), StoreError> {
    let Some(path) = &entry.path else {
        return Ok(());
    };
    let component = staging.join(path.as_str());
    let metadata = fs::symlink_metadata(&component).map_err(|source| StoreError::Io {
        path: component.clone(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(StoreError::InvalidArchive { what: "entry.path" });
    }
    if metadata.len() > MAX_ARCHIVE_FILE_BYTES {
        return Err(StoreError::LimitExceeded {
            limit: "archive.file",
        });
    }
    let actual = hash_file(&component, MAX_ARCHIVE_FILE_BYTES, "archive.file")?;
    if actual != entry.component_hash {
        return Err(StoreError::ManifestMismatch {
            field: "component_hash",
        });
    }
    Ok(())
}

/// Fsyncs every file and directory of the staging tree.
///
/// A platform that cannot fsync a directory yields `store.dir_fsync` instead
/// of failing, matching [`crate::atomic`].
fn sync_tree(root: &Path) -> Result<Vec<StoreWarning>, StoreError> {
    let mut warnings = Vec::new();
    sync_directory(root, &mut warnings)?;
    sync_dir(root, &mut warnings)?;
    Ok(warnings)
}

fn sync_directory(dir: &Path, warnings: &mut Vec<StoreWarning>) -> Result<(), StoreError> {
    let entries = fs::read_dir(dir).map_err(|source| io_error(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| io_error(dir, source))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|source| io_error(&path, source))?;
        if metadata.file_type().is_symlink() {
            return Err(StoreError::PathEscape {
                path: "tree.symlink",
            });
        }
        if metadata.is_dir() {
            sync_directory(&path, warnings)?;
            sync_dir(&path, warnings)?;
        } else if metadata.is_file() {
            File::open(&path)
                .and_then(|file| file.sync_all())
                .map_err(|source| io_error(&path, source))?;
        } else {
            return Err(StoreError::PathEscape {
                path: "tree.special",
            });
        }
    }
    Ok(())
}

fn sync_dir(dir: &Path, warnings: &mut Vec<StoreWarning>) -> Result<(), StoreError> {
    match atomic::fsync_dir(dir) {
        Ok(()) => Ok(()),
        Err(StoreError::Io { path, source }) if atomic::is_dir_fsync_unsupported(&source) => {
            warnings.push(StoreWarning::new(
                "store.dir_fsync",
                format!(
                    "directory fsync is unsupported for {}: {source}",
                    path.display()
                ),
            ));
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Publishes the staged tree at its content address.
///
/// An existing tree with the same hash is reused only after the same checks
/// the staged tree passed: canonical hash, signature (non-`Builtin`) and
/// component hash. An invalid one is moved to `store/trash` before the fresh
/// staging tree is renamed in, so a hash-valid tree with a garbage signature
/// can never be reported as installed and can never shadow a verified
/// artifact. `Builtin` trusts the inventory pins already checked against the
/// staged tree: the existing tree has the same `tree_hash`, so those pins hold.
fn publish_tree(
    store: &Store,
    staging: &Path,
    tree: Hash,
    source: SourceClass,
) -> Result<Vec<StoreWarning>, StoreError> {
    let trees = store.store_cache_dir().join("trees").join("blake3");
    create_dir_mode(&trees, 0o755)?;
    let destination = trees.join(hex(tree));

    match fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            if validate_existing_tree(store, &destination, tree, source).is_err() {
                move_to_trash(store, &destination)?;
                rename_into(staging, &destination)?;
            }
        }
        Ok(_) => {
            move_to_trash(store, &destination)?;
            rename_into(staging, &destination)?;
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            rename_into(staging, &destination)?;
        }
        Err(source) => return Err(io_error(&destination, source)),
    }

    let mut warnings = Vec::new();
    sync_dir(&trees, &mut warnings)?;
    Ok(warnings)
}

/// Re-runs the activation-relevant checks on a hash-valid existing tree.
///
/// `tree_hash` excludes the signature file, so a cached tree can hash to the
/// expected value while carrying garbage signature bytes. Reuse therefore
/// repeats the signature check, and the component check, exactly as the fresh
/// staging tree did.
fn validate_existing_tree(
    store: &Store,
    tree_path: &Path,
    tree: Hash,
    source: SourceClass,
) -> Result<(), StoreError> {
    verify_tree_at(tree_path, tree)?;
    let toml_bytes = read_bounded(
        &tree_path.join("plugin.toml"),
        MAX_PLUGIN_TOML_BYTES,
        "plugin.toml",
    )?;
    let text = std::str::from_utf8(&toml_bytes).map_err(|_| StoreError::Parse {
        file: "plugin.toml",
    })?;
    let manifest = parse_manifest(text)?;
    let entry = manifest
        .entry
        .as_ref()
        .ok_or(StoreError::ManifestMismatch { field: "entry" })?;
    if !matches!(source, SourceClass::Builtin) {
        verify_signature(store, tree_path, &manifest, &toml_bytes, tree)?;
    }
    check_component(tree_path, entry)
}

fn rename_into(staging: &Path, destination: &Path) -> Result<(), StoreError> {
    fs::rename(staging, destination).map_err(|source| io_error(destination, source))
}

fn move_to_trash(store: &Store, path: &Path) -> Result<(), StoreError> {
    let trash = store.store_cache_dir().join("trash");
    create_dir_mode(&trash, 0o700)?;
    let destination = trash.join(nonce());
    fs::rename(path, &destination).map_err(|source| io_error(path, source))
}

/// Publishes the compressed artifact and its metadata.
fn publish_artifact(
    store: &Store,
    artifact_path: &Path,
    artifact_hash: Hash,
    tree: Hash,
    size_bytes: u64,
    source: SourceClass,
) -> Result<Vec<StoreWarning>, StoreError> {
    let directory = store
        .store_cache_dir()
        .join("artifacts")
        .join("blake3")
        .join(hex(artifact_hash));
    create_dir_mode(&directory, 0o755)?;

    let mut warnings = crate::atomic::copy_file_atomic_collecting(
        artifact_path,
        &directory.join("plugin.tar.zst"),
    )?;
    let meta = ArtifactMeta {
        tree_hash: tree,
        size_bytes,
        source,
    };
    let bytes = serde_json::to_vec(&meta).map_err(|_| StoreError::Invariant {
        check: "artifact_meta",
    })?;
    warnings.extend(write_atomic_collecting(
        &directory.join("meta.json"),
        &bytes,
    )?);
    Ok(warnings)
}

/// `store/artifacts/blake3/<hash>/meta.json` (`design/47 §2.1`).
///
/// GC reads the same schema back, so the struct lives here rather than being
/// duplicated in `gc.rs`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArtifactMeta {
    pub(crate) tree_hash: Hash,
    size_bytes: u64,
    source: SourceClass,
}

/// Re-hashes an installed tree and compares it with `expected`.
fn verify_tree_at(tree: &Path, expected: Hash) -> Result<(), StoreError> {
    let metadata = fs::symlink_metadata(tree).map_err(|source| io_error(tree, source))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(StoreError::PathEscape { path: "tree" });
    }
    let exclude = manifest_signature_file(tree);
    let actual = tree_hash(tree, exclude.as_ref())?;
    if actual != expected {
        return Err(StoreError::TreeHashMismatch { expected, actual });
    }
    Ok(())
}

/// Reads `[signature].file` from the tree's `plugin.toml`, if it parses.
///
/// A corrupt manifest yields `None`, so the re-hash includes every file and
/// the mismatch is reported rather than the corruption being hidden.
fn manifest_signature_file(tree: &Path) -> Option<SafeRelPath> {
    let bytes = read_bounded(
        &tree.join("plugin.toml"),
        MAX_PLUGIN_TOML_BYTES,
        "plugin.toml",
    )
    .ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    parse_manifest(text)
        .ok()
        .and_then(|manifest| manifest.signature_file)
}

/// Creates a fresh `store/staging/<nonce>` directory.
fn create_staging(store: &Store) -> Result<PathBuf, StoreError> {
    let staging = store.store_cache_dir().join("staging");
    create_dir_mode(&staging, 0o700)?;
    for _ in 0..8 {
        let path = staging.join(nonce());
        match create_dir_mode(&path, 0o700) {
            Ok(()) => return Ok(path),
            Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {
            }
            Err(error) => return Err(error),
        }
    }
    Err(StoreError::Invariant {
        check: "staging_nonce",
    })
}

/// A process-unique staging or trash name.
fn nonce() -> String {
    #[allow(
        clippy::disallowed_methods,
        reason = "the staging nonce requires wall-clock nanoseconds (design/47 §2.5)"
    )]
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let counter = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
    format!("{nanos}-{}-{counter}", std::process::id())
}

fn remove_dir_best_effort(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

/// The 64 lowercase hex digits of a hash, without the `blake3:` prefix.
fn hex(hash: Hash) -> String {
    hash.to_string()["blake3:".len()..].to_owned()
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

    use tempfile::tempdir;

    use super::{MAX_ARCHIVE_FILE_BYTES, check_component, hash_file};
    use crate::manifest::ManifestEntry;
    use crate::safepath::SafeRelPath;
    use crate::{Hash, StoreError};

    fn entry(path: &str, hash: Hash) -> ManifestEntry {
        ManifestEntry {
            kind: String::from("wasm-component"),
            path: Some(SafeRelPath::parse(path).expect("safe path")),
            component_hash: hash,
        }
    }

    #[test]
    fn component_within_the_cap_is_hashed() {
        let dir = tempdir().expect("tempdir");
        let bytes = b"component bytes";
        fs::write(dir.path().join("plugin.wasm"), bytes).expect("component");

        let expected = hash_file(
            &dir.path().join("plugin.wasm"),
            MAX_ARCHIVE_FILE_BYTES,
            "archive.file",
        )
        .expect("hash");

        check_component(dir.path(), &entry("plugin.wasm", expected)).expect("component matches");
    }

    #[test]
    fn component_over_the_cap_is_rejected_before_reading() {
        let dir = tempdir().expect("tempdir");
        let component = dir.path().join("plugin.wasm");
        let file = fs::File::create(&component).expect("create");
        file.set_len(MAX_ARCHIVE_FILE_BYTES + 1)
            .expect("sparse size");

        assert_eq!(
            check_component(dir.path(), &entry("plugin.wasm", Hash::from_bytes([0; 32]))),
            Err(StoreError::LimitExceeded {
                limit: "archive.file"
            })
        );
    }

    #[test]
    fn component_hash_mismatch_is_rejected() {
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("plugin.wasm"), b"component bytes").expect("component");

        assert_eq!(
            check_component(dir.path(), &entry("plugin.wasm", Hash::from_bytes([0; 32]))),
            Err(StoreError::ManifestMismatch {
                field: "component_hash"
            })
        );
    }

    #[test]
    fn hash_file_enforces_the_cap_while_reading() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("data");
        fs::write(&path, b"0123456789").expect("data");

        assert_eq!(
            hash_file(&path, 9, "test.cap"),
            Err(StoreError::LimitExceeded { limit: "test.cap" })
        );
    }
}
