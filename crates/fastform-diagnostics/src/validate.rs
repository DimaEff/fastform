//! Validation of crash-log records (`design/50 §11.1`).

use std::fmt;

use crate::{CrashRecord, MAX_CRASH_RECORD_BYTES, SCHEMA_VERSION};

/// A crash record that violates the `fastform.crash/1` contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashValidationError {
    message: String,
}

impl CrashValidationError {
    /// Creates a validation error with a fixed, PII-free explanation.
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for CrashValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CrashValidationError {}

/// Validates one record against the `fastform.crash/1` rules.
///
/// # Errors
///
/// Returns an error when a field leaves the closed dictionary, violates a
/// bounded format, or makes the compact record exceed `MAX_CRASH_RECORD_BYTES`.
pub fn validate_record(record: &CrashRecord) -> Result<(), CrashValidationError> {
    if record.schema != SCHEMA_VERSION {
        return Err(CrashValidationError::new("schema is not fastform.crash/1"));
    }
    if !is_semantic_version(&record.app.version) || has_private_text(&record.app.version) {
        return Err(CrashValidationError::new(
            "app.version has an invalid format",
        ));
    }
    if !is_numeric(&record.app.build) || has_private_text(&record.app.build) {
        return Err(CrashValidationError::new("app.build has an invalid format"));
    }
    if !is_os_version(&record.os.version) || has_private_text(&record.os.version) {
        return Err(CrashValidationError::new(
            "os.version has an invalid format",
        ));
    }
    let bytes = serde_json::to_vec(record)
        .map_err(|_| CrashValidationError::new("record cannot be serialized as JSON"))?;
    if bytes.len() > MAX_CRASH_RECORD_BYTES {
        return Err(CrashValidationError::new(
            "record exceeds the 2048-byte limit",
        ));
    }
    Ok(())
}

/// Parses and validates one compact JSON record.
///
/// # Errors
///
/// Returns an error when the input exceeds the byte ceiling, is not valid
/// `CrashRecord` JSON, contains unknown fields, or fails `validate_record`.
pub fn validate_json(json: &str) -> Result<(), CrashValidationError> {
    if json.len() > MAX_CRASH_RECORD_BYTES {
        return Err(CrashValidationError::new(
            "record exceeds the 2048-byte limit",
        ));
    }
    let record: CrashRecord = serde_json::from_str(json)
        .map_err(|_| CrashValidationError::new("record JSON violates fastform.crash/1"))?;
    validate_record(&record)
}

/// True for `major.minor.patch` with decimal digits only.
fn is_semantic_version(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    is_numeric(major) && is_numeric(minor) && is_numeric(patch)
}

/// True for one or more ASCII digits.
fn is_numeric(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// True for `unknown` or a dotted decimal version of at most 32 bytes.
fn is_os_version(value: &str) -> bool {
    if value == "unknown" {
        return true;
    }
    if value.is_empty() || value.len() > 32 {
        return false;
    }
    value.split('.').all(is_numeric)
}

/// Rejects path separators, `@`, backslashes and UUID-shaped text.
///
/// The schema patterns already exclude these from every free-form field; this
/// check is defense in depth for a manually constructed record.
fn has_private_text(value: &str) -> bool {
    value
        .chars()
        .any(|character| matches!(character, '/' | '@' | '\\'))
        || contains_uuid(value)
}

/// True when `value` contains a canonical 8-4-4-4-12 hexadecimal UUID.
fn contains_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 36 {
        return false;
    }
    bytes.windows(36).any(|window| {
        [8, 13, 18, 23]
            .into_iter()
            .all(|index| window[index] == b'-')
            && window
                .iter()
                .enumerate()
                .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit())
    })
}
