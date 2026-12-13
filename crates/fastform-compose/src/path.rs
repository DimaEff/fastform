//! The compose-side `SafeRelPath` (`design/47 §9.3`).
//!
//! Manifest paths (`entry.path`, `signature.file`, `assets.*`, command
//! parameter paths) are validated at the TOML boundary before the host hands
//! anything to the store. The store cannot depend on compose and implements the
//! same small validator independently; both sides are pinned by
//! `contracts/fixtures/store/safe_rel_path.tsv`, so the copies cannot drift
//! silently.

use std::fmt;

/// Maximum path length in bytes (`design/47 §9.3`).
pub const MAX_PATH_BYTES: usize = 4096;
/// Maximum path-component length in bytes (`design/47 §9.3`).
pub const MAX_PATH_COMPONENT_BYTES: usize = 255;

/// A validated, relative, UTF-8 path inside a plugin-owned root.
///
/// The only normalization is a leading `./`: `./a` becomes `a`. Unicode is
/// never normalized, so NFC and NFD spellings stay distinct.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SafeRelPath(String);

/// Why a path failed validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    /// Empty, absolute, `.`/`..`, an empty component, `\` or NUL.
    Escape,
    /// A component longer than 255 bytes or a path longer than 4096 bytes.
    LimitExceeded,
}

impl fmt::Display for PathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Escape => formatter.write_str("path escapes its root"),
            Self::LimitExceeded => formatter.write_str("path exceeds a length limit"),
        }
    }
}

impl std::error::Error for PathError {}

impl SafeRelPath {
    /// Validates `value` and returns its normalized form.
    ///
    /// # Errors
    ///
    /// [`PathError::Escape`] for an empty path, an absolute path, `.`/`..`, an
    /// empty component, `\` or NUL; [`PathError::LimitExceeded`] for a
    /// component longer than 255 bytes or a path longer than 4096 bytes.
    pub fn parse(value: &str) -> Result<Self, PathError> {
        let mut normalized = value;
        while let Some(rest) = normalized.strip_prefix("./") {
            normalized = rest;
        }

        if normalized.is_empty() || normalized.starts_with('/') {
            return Err(PathError::Escape);
        }
        if normalized.contains('\0') || normalized.contains('\\') {
            return Err(PathError::Escape);
        }
        if normalized.len() > MAX_PATH_BYTES {
            return Err(PathError::LimitExceeded);
        }

        for component in normalized.split('/') {
            if component.is_empty() || component == "." || component == ".." {
                return Err(PathError::Escape);
            }
            if component.len() > MAX_PATH_COMPONENT_BYTES {
                return Err(PathError::LimitExceeded);
            }
        }

        Ok(Self(normalized.to_owned()))
    }

    /// The normalized relative path.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
