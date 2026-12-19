#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

//! Behavioural tests of the Task 2 edit ABI (`design/48 §1.4`): `FfEdit`
//! lifecycle, commit-only semantics, semantic transforms, cascade delete,
//! group/ungroup and block reorder.

use std::collections::BTreeMap;
use std::mem::size_of;
use std::ptr;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocumentHeader, DocumentId, GroupPayload, Mat2x3, ObjId,
    ObjStamp, ObjectRecord, Op, OrderKey, Payload, Rect, decode_change_set, encode_container,
};
use fastform_ffi as ffi;
use ffi::{FfArrange, FfEdit, FfHistoryView, FfObjId, FfObjInfo, FfStatus, FfTransform};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const LIMIT_EXCEEDED: FfStatus = 4;
const NOT_FOUND: FfStatus = 8;
const CONFLICT: FfStatus = 9;
const BUFFER_FULL: FfStatus = 11;
const PROTOCOL: FfStatus = 13;

const DOCUMENT_ID: [u8; 16] = [21; 16];
const NEXT_COUNTER: u64 = 1_000_000;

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

/// The root parent id.
fn ff_root() -> FfObjId {
    FfObjId {
        actor: 0,
        counter: 0,
    }
}

/// Parses a base-62 fixture key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group payload.
fn group_payload() -> Payload {
    Payload::Group(GroupPayload {
        unknown: Vec::new(),
    })
}

/// A group record at `pos` with the supplied placement and bounds.
fn record(
    object_id: ObjId,
    parent: ObjId,
    pos: &str,
    transform: Mat2x3,
    bounds: Rect,
) -> ObjectRecord {
    ObjectRecord {
        id: object_id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 0,
            actor: actor(),
        },
        transform,
        bounds,
        payload: group_payload(),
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
                next_counter: NEXT_COUNTER,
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
        // SAFETY: the buffers are valid for the duration of the call.
        let status = unsafe { ffi::ff_doc_create(bytes.as_ptr(), bytes.len(), &raw mut pointer) };
        assert_eq!(status, OK);
        assert!(!pointer.is_null());
        Self(pointer)
    }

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

/// A zeroed transform of `kind`.
fn transform(kind: u32) -> FfTransform {
    FfTransform {
        kind,
        dx: 0.0,
        dy: 0.0,
        sx: 0.0,
        sy: 0.0,
        scale: 0.0,
        angle_rad: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
    }
}

/// A translation transform.
fn translate(dx: f32, dy: f32) -> FfTransform {
    let mut value = transform(0);
    value.dx = dx;
    value.dy = dy;
    value
}

/// A rotation transform.
fn rotate(angle: f32, pivot_x: f32, pivot_y: f32) -> FfTransform {
    let mut value = transform(2);
    value.angle_rad = angle;
    value.pivot_x = pivot_x;
    value.pivot_y = pivot_y;
    value
}

/// A scale transform.
fn scale(sx: f32, sy: f32) -> FfTransform {
    let mut value = transform(1);
    value.sx = sx;
    value.sy = sy;
    value
}

/// A similarity transform.
fn similarity(dx: f32, dy: f32, scale: f32, angle: f32) -> FfTransform {
    let mut value = transform(3);
    value.dx = dx;
    value.dy = dy;
    value.scale = scale;
    value.angle_rad = angle;
    value
}

/// Reads the history view.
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

/// Reads one object info.
fn info(doc: &Doc, counter: u64) -> FfObjInfo {
    let mut value = zeroed_info();
    // SAFETY: the document is live and the info is writable.
    let status = unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(counter), &raw mut value) };
    assert_eq!(status, OK, "object {counter} must be live");
    value
}

/// Checks that an object id is absent.
fn assert_missing(doc: &Doc, counter: u64) {
    let mut value = zeroed_info();
    // SAFETY: the document is live and the info is writable.
    let status = unsafe { ffi::ff_doc_object_info(doc.as_mut(), ff_id(counter), &raw mut value) };
    assert_eq!(status, NOT_FOUND, "object {counter} must be absent");
}

/// A zeroed `FfObjInfo`.
fn zeroed_info() -> FfObjInfo {
    // SAFETY: `FfObjInfo` is a plain POD of integers, floats and byte arrays.
    unsafe { std::mem::zeroed() }
}

/// Asserts two bounds match within floating-point noise.
fn assert_bounds(actual: [f32; 4], expected: [f32; 4]) {
    assert_slice(&actual, &expected);
}

/// Asserts two float slices match within floating-point noise.
fn assert_slice(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() < 1e-4,
            "component {index}: {actual} != {expected} ({actual:?} vs {expected:?})"
        );
    }
}

/// Reads the live children of `parent`.
fn children(doc: &mut Doc, parent: FfObjId) -> Vec<FfObjId> {
    let mut count = 0_usize;
    // SAFETY: the handle is live and `count` is writable.
    let status =
        unsafe { ffi::ff_doc_children(doc.as_mut(), parent, ptr::null_mut(), 0, &raw mut count) };
    if count == 0 {
        assert_eq!(status, OK);
        return Vec::new();
    }
    assert_eq!(status, BUFFER_FULL);
    let mut ids = vec![
        FfObjId {
            actor: 0,
            counter: 0
        };
        count
    ];
    let mut written = 0_usize;
    // SAFETY: the buffer holds `count` writable slots.
    assert_eq!(
        unsafe {
            ffi::ff_doc_children(
                doc.as_mut(),
                parent,
                ids.as_mut_ptr(),
                ids.len(),
                &raw mut written,
            )
        },
        OK
    );
    assert_eq!(written, count);
    ids
}

/// Reads the cached diagnostics bytes of an edit handle.
fn change_set_bytes(edit: *mut FfEdit) -> Vec<u8> {
    let mut written = 0_usize;
    // SAFETY: the edit handle is live and `written` is writable.
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut written) },
        BUFFER_FULL
    );
    assert!(written > 0);
    let mut bytes = vec![0_u8; written];
    let mut out = 0_usize;
    // SAFETY: the buffer is writable and large enough.
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, bytes.as_mut_ptr(), bytes.len(), &raw mut out) },
        OK
    );
    assert_eq!(out, written);
    bytes
}

/// Creates a delete edit and asserts success.
fn edit_delete(doc: &mut Doc, ids: &[FfObjId]) -> *mut FfEdit {
    let mut edit = ptr::null_mut();
    // SAFETY: the handles and slice are valid.
    let status =
        unsafe { ffi::ff_edit_delete(doc.as_mut(), ids.as_ptr(), ids.len(), &raw mut edit) };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    edit
}

/// Creates a transform edit and asserts success.
fn edit_transform(doc: &mut Doc, ids: &[FfObjId], value: &FfTransform) -> *mut FfEdit {
    let mut edit = ptr::null_mut();
    // SAFETY: the handles and slice are valid.
    let status = unsafe {
        ffi::ff_edit_transform(doc.as_mut(), ids.as_ptr(), ids.len(), value, &raw mut edit)
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    edit
}

/// Creates a reorder edit and asserts success.
fn edit_reorder(doc: &mut Doc, ids: &[FfObjId], op: FfArrange) -> *mut FfEdit {
    let mut edit = ptr::null_mut();
    // SAFETY: the handles and slice are valid.
    let status =
        unsafe { ffi::ff_edit_reorder(doc.as_mut(), ids.as_ptr(), ids.len(), op, &raw mut edit) };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    edit
}

/// Creates a group edit and returns the edit and the new group id.
fn edit_group(doc: &mut Doc, ids: &[FfObjId]) -> (*mut FfEdit, FfObjId) {
    let mut group = FfObjId {
        actor: 0,
        counter: 0,
    };
    let mut edit = ptr::null_mut();
    // SAFETY: the handles and slice are valid.
    let status = unsafe {
        ffi::ff_edit_group(
            doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            &raw mut group,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    assert_eq!(group.actor, 1);
    assert!(group.counter >= 2);
    (edit, group)
}

/// Creates an ungroup edit and asserts success.
fn edit_ungroup(doc: &mut Doc, group: FfObjId) -> *mut FfEdit {
    let mut edit = ptr::null_mut();
    // SAFETY: the handle is live.
    let status = unsafe { ffi::ff_edit_ungroup(doc.as_mut(), group, &raw mut edit) };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    edit
}

/// One root-level object with the given bounds.
fn one_object(bounds: [f32; 4]) -> Doc {
    Doc::open(vec![record(
        id(2),
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(bounds[0], bounds[1], bounds[2], bounds[3]),
    )])
}

#[test]
fn edit_size_query_is_stable_across_calls() {
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_transform(&mut doc, &[ff_id(2)], &translate(5.0, 0.0));

    let mut first = 0_usize;
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut first) },
        BUFFER_FULL
    );
    assert!(first > 0);
    let mut second = 0_usize;
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut second) },
        BUFFER_FULL
    );
    assert_eq!(first, second, "size query is stable across calls");

    let mut small = [0xAA_u8; 4];
    let mut required = 0_usize;
    assert_eq!(
        unsafe {
            ffi::ff_edit_change_set(edit, small.as_mut_ptr(), small.len(), &raw mut required)
        },
        BUFFER_FULL
    );
    assert_eq!(required, first);
    assert_eq!(small, [0xAA_u8; 4], "a small buffer stays untouched");

    let mut left = vec![0_u8; first];
    let mut written = 0_usize;
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, left.as_mut_ptr(), left.len(), &raw mut written) },
        OK
    );
    assert_eq!(written, first);
    let mut right = vec![0_u8; second];
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, right.as_mut_ptr(), right.len(), &raw mut written) },
        OK
    );
    assert_eq!(left, right);
    // SAFETY: the edit handle is live.
    unsafe { ffi::ff_edit_cancel(edit) };
}

#[test]
fn edit_change_set_is_diagnostic_only_and_apply_is_conflict() {
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_transform(&mut doc, &[ff_id(2)], &translate(10.0, 0.0));
    let bytes = change_set_bytes(edit);

    // Replaying the diagnostic bytes directly is possible and changes state.
    // SAFETY: the document and buffer are live.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), bytes.as_ptr(), bytes.len()) },
        OK
    );
    assert_eq!(history(&doc).generation, 1);

    // The only apply for an edit is commit, and the generation moved.
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, CONFLICT);
    assert_eq!(history(&doc).generation, 1);
    assert_eq!(history(&doc).undo_depth, 1);

    // Diagnostics stay available after a failed commit.
    let mut written = 0_usize;
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut written) },
        BUFFER_FULL
    );
    assert_eq!(written, bytes.len());
    // SAFETY: the edit handle is still allocated until cancel.
    unsafe { ffi::ff_edit_cancel(edit) };
}

#[test]
fn edit_commit_applies_once_and_consumes_handle() {
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_transform(&mut doc, &[ff_id(2)], &translate(5.0, 7.0));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(history(&doc).generation, 1);
    assert_bounds(info(&doc, 2).bounds_parent, [5.0, 7.0, 10.0, 10.0]);

    // SAFETY: the consumed handle is still readable and reports Protocol.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, PROTOCOL);
    assert_eq!(history(&doc).generation, 1);
    // SAFETY: cancel on a consumed handle is a no-op.
    unsafe { ffi::ff_edit_cancel(edit) };
}

#[test]
fn edit_double_commit_is_protocol() {
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_delete(&mut doc, &[ff_id(2)]);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    // SAFETY: the consumed handle reports Protocol on the second commit.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, PROTOCOL);

    let mut failed_doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let failed = edit_transform(&mut failed_doc, &[ff_id(2)], &translate(5.0, 0.0));
    let bytes = change_set_bytes(failed);
    // SAFETY: the document and buffer are live.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(failed_doc.as_mut(), bytes.as_ptr(), bytes.len()) },
        OK
    );
    // SAFETY: both handles are live.
    assert_eq!(unsafe { ffi::ff_edit_commit(failed) }, CONFLICT);
    // SAFETY: the failed handle reports Protocol on a repeated commit.
    assert_eq!(unsafe { ffi::ff_edit_commit(failed) }, PROTOCOL);
    // SAFETY: cancel consumes the failed handle without applying.
    unsafe { ffi::ff_edit_cancel(failed) };
}

#[test]
fn edit_commit_after_external_mutation_is_conflict() {
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let stale = edit_transform(&mut doc, &[ff_id(2)], &translate(100.0, 0.0));
    let fresh = edit_transform(&mut doc, &[ff_id(2)], &translate(5.0, 0.0));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(fresh) }, OK);
    assert_eq!(history(&doc).generation, 1);
    assert_bounds(info(&doc, 2).bounds_parent, [5.0, 0.0, 10.0, 10.0]);

    // SAFETY: the stale edit handle is live; commit must not apply.
    assert_eq!(unsafe { ffi::ff_edit_commit(stale) }, CONFLICT);
    assert_eq!(history(&doc).generation, 1, "conflict left state unchanged");
    assert_bounds(info(&doc, 2).bounds_parent, [5.0, 0.0, 10.0, 10.0]);
    // SAFETY: cancel consumes the stale handle.
    unsafe { ffi::ff_edit_cancel(stale) };
}

#[test]
fn edit_cancel_does_not_apply() {
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_delete(&mut doc, &[ff_id(2)]);
    // SAFETY: the edit handle is live.
    unsafe { ffi::ff_edit_cancel(edit) };
    assert_eq!(history(&doc).generation, 0);
    assert_eq!(history(&doc).undo_depth, 0);
    assert_eq!(info(&doc, 2).id, ff_id(2));
}

#[test]
fn similarity_transform_is_one_undo() {
    let mut doc = one_object([0.0, 0.0, 2.0, 1.0]);
    let edit = edit_transform(
        &mut doc,
        &[ff_id(2)],
        &similarity(10.0, 0.0, 2.0, core::f32::consts::FRAC_PI_2),
    );
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);

    let state = history(&doc);
    assert_eq!(state.undo_depth, 1, "similarity is exactly one undo step");
    assert_eq!(state.can_undo, 1);
    assert_eq!(state.generation, 1);
    assert_bounds(info(&doc, 2).bounds_parent, [8.0, 0.0, 2.0, 4.0]);

    // SAFETY: the document handle is live.
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, OK);
    let state = history(&doc);
    assert_eq!(state.undo_depth, 0);
    assert_eq!(state.redo_depth, 1);
    assert_eq!(state.generation, 2);
    assert_bounds(info(&doc, 2).bounds_parent, [0.0, 0.0, 2.0, 1.0]);
}

#[test]
fn transform_pivot_is_point() {
    assert_eq!(size_of::<FfTransform>(), 36);
    let mut doc = one_object([0.0, 0.0, 2.0, 1.0]);
    let edit = edit_transform(
        &mut doc,
        &[ff_id(2)],
        &rotate(core::f32::consts::FRAC_PI_2, 0.0, 0.0),
    );
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_bounds(info(&doc, 2).bounds_parent, [-1.0, 0.0, 1.0, 2.0]);
    assert_slice(
        &info(&doc, 2).transform_parent,
        &[0.0, -1.0, 0.0, 1.0, 0.0, 0.0],
    );
}

#[test]
fn translate_scale_rotate_each_reads_only_its_fields() {
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 2.0, 1.0),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 1.0, 2.0, 2.0),
        ),
        record(
            id(4),
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 0.0, 2.0, 1.0),
        ),
        record(
            id(5),
            ObjId::ROOT,
            "D",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 0.0, 1.0, 1.0),
        ),
    ]);

    let mut only_translate = FfTransform {
        kind: 0,
        dx: 5.0,
        dy: 7.0,
        sx: 9.0,
        sy: 9.0,
        scale: 9.0,
        angle_rad: 1.2,
        pivot_x: 3.0,
        pivot_y: 4.0,
    };
    let edit = edit_transform(&mut doc, &[ff_id(2)], &only_translate);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_bounds(info(&doc, 2).bounds_parent, [5.0, 7.0, 2.0, 1.0]);

    only_translate.kind = 1;
    only_translate.sx = 2.0;
    only_translate.sy = 3.0;
    only_translate.pivot_x = 0.0;
    only_translate.pivot_y = 0.0;
    let edit = edit_transform(&mut doc, &[ff_id(3)], &only_translate);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_bounds(info(&doc, 3).bounds_parent, [2.0, 3.0, 4.0, 6.0]);

    let mut only_rotate = FfTransform {
        kind: 2,
        dx: 50.0,
        dy: 50.0,
        sx: 5.0,
        sy: 5.0,
        scale: 5.0,
        angle_rad: core::f32::consts::FRAC_PI_2,
        pivot_x: 0.0,
        pivot_y: 0.0,
    };
    let edit = edit_transform(&mut doc, &[ff_id(4)], &only_rotate);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_bounds(info(&doc, 4).bounds_parent, [-1.0, 1.0, 1.0, 2.0]);

    only_rotate.kind = 3;
    only_rotate.dx = 10.0;
    only_rotate.dy = 0.0;
    only_rotate.sx = 9.0;
    only_rotate.sy = 9.0;
    only_rotate.scale = 2.0;
    only_rotate.angle_rad = core::f32::consts::FRAC_PI_2;
    let edit = edit_transform(&mut doc, &[ff_id(5)], &only_rotate);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_bounds(info(&doc, 5).bounds_parent, [8.0, 2.0, 2.0, 2.0]);
}

#[test]
fn non_finite_or_non_positive_scale_is_invalid_argument() {
    let doc = one_object([0.0, 0.0, 2.0, 1.0]);

    let cases = [
        {
            let mut t = transform(0);
            t.dx = f32::NAN;
            t
        },
        {
            let mut t = transform(0);
            t.dy = f32::INFINITY;
            t
        },
        {
            let mut t = transform(0);
            t.sx = f32::NAN;
            t
        },
        transform(4),
        scale(0.0, 1.0),
        scale(-2.0, 1.0),
        scale(1.0, 0.0),
        scale(1.0, -1.0),
        similarity(0.0, 0.0, 0.0, 0.0),
        similarity(0.0, 0.0, -1.0, 0.0),
        {
            let mut t = rotate(core::f32::consts::FRAC_PI_2, 0.0, 0.0);
            t.angle_rad = f32::NAN;
            t
        },
    ];

    let target = ff_id(2);
    for value in &cases {
        let mut edit = ptr::dangling_mut::<FfEdit>();
        // SAFETY: the document and transform are valid; `out` is writable.
        let status = unsafe {
            ffi::ff_edit_transform(doc.as_mut(), &raw const target, 1, value, &raw mut edit)
        };
        assert_eq!(status, INVALID_ARGUMENT, "value {value:?}");
        assert!(edit.is_null(), "failed constructor must null out");
    }
    assert_eq!(history(&doc).generation, 0);
    assert_eq!(info(&doc, 2).id, ff_id(2));
}

#[test]
fn delete_cascades_children_before_parent_and_dedupes_selection() {
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 30.0, 30.0),
        ),
        record(
            id(3),
            id(2),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            id(4),
            id(3),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 5.0, 5.0),
        ),
        record(
            id(5),
            id(2),
            "B",
            Mat2x3::IDENTITY,
            Rect::new(10.0, 0.0, 10.0, 10.0),
        ),
        record(
            id(6),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(40.0, 0.0, 10.0, 10.0),
        ),
    ]);

    let mut missing_edit = ptr::dangling_mut::<FfEdit>();
    // SAFETY: the document and ids are valid; `out` is writable.
    let status = unsafe {
        ffi::ff_edit_delete(
            doc.as_mut(),
            [ff_id(2), ff_id(99)].as_ptr(),
            2,
            &raw mut missing_edit,
        )
    };
    assert_eq!(status, NOT_FOUND);
    assert!(missing_edit.is_null());
    assert_eq!(history(&doc).generation, 0);

    let edit = edit_delete(&mut doc, &[ff_id(2), ff_id(3), ff_id(2)]);
    let bytes = change_set_bytes(edit);
    let set = decode_change_set(&bytes).expect("change set decodes");
    let removed: Vec<ObjId> = set
        .ops
        .iter()
        .map(|op| match op {
            Op::Remove { id } => *id,
            other => panic!("unexpected op {other:?}"),
        })
        .collect();
    assert_eq!(removed, vec![id(4), id(3), id(5), id(2)]);

    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_missing(&doc, 2);
    assert_missing(&doc, 3);
    assert_missing(&doc, 4);
    assert_missing(&doc, 5);
    assert_eq!(info(&doc, 6).id, ff_id(6));
}

#[test]
fn group_creates_in_nearest_common_parent_and_preserves_world_geometry() {
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 500.0, 500.0),
        ),
        record(
            id(3),
            id(2),
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            id(4),
            id(2),
            "B",
            Mat2x3::new([1.0, 0.0, 200.0, 0.0, 1.0, 0.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            id(5),
            id(3),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            id(6),
            id(4),
            "A",
            Mat2x3::new([1.0, 0.0, 1.0, 0.0, 1.0, 1.0]),
            Rect::new(0.0, 0.0, 5.0, 5.0),
        ),
    ]);
    let before_a = info(&doc, 5).bounds_world;
    let before_b = info(&doc, 6).bounds_world;

    let (edit, group) = edit_group(&mut doc, &[ff_id(5), ff_id(6)]);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);

    let group_info = info(&doc, group.counter);
    assert_eq!(
        group_info.parent,
        ff_id(2),
        "group lands in nearest common parent"
    );
    assert_eq!(group_info.kind, 2, "group payload");
    assert_bounds(group_info.bounds_world, [100.0, 0.0, 105.0, 60.0]);
    assert_eq!(info(&doc, 5).parent, group);
    assert_eq!(info(&doc, 6).parent, group);
    assert_bounds(info(&doc, 5).bounds_world, before_a);
    assert_bounds(info(&doc, 6).bounds_world, before_b);
}

#[test]
fn ungroup_composes_group_transform_into_children() {
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            id(3),
            id(2),
            "A",
            Mat2x3::new([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]),
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
    ]);
    let before = info(&doc, 3).bounds_world;

    let edit = edit_ungroup(&mut doc, ff_id(2));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);

    assert_missing(&doc, 2);
    let child = info(&doc, 3);
    assert_eq!(child.parent, ff_root());
    assert_bounds(child.bounds_parent, [100.0, 50.0, 10.0, 10.0]);
    assert_slice(&child.transform_parent, &[1.0, 0.0, 105.0, 0.0, 1.0, 57.0]);
    assert_bounds(child.bounds_world, before);
}

#[test]
fn reorder_mixed_parents_is_invalid_argument() {
    assert_eq!(size_of::<FfArrange>(), 4);
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(30.0, 0.0, 20.0, 20.0),
        ),
        record(
            id(4),
            id(2),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            id(5),
            id(3),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(30.0, 0.0, 10.0, 10.0),
        ),
    ]);

    let mut edit = ptr::dangling_mut::<FfEdit>();
    // SAFETY: the document and ids are valid; `out` is writable.
    let status = unsafe {
        ffi::ff_edit_reorder(
            doc.as_mut(),
            [ff_id(4), ff_id(5)].as_ptr(),
            2,
            FfArrange::FF_ARRANGE_FORWARD,
            &raw mut edit,
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
    assert!(edit.is_null());
    assert_eq!(history(&doc).generation, 0);
    assert_eq!(children(&mut doc, ff_root()), vec![ff_id(2), ff_id(3)]);
}

#[test]
fn reorder_non_contiguous_keeps_block_order() {
    let objects = || {
        vec![
            record(
                id(2),
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
            record(
                id(3),
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(1.0, 0.0, 1.0, 1.0),
            ),
            record(
                id(4),
                ObjId::ROOT,
                "C",
                Mat2x3::IDENTITY,
                Rect::new(2.0, 0.0, 1.0, 1.0),
            ),
            record(
                id(5),
                ObjId::ROOT,
                "D",
                Mat2x3::IDENTITY,
                Rect::new(3.0, 0.0, 1.0, 1.0),
            ),
        ]
    };

    let mut doc = Doc::open(objects());
    let edit = edit_reorder(
        &mut doc,
        &[ff_id(4), ff_id(2)],
        FfArrange::FF_ARRANGE_FORWARD,
    );
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(
        children(&mut doc, ff_root()),
        vec![ff_id(3), ff_id(2), ff_id(4), ff_id(5)],
        "selected block keeps relative order while moving one sibling"
    );

    let mut doc = Doc::open(objects());
    let edit = edit_reorder(
        &mut doc,
        &[ff_id(4), ff_id(2)],
        FfArrange::FF_ARRANGE_BACKWARD,
    );
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(
        children(&mut doc, ff_root()),
        vec![ff_id(2), ff_id(4), ff_id(3), ff_id(5)]
    );
}

#[test]
fn edit_ops_and_cbor_limits_enforced() {
    let mut objects = Vec::new();
    for value in 0..4097_u64 {
        objects.push(record(
            id(value + 2),
            ObjId::ROOT,
            &format!("{value:04}"),
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ));
    }
    let ids: Vec<FfObjId> = (2..=4098).map(ff_id).collect();
    let mut doc = Doc::open(objects);

    // Exactly 4096 operations are valid and stay within the 1 MiB CBOR cap.
    let allowed = edit_delete(&mut doc, &ids[..4096]);
    let bytes = change_set_bytes(allowed);
    assert!(bytes.len() <= 1_048_576);
    // SAFETY: the edit handle is live; cancelling leaves the document intact.
    unsafe { ffi::ff_edit_cancel(allowed) };

    // 4097 operations exceed the op limit with no mutation.
    let mut edit = ptr::dangling_mut::<FfEdit>();
    // SAFETY: the document and ids are valid; `out` is writable.
    let status =
        unsafe { ffi::ff_edit_delete(doc.as_mut(), ids.as_ptr(), ids.len(), &raw mut edit) };
    assert_eq!(status, LIMIT_EXCEEDED);
    assert!(edit.is_null());
    assert_eq!(history(&doc).generation, 0);
    assert_eq!(children(&mut doc, ff_root()).len(), 4097);
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 4097);
}

#[test]
fn one_constructor_is_one_change_set() {
    // Transform: repeated diagnostics match and one commit is one undo step.
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_transform(&mut doc, &[ff_id(2)], &translate(3.0, 4.0));
    let first = change_set_bytes(edit);
    let second = change_set_bytes(edit);
    assert_eq!(first, second);
    assert_eq!(history(&doc).generation, 0, "queries never apply");
    assert_eq!(history(&doc).undo_depth, 0);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(history(&doc).undo_depth, 1);
    assert_eq!(history(&doc).generation, 1);

    // Delete.
    let mut doc = one_object([0.0, 0.0, 10.0, 10.0]);
    let edit = edit_delete(&mut doc, &[ff_id(2)]);
    assert_eq!(change_set_bytes(edit), change_set_bytes(edit));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(history(&doc).undo_depth, 1);

    // Reorder.
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 0.0, 1.0, 1.0),
        ),
    ]);
    let edit = edit_reorder(&mut doc, &[ff_id(2)], FfArrange::FF_ARRANGE_FRONT);
    assert_eq!(change_set_bytes(edit), change_set_bytes(edit));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(history(&doc).undo_depth, 1);

    // Group.
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
        record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 0.0, 1.0, 1.0),
        ),
    ]);
    let (edit, _group) = edit_group(&mut doc, &[ff_id(2), ff_id(3)]);
    assert_eq!(change_set_bytes(edit), change_set_bytes(edit));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(history(&doc).undo_depth, 1);

    // Ungroup.
    let mut doc = Doc::open(vec![
        record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            id(3),
            id(2),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 5.0, 5.0),
        ),
    ]);
    let edit = edit_ungroup(&mut doc, ff_id(2));
    assert_eq!(change_set_bytes(edit), change_set_bytes(edit));
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    assert_eq!(history(&doc).undo_depth, 1);
}
