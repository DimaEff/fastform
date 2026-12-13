//! `Hash`, domain separators and the raw BLAKE3 helpers (`design/47 §3.1`).

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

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
