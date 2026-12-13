//! Identifier grammar and formatting (`design/47 §1.5`).

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::StoreError;

/// A generation number, in `1..=999_999`.
///
/// The display form is always six ASCII digits; it is the pointer-file form.
/// Serde uses the integer form of `generation.toml` and `boot.json` and
/// validates the range on deserialize. Pointer writers compose the six-digit
/// text explicitly instead of relying on serde.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GenerationId(u32);

impl GenerationId {
    /// Creates a generation number.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidArgument`] for `0` and for values above
    /// `999_999`.
    #[must_use = "a validated generation id must not be discarded"]
    pub fn new(value: u32) -> Result<Self, StoreError> {
        if value == 0 || value > 999_999 {
            return Err(StoreError::InvalidArgument {
                what: "generation_id",
            });
        }
        Ok(Self(value))
    }

    /// Returns the numeric value.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for GenerationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:06}", self.0)
    }
}

impl Serialize for GenerationId {
    /// Writes the integer form used by `generation.toml` and `boot.json`.
    ///
    /// Pointer files use the six-digit display form instead (`design/47 §1.5`).
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for GenerationId {
    /// Reads the integer form and validates the `1..=999_999` range.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = u32::deserialize(deserializer)?;
        Self::new(value).map_err(D::Error::custom)
    }
}

impl FromStr for GenerationId {
    type Err = StoreError;

    /// Parses the canonical six-digit pointer form.
    ///
    /// # Errors
    ///
    /// Rejects anything but exactly six ASCII digits in `1..=999_999`; this
    /// is the same rule directory scanning applies.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = text.as_bytes();
        if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_digit) {
            return Err(StoreError::InvalidArgument {
                what: "generation_id",
            });
        }
        let value = text
            .bytes()
            .fold(0u32, |acc, digit| acc * 10 + u32::from(digit - b'0'));
        Self::new(value)
    }
}

/// A profile name: `[a-z0-9][a-z0-9-]{0,31}`.
///
/// The constructor validates before any path is joined, so a name that
/// escapes `profiles/` can never reach the filesystem.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProfileName(String);

impl ProfileName {
    /// Validates a profile name.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::PathEscape`] when the value contains a path
    /// separator, a NUL byte, `.` or `..`. Returns
    /// [`StoreError::InvalidArgument`] for any other grammar violation.
    #[must_use = "a validated profile name must not be discarded"]
    pub fn new(value: &str) -> Result<Self, StoreError> {
        if value == "."
            || value == ".."
            || value.bytes().any(|byte| matches!(byte, b'/' | b'\\' | 0))
        {
            return Err(StoreError::PathEscape { path: "profile" });
        }
        let bytes = value.as_bytes();
        let first_ok = bytes
            .first()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
        let rest_ok = bytes.get(1..).is_some_and(|rest| {
            rest.iter()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        });
        if !first_ok || !rest_ok || bytes.len() > 32 {
            return Err(StoreError::InvalidArgument {
                what: "profile_name",
            });
        }
        Ok(Self(value.to_owned()))
    }

    /// Returns the name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
