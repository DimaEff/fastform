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
