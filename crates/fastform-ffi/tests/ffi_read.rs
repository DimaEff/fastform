#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

//! Behavioural tests of the Task 1 read ABI (`design/48 §1.3`): history,
//! object info(s), children, hit-test and selection bounds.

use std::collections::BTreeMap;
use std::mem::size_of;
use std::ptr;

use fastform_api::{
    ActorId, ActorRecord, Base, CHANGESET_SCHEMA_V1, ChangeSet, Color, DecodedDocument,
    DocumentHeader, DocumentId, EmbeddedPayload, GroupPayload, ImagePayload, Mat2x3, MediaType,
    ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Payload, PluginId, PluginPayload,
    PluginRef, PluginTypeId, PrefixVersion, Rect, ResourceId, Sampling, StrokePayload, StrokeStyle,
    TxId, UnavailablePayload, UnavailableReason, encode_change_set, encode_container,
};
use fastform_ffi as ffi;
use ffi::{FfHistoryView, FfObjId, FfObjInfo, FfStatus, FfVersion};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const LIMIT_EXCEEDED: FfStatus = 4;
const NOT_FOUND: FfStatus = 8;
const BUFFER_FULL: FfStatus = 11;

const DOCUMENT_ID: [u8; 16] = [5; 16];

/// An owned document handle.
struct Doc(*mut ffi::FfDoc);

impl Doc {
    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut ffi::FfDoc {
        self.0
    }

    /// Returns the read-only raw handle.
    fn as_ptr(&self) -> *const ffi::FfDoc {
        self.0
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        unsafe { ffi::ff_doc_free(self.0) };
    }
}

/// A header with actor 1 and room for object counters.
fn header() -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new(DOCUMENT_ID),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: ActorId::new(1).expect("1 is a valid actor"),
            name: None,
            color: None,
            next_counter: 1_000,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

/// Opens an in-memory document with the given objects.
fn open(objects: Vec<ObjectRecord>) -> Doc {
    let decoded = DecodedDocument {
        header: header(),
        objects,
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    let bytes = encode_container(&decoded, &[]).expect("fixture container encodes");
    let mut pointer = ptr::null_mut();
    // SAFETY: the buffer is valid for the duration of the call.
    let status = unsafe { ffi::ff_doc_create(bytes.as_ptr(), bytes.len(), &raw mut pointer) };
    assert_eq!(status, OK);
    assert!(!pointer.is_null());
    Doc(pointer)
}

/// An empty document with actor 1 and counters past the frontier.
fn empty() -> Doc {
    open(Vec::new())
}

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// An object id for actor 1.
fn id(counter: u64) -> ObjId {
    ObjId::new(actor(), counter).expect("valid object id")
}

/// The C form of an object id.
fn ff_id(counter: u64) -> FfObjId {
    FfObjId { actor: 1, counter }
}

/// A fixture order key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group payload.
fn group_payload() -> Payload {
    Payload::Group(GroupPayload {
        unknown: Vec::new(),
    })
}

/// A stroke payload with the supplied brush.
fn stroke_payload(brush: &str, version: (u16, u16, u16)) -> Payload {
    Payload::Stroke(StrokePayload {
        brush: PluginRef {
            id: PluginId::new(brush).expect("valid plugin id"),
            version: PrefixVersion::new(version.0, version.1, version.2),
        },
        seed: 7,
        samples: Vec::new(),
        style: StrokeStyle {
            size: 4.0,
            color: Color(0xff00_0000),
            opacity: 1.0,
            extra: Vec::new(),
        },
        unknown: Vec::new(),
    })
}

/// An image payload.
fn image_payload(resource: [u8; 32], natural: [u32; 2]) -> Payload {
    Payload::Image(ImagePayload {
        resource: ResourceId::new(resource),
        natural,
        sampling: Sampling::Linear,
        unknown: Vec::new(),
    })
}

/// A record at `pos` with the supplied placement and payload.
fn record(
    object_id: ObjId,
    parent: ObjId,
    pos: &str,
    transform: Mat2x3,
    bounds: Rect,
    payload: Payload,
) -> ObjectRecord {
    ObjectRecord {
        id: object_id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 1,
            actor: object_id.actor(),
        },
        transform,
        bounds,
        payload,
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// A zeroed `FfObjInfo` for sentinel assertions.
fn zero_info() -> FfObjInfo {
    // SAFETY: `FfObjInfo` is a plain POD of integers, floats and byte arrays.
    unsafe { std::mem::zeroed() }
}

/// A single-root-change set adding one group object.
fn add_change_set(seq: u64, start_op: u64, rev: u64, lamport: u64) -> Vec<u8> {
    let change_set = ChangeSet {
        schema: CHANGESET_SCHEMA_V1,
        doc: DocumentId::new(DOCUMENT_ID),
        tx: TxId {
            actor: actor(),
            seq,
        },
        lamport,
        base: Base {
            rev,
            deps: Vec::new(),
        },
        start_op,
        origin: Origin::User,
        gesture: None,
        pre: Vec::new(),
        ops: vec![Op::Add {
            object: record(
                id(2),
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 10.0, 20.0),
                group_payload(),
            ),
        }],
        unknown: Vec::new(),
    };
    encode_change_set(&change_set).expect("change set encodes")
}

/// Reads the history view and asserts success.
fn history(doc: &Doc) -> FfHistoryView {
    let mut view = FfHistoryView {
        can_undo: 0,
        can_redo: 0,
        undo_depth: 0,
        redo_depth: 0,
        generation: 0,
    };
    // SAFETY: the document is live and the view is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_history(doc.as_ptr(), &raw mut view) },
        OK
    );
    view
}

#[test]
fn history_is_empty_after_save_and_reopen() {
    let doc = empty();
    let change_set = add_change_set(1, 2, 0, 1);
    // SAFETY: the document and buffer are live.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), change_set.as_ptr(), change_set.len()) },
        OK
    );
    assert_eq!(history(&doc).undo_depth, 1);

    let mut needed = 0_usize;
    // SAFETY: the document is live; a null buffer is a size query.
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_ptr(), ptr::null_mut(), 0, &raw mut needed) },
        BUFFER_FULL
    );
    let mut bytes = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the buffer is writable and large enough.
    assert_eq!(
        unsafe {
            ffi::ff_doc_save(
                doc.as_ptr(),
                bytes.as_mut_ptr(),
                bytes.len(),
                &raw mut written,
            )
        },
        OK
    );
    assert_eq!(written, needed);

    let mut reopened = ptr::null_mut();
    // SAFETY: the buffer is valid for the duration of the call.
    assert_eq!(
        unsafe { ffi::ff_doc_create(bytes.as_ptr(), written, &raw mut reopened) },
        OK
    );
    let mut view = FfHistoryView {
        can_undo: 1,
        can_redo: 1,
        undo_depth: 9,
        redo_depth: 9,
        generation: 9,
    };
    // SAFETY: the reopened handle is live and the view is writable.
    assert_eq!(unsafe { ffi::ff_doc_history(reopened, &raw mut view) }, OK);
    assert_eq!(view.can_undo, 0);
    assert_eq!(view.can_redo, 0);
    assert_eq!(view.undo_depth, 0);
    assert_eq!(view.redo_depth, 0);
    assert_eq!(view.generation, 1);
    // SAFETY: the handle is live and freed once.
    unsafe { ffi::ff_doc_free(reopened) };
}

#[test]
fn history_reports_undo_and_redo_depths() {
    let doc = empty();
    let view = history(&doc);
    assert_eq!(view.can_undo, 0);
    assert_eq!(view.can_redo, 0);
    assert_eq!(view.undo_depth, 0);
    assert_eq!(view.redo_depth, 0);
    assert_eq!(view.generation, 0);

    let change_set = add_change_set(1, 2, 0, 1);
    // SAFETY: the document and buffer are live.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), change_set.as_ptr(), change_set.len()) },
        OK
    );
    let view = history(&doc);
    assert_eq!(view.can_undo, 1);
    assert_eq!(view.can_redo, 0);
    assert_eq!(view.undo_depth, 1);
    assert_eq!(view.redo_depth, 0);
    assert_eq!(view.generation, 1);

    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, OK);
    let view = history(&doc);
    assert_eq!(view.can_undo, 0);
    assert_eq!(view.can_redo, 1);
    assert_eq!(view.undo_depth, 0);
    assert_eq!(view.redo_depth, 1);
    assert_eq!(view.generation, 2);

    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_redo(doc.as_mut()) }, OK);
    let view = history(&doc);
    assert_eq!(view.can_undo, 1);
    assert_eq!(view.can_redo, 0);
    assert_eq!(view.undo_depth, 1);
    assert_eq!(view.redo_depth, 0);
    assert_eq!(view.generation, 3);
}

#[test]
fn history_rejects_null_arguments() {
    let doc = empty();
    // SAFETY: null is explicitly allowed as an invalid-input probe.
    assert_eq!(
        unsafe { ffi::ff_doc_history(doc.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut view = FfHistoryView {
        can_undo: 0,
        can_redo: 0,
        undo_depth: 0,
        redo_depth: 0,
        generation: 0,
    };
    // SAFETY: null is explicitly allowed as an invalid-input probe.
    assert_eq!(
        unsafe { ffi::ff_doc_history(ptr::null(), &raw mut view) },
        INVALID_ARGUMENT
    );
}

#[test]
fn object_info_reports_kind_flags_and_versions() {
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 20.0),
            stroke_payload("com.fastform.brush.pencil", (1, 2, 3)),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(30.0, 0.0, 100.0, 50.0),
            image_payload([9; 32], [640, 480]),
        ),
        record(
            id(4),
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 100.0, 200.0, 200.0),
            group_payload(),
        ),
    ]);

    let mut info = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(2), &raw mut info) },
        OK
    );
    assert_eq!(info.struct_version, 1);
    assert_eq!(info.id, ff_id(2));
    assert_eq!(
        info.parent,
        FfObjId {
            actor: 0,
            counter: 0
        }
    );
    assert_eq!(info.kind, 0, "stroke");
    assert_eq!(info.flags & 0b11, 0b11, "can_edit | can_resize");
    assert_eq!(info.flags & 0b100, 0, "can_bind is false");
    assert_eq!(info.flags & 0b1000, 0b1000, "available");
    assert_eq!(info.flags & (1 << 5), 0, "not truncated");
    assert_eq!(info.bounds_parent, [0.0, 0.0, 10.0, 20.0]);
    assert_eq!(info.transform_parent, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    assert_eq!(
        info.brush_id_len as usize,
        "com.fastform.brush.pencil".len()
    );
    assert_eq!(
        &info.brush_id[..info.brush_id_len as usize],
        b"com.fastform.brush.pencil"
    );
    assert_eq!(
        FfVersion {
            major: info.brush_version.major,
            minor: info.brush_version.minor,
            patch: info.brush_version.patch,
            _pad: 0,
        },
        FfVersion {
            major: 1,
            minor: 2,
            patch: 3,
            _pad: 0,
        }
    );

    let mut image = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(3), &raw mut image) },
        OK
    );
    assert_eq!(image.kind, 1, "image");
    assert_eq!(image.flags & 0b11, 0b11);
    assert_eq!(image.natural_wh, [640, 480]);
    assert_eq!(image.resource_id, [9; 32]);
    assert_eq!(image.has_resource, 1);
    assert_eq!(image.has_poster, 0);

    let mut group = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(4), &raw mut group) },
        OK
    );
    assert_eq!(group.kind, 2, "group");
    assert_eq!(group.flags & 0b11, 0b11);
    assert_eq!(group.has_resource, 0);

    let mut untouched = zero_info();
    untouched.struct_version = 77;
    untouched.kind = 9;
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(999), &raw mut untouched) },
        NOT_FOUND
    );
    assert_eq!(untouched.struct_version, 77);
    assert_eq!(untouched.kind, 9);

    // SAFETY: null output is an invalid-input probe.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(2), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
}

#[test]
fn object_info_reports_embedded_plugin_and_unavailable_fields() {
    let plugin_type = PluginTypeId::new(
        PluginId::new("com.example.widgets").expect("valid plugin id"),
        "chart.bar",
    )
    .expect("valid type");
    let provider = PluginRef {
        id: PluginId::new("com.example.viewer").expect("valid plugin id"),
        version: PrefixVersion::new(4, 5, 6),
    };
    let poster = ResourceId::new([8; 32]);
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Payload::Embedded(EmbeddedPayload {
                media_type: MediaType::new("application/pdf").expect("valid media type"),
                provider: Some(provider.clone()),
                resource: ResourceId::new([7; 32]),
                natural: [595, 842],
                poster: Some(poster),
                settings: Vec::new(),
                unknown: Vec::new(),
            }),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Payload::Plugin(PluginPayload {
                type_id: plugin_type,
                schema: 3,
                provider: Some(provider),
                data: Vec::new(),
                unknown: Vec::new(),
            }),
        ),
        record(
            id(4),
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Payload::Unavailable(UnavailablePayload {
                original_type: String::from("com.example.unknown"),
                original_bytes: Vec::new(),
                reason: UnavailableReason::SchemaMismatch,
                unknown: Vec::new(),
            }),
        ),
    ]);

    let mut embedded = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(2), &raw mut embedded) },
        OK
    );
    assert_eq!(embedded.kind, 3, "embedded");
    assert_eq!(
        embedded.flags & 0b1,
        0,
        "can_edit is false without a runtime provider"
    );
    assert_eq!(
        &embedded.media_type[..embedded.media_type_len as usize],
        b"application/pdf"
    );
    assert_eq!(
        &embedded.provider_id[..embedded.provider_id_len as usize],
        b"com.example.viewer"
    );
    assert_eq!(embedded.provider_version.major, 4);
    assert_eq!(embedded.provider_version.minor, 5);
    assert_eq!(embedded.provider_version.patch, 6);
    assert_eq!(embedded.natural_wh, [595, 842]);
    assert_eq!(embedded.resource_id, [7; 32]);
    assert_eq!(embedded.has_resource, 1);
    assert_eq!(embedded.poster_id, [8; 32]);
    assert_eq!(embedded.has_poster, 1);

    let mut plugin = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(3), &raw mut plugin) },
        OK
    );
    assert_eq!(plugin.kind, 4, "plugin");
    assert_eq!(plugin.flags & 0b1, 0);
    assert_eq!(plugin.schema, 3);
    assert_eq!(
        &plugin.type_id[..plugin.type_id_len as usize],
        b"com.example.widgets:chart.bar"
    );
    assert_eq!(plugin.has_resource, 0);
    assert_eq!(plugin.has_poster, 0);

    let mut unavailable = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(4), &raw mut unavailable) },
        OK
    );
    assert_eq!(unavailable.kind, 5, "unavailable");
    assert_eq!(unavailable.flags, 0, "all flags false, available included");
    assert_eq!(unavailable.unavailable_reason, 2, "schema mismatch");
    assert_eq!(
        &unavailable.original_type[..unavailable.original_type_len as usize],
        b"com.example.unknown"
    );
}

#[test]
fn object_info_truncates_utf8_on_boundary_with_flag() {
    let long_type = format!("a{}", "ж".repeat(80));
    let brush_max = format!("com.{}", "a".repeat(92));
    assert_eq!(brush_max.len(), 96);
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Payload::Unavailable(UnavailablePayload {
                original_type: long_type.clone(),
                original_bytes: Vec::new(),
                reason: UnavailableReason::UnknownType,
                unknown: Vec::new(),
            }),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            stroke_payload(&brush_max, (2, 3, 4)),
        ),
    ]);

    let mut info = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(2), &raw mut info) },
        OK
    );
    assert_ne!(info.flags & (1 << 5), 0, "truncated flag is set");
    assert_eq!(info.original_type_len, 127);
    let prefix = std::str::from_utf8(&info.original_type[..127]).expect("valid UTF-8 prefix");
    assert_eq!(prefix.as_bytes(), &long_type.as_bytes()[..127]);
    assert_eq!(info.original_type[127], 0, "unwritten tail stays zero");
    assert!(prefix.len() < long_type.len());

    let mut stroke = zero_info();
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(3), &raw mut stroke) },
        OK
    );
    assert_eq!(stroke.brush_id_len, 96);
    assert_eq!(&stroke.brush_id[..96], brush_max.as_bytes());
    assert_eq!(stroke.flags & (1 << 5), 0);
    assert_eq!(stroke.brush_version.major, 2);
    assert_eq!(stroke.brush_version.minor, 3);
    assert_eq!(stroke.brush_version.patch, 4);
}

#[test]
fn object_infos_skips_missing_and_reports_counts() {
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            group_payload(),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            group_payload(),
        ),
        record(
            id(4),
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            group_payload(),
        ),
    ]);
    let missing_one = FfObjId {
        actor: 1,
        counter: 999,
    };
    let missing_two = FfObjId {
        actor: 2,
        counter: 2,
    };
    let ids = [ff_id(2), missing_one, ff_id(4), missing_two, ff_id(3)];
    let mut out = [
        zero_info(),
        zero_info(),
        zero_info(),
        zero_info(),
        zero_info(),
    ];
    out[3].struct_version = 77;
    out[4].struct_version = 77;
    let mut written = 0_usize;
    let mut missing = 0_usize;
    // SAFETY: all buffers are live and writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut written,
                &raw mut missing,
            )
        },
        OK
    );
    assert_eq!(written, 3);
    assert_eq!(missing, 2);
    assert_eq!(out[0].id, ff_id(2));
    assert_eq!(out[1].id, ff_id(4));
    assert_eq!(out[2].id, ff_id(3));
    assert_eq!(out[3].struct_version, 77, "no holes past written");

    // Size query reports the full counts without writing the buffer.
    let mut required = 0_usize;
    let mut missing_count = 0_usize;
    // SAFETY: the document is live; a null output is a size query.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                ptr::null_mut(),
                0,
                &raw mut required,
                &raw mut missing_count,
            )
        },
        BUFFER_FULL
    );
    assert_eq!(required, 3);
    assert_eq!(missing_count, 2);

    // A too-small buffer writes nothing and still reports the full size.
    let mut small = [zero_info(), zero_info()];
    small[0].struct_version = 77;
    small[1].struct_version = 77;
    let mut small_written = 0_usize;
    let mut small_missing = 0_usize;
    // SAFETY: all buffers are live and writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                small.as_mut_ptr(),
                small.len(),
                &raw mut small_written,
                &raw mut small_missing,
            )
        },
        BUFFER_FULL
    );
    assert_eq!(small_written, 3);
    assert_eq!(small_missing, 2);
    assert_eq!(small[0].struct_version, 77);
    assert_eq!(small[1].struct_version, 77);

    // Empty input succeeds even with null buffers.
    let mut written = 9_usize;
    let mut missing = 9_usize;
    // SAFETY: null pointers are allowed when the count is zero.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ptr::null(),
                0,
                ptr::null_mut(),
                0,
                &raw mut written,
                &raw mut missing,
            )
        },
        OK
    );
    assert_eq!(written, 0);
    assert_eq!(missing, 0);
}

#[test]
fn object_infos_rejects_null_and_over_limit() {
    let doc = empty();
    let mut written = 0_usize;
    let mut missing = 0_usize;
    // SAFETY: null pointers are invalid-input probes.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ptr::null(),
                1,
                ptr::null_mut(),
                0,
                &raw mut written,
                &raw mut missing,
            )
        },
        INVALID_ARGUMENT
    );
    let ids = [ff_id(2)];
    // SAFETY: null is an invalid-input probe.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ids.as_ptr(),
                1,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &raw mut missing,
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: null is an invalid-input probe.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ids.as_ptr(),
                1,
                ptr::null_mut(),
                0,
                &raw mut written,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    let too_many = vec![ff_id(2); 4097];
    let mut required = 0_usize;
    let mut missing = 0_usize;
    // SAFETY: the id buffer is readable and the counts are writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                too_many.as_ptr(),
                too_many.len(),
                ptr::null_mut(),
                0,
                &raw mut required,
                &raw mut missing,
            )
        },
        LIMIT_EXCEEDED
    );
}

#[test]
fn children_reports_sorted_order_and_size_query() {
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            group_payload(),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            group_payload(),
        ),
        record(
            id(4),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            group_payload(),
        ),
        record(
            id(5),
            id(3),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            group_payload(),
        ),
    ]);

    let root = FfObjId {
        actor: 0,
        counter: 0,
    };
    let mut count = 0_usize;
    // SAFETY: the document is live; a null output is a size query.
    assert_eq!(
        unsafe { ffi::ff_doc_children(doc.as_mut(), root, ptr::null_mut(), 0, &raw mut count) },
        BUFFER_FULL
    );
    assert_eq!(count, 3);

    let mut small = [FfObjId {
        actor: 9,
        counter: 9,
    }; 2];
    // SAFETY: the output is writable and small; nothing must be written.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(
                doc.as_mut(),
                root,
                small.as_mut_ptr(),
                small.len(),
                &raw mut count,
            )
        },
        BUFFER_FULL
    );
    assert_eq!(count, 3);
    assert_eq!(
        small[0],
        FfObjId {
            actor: 9,
            counter: 9
        }
    );

    let mut out = [FfObjId {
        actor: 0,
        counter: 0,
    }; 4];
    // SAFETY: the output is writable and has capacity for every child.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(
                doc.as_mut(),
                root,
                out.as_mut_ptr(),
                out.len(),
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 3);
    assert_eq!(out[..3], [ff_id(3), ff_id(4), ff_id(2)]);

    // A group returns its own children.
    // SAFETY: the output is writable and large enough.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(doc.as_mut(), ff_id(3), out.as_mut_ptr(), 1, &raw mut count)
        },
        OK
    );
    assert_eq!(count, 1);
    assert_eq!(out[0], ff_id(5));

    // An empty parent or unknown parent yields an empty Ok result.
    // SAFETY: null output is allowed for an empty result.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(doc.as_mut(), ff_id(999), ptr::null_mut(), 0, &raw mut count)
        },
        OK
    );
    assert_eq!(count, 0);

    // SAFETY: null count is invalid input.
    assert_eq!(
        unsafe { ffi::ff_doc_children(doc.as_mut(), root, ptr::null_mut(), 0, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
}

#[test]
fn hit_test_reports_topmost_and_size_query() {
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 100.0, 100.0),
            image_payload([1; 32], [100, 100]),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(10.0, 10.0, 50.0, 50.0),
            stroke_payload("com.fastform.brush.pencil", (1, 0, 0)),
        ),
    ]);

    let mut count = 0_usize;
    // SAFETY: a null output is the size query.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                20.0,
                20.0,
                8.0,
                ptr::null_mut(),
                0,
                &raw mut count,
            )
        },
        BUFFER_FULL
    );
    assert_eq!(count, 2);

    let mut small = [FfObjId {
        actor: 9,
        counter: 9,
    }; 1];
    // SAFETY: the output is writable and too small; nothing must be written.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                20.0,
                20.0,
                8.0,
                small.as_mut_ptr(),
                small.len(),
                &raw mut count,
            )
        },
        BUFFER_FULL
    );
    assert_eq!(count, 2);
    assert_eq!(
        small[0],
        FfObjId {
            actor: 9,
            counter: 9
        }
    );

    let mut out = [FfObjId {
        actor: 0,
        counter: 0,
    }; 2];
    // SAFETY: the output is writable and large enough.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                20.0,
                20.0,
                8.0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 2);
    assert_eq!(out[0], ff_id(3), "topmost object first");
    assert_eq!(out[1], ff_id(2));

    // No hit yields an empty Ok result even with a null output.
    // SAFETY: null output is allowed when nothing matches.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                500.0,
                500.0,
                8.0,
                ptr::null_mut(),
                0,
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 0);
}

#[test]
fn hit_test_tolerance_is_eight_points_and_rejects_bad_floats() {
    let doc = open(vec![record(
        id(2),
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 10.0, 10.0),
        group_payload(),
    )]);
    let mut out = [FfObjId {
        actor: 0,
        counter: 0,
    }; 1];
    let mut count = 0_usize;
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                17.9,
                8.0,
                out.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 1);
    assert_eq!(out[0], ff_id(2));
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                18.0,
                8.0,
                out.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 1, "the tolerance border is inclusive");
    // SAFETY: the document is live and the output is writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                18.1,
                8.0,
                out.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 0);

    // SAFETY: invalid floats are probe inputs and must not panic.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                5.0,
                -1.0,
                out.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: invalid floats are probe inputs and must not panic.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                5.0,
                f32::NAN,
                out.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: invalid floats are probe inputs and must not panic.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                f32::NAN,
                5.0,
                8.0,
                out.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: null count is invalid input.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                5.0,
                8.0,
                out.as_mut_ptr(),
                1,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
}

#[test]
fn selection_bounds_unions_world_aabbs_and_rejects_missing() {
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 100.0]),
            Rect::new(0.0, 0.0, 10.0, 10.0),
            group_payload(),
        ),
        record(
            id(3),
            id(2),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            group_payload(),
        ),
        record(
            id(4),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(-5.0, -5.0, 5.0, 5.0),
            group_payload(),
        ),
    ]);

    let ids = [ff_id(3), ff_id(4)];
    let mut aabb = [0.0_f32; 4];
    // SAFETY: the ids are readable and the output is writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(doc.as_mut(), ids.as_ptr(), ids.len(), aabb.as_mut_ptr())
        },
        OK
    );
    assert_eq!(aabb, [-5.0, -5.0, 115.0, 115.0]);

    let missing = FfObjId {
        actor: 1,
        counter: 999,
    };
    let with_missing = [ff_id(3), missing];
    let mut untouched = [9.0_f32; 4];
    // SAFETY: the ids are readable and the output is writable but must stay untouched.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(
                doc.as_mut(),
                with_missing.as_ptr(),
                with_missing.len(),
                untouched.as_mut_ptr(),
            )
        },
        NOT_FOUND
    );
    assert_eq!(untouched, [9.0; 4]);
    let leading_missing = [missing, ff_id(3)];
    // SAFETY: the ids are readable and the output is writable but must stay untouched.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(
                doc.as_mut(),
                leading_missing.as_ptr(),
                leading_missing.len(),
                untouched.as_mut_ptr(),
            )
        },
        NOT_FOUND
    );
    assert_eq!(untouched, [9.0; 4]);

    // Empty selection writes a zero AABB and accepts a null id buffer.
    let mut empty_aabb = [9.0_f32; 4];
    // SAFETY: null ids are allowed for an empty selection.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(doc.as_mut(), ptr::null(), 0, empty_aabb.as_mut_ptr())
        },
        OK
    );
    assert_eq!(empty_aabb, [0.0; 4]);

    // SAFETY: null output is invalid input.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(doc.as_mut(), ids.as_ptr(), ids.len(), ptr::null_mut())
        },
        INVALID_ARGUMENT
    );
    // SAFETY: null ids with a non-zero count is invalid input.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(doc.as_mut(), ptr::null(), 1, untouched.as_mut_ptr())
        },
        INVALID_ARGUMENT
    );
}

#[test]
fn read_calls_keep_working_on_a_poisoned_document() {
    let doc = ffi::poisoning_doc_fixture();
    let mut view = FfHistoryView {
        can_undo: 1,
        can_redo: 1,
        undo_depth: 9,
        redo_depth: 9,
        generation: 0,
    };
    // SAFETY: the handle is live (poisoned) and the view is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_history(doc.as_ptr(), &raw mut view) },
        OK
    );
    assert_eq!(view.generation, 5);

    let mut info = zero_info();
    // SAFETY: the handle is live and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut_ptr(), ff_id(2), &raw mut info) },
        OK
    );
    assert_eq!(info.kind, 2, "group");

    let mut count = 0_usize;
    // SAFETY: the handle is live; a null output is a size query.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(
                doc.as_mut_ptr(),
                FfObjId {
                    actor: 0,
                    counter: 0,
                },
                ptr::null_mut(),
                0,
                &raw mut count,
            )
        },
        BUFFER_FULL
    );
    assert_eq!(count, 1);

    let mut ids = [FfObjId {
        actor: 0,
        counter: 0,
    }; 1];
    // SAFETY: the handle is live and the output is writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut_ptr(),
                5.0,
                5.0,
                8.0,
                ids.as_mut_ptr(),
                1,
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 1);
    assert_eq!(ids[0], ff_id(2));

    let mut aabb = [0.0_f32; 4];
    let ids = [ff_id(2)];
    // SAFETY: the handle is live and the output is writable.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(
                doc.as_mut_ptr(),
                ids.as_ptr(),
                ids.len(),
                aabb.as_mut_ptr(),
            )
        },
        OK
    );
    assert_eq!(aabb, [0.0, 0.0, 10.0, 20.0]);
}

#[test]
fn read_types_have_the_documented_sizes() {
    assert_eq!(size_of::<FfVersion>(), 8);
    assert_eq!(size_of::<FfHistoryView>(), 32);
    assert_eq!(size_of::<FfObjInfo>(), 744);
    assert_eq!(size_of::<FfObjId>(), 16);
}

#[test]
fn ff_doc_bounds_matches_object_info_bounds_world() {
    let doc = open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            Rect::new(0.0, 0.0, 10.0, 20.0),
            group_payload(),
        ),
        record(
            id(3),
            id(2),
            "A",
            Mat2x3::new([0.0, -1.0, 0.0, 1.0, 0.0, 0.0]),
            Rect::new(0.0, 0.0, 10.0, 20.0),
            group_payload(),
        ),
        record(
            id(4),
            id(3),
            "A",
            Mat2x3::new([2.0, 0.0, 3.0, 0.0, 3.0, 4.0]),
            Rect::new(0.0, 0.0, 4.0, 6.0),
            group_payload(),
        ),
    ]);

    let mut bounds = [0.0_f32; 4];
    // SAFETY: the handle and output are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_bounds(doc.as_mut(), bounds.as_mut_ptr()) },
        OK
    );

    let mut union = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for counter in 2..=4_u64 {
        let mut info = zero_info();
        // SAFETY: the handle and output are valid.
        assert_eq!(
            unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(counter), &raw mut info) },
            OK
        );
        let world = info.bounds_world;
        union[0] = union[0].min(world[0]);
        union[1] = union[1].min(world[1]);
        union[2] = union[2].max(world[0] + world[2]);
        union[3] = union[3].max(world[1] + world[3]);
    }
    let expected = [union[0], union[1], union[2] - union[0], union[3] - union[1]];
    let eps = 1e-4;
    for (left, right) in bounds.iter().zip(expected.iter()) {
        assert!(
            (left - right).abs() <= eps,
            "bounds {bounds:?} vs union {expected:?}"
        );
    }
    assert!((bounds[0] - 94.0).abs() <= eps);
    assert!((bounds[1] - 50.0).abs() <= eps);
    assert!((bounds[2] - 16.0).abs() <= eps);
    assert!((bounds[3] - 20.0).abs() <= eps);
}
