//! Canonical CBOR for the logical document and the FFRM v1 container.
//!
//! The wire format is `design/45 §8`. The logical document is one
//! canonical-CBOR item ([RFC 8949 §4.2.1](https://www.rfc-editor.org/rfc/rfc8949#section-4.2.1)):
//! text keys, bytewise-sorted maps, shortest integer and float forms, definite
//! lengths only. Geometry (`transform`, `bounds`, `samples`) travels as
//! little-endian `f32` byte strings, never as CBOR floats, so the encoding is
//! identical across languages.
//!
//! The container wraps that item into a `.fastform` file with an FFRM header,
//! one document chunk and content-addressed resource chunks. The container
//! version is read before any CBOR is parsed, so a newer file is rejected
//! without a partial read.

use alloc::vec::Vec;

use crate::Unknown;
use crate::document::{DocumentHeader, ObjectRecord, Tombstone};
use crate::resource::{
    MAX_DOCUMENT_BYTES, MAX_RESOURCE_BYTES, MAX_RESOURCES, ResourceId, ResourceMeta,
};

mod container;
mod decode;
mod encode;

pub use container::{ContainerError, DecodedContainer, decode_container, encode_container};
pub use decode::{decode_change_set, decode_document};
pub use encode::{encode_change_set, encode_document};

/// Domain separator for [`document_digest`] (`design/45 §8.4`).
pub const DOCUMENT_DIGEST_DOMAIN: &[u8] = b"fastform/document/v1";

/// A logical document read from CBOR and not yet attached to a core document.
///
/// `objects`, `tombstones` and `resources` are in the canonical order the
/// encoder writes: objects by id, tombstones by id, resources by id.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedDocument {
    /// The document header.
    pub header: DocumentHeader,
    /// Live objects, sorted by id.
    pub objects: Vec<ObjectRecord>,
    /// Removed object ids, sorted by id.
    pub tombstones: Vec<Tombstone>,
    /// Resource metadata, sorted by id.
    pub resources: Vec<ResourceMeta>,
    /// Unknown document-level fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// Resource bytes carried by a container, paired with their content address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceBytes {
    /// `BLAKE3` of `bytes`.
    pub id: ResourceId,
    /// The uncompressed resource bytes.
    pub bytes: Vec<u8>,
}

/// Why a logical document could not be encoded or decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CborError {
    /// The bytes are not one well-formed canonical document of the expected
    /// shape: wrong major type, missing field, duplicate key, bad length.
    Malformed,
    /// A documented size or count limit was exceeded.
    LimitExceeded,
    /// `format_version` is newer than this build.
    FormatTooNew,
    /// A version, codec or unknown closed-enum variant is not supported.
    Unsupported,
    /// The bytes use a longer float width than the value needs (`f32` where
    /// `f16` fits, or `f64` where `f32` fits), an unsorted map, or a duplicate
    /// map key. Canonical writers never produce this form.
    NonCanonical,
    /// A document float violates the `NonFinite` rule: `NaN` and infinity are
    /// forbidden in a document.
    NonFiniteFloat,
    /// Bytes remain after the single top-level item.
    TrailingBytes,
}

/// Returns `BLAKE3("fastform/document/v1" || document_cbor)`.
#[must_use]
pub fn document_digest(document_cbor: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(DOCUMENT_DIGEST_DOMAIN);
    hasher.update(document_cbor);
    *hasher.finalize().as_bytes()
}

/// Returns the content address of resource bytes: `BLAKE3(bytes)`.
#[must_use]
pub(crate) fn resource_digest(bytes: &[u8]) -> ResourceId {
    ResourceId::of_bytes(bytes)
}

/// Validates resource metadata against the format limits.
///
/// Checks the count cap, `1..=MAX_RESOURCE_BYTES` per resource, the total
/// `MAX_DOCUMENT_BYTES` budget without overflow, media-type validity and
/// duplicate ids. Sizes are metadata only; nothing is allocated.
pub(crate) fn validate_resource_metas(resources: &[ResourceMeta]) -> Result<(), CborError> {
    if resources.len() > MAX_RESOURCES {
        return Err(CborError::LimitExceeded);
    }
    let mut total = 0_u64;
    for resource in resources {
        if resource.size == 0 {
            return Err(CborError::Malformed);
        }
        if resource.size > MAX_RESOURCE_BYTES {
            return Err(CborError::LimitExceeded);
        }
        total = total
            .checked_add(resource.size)
            .ok_or(CborError::LimitExceeded)?;
        if total > MAX_DOCUMENT_BYTES {
            return Err(CborError::LimitExceeded);
        }
        if crate::MediaType::new(resource.media_type.as_str()).is_none() {
            return Err(CborError::Malformed);
        }
    }
    let mut ids: alloc::vec::Vec<ResourceId> = resources.iter().map(|meta| meta.id).collect();
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(CborError::Malformed);
    }
    Ok(())
}
