//! Lock fixture -> `TargetSet` end to end, the shared host-adapter grammar and
//! the lock-only generation (`design/47 §8.1`, §8.1a, §8.4, §9.6).
//!
//! The store never reads `lock.toml`; this harness is the host that turns the
//! compose lock into store input types. `fastform-compose` is a dev-dependency
//! of this crate only, so the store still depends on `fastform-api` alone.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fastform_api::PrefixVersion;
use fastform_compose::Lock;
use fastform_compose::lock::Package;
use fastform_compose::manifest::Tier;
use fastform_store::{
    Activation, BootInput, BootOptions, BundleInventory, GenerationPlugin, GenerationSpec, Hash,
    LockSnapshot, OpenOptions, ProfileName, Reason, SourceClass, Store, StoreError, TargetSet,
    bytes_hash, parse_interface_ref, parse_plugin_ref,
};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate lives under crates/")
        .to_path_buf()
}

fn open(root: &Path) -> Store {
    Store::open(
        root,
        ProfileName::new("default").expect("valid profile"),
        BundleInventory::empty(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )
    .expect("open store")
}

fn hash(byte: u8) -> Hash {
    Hash::from_bytes([byte; 32])
}

/// One `host_adapter.tsv` row.
#[derive(Debug)]
struct AdapterRow {
    name: String,
    kind: String,
    input: String,
    expected: String,
    error: String,
}

/// Number of vectors the shared grammar pins. Deleting a row is a contract
/// change, not a silent reduction of coverage.
const ADAPTER_VECTORS: usize = 19;

fn adapter_rows(path: &Path) -> Vec<AdapterRow> {
    let text = std::fs::read_to_string(path).expect("host adapter fixture");
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut columns = line.split('\t');
        let name = columns.next().expect("name column").to_owned();
        let kind = columns.next().expect("kind column").to_owned();
        let input = columns.next().expect("input column").to_owned();
        let expected = columns.next().expect("expected column").to_owned();
        // The fifth column is optional; a success row may omit it entirely.
        let error = columns.next().unwrap_or("").to_owned();
        assert!(columns.next().is_none(), "{name}: extra column");
        rows.push(AdapterRow {
            name,
            kind,
            input,
            expected,
            error,
        });
    }
    assert_eq!(rows.len(), ADAPTER_VECTORS, "fixture vector count");
    rows
}

#[test]
fn host_adapter_vectors() {
    let spec = build_spec_from_fixture("contracts/fixtures/store/host_adapter.tsv");
    let parsed = parse_plugin_ref("com.example.a@1.2.3").expect("valid plugin ref");
    assert_eq!(parsed.version, PrefixVersion::new(1, 2, 3));
    assert_eq!(spec.target.plugins().len(), 2);
    assert!(spec.validate().is_ok());
}

/// The adapter reads the shared grammar before building any spec: an unknown
/// spelling is an error before `install_artifact`, never a silent skip.
fn build_spec_from_fixture(relative: &str) -> GenerationSpec {
    let path = workspace_root().join(relative);
    assert!(path.is_file(), "{} is missing", path.display());
    check_adapter_vectors(&path);
    spec_from_lock(&Lock::fixture())
}

fn check_adapter_vectors(path: &Path) {
    for row in adapter_rows(path) {
        match row.kind.as_str() {
            "plugin" => check_plugin_row(&row),
            "interface" => check_interface_row(&row),
            other => panic!("{}: unknown kind `{other}`", row.name),
        }
    }
}

fn check_plugin_row(row: &AdapterRow) {
    match parse_plugin_ref(&row.input) {
        Ok(parsed) => {
            assert!(row.error.is_empty(), "{}: unexpected success", row.name);
            let expected = format!(
                "{}|{}|{}|{}",
                parsed.id.as_str(),
                parsed.version.major,
                parsed.version.minor,
                parsed.version.patch
            );
            assert_eq!(expected, row.expected, "{}", row.name);
        }
        Err(error) => {
            assert_eq!(row.error, "invalid_argument", "{}", row.name);
            assert!(
                matches!(error, StoreError::InvalidArgument { .. }),
                "{}: {error:?}",
                row.name
            );
        }
    }
}

fn check_interface_row(row: &AdapterRow) {
    match parse_interface_ref(&row.input) {
        Ok(parsed) => {
            assert!(row.error.is_empty(), "{}: unexpected success", row.name);
            let expected = format!("{}|{}", parsed.name.as_str(), parsed.version);
            assert_eq!(expected, row.expected, "{}", row.name);
        }
        Err(error) => {
            assert_eq!(row.error, "invalid_argument", "{}", row.name);
            assert!(
                matches!(error, StoreError::InvalidArgument { .. }),
                "{}: {error:?}",
                row.name
            );
        }
    }
}

/// Opaque lock token for the host stand-in.
///
/// M3 has no lock writer (`design/47 §8.5`), so no component computes the
/// §8.4 semantic `lock_hash` yet. This byte hash of the canonical lock TOML is
/// explicitly not that hash: it only makes two snapshots distinct for the
/// target-set adapter, which never boots the fixture lock.
fn opaque_lock_hash(lock_toml: &str) -> Hash {
    bytes_hash(lock_toml.as_bytes())
}

/// The host side of §8.1: lock packages become `GenerationPlugin`s, the
/// target set is topologically ordered, and only exact references get in.
fn spec_from_lock(lock: &Lock) -> GenerationSpec {
    let lock_toml = lock.to_toml().expect("lock fixture serializes");
    let plugins = topo_order(lock)
        .into_iter()
        .map(plugin_from_package)
        .collect::<Vec<_>>();
    let target = TargetSet::new(plugins).expect("lock fixture is a valid target set");
    GenerationSpec {
        host_api: 1,
        config_hash: lock.config_hash.parse().expect("lock fixture config hash"),
        lock_hash: opaque_lock_hash(&lock_toml),
        reason: Reason::Boot,
        target,
        snapshot: LockSnapshot {
            config_toml: b"config_version = 1\nhost_api = 1\n".to_vec(),
            lock_toml: lock_toml.into_bytes(),
        },
    }
}

fn plugin_from_package(package: &Package) -> GenerationPlugin {
    let reference = parse_plugin_ref(&format!("{}@{}", package.id, package.version))
        .expect("lock package reference");
    let dependencies = package
        .dependencies
        .iter()
        .map(|text| parse_plugin_ref(text).expect("lock dependency reference"))
        .collect();
    let interfaces = package
        .interfaces
        .iter()
        .map(|text| parse_interface_ref(text).expect("lock interface reference"))
        .collect();
    GenerationPlugin {
        id: reference.id,
        version: reference.version,
        source: source_class(&package.source),
        tier_label: tier_label(package.tier).to_owned(),
        required: true,
        enabled: true,
        api_level: package.api_level,
        artifact_hash: package
            .artifact_hash
            .parse()
            .expect("fixture artifact hash"),
        tree_hash: package.tree_hash.parse().expect("fixture tree hash"),
        interfaces,
        capabilities: package.capabilities.clone(),
        dependencies,
        optional_dependencies: Vec::new(),
        settings_hash: bytes_hash(
            format!("settings:{}@{}", package.id, package.version).as_bytes(),
        ),
    }
}

fn source_class(source: &str) -> SourceClass {
    if source == "builtin" {
        SourceClass::Builtin
    } else if source.starts_with("channel:") {
        SourceClass::Channel
    } else if source.starts_with("local:") || source == "local" {
        SourceClass::Local
    } else {
        SourceClass::File
    }
}

fn tier_label(tier: Tier) -> &'static str {
    match tier {
        Tier::Core => "core",
        Tier::Verified => "verified",
        Tier::Community => "community",
        Tier::Local => "local",
    }
}

/// DFS over `dependencies`, ties broken by id (`design/47 §8.1` step 6).
fn topo_order(lock: &Lock) -> Vec<&Package> {
    let mut packages = lock.packages.iter().collect::<Vec<_>>();
    packages.sort_by(|left, right| left.id.cmp(&right.id));

    let mut ordered = Vec::new();
    let mut done = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    for package in &packages {
        visit(package, &packages, &mut done, &mut visiting, &mut ordered);
    }
    ordered
}

fn visit<'a>(
    package: &'a Package,
    packages: &[&'a Package],
    done: &mut BTreeSet<String>,
    visiting: &mut BTreeSet<String>,
    ordered: &mut Vec<&'a Package>,
) {
    if done.contains(&package.id) {
        return;
    }
    assert!(
        visiting.insert(package.id.clone()),
        "dependency cycle at {}",
        package.id
    );
    for dependency in &package.dependencies {
        let reference = parse_plugin_ref(dependency).expect("lock dependency reference");
        if let Some(found) = packages
            .iter()
            .find(|candidate| candidate.id == reference.id.as_str())
        {
            assert_eq!(
                found.version,
                format!(
                    "{}.{}.{}",
                    reference.version.major, reference.version.minor, reference.version.patch
                ),
                "exact dependency version"
            );
            visit(found, packages, done, visiting, ordered);
        }
    }
    visiting.remove(&package.id);
    done.insert(package.id.clone());
    ordered.push(package);
}

#[test]
fn adapter_builds_topological_order() {
    let spec = spec_from_lock(&Lock::fixture());
    let ids = spec
        .target
        .plugins()
        .iter()
        .map(|plugin| plugin.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            "com.example.util.geometry",
            "com.example.brush.pencil-texture"
        ]
    );
}

#[test]
fn adapter_keeps_interface_versions() {
    let spec = spec_from_lock(&Lock::fixture());
    let pencil = spec
        .target
        .plugins()
        .iter()
        .find(|plugin| plugin.id.as_str() == "com.example.brush.pencil-texture")
        .expect("fixture plugin");
    assert_eq!(pencil.interfaces.len(), 1);
    assert_eq!(pencil.interfaces[0].name.as_str(), "fastform:brush");
    assert_eq!(pencil.interfaces[0].version, 1);
}

fn empty_spec(reason: Reason, lock_hash: Hash, lock_toml: &[u8]) -> GenerationSpec {
    GenerationSpec {
        host_api: 1,
        config_hash: hash(0x11),
        lock_hash,
        reason,
        target: TargetSet::new(Vec::new()).expect("empty target set"),
        snapshot: LockSnapshot {
            config_toml: b"[profile]\nname = \"default\"\n".to_vec(),
            lock_toml: lock_toml.to_vec(),
        },
    }
}

fn commit(store: &mut Store, activation: &Activation) {
    store.commit(activation).expect("commit");
}

#[test]
fn lock_only_change_creates_reason_lock() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open(root.path());

    let first = empty_spec(Reason::Boot, hash(0x21), b"[lock]\nfirst\n");
    let report = store
        .boot(&BootOptions::default(), BootInput::Resolved(&first))
        .expect("first boot");
    commit(&mut store, &report.activation);

    // Same config and target; only the semantic lock hash moved (§8.4).
    let second = empty_spec(Reason::Lock, hash(0x22), b"[lock]\nsecond\n");
    let report = store
        .boot(&BootOptions::default(), BootInput::Resolved(&second))
        .expect("second boot");
    let generation = match &report.activation {
        Activation::Trial { generation, .. } => *generation,
        other => panic!("expected a trial, got {other:?}"),
    };
    assert_eq!(generation.get(), 2);
    let manifest = store.load_generation(generation).expect("generation");
    assert_eq!(manifest.reason, Reason::Lock);
    assert_eq!(manifest.lock_hash, hash(0x22));
}

#[test]
fn boot_never_writes_lock() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut store = open(root.path());
    let config = store.profile_dir().join("config.toml");
    let lock = store.profile_dir().join("lock.toml");
    std::fs::write(&config, b"[profile]\nname = \"default\"\n").expect("live config");
    std::fs::write(&lock, b"[lock]\nlive\n").expect("live lock");
    let before = std::fs::read(&lock).expect("live lock bytes");

    let spec = empty_spec(Reason::Boot, bytes_hash(&before), &before);
    store
        .boot(&BootOptions::default(), BootInput::Resolved(&spec))
        .expect("boot");

    assert_eq!(std::fs::read(&lock).expect("live lock bytes"), before);
}
