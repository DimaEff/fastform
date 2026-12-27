//! The FFRM v1 `.fastform` container (`design/45 §8.3`).
//!
//! ```text
//! File header (16 bytes):
//!   magic [4] = "FFRM", container_version u16 LE, flags u16 LE, file_length u64 LE
//! Chunk (56-byte header, payload padded to 8):
//!   type u16 LE, codec u8, reserved u8, id [32], reserved2 u32 LE,
//!   uncompressed_len u64 LE, stored_len u64 LE, payload, zero padding
//! ```
//!
//! Exactly one uncompressed document chunk comes first. Resource chunks are
//! sorted by id, have no duplicates and are verified against `BLAKE3` after
//! reading. Trailing bytes and non-zero padding are errors.

use alloc::vec::Vec;

use crate::resource::{MAX_DOCUMENT_BYTES, MAX_RESOURCE_BYTES, ResourceId};

use super::{CborError, DecodedDocument, ResourceBytes, decode_document, encode_document};

/// The file magic.
const MAGIC: &[u8; 4] = b"FFRM";

/// The container version understood by this build.
const CONTAINER_VERSION: u16 = 1;

/// The fixed file header length.
const FILE_HEADER_LEN: usize = 16;

/// The fixed chunk header length.
const CHUNK_HEADER_LEN: usize = 56;

/// The document chunk type.
const CHUNK_DOCUMENT: u16 = 1;

/// The resource chunk type.
const CHUNK_RESOURCE: u16 = 2;

/// The stored (uncompressed) codec.
const CODEC_STORE: u8 = 0;

/// A container and its decoded document.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedContainer {
    /// The logical document from the first chunk.
    pub document: DecodedDocument,
    /// Resource bytes in canonical id order.
    pub resources: Vec<ResourceBytes>,
}

/// Why a container could not be encoded or decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerError {
    /// The magic, flags, reserved fields, layout or ordering are invalid.
    Malformed,
    /// `container_version` is newer than this build.
    FormatTooNew,
    /// The version or codec is not supported.
    Unsupported,
    /// `file_length` or a chunk length does not match the actual bytes.
    LengthMismatch,
    /// Bytes remain after `file_length`, or a chunk has a non-zero pad.
    TrailingBytes,
    /// A resource's bytes do not hash to its chunk id.
    HashMismatch,
    /// The document chunk is not valid canonical CBOR.
    Document(CborError),
}

impl From<CborError> for ContainerError {
    fn from(error: CborError) -> Self {
        Self::Document(error)
    }
}

/// Encodes a document and its resources as an FFRM v1 container.
///
/// Resources are sorted by id and duplicate ids are rejected. Each resource id
/// must equal `BLAKE3(bytes)`.
///
/// # Errors
///
/// Returns [`ContainerError::HashMismatch`] for a wrong content address,
/// [`ContainerError::Malformed`] for duplicate resources, and
/// [`ContainerError::Document`] when the logical document cannot be encoded.
pub fn encode_container(
    document: &DecodedDocument,
    resources: &[ResourceBytes],
) -> Result<Vec<u8>, ContainerError> {
    let document_cbor = encode_document(document)?;
    let mut resources: Vec<&ResourceBytes> = resources.iter().collect();
    resources.sort_by_key(|resource| resource.id);
    for pair in resources.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(ContainerError::Malformed);
        }
    }
    for meta in &document.resources {
        if resources
            .binary_search_by_key(&meta.id, |resource| resource.id)
            .is_err()
        {
            return Err(ContainerError::Malformed);
        }
    }
    let chunk_header =
        u64::try_from(CHUNK_HEADER_LEN).map_err(|_| ContainerError::LengthMismatch)?;
    let document_len =
        u64::try_from(document_cbor.len()).map_err(|_| ContainerError::LengthMismatch)?;
    let mut container_bytes = u64::try_from(FILE_HEADER_LEN)
        .map_err(|_| ContainerError::LengthMismatch)?
        .checked_add(chunk_header)
        .and_then(|total| total.checked_add(document_len))
        .and_then(|total| total.checked_add(chunk_padding(document_len)))
        .ok_or(ContainerError::Document(CborError::LimitExceeded))?;
    for resource in &resources {
        let len =
            u64::try_from(resource.bytes.len()).map_err(|_| ContainerError::LengthMismatch)?;
        if len == 0 {
            return Err(ContainerError::Malformed);
        }
        if resource_size_exceeds_limit(len) {
            return Err(ContainerError::Document(CborError::LimitExceeded));
        }
        if let Some(meta) = document
            .resources
            .iter()
            .find(|meta| meta.id == resource.id)
            && meta.size != len
        {
            return Err(ContainerError::Malformed);
        }
        if super::resource_digest(&resource.bytes) != resource.id {
            return Err(ContainerError::HashMismatch);
        }
        container_bytes = container_bytes
            .checked_add(chunk_header)
            .and_then(|total| total.checked_add(len))
            .and_then(|total| total.checked_add(chunk_padding(len)))
            .ok_or(ContainerError::Document(CborError::LimitExceeded))?;
        if document_size_exceeds_limit(container_bytes) {
            return Err(ContainerError::Document(CborError::LimitExceeded));
        }
    }
    if document_size_exceeds_limit(container_bytes) {
        return Err(ContainerError::Document(CborError::LimitExceeded));
    }
    let mut file = Vec::new();
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&CONTAINER_VERSION.to_le_bytes());
    file.extend_from_slice(&0_u16.to_le_bytes());
    file.extend_from_slice(&0_u64.to_le_bytes());
    write_chunk(
        &mut file,
        CHUNK_DOCUMENT,
        CODEC_STORE,
        &[0_u8; 32],
        &document_cbor,
    )?;
    for resource in resources {
        write_chunk(
            &mut file,
            CHUNK_RESOURCE,
            CODEC_STORE,
            resource.id.as_bytes(),
            &resource.bytes,
        )?;
    }
    let file_length = u64::try_from(file.len()).map_err(|_| ContainerError::LengthMismatch)?;
    file[8..16].copy_from_slice(&file_length.to_le_bytes());
    Ok(file)
}

/// Zero padding needed to align `len` bytes to an 8-byte boundary.
fn chunk_padding(len: u64) -> u64 {
    (8 - len % 8) % 8
}

/// Whether a resource payload exceeds the encoded resource byte limit.
fn resource_size_exceeds_limit(len: u64) -> bool {
    len > MAX_RESOURCE_BYTES
}

/// Whether the accounted container size exceeds the encoded document byte limit.
fn document_size_exceeds_limit(total: u64) -> bool {
    total > MAX_DOCUMENT_BYTES
}

/// Validates the declared file length against the actual bytes and the limit.
fn check_file_length(file_length: u64, actual: u64) -> Result<(), ContainerError> {
    if file_length > actual {
        return Err(ContainerError::LengthMismatch);
    }
    if file_length < actual {
        return Err(ContainerError::TrailingBytes);
    }
    if file_length > MAX_DOCUMENT_BYTES {
        return Err(ContainerError::Document(CborError::LimitExceeded));
    }
    Ok(())
}

/// Appends one chunk with its zero padding.
fn write_chunk(
    file: &mut Vec<u8>,
    chunk_type: u16,
    codec: u8,
    id: &[u8; 32],
    payload: &[u8],
) -> Result<(), ContainerError> {
    let len = u64::try_from(payload.len()).map_err(|_| ContainerError::LengthMismatch)?;
    file.extend_from_slice(&chunk_type.to_le_bytes());
    file.push(codec);
    file.push(0);
    file.extend_from_slice(id);
    file.extend_from_slice(&0_u32.to_le_bytes());
    file.extend_from_slice(&len.to_le_bytes());
    file.extend_from_slice(&len.to_le_bytes());
    file.extend_from_slice(payload);
    let remainder = payload.len() % 8;
    if remainder != 0 {
        file.resize(file.len() + (8 - remainder), 0);
    }
    Ok(())
}

/// Decodes an FFRM v1 container.
///
/// # Errors
///
/// Returns [`ContainerError::FormatTooNew`] for a newer version,
/// [`ContainerError::Unsupported`] for an unknown version, codec or chunk
/// type, [`ContainerError::LengthMismatch`] and
/// [`ContainerError::TrailingBytes`] for a broken layout,
/// [`ContainerError::HashMismatch`] for a corrupted resource, and
/// [`ContainerError::Document`] for an invalid document chunk.
#[allow(
    clippy::too_many_lines,
    reason = "the v1 layout is one linear byte-offset parser; splitting it would hide the offsets"
)]
pub fn decode_container(bytes: &[u8]) -> Result<DecodedContainer, ContainerError> {
    if bytes.len() < FILE_HEADER_LEN {
        return Err(ContainerError::Malformed);
    }
    if &bytes[..4] != MAGIC {
        return Err(ContainerError::Malformed);
    }
    let version = u16::from_le_bytes(
        bytes[4..6]
            .try_into()
            .map_err(|_| ContainerError::Malformed)?,
    );
    if version > CONTAINER_VERSION {
        return Err(ContainerError::FormatTooNew);
    }
    if version != CONTAINER_VERSION {
        return Err(ContainerError::Unsupported);
    }
    let flags = u16::from_le_bytes(
        bytes[6..8]
            .try_into()
            .map_err(|_| ContainerError::Malformed)?,
    );
    if flags != 0 {
        return Err(ContainerError::Malformed);
    }
    let file_length = u64::from_le_bytes(
        bytes[8..16]
            .try_into()
            .map_err(|_| ContainerError::Malformed)?,
    );
    let actual = u64::try_from(bytes.len()).map_err(|_| ContainerError::LengthMismatch)?;
    check_file_length(file_length, actual)?;
    let mut position = FILE_HEADER_LEN;
    let mut document = None;
    let mut resources = Vec::new();
    let mut last_id = None;
    while position < bytes.len() {
        if bytes.len() - position < CHUNK_HEADER_LEN {
            return Err(ContainerError::Malformed);
        }
        let header = &bytes[position..position + CHUNK_HEADER_LEN];
        let chunk_type = u16::from_le_bytes([header[0], header[1]]);
        let codec = header[2];
        if header[3] != 0 {
            return Err(ContainerError::Malformed);
        }
        let chunk_id: [u8; 32] = header[4..36]
            .try_into()
            .map_err(|_| ContainerError::Malformed)?;
        let reserved = u32::from_le_bytes(
            header[36..40]
                .try_into()
                .map_err(|_| ContainerError::Malformed)?,
        );
        if reserved != 0 {
            return Err(ContainerError::Malformed);
        }
        let uncompressed_len = u64::from_le_bytes(
            header[40..48]
                .try_into()
                .map_err(|_| ContainerError::Malformed)?,
        );
        let stored_len = u64::from_le_bytes(
            header[48..56]
                .try_into()
                .map_err(|_| ContainerError::Malformed)?,
        );
        position += CHUNK_HEADER_LEN;
        let stored_len = usize::try_from(stored_len).map_err(|_| ContainerError::LengthMismatch)?;
        if stored_len > bytes.len() - position {
            return Err(ContainerError::LengthMismatch);
        }
        if chunk_type == CHUNK_RESOURCE {
            if codec != CODEC_STORE {
                return Err(ContainerError::Unsupported);
            }
            if uncompressed_len > MAX_RESOURCE_BYTES {
                return Err(ContainerError::Document(CborError::LimitExceeded));
            }
        }
        let payload = &bytes[position..position + stored_len];
        position += stored_len;
        let padding = (8 - stored_len % 8) % 8;
        if padding > bytes.len() - position {
            return Err(ContainerError::LengthMismatch);
        }
        if bytes[position..position + padding]
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err(ContainerError::TrailingBytes);
        }
        position += padding;
        let uncompressed_len =
            usize::try_from(uncompressed_len).map_err(|_| ContainerError::LengthMismatch)?;
        match chunk_type {
            CHUNK_DOCUMENT => {
                if document.is_some() || !resources.is_empty() {
                    return Err(ContainerError::Malformed);
                }
                if chunk_id != [0_u8; 32] {
                    return Err(ContainerError::Malformed);
                }
                if codec != CODEC_STORE {
                    return Err(ContainerError::Unsupported);
                }
                if uncompressed_len != stored_len {
                    return Err(ContainerError::LengthMismatch);
                }
                document = Some(decode_document(payload)?);
            }
            CHUNK_RESOURCE => {
                if document.is_none() {
                    return Err(ContainerError::Malformed);
                }
                if codec != CODEC_STORE {
                    return Err(ContainerError::Unsupported);
                }
                if uncompressed_len != stored_len {
                    return Err(ContainerError::LengthMismatch);
                }
                let id = ResourceId::new(chunk_id);
                if last_id.is_some_and(|previous| id <= previous) {
                    return Err(ContainerError::Malformed);
                }
                last_id = Some(id);
                let payload_len =
                    u64::try_from(stored_len).map_err(|_| ContainerError::LengthMismatch)?;
                if let Some(meta) = document
                    .as_ref()
                    .and_then(|document| document.resources.iter().find(|meta| meta.id == id))
                    && meta.size != payload_len
                {
                    return Err(ContainerError::Malformed);
                }
                if super::resource_digest(payload) != id {
                    return Err(ContainerError::HashMismatch);
                }
                resources.push(ResourceBytes {
                    id,
                    bytes: payload.to_vec(),
                });
            }
            _ => return Err(ContainerError::Unsupported),
        }
    }
    let document = document.ok_or(ContainerError::Malformed)?;
    for meta in &document.resources {
        if resources
            .binary_search_by_key(&meta.id, |resource| resource.id)
            .is_err()
        {
            return Err(ContainerError::Malformed);
        }
    }
    Ok(DecodedContainer {
        document,
        resources,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CHUNK_DOCUMENT, CHUNK_RESOURCE, CODEC_STORE, CONTAINER_VERSION, ContainerError, MAGIC,
        check_file_length, chunk_padding, decode_container, document_size_exceeds_limit,
        encode_container, resource_size_exceeds_limit, write_chunk,
    };
    use crate::resource::{MAX_DOCUMENT_BYTES, MAX_RESOURCE_BYTES};
    use crate::{
        CborError, DecodedDocument, DocumentHeader, DocumentId, MediaType, ResourceBytes,
        ResourceId, ResourceMeta, encode_document,
    };

    fn header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([3; 16]),
            generation: 0,
            lamport: 0,
            frontier: alloc::vec::Vec::new(),
            actors: alloc::vec::Vec::new(),
            produced_by: alloc::vec::Vec::new(),
            requires: alloc::vec::Vec::new(),
            unknown: alloc::vec::Vec::new(),
        }
    }

    fn document(resources: alloc::vec::Vec<ResourceMeta>) -> DecodedDocument {
        DecodedDocument {
            header: header(),
            objects: alloc::vec::Vec::new(),
            tombstones: alloc::vec::Vec::new(),
            resources,
            unknown: alloc::vec::Vec::new(),
        }
    }

    fn meta(id: ResourceId, size: u64) -> ResourceMeta {
        ResourceMeta {
            id,
            media_type: MediaType::new("application/octet-stream").expect("valid media type"),
            size,
            unknown: alloc::vec::Vec::new(),
        }
    }

    fn blob(id: ResourceId, bytes: &[u8]) -> ResourceBytes {
        ResourceBytes {
            id,
            bytes: bytes.to_vec(),
        }
    }

    fn manual_container(
        document: &DecodedDocument,
        chunks: &[(ResourceId, &[u8])],
    ) -> alloc::vec::Vec<u8> {
        let document_cbor = encode_document(document).expect("document encodes");
        let mut file = alloc::vec::Vec::new();
        file.extend_from_slice(MAGIC);
        file.extend_from_slice(&CONTAINER_VERSION.to_le_bytes());
        file.extend_from_slice(&0_u16.to_le_bytes());
        file.extend_from_slice(&0_u64.to_le_bytes());
        write_chunk(
            &mut file,
            CHUNK_DOCUMENT,
            CODEC_STORE,
            &[0_u8; 32],
            &document_cbor,
        )
        .expect("document chunk writes");
        for (id, bytes) in chunks {
            write_chunk(&mut file, CHUNK_RESOURCE, CODEC_STORE, id.as_bytes(), bytes)
                .expect("resource chunk writes");
        }
        let length = u64::try_from(file.len()).expect("file length fits");
        file[8..16].copy_from_slice(&length.to_le_bytes());
        file
    }

    #[test]
    fn resource_codec_validates_id_and_size() {
        let bytes = b"resource-payload";
        let id = ResourceId::of_bytes(bytes);
        let size = u64::try_from(bytes.len()).expect("fits");
        let metadata = alloc::vec![meta(id, size)];

        // A matching document and blob round-trip.
        let encoded = encode_container(&document(metadata.clone()), &[blob(id, bytes)])
            .expect("matching container encodes");
        let decoded = decode_container(&encoded).expect("matching container decodes");
        assert_eq!(decoded.resources.len(), 1);
        assert_eq!(decoded.resources[0].id, id);
        assert_eq!(decoded.resources[0].bytes, bytes);

        // A wrong content address is rejected by the encoder (HashMismatch maps
        // to Malformed at the FFI boundary).
        let wrong = ResourceId::new([9_u8; 32]);
        assert_eq!(
            encode_container(&document(alloc::vec::Vec::new()), &[blob(wrong, bytes)]),
            Err(ContainerError::HashMismatch)
        );

        // meta.size must equal the chunk length on encode.
        let mismatched = alloc::vec![meta(id, size + 1)];
        assert_eq!(
            encode_container(&document(mismatched), &[blob(id, bytes)]),
            Err(ContainerError::Malformed)
        );

        // And on decode, even for a hand-built container.
        let crafted = manual_container(&document(alloc::vec![meta(id, size + 1)]), &[(id, bytes)]);
        assert_eq!(decode_container(&crafted), Err(ContainerError::Malformed));

        // A wrong chunk id is rejected when decoding.
        let crafted = manual_container(&document(alloc::vec::Vec::new()), &[(wrong, bytes)]);
        assert_eq!(
            decode_container(&crafted),
            Err(ContainerError::HashMismatch)
        );

        // Duplicate metadata ids are rejected on encode.
        let duplicate_meta = alloc::vec![meta(id, size), meta(id, size)];
        assert_eq!(
            encode_container(&document(duplicate_meta), &[blob(id, bytes)]),
            Err(ContainerError::Document(CborError::Malformed))
        );

        // Duplicate resource chunks are rejected on decode.
        let crafted = manual_container(&document(metadata), &[(id, bytes), (id, bytes)]);
        assert_eq!(decode_container(&crafted), Err(ContainerError::Malformed));
    }

    #[test]
    fn resource_id_matches_container_hash_check() {
        let bytes = b"hash-check-resource";
        let good = ResourceId::of_bytes(bytes);
        let wrong = ResourceId::new([0xab_u8; 32]);
        let size = u64::try_from(bytes.len()).expect("fits");

        // A matching document metadata entry and blob round-trip.
        let encoded = encode_container(
            &document(alloc::vec![meta(good, size)]),
            &[blob(good, bytes)],
        )
        .expect("valid container encodes");
        let decoded = decode_container(&encoded).expect("valid container decodes");
        assert_eq!(decoded.resources[0].id, good);
        assert_eq!(decoded.resources[0].bytes, bytes);

        // The encoder rejects a blob whose id is not BLAKE3(bytes).
        assert_eq!(
            encode_container(
                &document(alloc::vec![meta(wrong, size)]),
                &[blob(wrong, bytes)],
            ),
            Err(ContainerError::HashMismatch)
        );
        // The encoder rejects metadata whose id matches no content-addressed bytes.
        assert_eq!(
            encode_container(
                &document(alloc::vec![meta(wrong, size)]),
                &[blob(good, bytes)],
            ),
            Err(ContainerError::Malformed)
        );

        // The decoder rejects a chunk whose id is not BLAKE3(bytes).
        let crafted =
            manual_container(&document(alloc::vec![meta(wrong, size)]), &[(wrong, bytes)]);
        assert_eq!(
            decode_container(&crafted),
            Err(ContainerError::HashMismatch)
        );
        // The decoder rejects metadata whose id has no matching chunk.
        let crafted = manual_container(&document(alloc::vec![meta(wrong, size)]), &[(good, bytes)]);
        assert_eq!(decode_container(&crafted), Err(ContainerError::Malformed));
    }

    fn header_bytes(version: u16, file_length: u64) -> alloc::vec::Vec<u8> {
        let mut bytes = alloc::vec::Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&0_u16.to_le_bytes());
        bytes.extend_from_slice(&file_length.to_le_bytes());
        bytes
    }

    fn raw_chunk(
        chunk_type: u16,
        codec: u8,
        id: [u8; 32],
        uncompressed_len: u64,
        stored_len: u64,
    ) -> alloc::vec::Vec<u8> {
        let mut header = alloc::vec::Vec::new();
        header.extend_from_slice(&chunk_type.to_le_bytes());
        header.push(codec);
        header.push(0);
        header.extend_from_slice(&id);
        header.extend_from_slice(&0_u32.to_le_bytes());
        header.extend_from_slice(&uncompressed_len.to_le_bytes());
        header.extend_from_slice(&stored_len.to_le_bytes());
        header
    }

    fn raw_container(body: &[u8]) -> alloc::vec::Vec<u8> {
        let file_length = 16 + u64::try_from(body.len()).expect("body length fits");
        let mut bytes = header_bytes(CONTAINER_VERSION, file_length);
        bytes.extend_from_slice(body);
        bytes
    }

    #[test]
    fn padding_and_size_helpers_hold_their_boundaries() {
        for (len, expected) in [
            (0, 0),
            (1, 7),
            (2, 6),
            (3, 5),
            (4, 4),
            (5, 3),
            (6, 2),
            (7, 1),
            (8, 0),
            (9, 7),
            (15, 1),
            (16, 0),
        ] {
            assert_eq!(chunk_padding(len), expected, "padding for len {len}");
        }

        assert!(!resource_size_exceeds_limit(0));
        assert!(!resource_size_exceeds_limit(MAX_RESOURCE_BYTES));
        assert!(resource_size_exceeds_limit(MAX_RESOURCE_BYTES + 1));
        assert!(!document_size_exceeds_limit(0));
        assert!(!document_size_exceeds_limit(MAX_DOCUMENT_BYTES));
        assert!(document_size_exceeds_limit(MAX_DOCUMENT_BYTES + 1));
    }

    #[test]
    fn file_length_check_covers_mismatch_trailing_and_limit() {
        assert_eq!(
            check_file_length(10, 9),
            Err(ContainerError::LengthMismatch)
        );
        assert_eq!(check_file_length(9, 10), Err(ContainerError::TrailingBytes));
        assert_eq!(check_file_length(9, 9), Ok(()));
        assert_eq!(
            check_file_length(MAX_DOCUMENT_BYTES, MAX_DOCUMENT_BYTES),
            Ok(())
        );
        assert_eq!(
            check_file_length(MAX_DOCUMENT_BYTES + 1, MAX_DOCUMENT_BYTES + 1),
            Err(ContainerError::Document(CborError::LimitExceeded))
        );
    }

    #[test]
    fn decode_rejects_short_and_newer_file_headers() {
        let mut short = header_bytes(CONTAINER_VERSION, 16);
        short.truncate(15);
        assert_eq!(decode_container(&short), Err(ContainerError::Malformed));

        let newer = header_bytes(CONTAINER_VERSION + 1, 16);
        assert_eq!(decode_container(&newer), Err(ContainerError::FormatTooNew));
    }

    #[test]
    fn decode_rejects_short_or_malformed_chunk_headers() {
        // 24 bytes remain after the file header: too short for a chunk header.
        let mut short = header_bytes(CONTAINER_VERSION, 40);
        short.resize(40, 0);
        assert_eq!(decode_container(&short), Err(ContainerError::Malformed));

        // Exactly 56 bytes remain, but the chunk type is unsupported.
        let unknown_chunk = raw_chunk(99, CODEC_STORE, [0; 32], 0, 0);
        let container = raw_container(&unknown_chunk);
        assert_eq!(
            decode_container(&container),
            Err(ContainerError::Unsupported)
        );
    }

    #[test]
    fn decode_rejects_stored_length_past_the_end() {
        let chunk = raw_chunk(CHUNK_DOCUMENT, CODEC_STORE, [0; 32], 100, 100);
        let container = raw_container(&chunk);
        assert_eq!(
            decode_container(&container),
            Err(ContainerError::LengthMismatch)
        );
    }

    #[test]
    fn decode_checks_resource_declared_size_only_for_resource_chunks() {
        let chunk = raw_chunk(
            CHUNK_DOCUMENT,
            CODEC_STORE,
            [0; 32],
            MAX_RESOURCE_BYTES + 1,
            0,
        );
        let container = raw_container(&chunk);
        assert_eq!(
            decode_container(&container),
            Err(ContainerError::LengthMismatch)
        );
    }

    #[test]
    fn decode_accepts_resource_size_at_the_limit_and_rejects_larger() {
        let doc_cbor = encode_document(&document(alloc::vec::Vec::new())).expect("encodes");
        let mut body = alloc::vec::Vec::new();
        write_chunk(&mut body, CHUNK_DOCUMENT, CODEC_STORE, &[0; 32], &doc_cbor)
            .expect("document chunk writes");

        let at_limit = {
            let mut bytes = body.clone();
            bytes.extend_from_slice(&raw_chunk(
                CHUNK_RESOURCE,
                CODEC_STORE,
                [9; 32],
                MAX_RESOURCE_BYTES,
                0,
            ));
            bytes
        };
        let container = raw_container(&at_limit);
        assert_eq!(
            decode_container(&container),
            Err(ContainerError::LengthMismatch)
        );

        let mut over = body;
        over.extend_from_slice(&raw_chunk(
            CHUNK_RESOURCE,
            CODEC_STORE,
            [9; 32],
            MAX_RESOURCE_BYTES + 1,
            0,
        ));
        let container = raw_container(&over);
        assert_eq!(
            decode_container(&container),
            Err(ContainerError::Document(CborError::LimitExceeded))
        );
    }

    #[test]
    fn decode_rejects_padding_past_the_end() {
        let mut chunk = raw_chunk(CHUNK_DOCUMENT, CODEC_STORE, [0; 32], 1, 1);
        chunk.push(0);
        let container = raw_container(&chunk);
        assert_eq!(
            decode_container(&container),
            Err(ContainerError::LengthMismatch)
        );
    }

    #[test]
    fn decode_rejects_a_second_document_chunk_even_without_resources() {
        let doc_cbor = encode_document(&document(alloc::vec::Vec::new())).expect("encodes");
        let mut body = alloc::vec::Vec::new();
        for _ in 0..2 {
            write_chunk(&mut body, CHUNK_DOCUMENT, CODEC_STORE, &[0; 32], &doc_cbor)
                .expect("document chunk writes");
        }
        let container = raw_container(&body);
        assert_eq!(decode_container(&container), Err(ContainerError::Malformed));
    }
}
