//! The host adapter grammar (`design/47 §8.1a`).
//!
//! Lock files spell plugin references as `id@x.y.z` and interface references
//! as `namespace:name@v`. This module is the only place those strings become
//! store input types; it reads no files and performs no resolution.
//!
//! The frozen `fastform_api` types are reused as-is: the store never defines a
//! second `PluginRef` or `InterfaceRef`.

use fastform_api::{InterfaceName, InterfaceRef, PluginId, PluginRef, PrefixVersion};

use crate::StoreError;

/// Parses `id@major.minor.patch` into a [`PluginRef`].
///
/// # Errors
///
/// [`StoreError::InvalidArgument`] when `@` is missing, the id is not a valid
/// [`PluginId`], or the version is not exactly three canonical decimal
/// components in `u16` range.
#[must_use = "a parsed plugin reference must not be discarded"]
pub fn parse_plugin_ref(text: &str) -> Result<PluginRef, StoreError> {
    let (id, version) = text
        .split_once('@')
        .ok_or(StoreError::InvalidArgument { what: "plugin_ref" })?;
    let id = PluginId::new(id).ok_or(StoreError::InvalidArgument { what: "plugin_ref" })?;
    let version = parse_version(version)?;
    Ok(PluginRef { id, version })
}

/// Parses `namespace:name@v` into a frozen [`InterfaceRef`].
///
/// The version is a single `u16`: `@1` is valid, `@1.2.0` is not, because an
/// interface version is not a [`PrefixVersion`] (`design/47 §8.1a`).
///
/// # Errors
///
/// [`StoreError::InvalidArgument`] when `@` is missing, the name is not
/// `namespace:name`, or the version is not one canonical `u16`.
#[must_use = "a parsed interface reference must not be discarded"]
pub fn parse_interface_ref(text: &str) -> Result<InterfaceRef, StoreError> {
    let (name, version) = text.split_once('@').ok_or(StoreError::InvalidArgument {
        what: "interface_ref",
    })?;
    let name = InterfaceName::new(name).ok_or(StoreError::InvalidArgument {
        what: "interface_ref",
    })?;
    let version = parse_u16(version)?;
    Ok(InterfaceRef { name, version })
}

/// Parses exactly `major.minor.patch`, each a canonical `u16`.
fn parse_version(text: &str) -> Result<PrefixVersion, StoreError> {
    let invalid = || StoreError::InvalidArgument { what: "plugin_ref" };
    let mut parts = text.split('.');
    let major = parts
        .next()
        .map(parse_u16)
        .transpose()?
        .ok_or_else(invalid)?;
    let minor = parts
        .next()
        .map(parse_u16)
        .transpose()?
        .ok_or_else(invalid)?;
    let patch = parts
        .next()
        .map(parse_u16)
        .transpose()?
        .ok_or_else(invalid)?;
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(PrefixVersion::new(major, minor, patch))
}

/// Parses one canonical decimal `u16`: digits only, no leading zero unless
/// the value is exactly `0`.
fn parse_u16(text: &str) -> Result<u16, StoreError> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(StoreError::InvalidArgument { what: "version" });
    }
    if text.len() > 1 && text.starts_with('0') {
        return Err(StoreError::InvalidArgument { what: "version" });
    }
    text.parse()
        .map_err(|_| StoreError::InvalidArgument { what: "version" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_ref_roundtrips_canonical_versions() {
        let parsed = parse_plugin_ref("com.example.a@1.2.3").expect("valid");
        assert_eq!(parsed.id.as_str(), "com.example.a");
        assert_eq!(parsed.version, PrefixVersion::new(1, 2, 3));

        let max = parse_plugin_ref("com.example.a@65535.65535.65535").expect("valid");
        assert_eq!(max.version, PrefixVersion::new(65_535, 65_535, 65_535));
    }

    #[test]
    fn interface_ref_accepts_only_a_single_u16() {
        let parsed = parse_interface_ref("fastform:brush@1").expect("valid");
        assert_eq!(parsed.name.as_str(), "fastform:brush");
        assert_eq!(parsed.version, 1);

        assert!(parse_interface_ref("fastform:brush@1.0").is_err());
        assert!(parse_interface_ref("fastform:brush@65536").is_err());
    }

    #[test]
    fn version_components_are_canonical_decimals() {
        for text in ["1.2.3", "0.0.0", "65535.65535.65535"] {
            assert!(parse_version(text).is_ok(), "{text}");
        }
        for text in [
            "01.2.3", "1.02.3", "1.2.03", "1.2", "1.2.3.4", "1..3", "", "1.2.-3",
        ] {
            assert!(parse_version(text).is_err(), "{text}");
        }
    }
}
