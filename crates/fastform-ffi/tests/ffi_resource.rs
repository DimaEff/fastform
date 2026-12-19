#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

//! Behavioural tests of the read-only resource ABI (`design/48 §1.9`,
//! `design/49 §6`): metadata comes from the core without decoding, reads are
//! chunked at 64 KiB, and missing ids or offsets are `NotFound`.

use std::collections::BTreeMap;
use std::mem::size_of;
use std::ptr;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocumentHeader, DocumentId, EmbeddedPayload, Mat2x3,
    MediaType, ObjId, ObjStamp, ObjectRecord, OrderKey, Payload, Rect, ResourceBytes, ResourceId,
    ResourceMeta, encode_container,
};
use fastform_ffi as ffi;
use ffi::{FfResourceMeta, FfResourceRef, FfStatus};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const NOT_FOUND: FfStatus = 8;
const BUFFER_FULL: FfStatus = 11;

const CHUNK: usize = 64 * 1024;

/// An owned document handle.
struct Doc(*mut ffi::FfDoc);

impl Doc {
    /// Creates a document from encoded `.fastform` container bytes.
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffer is valid for the duration of the call.
        let status = unsafe { ffi::ff_doc_create(bytes.as_ptr(), bytes.len(), &raw mut pointer) };
        assert_eq!(status, OK);
        assert!(!pointer.is_null());
        Self(pointer)
    }

    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut ffi::FfDoc {
        self.0
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        unsafe { ffi::ff_doc_free(self.0) };
    }
}

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// A base-62 fixture key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// The image resource bytes.
fn image_bytes() -> Vec<u8> {
    b"\x89PNG\r\n\x1a\nimage-bytes".to_vec()
}

/// The poster resource bytes.
fn poster_bytes() -> &'static [u8] {
    b"RIFFposter-webp"
}

/// The embedded resource bytes.
fn embedded_bytes() -> &'static [u8] {
    b"%PDF-1.7 embedded bytes"
}

/// The large chunked resource bytes.
fn large_bytes() -> Vec<u8> {
    (0..150_000_u32)
        .map(|index| (index.wrapping_mul(37).wrapping_add(11) % 251) as u8)
        .collect()
}

/// The resource content address of `bytes`.
fn digest(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// The content address of the image resource.
fn image_id() -> [u8; 32] {
    digest(&image_bytes())
}

/// The content address of the poster resource.
fn poster_id() -> [u8; 32] {
    digest(poster_bytes())
}

/// The content address of the embedded resource.
fn embedded_id() -> [u8; 32] {
    digest(embedded_bytes())
}

/// The content address of the large resource.
fn large_id() -> [u8; 32] {
    digest(&large_bytes())
}

/// A resource meta with the frozen media type.
fn meta(id: ResourceId, media_type: &str, size: u64) -> ResourceMeta {
    ResourceMeta {
        id,
        media_type: MediaType::new(media_type).expect("valid media type"),
        size,
        unknown: Vec::new(),
    }
}

/// Builds the resource fixture container.
fn resource_container() -> Vec<u8> {
    let image = image_bytes();
    let large = large_bytes();
    let image_id = ResourceId::new(image_id());
    let poster_id = ResourceId::new(poster_id());
    let embedded_id = ResourceId::new(embedded_id());
    let large_id = ResourceId::new(large_id());

    let resources = vec![
        meta(image_id, "image/png", image.len() as u64),
        meta(poster_id, "image/webp", poster_bytes().len() as u64),
        meta(
            embedded_id,
            "application/pdf",
            embedded_bytes().len() as u64,
        ),
        meta(large_id, "application/octet-stream", large.len() as u64),
    ];
    let blobs = vec![
        ResourceBytes {
            id: image_id,
            bytes: image,
        },
        ResourceBytes {
            id: poster_id,
            bytes: poster_bytes().to_vec(),
        },
        ResourceBytes {
            id: embedded_id,
            bytes: embedded_bytes().to_vec(),
        },
        ResourceBytes {
            id: large_id,
            bytes: large,
        },
    ];

    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([11; 16]),
        generation: 3,
        lamport: 1,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor(),
            name: None,
            color: None,
            next_counter: 10,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    };
    let stamp = ObjStamp {
        lamport: 1,
        actor: actor(),
    };
    let objects = vec![
        ObjectRecord {
            id: ObjId::new(actor(), 2).expect("valid id"),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: stamp,
            transform: Mat2x3::IDENTITY,
            bounds: Rect::new(0.0, 0.0, 64.0, 32.0),
            payload: Payload::Image(fastform_api::ImagePayload {
                resource: image_id,
                natural: [64, 32],
                sampling: fastform_api::Sampling::Linear,
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        },
        ObjectRecord {
            id: ObjId::new(actor(), 3).expect("valid id"),
            parent: ObjId::ROOT,
            pos: key("B"),
            at: stamp,
            transform: Mat2x3::IDENTITY,
            bounds: Rect::new(0.0, 0.0, 595.0, 842.0),
            payload: Payload::Embedded(EmbeddedPayload {
                media_type: MediaType::new("application/pdf").expect("valid media type"),
                provider: None,
                resource: embedded_id,
                natural: [595, 842],
                poster: Some(poster_id),
                settings: Vec::new(),
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        },
    ];
    let decoded = DecodedDocument {
        header,
        objects,
        tombstones: Vec::new(),
        resources,
        unknown: Vec::new(),
    };
    encode_container(&decoded, &blobs).expect("fixture container encodes")
}

/// A zeroed resource metadata struct.
fn zeroed_meta() -> FfResourceMeta {
    FfResourceMeta {
        id: [0; 32],
        media_type: [0; 64],
        media_type_len: 0,
        size: 0,
        width: 0,
        height: 0,
    }
}

/// Reads one resource metadata record.
fn read_meta(doc: &Doc, id: *const u8) -> (FfStatus, FfResourceMeta) {
    let mut out = zeroed_meta();
    // SAFETY: the document and id are valid and `out` is writable.
    let status = unsafe { ffi::ff_resource_meta(doc.as_mut(), id, &raw mut out) };
    (status, out)
}

/// Reads the whole resource through chunked calls.
fn read_all(doc: &Doc, id: *const u8, size: u64) -> Vec<u8> {
    let mut collected = Vec::new();
    let mut offset = 0_u64;
    let mut buffer = vec![0_u8; CHUNK];
    while offset < size {
        let mut written = 0_usize;
        // SAFETY: the document and id are valid and the buffer is writable.
        let status = unsafe {
            ffi::ff_resource_read(
                doc.as_mut(),
                id,
                offset,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        };
        assert_eq!(status, OK);
        assert!(written > 0 && written <= CHUNK);
        collected.extend_from_slice(&buffer[..written]);
        offset += u64::try_from(written).expect("small chunk");
    }
    collected
}

#[test]
fn resource_meta_reports_media_type_size_and_zero_dims() {
    let doc = Doc::from_bytes(&resource_container());
    let (status, out) = read_meta(&doc, image_id().as_ptr());
    assert_eq!(status, OK);
    assert_eq!(out.id, image_id());
    assert_eq!(&out.media_type[..out.media_type_len as usize], b"image/png");
    assert_eq!(out.size, image_bytes().len() as u64);
    assert_eq!(out.width, 0, "the core never decodes dimensions");
    assert_eq!(out.height, 0);
    assert!(
        out.media_type[out.media_type_len as usize..]
            .iter()
            .all(|&byte| byte == 0),
        "trailing media_type bytes stay zero"
    );

    let (status, large) = read_meta(&doc, large_id().as_ptr());
    assert_eq!(status, OK);
    assert_eq!(large.size, 150_000);
    assert_eq!(
        &large.media_type[..large.media_type_len as usize],
        b"application/octet-stream"
    );
    assert_eq!((large.width, large.height), (0, 0));
}

#[test]
fn resource_meta_missing_is_not_found_and_leaves_out_unchanged() {
    let doc = Doc::from_bytes(&resource_container());
    let mut out = FfResourceMeta {
        id: [0xAA; 32],
        media_type: [0xAA; 64],
        media_type_len: 7,
        size: 9,
        width: 3,
        height: 4,
    };
    // SAFETY: the id is valid and the out pointer is writable.
    let status = unsafe { ffi::ff_resource_meta(doc.as_mut(), [99; 32].as_ptr(), &raw mut out) };
    assert_eq!(status, NOT_FOUND);
    assert_eq!(out.id, [0xAA; 32]);
    assert_eq!(out.media_type_len, 7);
    assert_eq!(out.size, 9);
    assert_eq!((out.width, out.height), (3, 4));
}

#[test]
fn resource_read_is_chunked_and_missing_is_not_found() {
    let doc = Doc::from_bytes(&resource_container());
    let expected = large_bytes();
    let collected = read_all(&doc, large_id().as_ptr(), expected.len() as u64);
    assert_eq!(collected, expected);

    let mut buffer = [0xAA_u8; 16];
    let mut written = 77_usize;
    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            [99; 32].as_ptr(),
            0,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, NOT_FOUND);
    assert_eq!(buffer, [0xAA_u8; 16], "missing read writes nothing");
    assert_eq!(written, 0);
}

#[test]
fn resource_read_offset_out_of_range_is_not_found() {
    let doc = Doc::from_bytes(&resource_container());
    let size = poster_bytes().len() as u64;
    let mut buffer = [0xAA_u8; 64];
    let mut written = 0_usize;

    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            poster_id().as_ptr(),
            size,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, NOT_FOUND, "offset equal to size is out of range");
    assert_eq!(buffer, [0xAA_u8; 64]);

    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            poster_id().as_ptr(),
            size + 1,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, NOT_FOUND);
    assert_eq!(written, 0);

    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            poster_id().as_ptr(),
            u64::MAX,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, NOT_FOUND);

    let mut tail = 0_usize;
    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            poster_id().as_ptr(),
            size - 1,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut tail,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(tail, 1);
    assert_eq!(buffer[0], *poster_bytes().last().expect("non-empty poster"));
}

#[test]
fn image_and_poster_resources_are_readable() {
    let doc = Doc::from_bytes(&resource_container());
    let image = read_all(&doc, image_id().as_ptr(), image_bytes().len() as u64);
    assert_eq!(image, image_bytes());
    let poster = read_all(&doc, poster_id().as_ptr(), poster_bytes().len() as u64);
    assert_eq!(poster, poster_bytes());
    let embedded = read_all(&doc, embedded_id().as_ptr(), embedded_bytes().len() as u64);
    assert_eq!(embedded, embedded_bytes());

    let (status, image_meta) = read_meta(&doc, image_id().as_ptr());
    assert_eq!(status, OK);
    assert_eq!(
        &image_meta.media_type[..image_meta.media_type_len as usize],
        b"image/png"
    );
    let (status, poster_meta) = read_meta(&doc, poster_id().as_ptr());
    assert_eq!(status, OK);
    assert_eq!(
        &poster_meta.media_type[..poster_meta.media_type_len as usize],
        b"image/webp"
    );
    assert_eq!(poster_meta.size, poster_bytes().len() as u64);
}

#[test]
fn resource_read_chunk_boundary_is_64kib() {
    let doc = Doc::from_bytes(&resource_container());
    let large = large_bytes();
    let mut buffer = vec![0_u8; 1_048_576];
    let mut written = 0_usize;
    // SAFETY: the document, id and oversized buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            large_id().as_ptr(),
            0,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, CHUNK, "one call never returns more than 64 KiB");
    assert_eq!(&buffer[..written], &large[..CHUNK]);

    // Read the exact remainder from the second chunk.
    let mut second = 0_usize;
    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            large_id().as_ptr(),
            CHUNK as u64,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut second,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(second, CHUNK);
    assert_eq!(&buffer[..second], &large[CHUNK..2 * CHUNK]);

    // The tail is shorter than the chunk cap and reads exactly the remainder.
    let remaining = large.len() - 2 * CHUNK;
    let mut tail = 0_usize;
    // SAFETY: the document, id and buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            large_id().as_ptr(),
            (2 * CHUNK) as u64,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut tail,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(tail, remaining);
    assert_eq!(&buffer[..tail], &large[2 * CHUNK..]);
}

#[test]
fn resource_read_buffer_full_reports_required_size_and_writes_nothing() {
    let doc = Doc::from_bytes(&resource_container());
    let mut written = 1_usize;
    // SAFETY: the document and id are valid; a null buffer is the size query.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            large_id().as_ptr(),
            0,
            ptr::null_mut(),
            0,
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, CHUNK, "required size is min(64 KiB, remaining)");

    let mut small = [0xAA_u8; 16];
    // SAFETY: the document, id and small buffer are valid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            large_id().as_ptr(),
            0,
            small.as_mut_ptr(),
            small.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, CHUNK);
    assert_eq!(small, [0xAA_u8; 16], "BufferFull writes nothing");

    let image_size = image_bytes().len();
    let mut query = 0_usize;
    // SAFETY: the document and id are valid; a null buffer is the size query.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            image_id().as_ptr(),
            0,
            ptr::null_mut(),
            0,
            &raw mut query,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(query, image_size, "a short resource reports its full size");
}

#[test]
fn resource_invalid_arguments_are_invalid_argument() {
    let doc = Doc::from_bytes(&resource_container());
    let mut out = zeroed_meta();
    let mut written = 0_usize;
    let mut buffer = [0_u8; 8];

    // SAFETY: the arguments are deliberately invalid.
    let status = unsafe { ffi::ff_resource_meta(ptr::null(), image_id().as_ptr(), &raw mut out) };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the arguments are deliberately invalid.
    let status = unsafe { ffi::ff_resource_meta(doc.as_mut(), ptr::null(), &raw mut out) };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the arguments are deliberately invalid.
    let status =
        unsafe { ffi::ff_resource_meta(doc.as_mut(), image_id().as_ptr(), ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);

    // SAFETY: the arguments are deliberately invalid.
    let status = unsafe {
        ffi::ff_resource_read(
            ptr::null_mut(),
            image_id().as_ptr(),
            0,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the arguments are deliberately invalid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            ptr::null(),
            0,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the arguments are deliberately invalid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            image_id().as_ptr(),
            0,
            ptr::null_mut(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the arguments are deliberately invalid.
    let status = unsafe {
        ffi::ff_resource_read(
            doc.as_mut(),
            image_id().as_ptr(),
            0,
            buffer.as_mut_ptr(),
            buffer.len(),
            ptr::null_mut(),
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
}

#[test]
fn resource_pods_match_design_49_size() {
    assert_eq!(size_of::<FfResourceMeta>(), 120);
    assert_eq!(size_of::<FfResourceRef>(), 108);
}
