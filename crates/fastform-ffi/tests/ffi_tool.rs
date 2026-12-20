#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]
#![allow(
    clippy::float_cmp,
    reason = "fixture bounds and transforms are exact small values"
)]

//! Behavioural tests of the Task 4 tool ABI (`design/48 §1.5`,
//! `design/49 §4`): the borrowed document guard, one active session per
//! document, the eraser's size-query/retry, the selection result and the
//! borrowed preview lifetime.

use std::collections::BTreeMap;
use std::mem::size_of;
use std::ptr;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocumentHeader, DocumentId, GroupPayload, Mat2x3, ObjId,
    ObjStamp, ObjectRecord, Op, OrderKey, Payload, Rect, Sample, decode_change_set,
    encode_container,
};
use fastform_ffi as ffi;
use ffi::{
    FfBrushParams, FfGeometryView, FfHistoryView, FfObjId, FfObjInfo, FfReplica, FfResourceMeta,
    FfSceneView, FfSelectMode, FfSelection, FfStatus, FfTool, FfToolKind, FfToolParams,
    FfToolPreview,
};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const CONFLICT: FfStatus = 9;
const BUFFER_FULL: FfStatus = 11;
const PROTOCOL: FfStatus = 13;

const BUDGET_NS: u64 = 2_000_000;
const DOCUMENT_ID: [u8; 16] = [7; 16];

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// An object id for actor 1.
fn id(counter: u64) -> ObjId {
    ObjId::new(actor(), counter).expect("valid object id")
}

/// The C form of an object id for actor 1.
fn ff_id(counter: u64) -> FfObjId {
    FfObjId { actor: 1, counter }
}

/// A fixture order key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group record at `pos` with the supplied bounds.
fn group_record(counter: u64, pos: &str, bounds: Rect) -> ObjectRecord {
    ObjectRecord {
        id: id(counter),
        parent: ObjId::ROOT,
        pos: key(pos),
        at: ObjStamp {
            lamport: 0,
            actor: actor(),
        },
        transform: Mat2x3::IDENTITY,
        bounds,
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// An owned document handle.
struct Doc(*mut ffi::FfDoc);

impl Doc {
    /// Opens an in-memory document with the given live objects.
    fn open(objects: Vec<ObjectRecord>) -> Self {
        let header = DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new(DOCUMENT_ID),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: actor(),
                name: None,
                color: None,
                next_counter: 1_000_000,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        };
        let decoded = DecodedDocument {
            header,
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
        Self(pointer)
    }

    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut ffi::FfDoc {
        self.0
    }

    /// Returns the current generation.
    fn generation(&self) -> u64 {
        // SAFETY: the handle is live.
        unsafe { ffi::ff_doc_generation(self.0) }
    }

    /// Returns the live object count.
    fn object_count(&self) -> u64 {
        // SAFETY: the handle is live.
        unsafe { ffi::ff_doc_object_count(self.0) }
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        unsafe { ffi::ff_doc_free(self.0) };
    }
}

/// Two separated objects: `(1, 2)` at `[0,0,10,10]` and `(1, 3)` at
/// `[100,0,10,10]`.
fn two_objects() -> Doc {
    Doc::open(vec![
        group_record(2, "A", Rect::new(0.0, 0.0, 10.0, 10.0)),
        group_record(3, "B", Rect::new(100.0, 0.0, 10.0, 10.0)),
    ])
}

/// A zeroed tool parameter block: eraser object mode, default tolerance.
fn params() -> FfToolParams {
    FfToolParams::default()
}

/// Selection parameters with the requested mode and default tolerance.
fn selection_params(mode: FfSelectMode) -> FfToolParams {
    FfToolParams {
        selection_mode: mode as u32,
        eraser_mode: 0,
        tolerance: 0.0,
        reserved: 0,
    }
}

/// A sample at `(x, y)`.
fn sample(x: f32, y: f32, t_micros: u64) -> Sample {
    Sample::new(x, y, 1.0, 0.0, 0.0, t_micros)
}

/// The raw sample pointer for an empty or populated slice.
fn samples_ptr(samples: &[Sample]) -> *const Sample {
    if samples.is_empty() {
        ptr::null()
    } else {
        samples.as_ptr()
    }
}

/// Starts one tool session.
fn begin(doc: &Doc, kind: FfToolKind, params: &FfToolParams) -> Result<*mut FfTool, FfStatus> {
    let mut pointer = ptr::null_mut();
    // SAFETY: the handle and parameter block are live and `pointer` is writable.
    let status = unsafe { ffi::ff_tool_begin(doc.as_mut(), kind, params, &raw mut pointer) };
    if status == OK {
        assert!(!pointer.is_null());
        Ok(pointer)
    } else {
        assert!(pointer.is_null(), "a failed begin must not return a handle");
        Err(status)
    }
}

/// Feeds one batch of samples to `tool` into a host-owned preview struct.
fn update_into(tool: *mut FfTool, samples: &[Sample], preview: &mut FfToolPreview) -> FfStatus {
    // SAFETY: `tool` and `preview` are live and the slice is valid for the call.
    unsafe { ffi::ff_tool_update(tool, samples_ptr(samples), samples.len(), preview) }
}

/// Feeds one batch of samples to `tool` and returns the preview.
fn update(tool: *mut FfTool, samples: &[Sample]) -> (FfStatus, FfToolPreview) {
    let mut preview = FfToolPreview::default();
    // SAFETY: `tool` is live and the slice is valid for the call.
    let status =
        unsafe { ffi::ff_tool_update(tool, samples_ptr(samples), samples.len(), &raw mut preview) };
    (status, preview)
}

/// Reads the preview's borrowed hit ids.
fn preview_hit_ids(preview: &FfToolPreview) -> Vec<FfObjId> {
    if preview.hit_count == 0 {
        return Vec::new();
    }
    assert!(!preview.hit_ids.is_null());
    // SAFETY: the borrowed array holds `hit_count` readable ids until the next
    // tool call.
    unsafe { std::slice::from_raw_parts(preview.hit_ids, preview.hit_count) }.to_vec()
}

/// Reads the preview's borrowed path samples.
fn preview_path(preview: &FfToolPreview) -> Vec<Sample> {
    if preview.path_count == 0 {
        return Vec::new();
    }
    assert!(!preview.path.is_null());
    // SAFETY: the borrowed array holds `path_count` readable samples until the
    // next tool call.
    unsafe { std::slice::from_raw_parts(preview.path, preview.path_count) }.to_vec()
}

/// Ends `tool` with a size query followed by a retry.
fn end_with_retry(tool: *mut FfTool) -> (FfStatus, Vec<u8>, FfSelection) {
    let mut needed = 0_usize;
    // SAFETY: `tool` is live and `needed` is writable.
    let status =
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut needed, ptr::null_mut()) };
    if status != BUFFER_FULL {
        return (status, Vec::new(), FfSelection::default());
    }
    assert!(needed > 0);
    let mut buffer = vec![0_u8; needed];
    let mut written = 0_usize;
    let mut selection = FfSelection::default();
    // SAFETY: the buffer is writable and large enough; selection is writable.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
            &raw mut selection,
        )
    };
    if status == OK {
        assert_eq!(written, needed);
        buffer.truncate(written);
    }
    (status, buffer, selection)
}

/// Builds a 10 000-object fixture for the budget test.
fn fixture_10k() -> Doc {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut objects = Vec::with_capacity(10_000);
    for counter in 2..10_002_u64 {
        let mut value = usize::try_from(counter - 2).expect("fixture index fits");
        let mut bytes = [b'0'; 4];
        for slot in bytes.iter_mut().rev() {
            *slot = ALPHABET[value % ALPHABET.len()];
            value /= ALPHABET.len();
        }
        let pos = OrderKey::parse(&bytes).expect("four base-62 digits form a key");
        let x = f32::from(u16::try_from(counter % 100).expect("small column")) * 20.0;
        let y = f32::from(u16::try_from(counter / 100).expect("small row")) * 20.0;
        let mut record = group_record(counter, "A", Rect::new(x, y, 10.0, 10.0));
        record.pos = pos;
        objects.push(record);
    }
    Doc::open(objects)
}

#[test]
fn tool_begin_borrows_document_until_end() {
    let doc = two_objects();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");
    // `ff_tool_update` takes no document pointer: the session owns the borrow.
    let (status, preview) = update(tool, &[sample(5.0, 5.0, 1_000)]);
    assert_eq!(status, OK);
    assert_eq!(preview.valid, 1);
    assert_eq!(preview_hit_ids(&preview), vec![ff_id(2)]);

    let mut needed = 0_usize;
    // SAFETY: `tool` is live, buffer is null, `needed` is writable.
    let status =
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut needed, ptr::null_mut()) };
    assert_eq!(status, BUFFER_FULL);
    assert!(needed > 0);
    let mut bytes = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the buffer is writable and large enough.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            bytes.as_mut_ptr(),
            bytes.len(),
            &raw mut written,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, needed);

    // The borrow is released on end: a document mutation is allowed again.
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, OK);
}

#[test]
fn second_tool_begin_is_protocol() {
    let doc = two_objects();
    let first = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("first begin");

    let mut second = ptr::null_mut();
    // SAFETY: the handle is live and `second` is writable.
    let status = unsafe {
        ffi::ff_tool_begin(
            doc.as_mut(),
            FfToolKind::FF_TOOL_SELECTION,
            &selection_params(FfSelectMode::FF_SELECT_TAP),
            &raw mut second,
        )
    };
    assert_eq!(status, PROTOCOL);
    assert!(second.is_null());
    assert_eq!(
        begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).unwrap_err(),
        PROTOCOL
    );

    // Cancelling the one active session releases the document for a new one.
    unsafe { ffi::ff_tool_cancel(first) };
    let next = begin(
        &doc,
        FfToolKind::FF_TOOL_SELECTION,
        &selection_params(FfSelectMode::FF_SELECT_TAP),
    )
    .expect("begin after cancel");
    unsafe { ffi::ff_tool_cancel(next) };
}

#[test]
fn doc_apply_during_session_is_protocol() {
    let doc = two_objects();

    // A pre-existing edit and stroke show that every mutation is refused while
    // the session is active, not only new constructors.
    let mut edit = ptr::null_mut();
    let delete_id = ff_id(2);
    // SAFETY: the handle and id array are live.
    let status = unsafe {
        ffi::ff_edit_delete(
            doc.as_mut(),
            (&raw const delete_id).cast(),
            1,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());

    let brush = FfBrushParams {
        size: 4.0,
        opacity: 1.0,
        color: 0xff00_0000,
        reserved: 0,
    };
    let mut stroke = ptr::null_mut();
    // SAFETY: the parameter block is readable and `stroke` is writable.
    let status =
        unsafe { ffi::ff_stroke_begin(&raw const brush, ptr::null(), 0, 7, &raw mut stroke) };
    assert_eq!(status, OK);
    let pushed = [sample(1.0, 1.0, 1_000), sample(2.0, 2.0, 2_000)];
    // SAFETY: `stroke` is live and the samples are readable.
    let status = unsafe { ffi::ff_stroke_push(stroke, pushed.as_ptr(), pushed.len()) };
    assert_eq!(status, OK);

    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("tool session starts");

    let empty = ffi::empty_change_set();
    // SAFETY: the handle and byte slice are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), empty.as_ptr(), empty.len()) },
        PROTOCOL
    );
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, PROTOCOL);
    assert_eq!(unsafe { ffi::ff_doc_redo(doc.as_mut()) }, PROTOCOL);

    let mut refused = ptr::null_mut();
    let refused_id = ff_id(3);
    // SAFETY: the handle is live and the id array is readable.
    let status = unsafe {
        ffi::ff_edit_delete(
            doc.as_mut(),
            (&raw const refused_id).cast(),
            1,
            &raw mut refused,
        )
    };
    assert_eq!(status, PROTOCOL);
    assert!(refused.is_null());
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, PROTOCOL);

    let mut written = 0_usize;
    // SAFETY: `doc` and `stroke` are live handles.
    let status = unsafe {
        ffi::ff_stroke_finish(doc.as_mut(), stroke, ptr::null_mut(), 0, &raw mut written)
    };
    assert_eq!(status, PROTOCOL);

    // Cancel releases the guard; the document is unchanged and the edit and
    // stroke are still usable on the same thread.
    unsafe { ffi::ff_tool_cancel(tool) };
    assert_eq!(doc.generation(), 0);
    assert_eq!(doc.object_count(), 2);
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(doc.object_count(), 1);
    unsafe { ffi::ff_stroke_abort(stroke) };
    unsafe { ffi::ff_stroke_free(stroke) };
}

#[test]
fn tool_update_after_external_generation_is_conflict() {
    let doc = two_objects();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");

    // A foreign path mutates the document without the session.
    // SAFETY: the handle and id are valid; the helper is test-only.
    let status = unsafe { ffi::fixture_apply_external_delete(doc.as_mut(), ff_id(2)) };
    assert_eq!(status, OK);
    assert_eq!(doc.generation(), 1);

    let (status, preview) = update(tool, &[sample(5.0, 5.0, 1_000)]);
    assert_eq!(status, CONFLICT);
    assert_eq!(
        preview.valid, 0,
        "a rejected update leaves no valid preview"
    );

    let mut written = 0_usize;
    // SAFETY: the handle is live and `written` is writable.
    let status =
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut written, ptr::null_mut()) };
    assert_eq!(status, CONFLICT);
    // The handle is still consumable by cancel.
    unsafe { ffi::ff_tool_cancel(tool) };
}

#[test]
fn tool_end_size_query_does_not_consume() {
    let doc = two_objects();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");
    let (status, preview) = update(tool, &[sample(5.0, 5.0, 1_000), sample(105.0, 5.0, 2_000)]);
    assert_eq!(status, OK);
    assert_eq!(preview.hit_count, 2);

    let mut first = 0_usize;
    let mut second = 0_usize;
    // SAFETY: the handle is live and both counters are writable.
    assert_eq!(
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut first, ptr::null_mut()) },
        BUFFER_FULL
    );
    assert_eq!(
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut second, ptr::null_mut()) },
        BUFFER_FULL
    );
    assert!(first > 0);
    assert_eq!(
        first, second,
        "the size query is stable and keeps the handle"
    );

    // A small buffer is also only a size query and writes nothing.
    let mut tiny = [0xAA_u8; 4];
    let mut small = 0_usize;
    // SAFETY: the handle is live and the small buffer is writable.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            tiny.as_mut_ptr(),
            tiny.len(),
            &raw mut small,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(small, first);
    assert_eq!(tiny, [0xAA_u8; 4]);

    // The handle is still alive for cancel.
    unsafe { ffi::ff_tool_cancel(tool) };
    let (status, _) = update(tool, &[sample(5.0, 5.0, 3_000)]);
    assert_eq!(status, PROTOCOL);
}

#[test]
fn tool_end_writes_change_set_and_consumes() {
    let doc = two_objects();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");
    let (status, _) = update(tool, &[sample(5.0, 5.0, 1_000)]);
    assert_eq!(status, OK);

    let (status, bytes, _) = end_with_retry(tool);
    assert_eq!(status, OK);
    let change_set = decode_change_set(&bytes).expect("the eraser emits a canonical change set");
    assert!(
        change_set.ops.contains(&Op::Remove { id: id(2) }),
        "the hit object is removed: {:?}",
        change_set.ops
    );
    assert!(
        !change_set.ops.contains(&Op::Remove { id: id(3) }),
        "objects outside the hits stay untouched"
    );

    // The consumed handle stays readable enough to answer Protocol.
    let mut written = 0_usize;
    // SAFETY: the retired handle is still allocated inside the document.
    let status =
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut written, ptr::null_mut()) };
    assert_eq!(status, PROTOCOL);

    // The returned bytes apply through `ff_doc_apply` after the session ends.
    // SAFETY: the document is live and the byte slice is readable.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), bytes.as_ptr(), bytes.len()) },
        OK
    );
    assert_eq!(doc.object_count(), 1);
    assert_eq!(doc.generation(), 1);
}

#[test]
fn tool_cancel_consumes_without_change() {
    let doc = two_objects();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");
    let (status, preview) = update(tool, &[sample(5.0, 5.0, 1_000)]);
    assert_eq!(status, OK);
    assert_eq!(preview.hit_count, 1);

    unsafe { ffi::ff_tool_cancel(tool) };
    assert_eq!(doc.generation(), 0);
    assert_eq!(doc.object_count(), 2);

    let (status, _) = update(tool, &[sample(5.0, 5.0, 2_000)]);
    assert_eq!(status, PROTOCOL);
    let mut written = 0_usize;
    // SAFETY: the consumed handle still answers Protocol safely.
    assert_eq!(
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, &raw mut written, ptr::null_mut()) },
        PROTOCOL
    );
}

#[test]
fn selection_result_has_no_change_set() {
    let doc = two_objects();
    let tool = begin(
        &doc,
        FfToolKind::FF_TOOL_SELECTION,
        &selection_params(FfSelectMode::FF_SELECT_TAP),
    )
    .expect("begin selection");
    let (status, preview) = update(tool, &[sample(5.0, 5.0, 1_000)]);
    assert_eq!(status, OK);
    assert_eq!(preview.valid, 1);
    assert_eq!(preview_hit_ids(&preview), vec![ff_id(2)]);

    // Selection has no ChangeSet: a null buffer is not a size query.
    let mut written = 99_usize;
    let mut selection = FfSelection::default();
    // SAFETY: the handle is live and the out pointers are writable.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            ptr::null_mut(),
            0,
            &raw mut written,
            &raw mut selection,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, 0, "selection ends with written=0");
    assert_eq!(selection.struct_version, 1);
    assert_eq!(selection.id_count, 1);
    assert_eq!(selection.ids[0], ff_id(2));
    assert_eq!(
        selection.handle_count, 8,
        "single selection exposes 8 OBB handles"
    );
    assert_eq!(selection.reserved, 0);
    assert_eq!(selection.bounds_world, [0.0, 0.0, 10.0, 10.0]);
    assert_eq!(selection.transform, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);

    // The handle is consumed immediately.
    let (status, _) = update(tool, &[sample(5.0, 5.0, 2_000)]);
    assert_eq!(status, PROTOCOL);

    // Lasso around both objects selects both and returns AABB handles.
    let lasso = begin(
        &doc,
        FfToolKind::FF_TOOL_SELECTION,
        &selection_params(FfSelectMode::FF_SELECT_LASSO),
    )
    .expect("begin lasso");
    let path = [
        sample(-5.0, -5.0, 1_000),
        sample(120.0, -5.0, 2_000),
        sample(120.0, 20.0, 3_000),
        sample(-5.0, 20.0, 4_000),
        sample(-5.0, -5.0, 5_000),
    ];
    let (status, preview) = update(lasso, &path);
    assert_eq!(status, OK);
    assert_eq!(preview.valid, 1);
    assert_eq!(preview_path(&preview), path.to_vec());
    let mut written = 0_usize;
    let mut selection = FfSelection::default();
    // SAFETY: the handle is live and the out pointers are writable.
    let status = unsafe {
        ffi::ff_tool_end(
            lasso,
            ptr::null_mut(),
            0,
            &raw mut written,
            &raw mut selection,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, 0);
    assert_eq!(selection.id_count, 2);
    assert_eq!(
        selection.handle_count, 4,
        "multi selection exposes 4 AABB handles"
    );
    assert_eq!(selection.bounds_world, [0.0, 0.0, 110.0, 10.0]);
    assert_eq!(selection.transform, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
}

#[test]
fn tool_preview_is_invalid_after_end_or_cancel() {
    let doc = two_objects();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");

    let mut first = FfToolPreview::default();
    assert_eq!(
        update_into(tool, &[sample(5.0, 5.0, 1_000)], &mut first),
        OK
    );
    assert_eq!(first.valid, 1);
    assert_eq!(first.path_count, 0, "eraser preview carries no path");
    assert!(first.path.is_null());
    assert_eq!(first.hit_count, 1);

    // A new update invalidates the previous borrowed preview.
    let mut second = FfToolPreview::default();
    assert_eq!(
        update_into(tool, &[sample(105.0, 5.0, 2_000)], &mut second),
        OK
    );
    assert_eq!(first.valid, 0);
    assert_eq!(second.valid, 1);
    assert_eq!(second.hit_count, 2);

    unsafe { ffi::ff_tool_cancel(tool) };
    assert_eq!(second.valid, 0, "cancel invalidates the borrowed preview");
    assert!(second.path.is_null());
    assert!(second.hit_ids.is_null());

    let (status, _) = update(tool, &[sample(5.0, 5.0, 3_000)]);
    assert_eq!(status, PROTOCOL);

    // Selection preview path is also invalidated by end.
    let selection = begin(
        &doc,
        FfToolKind::FF_TOOL_SELECTION,
        &selection_params(FfSelectMode::FF_SELECT_LASSO),
    )
    .expect("begin selection");
    let mut preview = FfToolPreview::default();
    assert_eq!(
        update_into(selection, &[sample(5.0, 5.0, 1_000)], &mut preview),
        OK
    );
    assert_eq!(preview.valid, 1);
    assert_eq!(preview.path_count, 1);
    assert_eq!(preview_path(&preview), vec![sample(5.0, 5.0, 1_000)]);

    let mut written = 0_usize;
    let mut result = FfSelection::default();
    // SAFETY: the handle is live and the out pointers are writable.
    let status = unsafe {
        ffi::ff_tool_end(
            selection,
            ptr::null_mut(),
            0,
            &raw mut written,
            &raw mut result,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(preview.valid, 0, "end invalidates the borrowed preview");
    let (status, _) = update(selection, &[sample(5.0, 5.0, 2_000)]);
    assert_eq!(status, PROTOCOL);
}

#[test]
fn cancel_then_free_is_safe() {
    let doc = two_objects();
    let raw = doc.as_mut();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");
    let (status, _) = update(tool, &[sample(5.0, 5.0, 1_000)]);
    assert_eq!(status, OK);
    unsafe { ffi::ff_tool_cancel(tool) };
    // Cancel releases the borrow, so freeing the document is safe even though
    // the consumed handle was retired into it.
    std::mem::forget(doc);
    // SAFETY: the document is live and is freed exactly once.
    unsafe { ffi::ff_doc_free(raw) };
}

#[test]
fn tool_begin_validates_parameters() {
    let doc = two_objects();
    let mut out = ptr::null_mut();
    let bad = FfToolParams {
        selection_mode: 9,
        eraser_mode: 0,
        tolerance: 0.0,
        reserved: 0,
    };
    // SAFETY: the handle and parameter block are valid.
    let status = unsafe {
        ffi::ff_tool_begin(
            doc.as_mut(),
            FfToolKind::FF_TOOL_SELECTION,
            &raw const bad,
            &raw mut out,
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    assert!(out.is_null());

    let bad = FfToolParams {
        selection_mode: 0,
        eraser_mode: 1,
        tolerance: 0.0,
        reserved: 0,
    };
    // SAFETY: the handle and parameter block are valid.
    let status = unsafe {
        ffi::ff_tool_begin(
            doc.as_mut(),
            FfToolKind::FF_TOOL_ERASER,
            &raw const bad,
            &raw mut out,
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    assert!(out.is_null());

    assert_eq!(
        begin(
            &doc,
            FfToolKind::FF_TOOL_SELECTION,
            &FfToolParams {
                selection_mode: 0,
                eraser_mode: 0,
                tolerance: f32::NAN,
                reserved: 0,
            }
        )
        .unwrap_err(),
        INVALID_ARGUMENT
    );
}

#[test]
fn tool_abi_pod_sizes_match_design_49() {
    assert_eq!(size_of::<FfToolParams>(), 16);
    assert_eq!(size_of::<FfToolPreview>(), 40);
    assert_eq!(size_of::<ffi::FfSelectionHandle>(), 16);
    assert_eq!(size_of::<FfSelection>(), 4280);
    assert_eq!(size_of::<FfToolKind>(), 4);
    assert_eq!(size_of::<FfSelectMode>(), 4);
    assert_eq!(size_of::<ffi::FfHandleKind>(), 4);
}

#[test]
#[ignore = "device-only budget; host run is a proxy (cargo test --release -- --ignored)"]
fn tool_update_p95_under_two_ms() {
    let doc = fixture_10k();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("begin");
    let samples = [sample(5.0, 5.0, 1_000)];
    // Warm the code path before measuring.
    for _ in 0..10 {
        let (status, _) = update(tool, &samples);
        assert_eq!(status, OK);
    }
    let mut durations = Vec::with_capacity(100);
    for index in 0..100_u64 {
        let batch = [sample(5.0, 5.0, 10_000 + index * 1_000)];
        let start = std::time::Instant::now();
        let (status, _) = update(tool, &batch);
        durations.push(u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX));
        assert_eq!(status, OK);
    }
    durations.sort_unstable();
    let p95 = durations[94];
    println!(
        "tool_update p95={p95}ns budget={BUDGET_NS}ns (host proxy, target={}; device gate is the Metal trace)",
        std::env::consts::ARCH
    );
    assert!(
        p95 <= BUDGET_NS,
        "ff_tool_update p95 {p95}ns exceeds the {BUDGET_NS}ns budget on the host proxy"
    );
    unsafe { ffi::ff_tool_cancel(tool) };
}

#[test]
fn active_tool_session_blocks_mutations_save_scene_and_reads_but_allows_pure_reads() {
    let doc = two_objects();
    let generation = doc.generation();
    let tool = begin(&doc, FfToolKind::FF_TOOL_ERASER, &params()).expect("tool session starts");

    // Mutations, save, scene, hit-test, clone and resource reads are refused.
    let empty = ffi::empty_change_set();
    // SAFETY: the handle and byte slice are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), empty.as_ptr(), empty.len()) },
        PROTOCOL
    );
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, PROTOCOL);
    assert_eq!(unsafe { ffi::ff_doc_redo(doc.as_mut()) }, PROTOCOL);
    let mut written = 0_usize;
    // SAFETY: `written` is writable; a null buffer is the size query.
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut written) },
        PROTOCOL
    );

    let viewport = [0.0_f32, 0.0, 1_000.0, 1_000.0];
    let mut geometry: FfGeometryView = unsafe { std::mem::zeroed() };
    // SAFETY: the handle, viewport and output are valid.
    assert_eq!(
        unsafe { ffi::ff_scene_build(doc.as_mut(), viewport.as_ptr(), &raw mut geometry) },
        PROTOCOL
    );
    let mut scene: FfSceneView = unsafe { std::mem::zeroed() };
    // SAFETY: the handle, viewport and output are valid.
    assert_eq!(
        unsafe { ffi::ff_scene_build_v2(doc.as_mut(), viewport.as_ptr(), &raw mut scene) },
        PROTOCOL
    );
    let selected = [ff_id(2)];
    // SAFETY: the handle, id array and output are valid.
    assert_eq!(
        unsafe {
            ffi::ff_scene_build_selection(
                doc.as_mut(),
                selected.as_ptr(),
                selected.len(),
                &raw mut scene,
            )
        },
        PROTOCOL
    );
    let mut dirty_out = [ff_id(2); 1];
    let mut count = 0_usize;
    let mut full_rebuild = 0_u32;
    // SAFETY: the handle and all outputs are valid.
    assert_eq!(
        unsafe {
            ffi::ff_scene_dirty(
                doc.as_mut(),
                0,
                dirty_out.as_mut_ptr(),
                dirty_out.len(),
                &raw mut count,
                &raw mut full_rebuild,
            )
        },
        PROTOCOL
    );
    // `ff_scene_invalidate` is void; it must be a safe no-op during a session.
    // SAFETY: the handle is live.
    unsafe { ffi::ff_scene_invalidate(doc.as_mut()) };

    let mut hits = [ff_id(2); 1];
    let mut hit_count = 0_usize;
    // SAFETY: the handle and outputs are valid.
    assert_eq!(
        unsafe {
            ffi::ff_doc_hit_test(
                doc.as_mut(),
                5.0,
                5.0,
                8.0,
                hits.as_mut_ptr(),
                hits.len(),
                &raw mut hit_count,
            )
        },
        PROTOCOL
    );

    let new_id = [9_u8; 16];
    let mut cloned = ptr::null_mut();
    // SAFETY: the handle, id and output are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_clone(doc.as_mut(), new_id.as_ptr(), &raw mut cloned) },
        PROTOCOL
    );
    assert!(cloned.is_null());

    let resource = [0_u8; 32];
    let mut meta: FfResourceMeta = unsafe { std::mem::zeroed() };
    // SAFETY: the handle, id and output are valid.
    assert_eq!(
        unsafe { ffi::ff_resource_meta(doc.as_mut(), resource.as_ptr(), &raw mut meta) },
        PROTOCOL
    );
    let mut buffer = [0_u8; 8];
    let mut written = 0_usize;
    // SAFETY: the handle, id, buffer and output are valid.
    assert_eq!(
        unsafe {
            ffi::ff_resource_read(
                doc.as_mut(),
                resource.as_ptr(),
                0,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        },
        PROTOCOL
    );

    // Pure reads stay available and do not mutate the document.
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), 2);
    let mut bounds = [0.0_f32; 4];
    // SAFETY: the handle and output are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_bounds(doc.as_mut(), bounds.as_mut_ptr()) },
        OK
    );
    assert_eq!(bounds, [0.0, 0.0, 110.0, 10.0]);

    let mut history: FfHistoryView = unsafe { std::mem::zeroed() };
    // SAFETY: the handle and output are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_history(doc.as_mut(), &raw mut history) },
        OK
    );
    assert_eq!(history.generation, generation);

    let mut info = unsafe { std::mem::zeroed::<FfObjInfo>() };
    // SAFETY: the handle and output are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(2), &raw mut info) },
        OK
    );
    let zero_info = unsafe { std::mem::zeroed::<FfObjInfo>() };
    let mut infos = [zero_info; 2];
    let ids = [ff_id(2), ff_id(3)];
    let mut written_infos = 0_usize;
    let mut missing = 0_usize;
    // SAFETY: the handle, ids and outputs are valid.
    assert_eq!(
        unsafe {
            ffi::ff_doc_object_infos(
                doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                infos.as_mut_ptr(),
                infos.len(),
                &raw mut written_infos,
                &raw mut missing,
            )
        },
        OK
    );
    assert_eq!(written_infos, 2);
    assert_eq!(missing, 0);

    let root = FfObjId {
        actor: 0,
        counter: 0,
    };
    let mut child_ids = [ff_id(0); 2];
    let mut child_count = 0_usize;
    // SAFETY: the handle and outputs are valid.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(
                doc.as_mut(),
                root,
                child_ids.as_mut_ptr(),
                child_ids.len(),
                &raw mut child_count,
            )
        },
        OK
    );
    assert_eq!(child_count, 2);

    let mut selection_bounds = [0.0_f32; 4];
    // SAFETY: the handle, ids and output are valid.
    assert_eq!(
        unsafe {
            ffi::ff_doc_selection_bounds(
                doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                selection_bounds.as_mut_ptr(),
            )
        },
        OK
    );
    assert_eq!(selection_bounds, [0.0, 0.0, 110.0, 10.0]);

    let mut query_ids = [ff_id(0); 2];
    let mut query_count = 0_usize;
    // SAFETY: the handle, viewport and outputs are valid.
    assert_eq!(
        unsafe {
            ffi::ff_doc_query(
                doc.as_mut(),
                viewport.as_ptr(),
                query_ids.as_mut_ptr(),
                query_ids.len(),
                &raw mut query_count,
            )
        },
        OK
    );
    assert_eq!(query_count, 2);

    let mut replica: FfReplica = unsafe { std::mem::zeroed() };
    // SAFETY: the handle and output are valid.
    assert_eq!(
        unsafe { ffi::ff_doc_replica(doc.as_mut(), &raw mut replica) },
        OK
    );
    assert_eq!(replica.actor, 1);

    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), 2);
    // SAFETY: the session handle is live and cancelled once.
    unsafe { ffi::ff_tool_cancel(tool) };
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), 2);
}
