//! Versioned plugin and interface references, media types and sampling.

use alloc::string::String;

/// The longest plugin id, in bytes.
const MAX_PLUGIN_ID_LEN: usize = 96;

/// The longest media type, in bytes.
const MAX_MEDIA_TYPE_LEN: usize = 64;

/// True for the `[a-z0-9.-]` bytes allowed in a plugin or interface segment.
fn is_segment_byte(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.' || byte == b'-'
}

/// True for the bytes allowed in a media type.
///
/// The set is the `RFC 6838` restricted-name character set, restricted to
/// lowercase because `design/45 §2.3` fixes lowercase media types.
fn is_media_type_byte(byte: u8) -> bool {
    byte.is_ascii_lowercase()
        || byte.is_ascii_digit()
        || matches!(
            byte,
            b'!' | b'#' | b'$' | b'&' | b'^' | b'_' | b'.' | b'+' | b'-'
        )
}

/// A plugin identifier: a reverse-DNS name over `[a-z0-9.-]`, at most 96
/// bytes.
///
/// Comparison is bytewise; no Unicode normalization is applied.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginId(String);

impl PluginId {
    /// Parses a plugin id.
    ///
    /// Returns `None` unless the id is non-empty, at most 96 bytes, uses only
    /// `[a-z0-9.-]`, contains at least one dot, and has no empty segment.
    #[must_use]
    pub fn new(id: &str) -> Option<Self> {
        let bytes = id.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_PLUGIN_ID_LEN {
            return None;
        }
        if !bytes.iter().all(|&byte| is_segment_byte(byte)) {
            return None;
        }
        if !id.contains('.') || id.split('.').any(str::is_empty) {
            return None;
        }
        Some(Self(String::from(id)))
    }

    /// Returns the id as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A borrowed [`PluginId`] for trait boundaries; it never allocates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginIdRef<'a>(pub &'a str);

impl<'a> PluginIdRef<'a> {
    /// Returns the borrowed id.
    #[must_use]
    pub const fn as_str(self) -> &'a str {
        self.0
    }
}

/// An exact plugin version: a semver subset without pre-release or build
/// parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PrefixVersion {
    /// Major version.
    pub major: u16,
    /// Minor version.
    pub minor: u16,
    /// Patch version.
    pub patch: u16,
}

impl PrefixVersion {
    /// Creates an exact version.
    #[must_use]
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

/// A plugin identity: its id and exact version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginRef {
    /// Plugin id.
    pub id: PluginId,
    /// Exact plugin version.
    pub version: PrefixVersion,
}

/// An interface name: `namespace:name`, both segments over `[a-z0-9.-]`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InterfaceName(String);

impl InterfaceName {
    /// Parses an interface name.
    ///
    /// Returns `None` unless the name is `namespace:name` with exactly one
    /// colon and both segments non-empty and over `[a-z0-9.-]`.
    #[must_use]
    pub fn new(name: &str) -> Option<Self> {
        let (namespace, item) = name.split_once(':')?;
        if namespace.is_empty() || item.is_empty() || item.contains(':') {
            return None;
        }
        if !namespace.bytes().all(is_segment_byte) || !item.bytes().all(is_segment_byte) {
            return None;
        }
        Some(Self(String::from(name)))
    }

    /// Returns the name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An interface identity: its name and the minimum `api_level` it needs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InterfaceRef {
    /// Interface name.
    pub name: InterfaceName,
    /// Minimum interface version.
    pub version: u16,
}

/// A media type: `type/subtype`, lowercase, at most 64 bytes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MediaType(String);

impl MediaType {
    /// Parses a media type.
    ///
    /// Returns `None` unless the value is `type/subtype` with exactly one
    /// slash, both parts non-empty and starting with an `ASCII` alphanumeric
    /// byte, both over the lowercase `RFC 6838` restricted-name set, and the
    /// whole value at most 64 bytes.
    #[must_use]
    pub fn new(media_type: &str) -> Option<Self> {
        let bytes = media_type.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_MEDIA_TYPE_LEN {
            return None;
        }
        let (kind, subtype) = media_type.split_once('/')?;
        if kind.is_empty() || subtype.is_empty() || subtype.contains('/') {
            return None;
        }
        let kind_starts_alphanumeric = kind
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric);
        let subtype_starts_alphanumeric = subtype
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric);
        if !kind_starts_alphanumeric || !subtype_starts_alphanumeric {
            return None;
        }
        if !kind.bytes().all(is_media_type_byte) || !subtype.bytes().all(is_media_type_byte) {
            return None;
        }
        Some(Self(String::from(media_type)))
    }

    /// Returns the media type as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InterfaceName, InterfaceRef, MediaType, PluginId, PluginIdRef, PluginRef, PrefixVersion,
    };
    use alloc::string::String;

    #[test]
    fn plugin_id_accepts_reverse_dns_only() {
        let id = PluginId::new("com.example.brush").expect("valid reverse-DNS id");
        assert_eq!(id.as_str(), "com.example.brush");
        assert_eq!(
            PluginIdRef("com.example.brush").as_str(),
            "com.example.brush"
        );
        assert!(PluginId::new("").is_none());
        assert!(PluginId::new("pencil").is_none());
        assert!(PluginId::new("com..example").is_none());
        assert!(PluginId::new(".com").is_none());
        assert!(PluginId::new("com.").is_none());
        assert!(PluginId::new("Com.example").is_none());
        assert!(PluginId::new("com_example.brush").is_none());
        let too_long = String::from("com.") + &"a".repeat(93);
        assert_eq!(too_long.len(), 97);
        assert!(PluginId::new(&too_long).is_none());
        assert!(PluginId::new(&too_long[..96]).is_some());
    }

    #[test]
    fn prefix_version_is_exact() {
        let version = PrefixVersion::new(1, 2, 3);
        assert_eq!((version.major, version.minor, version.patch), (1, 2, 3));
        assert!(PrefixVersion::new(1, 2, 3) < PrefixVersion::new(1, 3, 0));
    }

    #[test]
    fn plugin_ref_bundles_id_and_version() {
        let plugin = PluginRef {
            id: PluginId::new("com.example.brush").expect("valid"),
            version: PrefixVersion::new(1, 0, 0),
        };
        assert_eq!(plugin.id.as_str(), "com.example.brush");
        assert_eq!(plugin.version, PrefixVersion::new(1, 0, 0));
    }

    #[test]
    fn interface_name_is_namespace_colon_name() {
        let name = InterfaceName::new("fastform:brush").expect("valid interface name");
        assert_eq!(name.as_str(), "fastform:brush");
        assert!(InterfaceName::new("fastform").is_none());
        assert!(InterfaceName::new("fastform:").is_none());
        assert!(InterfaceName::new(":brush").is_none());
        assert!(InterfaceName::new("fastform:brush:extra").is_none());
        assert!(InterfaceName::new("Fastform:brush").is_none());
        assert!(InterfaceName::new("fast_form:brush").is_none());
    }

    #[test]
    fn interface_ref_bundles_name_and_api_level() {
        let interface = InterfaceRef {
            name: InterfaceName::new("fastform:brush").expect("valid"),
            version: 1,
        };
        assert_eq!(interface.name.as_str(), "fastform:brush");
        assert_eq!(interface.version, 1);
    }

    #[test]
    fn media_type_is_lowercase_type_slash_subtype() {
        assert_eq!(
            MediaType::new("application/pdf").expect("valid").as_str(),
            "application/pdf"
        );
        assert!(MediaType::new("model/gltf-binary").is_some());
        assert!(MediaType::new("image/svg+xml").is_some());
        assert!(MediaType::new("Application/PDF").is_none());
        assert!(MediaType::new("application").is_none());
        assert!(MediaType::new("application/").is_none());
        assert!(MediaType::new("/pdf").is_none());
        assert!(MediaType::new("application/pdf/extra").is_none());
        assert!(MediaType::new("application/p df").is_none());
        assert!(MediaType::new(".application/pdf").is_none());
        assert!(MediaType::new("application/.pdf").is_none());
        assert!(MediaType::new("application/-pdf").is_none());
        assert!(MediaType::new("application/x-1").is_some());
        let too_long = String::from("type/") + &"a".repeat(60);
        assert_eq!(too_long.len(), 65);
        assert!(MediaType::new(&too_long).is_none());
    }
}
