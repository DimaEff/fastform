//! `fastform.lock`: the exact plugin set a build saw.
//!
//! The lock is deterministic: packages sort by `(id, version)` and channels by
//! `url`. `generated_by` is diagnostic and never part of a reproducibility
//! comparison; boot never rewrites the lock.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::capabilities::HostRequirements;
use crate::manifest::Tier;

/// A lockfile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// Lock format version.
    pub lock_version: u32,
    /// Tool that wrote the lock; diagnostic only.
    pub generated_by: String,
    /// Hash of the resolved config this lock was built for.
    pub config_hash: String,
    /// Host API level.
    pub host_api: u32,
    /// Channel indexes the build consulted.
    #[serde(rename = "channel", default)]
    pub channels: Vec<Channel>,
    /// Resolved packages.
    #[serde(rename = "package", default)]
    pub packages: Vec<Package>,
}

/// One signed channel index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// Index URL.
    pub url: String,
    /// BLAKE3 of the index bytes.
    pub index_hash: String,
    /// Signature over the index.
    pub index_signature: String,
}

/// One locked plugin package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// Plugin id.
    pub id: String,
    /// Exact version.
    pub version: String,
    /// API level the plugin is built against.
    pub api_level: u32,
    /// Verified tier.
    pub tier: Tier,
    /// Source selector.
    pub source: String,
    /// BLAKE3 of the compressed artifact.
    pub artifact_hash: String,
    /// BLAKE3 of the canonical tree; the signature covers this.
    pub tree_hash: String,
    /// Artifact size in bytes.
    pub size_bytes: u64,
    /// Interfaces the plugin provides.
    pub interfaces: Vec<String>,
    /// Capabilities the plugin declares.
    pub capabilities: Vec<String>,
    /// Host features the schema-2 manifest requires (`design/48 §4.9`).
    #[serde(default, skip_serializing_if = "HostRequirements::is_empty")]
    pub host_requirements: HostRequirements,
    /// Exact dependencies as `id@version`.
    pub dependencies: Vec<String>,
    /// Signature over `plugin.toml` plus `tree_hash`.
    pub signature: String,
    /// Whether the version is yanked from new resolutions.
    pub yanked: bool,
}

impl Lock {
    /// A small valid lock used by the contract tests.
    #[must_use]
    pub fn fixture() -> Self {
        Self {
            lock_version: 1,
            generated_by: String::from("fastform 0.4.0"),
            config_hash: String::from(
                "blake3:2d9a2f2e6a0c1f7b3f4d5c6b7a8091a2b3c4d5e6f708192a3b4c5d6e7f80912a",
            ),
            host_api: 1,
            channels: vec![
                Channel {
                    url: String::from("https://plugins.fastform.app/index/v1"),
                    index_hash: String::from(
                        "blake3:aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31aa31",
                    ),
                    index_signature: String::from("minisig:RWSfixture"),
                },
                Channel {
                    url: String::from("https://mirror.example.com/index/v1"),
                    index_hash: String::from(
                        "blake3:bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42bb42",
                    ),
                    index_signature: String::from("minisig:RWTfixture"),
                },
            ],
            packages: vec![
                Package {
                    id: String::from("com.example.util.geometry"),
                    version: String::from("1.2.0"),
                    api_level: 1,
                    tier: Tier::Verified,
                    source: String::from("channel:stable"),
                    artifact_hash: String::from(
                        "blake3:1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d1c0d",
                    ),
                    tree_hash: String::from(
                        "blake3:44e144e144e144e144e144e144e144e144e144e144e144e144e144e144e144e1",
                    ),
                    size_bytes: 88_120,
                    interfaces: vec![String::from("fastform:geometry@1")],
                    capabilities: Vec::new(),
                    host_requirements: HostRequirements::default(),
                    dependencies: Vec::new(),
                    signature: String::from("minisig:RWUfixture"),
                    yanked: false,
                },
                Package {
                    id: String::from("com.example.brush.pencil-texture"),
                    version: String::from("1.3.0"),
                    api_level: 1,
                    tier: Tier::Community,
                    source: String::from("channel:stable"),
                    artifact_hash: String::from(
                        "blake3:9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c9f2c",
                    ),
                    tree_hash: String::from(
                        "blake3:7a107a107a107a107a107a107a107a107a107a107a107a107a107a107a107a10",
                    ),
                    size_bytes: 412_336,
                    interfaces: vec![String::from("fastform:brush@1")],
                    capabilities: vec![
                        String::from("document.read=selection"),
                        String::from("document.write=own-layer"),
                        String::from("storage.own"),
                    ],
                    host_requirements: HostRequirements::default(),
                    dependencies: vec![String::from("com.example.util.geometry@1.2.0")],
                    signature: String::from("minisig:RWTfixture"),
                    yanked: false,
                },
            ],
        }
    }

    /// Packages sorted by `(id, version)`, the reproducible order.
    #[must_use]
    pub fn sorted_packages(&self) -> Vec<Package> {
        let mut packages = self.packages.clone();
        packages.sort_by(|left, right| {
            left.id
                .cmp(&right.id)
                .then_with(|| left.version.cmp(&right.version))
        });
        packages
    }

    /// Channels sorted by `url`, the reproducible order.
    #[must_use]
    pub fn sorted_channels(&self) -> Vec<Channel> {
        let mut channels = self.channels.clone();
        channels.sort_by(|left, right| left.url.cmp(&right.url));
        channels
    }

    /// The reproducible form: packages sorted by `(id, version)` and channels
    /// by `url`.
    ///
    /// `generated_by` is diagnostic and is left untouched; comparisons that
    /// must ignore it use [`Lock::reproducible_eq`].
    #[must_use]
    pub fn canonical(&self) -> Self {
        Self {
            lock_version: self.lock_version,
            generated_by: self.generated_by.clone(),
            config_hash: self.config_hash.clone(),
            host_api: self.host_api,
            channels: self.sorted_channels(),
            packages: self.sorted_packages(),
        }
    }

    /// Serializes the canonical form; this is the lock writer.
    ///
    /// # Errors
    ///
    /// Returns the TOML serialization error, which the concrete types make
    /// unreachable in practice.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string(&self.canonical())
    }

    /// True when two locks describe the same build.
    ///
    /// This is the `--frozen` comparison: array order is normalized and
    /// `generated_by` is ignored, because it names the tool, not the build.
    #[must_use]
    pub fn reproducible_eq(&self, other: &Self) -> bool {
        let mut left = self.canonical();
        let mut right = other.canonical();
        left.generated_by.clear();
        right.generated_by.clear();
        left == right
    }
}
