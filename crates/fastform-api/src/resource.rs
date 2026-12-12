//! Resources: immutable content-addressed bytes and the read-only view.
//!
//! Resources are read in chunks, never loaded whole: a PDF larger than memory
//! must remain usable. The view is the only path a plugin has into resource
//! bytes, so it is also where `document.resources` would be enforced.

use crate::Unknown;
use crate::version::MediaType;

/// The `BLAKE3` content address of a resource, 32 bytes.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceId([u8; 32]);

impl ResourceId {
    /// Creates a resource id from its 32 bytes.
    #[must_use]
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the 32 raw bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// The metadata of one resource stored next to the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceMeta {
    /// The content address.
    pub id: ResourceId,
    /// The media type of the bytes.
    pub media_type: MediaType,
    /// The byte length.
    pub size: u64,
    /// Unknown resource fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// Read-only chunked access to resource bytes.
pub trait ResourceView {
    /// Returns the byte length, or `None` when the resource is absent.
    fn len(&self, id: ResourceId) -> Option<u64>;

    /// Reads at most `dst.len()` bytes at `offset` into `dst`.
    ///
    /// Returns the number of bytes read, which is smaller than `dst.len()`
    /// only at the end of the resource.
    ///
    /// # Errors
    ///
    /// Returns [`ResourceError::Missing`] when the resource is absent,
    /// [`ResourceError::OutOfRange`] when `offset` is past the end, and
    /// [`ResourceError::Io`] when the backing store fails.
    fn read(&self, id: ResourceId, offset: u64, dst: &mut [u8]) -> Result<usize, ResourceError>;
}

/// Why a resource read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceError {
    /// The resource does not exist.
    Missing,
    /// The requested offset is past the end of the resource.
    OutOfRange,
    /// The backing store failed.
    Io,
}
