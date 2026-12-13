//! One parser for every path that crosses the store boundary
//! (`design/47 §9.3`).

use crate::StoreError;
use crate::limits::{MAX_PATH_BYTES, MAX_PATH_COMPONENT_BYTES};

/// A validated, relative, UTF-8 path inside a store-owned root.
///
/// The only normalization is a leading `./`: `./a` becomes `a`. Unicode is
/// never normalized, so NFC and NFD spellings stay distinct here; collision
/// checks happen where a set of paths is materialized (tree walk, archive).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SafeRelPath(String);

impl SafeRelPath {
    /// Validates `value` and returns its normalized form.
    ///
    /// # Errors
    ///
    /// [`StoreError::PathEscape`] for an empty path, an absolute path, `.`/`..`,
    /// an empty component, `\` or NUL; [`StoreError::LimitExceeded`] for a
    /// component longer than 255 bytes or a path longer than 4096 bytes.
    pub fn parse(value: &str) -> Result<Self, StoreError> {
        let mut normalized = value;
        while let Some(rest) = normalized.strip_prefix("./") {
            normalized = rest;
        }

        if normalized.is_empty() || normalized.starts_with('/') {
            return Err(StoreError::PathEscape { path: "path" });
        }
        if normalized.contains('\0') || normalized.contains('\\') {
            return Err(StoreError::PathEscape { path: "path" });
        }
        if normalized.len() > MAX_PATH_BYTES {
            return Err(StoreError::LimitExceeded {
                limit: "path.length",
            });
        }

        for component in normalized.split('/') {
            if component.is_empty() || component == "." || component == ".." {
                return Err(StoreError::PathEscape { path: "path" });
            }
            if component.len() > MAX_PATH_COMPONENT_BYTES {
                return Err(StoreError::LimitExceeded {
                    limit: "path.component",
                });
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

#[cfg(test)]
mod tests {
    use super::SafeRelPath;
    use crate::StoreError;

    #[test]
    fn leading_dot_slash_is_the_only_normalization() {
        for (input, expected) in [
            ("a", "a"),
            ("./a", "a"),
            ("././a", "a"),
            ("a/b", "a/b"),
            ("a/./b", "a/./b"),
        ] {
            let parsed = SafeRelPath::parse(input);
            if input == "a/./b" {
                assert!(parsed.is_err(), "{input}");
            } else {
                assert_eq!(parsed.expect("valid").as_str(), expected, "{input}");
            }
        }
    }

    #[test]
    fn escapes_and_empty_components_are_rejected() {
        for bad in [
            "", ".", "..", "/", "//a", "/a", "a//b", "a/", "../a", "a/../b",
        ] {
            assert!(SafeRelPath::parse(bad).is_err(), "{bad:?}");
        }
        assert!(SafeRelPath::parse("a\\b").is_err());
        assert!(SafeRelPath::parse("a\0b").is_err());
        assert!(SafeRelPath::parse("a\tb").is_ok());
        assert!(SafeRelPath::parse("a\nb").is_ok());
    }

    #[test]
    fn limits_are_bytes_not_characters() {
        let component = "c".repeat(255);
        assert!(SafeRelPath::parse(&component).is_ok());
        assert!(matches!(
            SafeRelPath::parse(&"c".repeat(256)),
            Err(StoreError::LimitExceeded { .. })
        ));

        let path = vec![component; 15]
            .into_iter()
            .chain(["d".repeat(254), String::from("e")])
            .collect::<Vec<_>>()
            .join("/");
        assert_eq!(path.len(), 4096);
        assert!(SafeRelPath::parse(&path).is_ok());
        assert!(matches!(
            SafeRelPath::parse(&format!("{path}f")),
            Err(StoreError::LimitExceeded { .. })
        ));
    }

    #[test]
    fn unicode_is_preserved_verbatim() {
        let nfc = "\u{e9}.txt";
        let nfd = "e\u{301}.txt";
        assert_eq!(SafeRelPath::parse(nfc).expect("nfc").as_str(), nfc);
        assert_eq!(SafeRelPath::parse(nfd).expect("nfd").as_str(), nfd);
    }
}
