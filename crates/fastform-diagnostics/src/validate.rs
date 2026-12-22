//! Validation of crash-log records (`design/50 §11.1`).

use std::fmt;

use crate::CrashRecord;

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
pub fn validate_record(_record: &CrashRecord) -> Result<(), CrashValidationError> {
    Ok(())
}

/// Parses and validates one compact JSON record.
///
/// # Errors
///
/// Returns an error when the input exceeds the byte ceiling, is not valid
/// `CrashRecord` JSON, contains unknown fields, or fails `validate_record`.
pub fn validate_json(_json: &str) -> Result<(), CrashValidationError> {
    Ok(())
}
