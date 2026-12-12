//! Errors of document mutation.
//!
//! The variants mirror the stable codes of `design/45 §11.2`; a failure mode
//! maps to [`ErrorCode`] one to one and carries no strings except the static
//! limit name required by `design/46 §1.5`.

use fastform_api::ErrorCode;

/// Why a change set could not be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyError {
    /// The caller lacks a capability or a namespace.
    Denied,
    /// An argument is outside its documented range.
    InvalidArgument,
    /// The version or the variant is not supported.
    Unsupported,
    /// A documented size, count or depth limit was exceeded.
    LimitExceeded {
        /// The name of the exceeded limit.
        limit: &'static str,
    },
    /// An invariant failed inside the implementation.
    Internal,
    /// The operation was cancelled.
    Cancelled,
    /// The document was poisoned by an earlier failure.
    Poisoned,
    /// The requested object does not exist.
    NotFound,
    /// The operation conflicts with the current state.
    Conflict,
    /// The input is structurally invalid.
    Malformed,
    /// A host-owned buffer is full.
    BufferFull,
    /// The operation violates the protocol sequence.
    Protocol,
    /// The change set was already applied and was skipped.
    AlreadyApplied,
}

impl ApplyError {
    /// Returns the stable code this error maps to.
    #[must_use]
    pub const fn code(self) -> ErrorCode {
        match self {
            Self::Denied => ErrorCode::Denied,
            Self::InvalidArgument => ErrorCode::InvalidArgument,
            Self::Unsupported => ErrorCode::Unsupported,
            Self::LimitExceeded { .. } => ErrorCode::LimitExceeded,
            Self::Internal => ErrorCode::Internal,
            Self::Cancelled => ErrorCode::Cancelled,
            Self::Poisoned => ErrorCode::Poisoned,
            Self::NotFound => ErrorCode::NotFound,
            Self::Conflict => ErrorCode::Conflict,
            Self::Malformed => ErrorCode::Malformed,
            Self::BufferFull => ErrorCode::BufferFull,
            Self::Protocol => ErrorCode::Protocol,
            Self::AlreadyApplied => ErrorCode::AlreadyApplied,
        }
    }
}

impl From<ErrorCode> for ApplyError {
    fn from(code: ErrorCode) -> Self {
        match code {
            ErrorCode::Ok | ErrorCode::Internal => Self::Internal,
            ErrorCode::Denied => Self::Denied,
            ErrorCode::InvalidArgument => Self::InvalidArgument,
            ErrorCode::Unsupported | ErrorCode::FormatTooNew => Self::Unsupported,
            ErrorCode::LimitExceeded => Self::LimitExceeded { limit: "op" },
            ErrorCode::Cancelled => Self::Cancelled,
            ErrorCode::Poisoned => Self::Poisoned,
            ErrorCode::NotFound => Self::NotFound,
            ErrorCode::Conflict => Self::Conflict,
            ErrorCode::Malformed => Self::Malformed,
            ErrorCode::BufferFull => Self::BufferFull,
            ErrorCode::Protocol => Self::Protocol,
            ErrorCode::AlreadyApplied => Self::AlreadyApplied,
        }
    }
}
