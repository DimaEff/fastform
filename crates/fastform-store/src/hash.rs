//! `Hash`, domain separators and the raw BLAKE3 helpers (`design/47 §3.1`).

use std::fmt;
use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::str::FromStr;

use fastform_api::{InterfaceRef, PluginRef, PrefixVersion};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::StoreError;
use crate::manifest::GenerationPlugin;
use crate::report::QuarantineEntry;
use crate::safepath::SafeRelPath;
use crate::tree::{TreeKind, walk};

/// Domain separator for the canonical tree hash.
pub const TREE_DOMAIN: &[u8] = b"fastform/tree/v1";
/// Domain separator for the target-set hash.
pub const TARGET_DOMAIN: &[u8] = b"fastform/target/v1";
/// Domain separator for the quarantine hash.
pub const QUARANTINE_DOMAIN: &[u8] = b"fastform/quarantine/v1";
/// Domain separator for the signed message.
pub const SIGNATURE_DOMAIN: &[u8] = b"fastform/sig/v1";

/// A BLAKE3 digest.
///
/// Text form is `blake3:` followed by 64 lowercase hexadecimal digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hash([u8; 32]);

impl Hash {
    /// Wraps 32 digest bytes.
    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the 32 digest bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Hash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("blake3:")?;
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for Hash {
    /// Writes the canonical `blake3:<hex>` text form.
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hash {
    /// Parses the canonical `blake3:<hex>` text form.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(D::Error::custom)
    }
}

impl FromStr for Hash {
    type Err = HashParseError;

    /// Parses `blake3:` plus exactly 64 lowercase hexadecimal digits.
    ///
    /// # Errors
    ///
    /// Returns [`HashParseError`] on a missing or wrong prefix, a wrong
    /// length, uppercase digits, or a non-hexadecimal character.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let hex = text.strip_prefix("blake3:").ok_or(HashParseError)?;
        let digits = hex.as_bytes();
        if digits.len() != 64 {
            return Err(HashParseError);
        }
        let mut bytes = [0u8; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            let high = hex_value(digits[index * 2]).ok_or(HashParseError)?;
            let low = hex_value(digits[index * 2 + 1]).ok_or(HashParseError)?;
            *byte = (high << 4) | low;
        }
        Ok(Self(bytes))
    }
}

/// The value that failed to parse as a [`Hash`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HashParseError;

impl fmt::Display for HashParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("expected `blake3:` followed by 64 lowercase hexadecimal digits")
    }
}

impl std::error::Error for HashParseError {}

/// One lowercase hexadecimal digit.
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// The content address of a compressed artifact: raw BLAKE3, no domain.
#[must_use]
pub fn artifact_hash(bytes: &[u8]) -> Hash {
    Hash(*blake3::hash(bytes).as_bytes())
}

/// The raw BLAKE3 of a `config.toml`/`lock.toml` snapshot.
#[must_use]
pub fn bytes_hash(bytes: &[u8]) -> Hash {
    artifact_hash(bytes)
}

/// The canonical tree hash of `root` (`design/47 §3.2`).
///
/// The preimage is `TREE_DOMAIN` followed by one record per directory and
/// regular file, sorted by the bytes of the relative path. Time, uid/gid,
/// creation order and archive order never enter. Exactly the `exclude` path
/// is omitted, so the signature file cannot make its own bytes part of the
/// signed tree identity.
///
/// # Errors
///
/// [`StoreError::Io`] when the tree cannot be read, and the walk's path errors
/// for symlinks, hardlinks, special files, special modes, non-UTF-8 names or
/// case/Unicode-normalization collisions.
pub fn tree_hash(root: &Path, exclude: Option<&SafeRelPath>) -> Result<Hash, StoreError> {
    let entries = walk(root, exclude)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(TREE_DOMAIN);
    let mut buffer = vec![0u8; 64 * 1024];

    for entry in entries {
        hasher.update(&[match entry.kind {
            TreeKind::Directory => b'd',
            TreeKind::File => b'f',
        }]);
        let rel_len = u32::try_from(entry.rel.len()).map_err(|_| StoreError::LimitExceeded {
            limit: "path.length",
        })?;
        hasher.update(&rel_len.to_le_bytes());
        hasher.update(entry.rel.as_bytes());
        hasher.update(&entry.mode.to_le_bytes());
        hasher.update(&entry.len.to_le_bytes());

        if entry.kind == TreeKind::File {
            let mut file = fs::File::open(&entry.path).map_err(|source| StoreError::Io {
                path: entry.path.clone(),
                source,
            })?;
            let mut written = 0u64;
            loop {
                let read = file.read(&mut buffer).map_err(|source| StoreError::Io {
                    path: entry.path.clone(),
                    source,
                })?;
                if read == 0 {
                    break;
                }
                written += read as u64;
                if written > entry.len {
                    return Err(StoreError::Invariant {
                        check: "tree.length_changed",
                    });
                }
                hasher.update(&buffer[..read]);
            }
            if written != entry.len {
                return Err(StoreError::Invariant {
                    check: "tree.length_changed",
                });
            }
        }
    }

    Ok(Hash(*hasher.finalize().as_bytes()))
}

/// The canonical target-set hash (`design/47 §3.4`).
///
/// The preimage is `TARGET_DOMAIN` followed by one canonical CBOR array of
/// plugin maps. Plugins sort by `(id, version)` and every set-like member
/// sorts internally, so host order never changes the result. `artifact_hash`
/// (a compression-dependent cache key) and `tier_label` (diagnostics) are not
/// part of the identity.
#[must_use]
pub fn target_set_hash(plugins: &[GenerationPlugin]) -> Hash {
    Hash(*blake3::hash(&target_preimage(plugins)).as_bytes())
}

/// The quarantine snapshot hash (`design/47 §3.4`).
///
/// Every record participates, including versions outside the current target
/// set; records sort by `(id, version)`.
#[must_use]
pub fn quarantine_hash(entries: &[QuarantineEntry]) -> Hash {
    Hash(*blake3::hash(&quarantine_preimage(entries)).as_bytes())
}

/// `QUARANTINE_DOMAIN || canonical_cbor(sorted [(id, version)])`.
fn quarantine_preimage(entries: &[QuarantineEntry]) -> Vec<u8> {
    let mut sorted: Vec<&QuarantineEntry> = entries.iter().collect();
    sorted.sort_by(|left, right| {
        (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
    });

    let items = sorted
        .iter()
        .map(|entry| {
            cbor_array(vec![
                cbor_tstr(entry.id.as_str()),
                cbor_version(entry.version),
            ])
        })
        .collect();

    let mut preimage = Vec::from(QUARANTINE_DOMAIN);
    preimage.extend_from_slice(&cbor_array(items));
    preimage
}

/// `TARGET_DOMAIN || canonical_cbor(sorted plugins)`.
fn target_preimage(plugins: &[GenerationPlugin]) -> Vec<u8> {
    let mut sorted: Vec<&GenerationPlugin> = plugins.iter().collect();
    sorted.sort_by(|left, right| {
        (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
    });

    let items = sorted.iter().map(|plugin| plugin_cbor(plugin)).collect();
    let mut preimage = Vec::from(TARGET_DOMAIN);
    preimage.extend_from_slice(&cbor_array(items));
    preimage
}

/// One plugin map of the canonical preimage.
fn plugin_cbor(plugin: &GenerationPlugin) -> Vec<u8> {
    let mut interfaces: Vec<&InterfaceRef> = plugin.interfaces.iter().collect();
    interfaces.sort_by(|left, right| {
        (left.name.as_str(), left.version).cmp(&(right.name.as_str(), right.version))
    });
    let interfaces = interfaces
        .into_iter()
        .map(|interface| {
            let mut map = CborMap::new();
            map.put("name", cbor_tstr(interface.name.as_str()));
            map.put("version", cbor_uint(u64::from(interface.version)));
            map.into_bytes()
        })
        .collect();

    let mut capabilities = plugin.capabilities.clone();
    capabilities.sort();
    let capabilities = capabilities
        .iter()
        .map(|capability| cbor_tstr(capability))
        .collect();

    let dependencies = dependencies_cbor(&plugin.dependencies);
    let optional_dependencies = dependencies_cbor(&plugin.optional_dependencies);

    let mut map = CborMap::new();
    map.put("id", cbor_tstr(plugin.id.as_str()));
    map.put("version", cbor_version(plugin.version));
    map.put("source", cbor_tstr(plugin.source.as_str()));
    map.put("enabled", cbor_bool(plugin.enabled));
    map.put("required", cbor_bool(plugin.required));
    map.put("api_level", cbor_uint(u64::from(plugin.api_level)));
    map.put("tree_hash", cbor_bstr(plugin.tree_hash.as_bytes()));
    map.put("settings_hash", cbor_bstr(plugin.settings_hash.as_bytes()));
    map.put("interfaces", cbor_array(interfaces));
    map.put("capabilities", cbor_array(capabilities));
    map.put("dependencies", cbor_array(dependencies));
    map.put("optional_dependencies", cbor_array(optional_dependencies));
    map.into_bytes()
}

/// Sorted dependency maps: `{id, version}`.
fn dependencies_cbor(dependencies: &[PluginRef]) -> Vec<Vec<u8>> {
    let mut sorted: Vec<&PluginRef> = dependencies.iter().collect();
    sorted.sort_by(|left, right| {
        (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
    });
    sorted
        .into_iter()
        .map(|dependency| {
            let mut map = CborMap::new();
            map.put("id", cbor_tstr(dependency.id.as_str()));
            map.put("version", cbor_version(dependency.version));
            map.into_bytes()
        })
        .collect()
}

/// A prefix version as a three-element array of canonical uints.
fn cbor_version(version: PrefixVersion) -> Vec<u8> {
    cbor_array(vec![
        cbor_uint(u64::from(version.major)),
        cbor_uint(u64::from(version.minor)),
        cbor_uint(u64::from(version.patch)),
    ])
}

/// Builds a map whose entries sort by their encoded key bytes.
///
/// The encoded key order is the RFC 8949 §4.2.1 order, not the text order: a
/// one-byte key sorts before a two-byte key even when its text is larger.
#[derive(Debug, Default)]
struct CborMap {
    entries: Vec<(Vec<u8>, Vec<u8>)>,
}

impl CborMap {
    fn new() -> Self {
        Self::default()
    }

    fn put(&mut self, key: &str, value: Vec<u8>) {
        self.entries.push((cbor_tstr(key), value));
    }

    fn into_bytes(mut self) -> Vec<u8> {
        self.entries.sort_by(|left, right| left.0.cmp(&right.0));
        let mut encoded = Vec::new();
        write_head(&mut encoded, 5, self.entries.len() as u64);
        for (key, value) in self.entries {
            encoded.extend_from_slice(&key);
            encoded.extend_from_slice(&value);
        }
        debug_assert!(
            cbor2::validate_slice(&encoded).is_ok(),
            "the canonical CBOR builder produced malformed bytes"
        );
        encoded
    }
}

/// Writes a definite-length CBOR head in the shortest form.
fn write_head(out: &mut Vec<u8>, major: u8, value: u64) {
    let prefix = major << 5;
    if value < 24 {
        out.push(prefix | u8::try_from(value).unwrap_or(23));
    } else if u8::try_from(value).is_ok() {
        out.push(prefix | 0x18);
        out.push(u8::try_from(value).unwrap_or(u8::MAX));
    } else if u16::try_from(value).is_ok() {
        out.push(prefix | 0x19);
        out.extend_from_slice(&u16::try_from(value).unwrap_or(u16::MAX).to_be_bytes());
    } else if u32::try_from(value).is_ok() {
        out.push(prefix | 0x1a);
        out.extend_from_slice(&u32::try_from(value).unwrap_or(u32::MAX).to_be_bytes());
    } else {
        out.push(prefix | 0x1b);
        out.extend_from_slice(&value.to_be_bytes());
    }
}

/// A canonical unsigned integer.
fn cbor_uint(value: u64) -> Vec<u8> {
    let mut encoded = Vec::new();
    write_head(&mut encoded, 0, value);
    encoded
}

/// A canonical byte string.
fn cbor_bstr(value: &[u8]) -> Vec<u8> {
    let mut encoded = Vec::new();
    write_head(&mut encoded, 2, value.len() as u64);
    encoded.extend_from_slice(value);
    encoded
}

/// A canonical text string.
fn cbor_tstr(value: &str) -> Vec<u8> {
    let mut encoded = Vec::new();
    write_head(&mut encoded, 3, value.len() as u64);
    encoded.extend_from_slice(value.as_bytes());
    encoded
}

/// A canonical boolean.
fn cbor_bool(value: bool) -> Vec<u8> {
    vec![if value { 0xf5 } else { 0xf4 }]
}

/// A canonical definite-length array.
fn cbor_array(items: Vec<Vec<u8>>) -> Vec<u8> {
    let mut encoded = Vec::new();
    write_head(&mut encoded, 4, items.len() as u64);
    for item in items {
        encoded.extend_from_slice(&item);
    }
    encoded
}

#[cfg(test)]
mod tests {
    use fastform_api::{InterfaceName, PluginId};

    use super::*;
    use crate::manifest::SourceClass;

    fn plugin_id(text: &str) -> PluginId {
        PluginId::new(text).expect("valid plugin id")
    }

    fn hash(byte: u8) -> Hash {
        Hash::from_bytes([byte; 32])
    }

    fn plugin() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.a"),
            version: PrefixVersion::new(1, 0, 0),
            source: SourceClass::Builtin,
            tier_label: String::from("core"),
            required: true,
            enabled: true,
            api_level: 1,
            artifact_hash: hash(1),
            tree_hash: hash(2),
            interfaces: vec![InterfaceRef {
                name: InterfaceName::new("fastform:brush").expect("valid"),
                version: 1,
            }],
            capabilities: vec![String::from("storage.own")],
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(3),
        }
    }

    #[test]
    fn preimage_is_canonical_cbor() {
        let preimage = target_preimage(&[plugin()]);
        let cbor = preimage.strip_prefix(TARGET_DOMAIN).expect("domain");
        cbor2::validate_slice(cbor).expect("well-formed canonical CBOR");
    }

    #[test]
    fn uint_heads_use_the_shortest_form() {
        assert_eq!(cbor_uint(0), [0x00]);
        assert_eq!(cbor_uint(23), [0x17]);
        assert_eq!(cbor_uint(24), [0x18, 24]);
        assert_eq!(cbor_uint(256), [0x19, 0x01, 0x00]);
        assert_eq!(cbor_uint(65_536), [0x1a, 0x00, 0x01, 0x00, 0x00]);
    }

    #[test]
    fn map_keys_sort_by_encoded_bytes() {
        let mut map = CborMap::new();
        map.put("b", cbor_uint(2));
        map.put("a", cbor_uint(1));
        let encoded = map.into_bytes();
        // map(2), "a", 1, "b", 2
        assert_eq!(encoded, [0xa2, 0x61, b'a', 0x01, 0x61, b'b', 0x02]);
    }

    #[test]
    fn encoded_key_order_is_not_text_order() {
        // Text order puts "aa" first; the RFC 8949 §4.2.1 encoded order puts
        // the one-byte key "b" first. A text-order regression must fail.
        let mut map = CborMap::new();
        map.put("aa", cbor_uint(2));
        map.put("b", cbor_uint(1));
        let encoded = map.into_bytes();
        assert_eq!(encoded, [0xa2, 0x61, b'b', 0x01, 0x62, b'a', b'a', 0x02]);

        let reference = cbor2::to_canonical_vec(&cbor2::Value::Map(vec![
            (reference_text("aa"), reference_uint(2)),
            (reference_text("b"), reference_uint(1)),
        ]))
        .expect("canonical CBOR");
        assert_eq!(encoded, reference);
    }

    // Golden vectors pin the identity bytes. They are deliberately explicit:
    // a change here means every existing generation becomes a new goal and
    // must be a reviewed format decision, not an incidental refactor.

    fn golden_plugin_a() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.a"),
            version: PrefixVersion::new(0, 9, 0),
            source: SourceClass::Builtin,
            tier_label: String::from("core"),
            required: true,
            enabled: true,
            api_level: 1,
            artifact_hash: hash(0xa0),
            tree_hash: hash(0xa1),
            interfaces: vec![
                InterfaceRef {
                    name: InterfaceName::new("fastform:brush").expect("valid"),
                    version: 2,
                },
                InterfaceRef {
                    name: InterfaceName::new("fastform:selection").expect("valid"),
                    version: 1,
                },
            ],
            capabilities: vec![
                String::from("storage.own"),
                String::from("document.read=all"),
                String::from("permissions.network=[a.example,b.example]"),
            ],
            dependencies: vec![PluginRef {
                id: plugin_id("com.example.zz"),
                version: PrefixVersion::new(1, 0, 0),
            }],
            optional_dependencies: vec![PluginRef {
                id: plugin_id("com.example.optional"),
                version: PrefixVersion::new(2, 3, 4),
            }],
            settings_hash: hash(0xa2),
        }
    }

    fn golden_plugin_b() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.zz"),
            version: PrefixVersion::new(1, 0, 0),
            source: SourceClass::Local,
            tier_label: String::from("local"),
            required: false,
            enabled: true,
            api_level: 1,
            artifact_hash: hash(0xb0),
            tree_hash: hash(0xb1),
            interfaces: Vec::new(),
            capabilities: Vec::new(),
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(0xb2),
        }
    }

    /// Ids of equal length exercise a stable sort; the long id exercises
    /// lengths above one byte of CBOR text head.
    fn golden_plugin_c() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.equal.aa"),
            version: PrefixVersion::new(3, 4, 5),
            source: SourceClass::File,
            tier_label: String::from("local"),
            required: false,
            enabled: false,
            api_level: 1,
            artifact_hash: hash(0xc0),
            tree_hash: hash(0xc1),
            interfaces: Vec::new(),
            capabilities: vec![String::from("ui.panel=none")],
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(0xc2),
        }
    }

    fn golden_plugin_d() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.equal.bb"),
            version: PrefixVersion::new(3, 4, 5),
            source: SourceClass::Channel,
            tier_label: String::from("community"),
            required: true,
            enabled: true,
            api_level: 1,
            artifact_hash: hash(0xd0),
            tree_hash: hash(0xd1),
            interfaces: vec![InterfaceRef {
                name: InterfaceName::new("fastform:geometry").expect("valid"),
                version: 65_535,
            }],
            capabilities: Vec::new(),
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(0xd2),
        }
    }

    fn golden_plugin_long() -> GenerationPlugin {
        GenerationPlugin {
            id: plugin_id("com.example.a.very.long.reverse.dns.plugin.identifier.for.identity"),
            version: PrefixVersion::new(65_535, 65_535, 65_535),
            source: SourceClass::Local,
            tier_label: String::from("local"),
            required: true,
            enabled: true,
            api_level: 1,
            artifact_hash: hash(0xe0),
            tree_hash: hash(0xe1),
            interfaces: Vec::new(),
            capabilities: Vec::new(),
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(0xe2),
        }
    }

    fn golden_target_sets() -> Vec<(&'static str, Vec<GenerationPlugin>)> {
        vec![
            ("empty", Vec::new()),
            ("single", vec![golden_plugin_a()]),
            (
                "pair",
                vec![golden_plugin_b(), golden_plugin_long(), golden_plugin_a()],
            ),
            (
                "equal-length-ids",
                vec![
                    golden_plugin_d(),
                    golden_plugin_c(),
                    golden_plugin_a(),
                    golden_plugin_b(),
                ],
            ),
        ]
    }

    fn golden_entry(
        id: &str,
        version: PrefixVersion,
        failures: u32,
    ) -> crate::report::QuarantineEntry {
        crate::report::QuarantineEntry {
            id: plugin_id(id),
            version,
            reason: crate::report::QuarantineReason::Manual,
            first_seen_at_unix: 1_790_000_000,
            failures,
        }
    }

    fn golden_quarantine_sets() -> Vec<(&'static str, Vec<crate::report::QuarantineEntry>)> {
        vec![
            ("empty", Vec::new()),
            (
                "pair",
                vec![
                    golden_entry("com.example.zz", PrefixVersion::new(1, 0, 0), 2),
                    golden_entry("com.example.a", PrefixVersion::new(0, 9, 0), 1),
                ],
            ),
            (
                "version-order",
                vec![
                    golden_entry("com.example.a", PrefixVersion::new(2, 0, 0), 3),
                    golden_entry("com.example.a", PrefixVersion::new(1, 0, 0), 1),
                ],
            ),
        ]
    }

    fn reference_uint(value: u64) -> cbor2::Value {
        cbor2::Value::Integer(cbor2::value::Integer::from(value))
    }

    fn reference_text(value: &str) -> cbor2::Value {
        cbor2::Value::Text(value.to_owned())
    }

    fn reference_version(version: PrefixVersion) -> cbor2::Value {
        cbor2::Value::Array(vec![
            reference_uint(u64::from(version.major)),
            reference_uint(u64::from(version.minor)),
            reference_uint(u64::from(version.patch)),
        ])
    }

    fn reference_dependencies(dependencies: &[PluginRef]) -> cbor2::Value {
        let mut sorted: Vec<&PluginRef> = dependencies.iter().collect();
        sorted.sort_by(|left, right| {
            (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
        });
        cbor2::Value::Array(
            sorted
                .into_iter()
                .map(|dependency| {
                    cbor2::Value::Map(vec![
                        (reference_text("id"), reference_text(dependency.id.as_str())),
                        (
                            reference_text("version"),
                            reference_version(dependency.version),
                        ),
                    ])
                })
                .collect(),
        )
    }

    fn reference_plugin(plugin: &GenerationPlugin) -> cbor2::Value {
        let mut interfaces: Vec<&InterfaceRef> = plugin.interfaces.iter().collect();
        interfaces.sort_by(|left, right| {
            (left.name.as_str(), left.version).cmp(&(right.name.as_str(), right.version))
        });
        let interfaces = cbor2::Value::Array(
            interfaces
                .into_iter()
                .map(|interface| {
                    cbor2::Value::Map(vec![
                        (
                            reference_text("name"),
                            reference_text(interface.name.as_str()),
                        ),
                        (
                            reference_text("version"),
                            reference_uint(u64::from(interface.version)),
                        ),
                    ])
                })
                .collect(),
        );

        let mut capabilities = plugin.capabilities.clone();
        capabilities.sort();
        let capabilities = cbor2::Value::Array(
            capabilities
                .iter()
                .map(|capability| reference_text(capability))
                .collect(),
        );

        cbor2::Value::Map(vec![
            (reference_text("id"), reference_text(plugin.id.as_str())),
            (reference_text("version"), reference_version(plugin.version)),
            (
                reference_text("source"),
                reference_text(plugin.source.as_str()),
            ),
            (
                reference_text("enabled"),
                cbor2::Value::Bool(plugin.enabled),
            ),
            (
                reference_text("required"),
                cbor2::Value::Bool(plugin.required),
            ),
            (
                reference_text("api_level"),
                reference_uint(u64::from(plugin.api_level)),
            ),
            (
                reference_text("tree_hash"),
                cbor2::Value::Bytes(plugin.tree_hash.as_bytes().to_vec()),
            ),
            (
                reference_text("settings_hash"),
                cbor2::Value::Bytes(plugin.settings_hash.as_bytes().to_vec()),
            ),
            (reference_text("interfaces"), interfaces),
            (reference_text("capabilities"), capabilities),
            (
                reference_text("dependencies"),
                reference_dependencies(&plugin.dependencies),
            ),
            (
                reference_text("optional_dependencies"),
                reference_dependencies(&plugin.optional_dependencies),
            ),
        ])
    }

    fn reference_target(plugins: &[GenerationPlugin]) -> Vec<u8> {
        let mut sorted: Vec<&GenerationPlugin> = plugins.iter().collect();
        sorted.sort_by(|left, right| {
            (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
        });
        let items: Vec<cbor2::Value> = sorted.into_iter().map(reference_plugin).collect();
        cbor2::to_canonical_vec(&cbor2::Value::Array(items)).expect("canonical target CBOR")
    }

    fn reference_quarantine(entries: &[crate::report::QuarantineEntry]) -> Vec<u8> {
        let mut sorted: Vec<&crate::report::QuarantineEntry> = entries.iter().collect();
        sorted.sort_by(|left, right| {
            (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version))
        });
        let items: Vec<cbor2::Value> = sorted
            .into_iter()
            .map(|entry| {
                cbor2::Value::Array(vec![
                    reference_text(entry.id.as_str()),
                    reference_version(entry.version),
                ])
            })
            .collect();
        cbor2::to_canonical_vec(&cbor2::Value::Array(items)).expect("canonical quarantine CBOR")
    }

    #[test]
    fn manual_preimage_matches_cbor2_rfc8949_bytewise_order() {
        for (name, plugins) in golden_target_sets() {
            let preimage = target_preimage(&plugins);
            let cbor = preimage.strip_prefix(TARGET_DOMAIN).expect("domain");
            assert_eq!(cbor, reference_target(&plugins), "target set {name}");
        }
        for (name, entries) in golden_quarantine_sets() {
            let preimage = quarantine_preimage(&entries);
            let cbor = preimage.strip_prefix(QUARANTINE_DOMAIN).expect("domain");
            assert_eq!(cbor, reference_quarantine(&entries), "quarantine {name}");
        }
    }

    #[test]
    fn golden_identity_hashes_are_pinned() {
        let mut actual = Vec::new();
        for (_, plugins) in golden_target_sets() {
            actual.push(target_set_hash(&plugins).to_string());
        }
        for (_, entries) in golden_quarantine_sets() {
            actual.push(quarantine_hash(&entries).to_string());
        }

        let expected = vec![
            "blake3:8464d321a14bf1c3af15d104f8238faefaf30d7f78a6ca4d3b8f068fe1b739df",
            "blake3:f1a807347c14ee9a390a7dd012e23d4dac248588d5ac4f45f916b09d76772f16",
            "blake3:520ffcde634d1fd818a2eb97adaf752a8cc061c5489b0160249136d25ce777c0",
            "blake3:864e3cb4382f875f43484f728c72486a15584b422adb8269a0c9881ff7070e2e",
            "blake3:5893a661531c5305c657d3be91c952f3bac92a6bb9e2e97a8830124f6f222972",
            "blake3:b9b4d10860b462a9459e2be57b4d0819aaba87de625f8f020a43fabf2ed128c4",
            "blake3:517da3a0131820037b3e91bd2cb3eaccb33be3e75ecc035596c31d8f43ac9f35",
        ];
        assert_eq!(actual, expected, "{actual:#?}");
    }
}
