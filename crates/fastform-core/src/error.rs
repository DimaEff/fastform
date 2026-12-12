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

/// Why [`Document::debug_check`] rejected the document state.
///
/// Every variant names one invariant of `design/46 §1.7`; the type carries no
/// strings so it can map to a code without allocating.
///
/// [`Document::debug_check`]: crate::Document::debug_check
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvariantError {
    /// `ROOT` is stored as an object.
    RootIsAnObject,
    /// `ROOT` has a tombstone.
    RootHasTombstone,
    /// The `children` map has no `ROOT` key.
    RootMissing,
    /// A child list is unsorted or contains a duplicate.
    ChildrenUnsorted,
    /// A child is not a live object.
    ChildNotLive,
    /// A child's `parent` points at another parent.
    ChildParentMismatch,
    /// A live object appears in more than one child list.
    ChildListedTwice,
    /// A live object is missing from its parent's child list.
    ChildMissing,
    /// A live object also has a tombstone.
    ObjectAndTombstone,
    /// A tombstone carries an invalid stamp.
    TombstoneInvalid,
    /// The parent chain forms a cycle.
    Cycle,
    /// An object's parent is not live.
    ParentNotLive,
    /// A parent chain is deeper than the limit.
    DepthExceeded,
    /// A record stamp is above the document lamport.
    LamportTooSmall,
    /// `header.lamport` and the cached lamport disagree.
    ClockMismatch,
    /// The index was built for a generation it cannot name.
    IndexStale,
    /// The clean index does not cover the live objects.
    IndexMismatch,
    /// A record's bounds are non-finite or negative.
    BoundsInvalid,
    /// A record's transform is non-finite.
    TransformInvalid,
    /// A stroke carries more samples than a payload allows.
    SamplesTooLarge,
    /// A sample's reserved field is not `0.0`.
    SampleReserved,
    /// Opaque plugin bytes exceed their limit.
    OpaqueTooLarge,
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
