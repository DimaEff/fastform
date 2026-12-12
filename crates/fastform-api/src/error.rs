//! Stable error codes shared by the API, FFI and plugins.
//!
//! The numbers are frozen by `design/45 §11.2`: a code is never removed or
//! reused, and a new failure mode gets a new number. Modular errors map onto
//! these codes instead of introducing their own.

/// A stable, numeric error code.
///
/// Module-level errors (`ResourceError`, `BrushError`, a future `CborError`)
/// expose their own variants and map to this enum; the numbers themselves are
/// part of the C ABI and never change.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    /// The operation succeeded.
    Ok = 0,
    /// The caller lacks a capability or a namespace.
    Denied = 1,
    /// An argument is outside its documented range.
    InvalidArgument = 2,
    /// The version or the variant is not supported.
    Unsupported = 3,
    /// A documented size or count limit was exceeded.
    LimitExceeded = 4,
    /// An invariant failed inside the implementation.
    Internal = 5,
    /// The operation was cancelled.
    Cancelled = 6,
    /// A handle was poisoned by an earlier panic.
    Poisoned = 7,
    /// The requested object or resource does not exist.
    NotFound = 8,
    /// The operation conflicts with the current state.
    Conflict = 9,
    /// The input is structurally invalid.
    Malformed = 10,
    /// A host-owned buffer is full.
    BufferFull = 11,
    /// The document or container format is newer than this build.
    FormatTooNew = 12,
    /// The operation violates the protocol sequence.
    Protocol = 13,
    /// The change set was already applied and was skipped.
    AlreadyApplied = 14,
}

impl ErrorCode {
    /// Every stable code, in numeric order.
    ///
    /// The array is exhaustive by construction: a new variant is added here
    /// and in [`Self::key`], and the tests reject a duplicate key or number.
    pub const ALL: [Self; 15] = [
        Self::Ok,
        Self::Denied,
        Self::InvalidArgument,
        Self::Unsupported,
        Self::LimitExceeded,
        Self::Internal,
        Self::Cancelled,
        Self::Poisoned,
        Self::NotFound,
        Self::Conflict,
        Self::Malformed,
        Self::BufferFull,
        Self::FormatTooNew,
        Self::Protocol,
        Self::AlreadyApplied,
    ];

    /// The stable i18n key of this code.
    ///
    /// The `match` has no wildcard arm on purpose: a new code fails to
    /// compile until it is given a key. `Ok` has no user-facing message, so
    /// its key is the empty string, which matches the `—` cell in
    /// `design/45 §11.2` while keeping the code-to-key mapping total and
    /// injective.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Ok => "",
            Self::Denied => "error.denied",
            Self::InvalidArgument => "error.invalid_argument",
            Self::Unsupported => "error.unsupported",
            Self::LimitExceeded => "error.limit",
            Self::Internal => "error.internal",
            Self::Cancelled => "error.cancelled",
            Self::Poisoned => "error.poisoned",
            Self::NotFound => "error.not_found",
            Self::Conflict => "error.conflict",
            Self::Malformed => "error.malformed",
            Self::BufferFull => "error.buffer_full",
            Self::FormatTooNew => "error.format_too_new",
            Self::Protocol => "error.protocol",
            Self::AlreadyApplied => "error.already_applied",
        }
    }
}
