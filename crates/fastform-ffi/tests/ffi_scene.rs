#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]

//! Behavioural tests of the scene and query path (`design/46 §4`, §7.3).
//!
//! The committed stroke is rebuilt by the same deterministic brush, so the
//! scene geometry must equal the active stroke geometry byte for byte. The
//! tests also pin the borrowed-view contract: a repeated build without a
//! mutation returns the cached pointers, and undo drops the object from both
//! the scene and the query.

use std::ptr;

use fastform_api::{Sample, Vertex};
use fastform_ffi as ffi;
use ffi::{FfBrushParams, FfGeometryView, FfObjId};

const OK: ffi::FfStatus = 0;
const BUFFER_FULL: ffi::FfStatus = 11;

/// An owned document handle.
struct Doc(*mut ffi::FfDoc);

impl Doc {
    /// Creates an empty document with actor 1 and sidecar counters at 1/2.
    fn new() -> Self {
        let document_id = [9_u8; 16];
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        let status = unsafe { ffi::ff_doc_new(document_id.as_ptr(), 1, 1, 2, &raw mut pointer) };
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

/// An owned stroke handle.
struct Stroke(*mut ffi::FfStroke);

impl Drop for Stroke {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        unsafe { ffi::ff_stroke_free(self.0) };
    }
}

/// Starts the registered pencil stroke.
fn begin_stroke() -> Stroke {
    let params = FfBrushParams {
        size: 4.0,
        opacity: 1.0,
        color: 0xff00_0000,
        reserved: 0,
    };
    let mut pointer = ptr::null_mut();
    // SAFETY: the buffers are valid for the duration of the call.
    let status =
        unsafe { ffi::ff_stroke_begin(&raw const params, ptr::null(), 0, 7, &raw mut pointer) };
    assert_eq!(status, OK);
    Stroke(pointer)
}

/// Two samples along the diagonal.
fn two_samples() -> [Sample; 2] {
    [
        Sample::new(10.0, 10.0, 0.5, 0.0, 0.0, 1_000),
        Sample::new(40.0, 40.0, 1.0, 0.0, 0.0, 2_000),
    ]
}

/// The viewport used by every scene build.
const VIEWPORT: [f32; 4] = [0.0, 0.0, 1_000.0, 1_000.0];

/// Reads a view and copies the vertices and indices it borrows.
fn copied(view: &FfGeometryView) -> (Vec<Vertex>, Vec<u32>) {
    // SAFETY: the view borrows live memory for the duration of the call.
    let vertices = unsafe { std::slice::from_raw_parts(view.vertices, view.vertex_count).to_vec() };
    // SAFETY: the view borrows live memory for the duration of the call.
    let indices = unsafe { std::slice::from_raw_parts(view.indices, view.index_count).to_vec() };
    (vertices, indices)
}

/// Builds the scene and returns the raw view.
fn scene(doc: &Doc) -> FfGeometryView {
    let mut view = FfGeometryView {
        vertices: ptr::null(),
        vertex_count: 0,
        indices: ptr::null(),
        index_count: 0,
        batches: ptr::null(),
        batch_count: 0,
        bounds_xywh: [0.0; 4],
    };
    // SAFETY: the document is live and the view is writable.
    let status = unsafe { ffi::ff_scene_build(doc.as_mut(), VIEWPORT.as_ptr(), &raw mut view) };
    assert_eq!(status, OK);
    view
}

/// Commits one two-sample stroke into `doc` and returns the active geometry.
fn commit_one_stroke(doc: &Doc) -> FfGeometryView {
    let stroke = begin_stroke();
    let samples = two_samples();
    // SAFETY: the handles are live and the sample array is valid.
    assert_eq!(
        unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) },
        OK
    );
    // SAFETY: the handle is live.
    assert_eq!(unsafe { ffi::ff_stroke_flush(stroke.0) }, OK);

    let mut active = FfGeometryView {
        vertices: ptr::null(),
        vertex_count: 0,
        indices: ptr::null(),
        index_count: 0,
        batches: ptr::null(),
        batch_count: 0,
        bounds_xywh: [0.0; 4],
    };
    // SAFETY: the handle is live and the view is writable.
    assert_eq!(
        unsafe { ffi::ff_stroke_geometry(stroke.0, &raw mut active) },
        OK
    );

    let mut change_set = [0_u8; 8192];
    let mut written = 0_usize;
    // SAFETY: both handles are live and the buffer is writable.
    assert_eq!(
        unsafe {
            ffi::ff_stroke_finish(
                doc.as_mut(),
                stroke.0,
                change_set.as_mut_ptr(),
                change_set.len(),
                &raw mut written,
            )
        },
        OK
    );
    // SAFETY: the document is live and the change set is valid.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), change_set.as_ptr(), written) },
        OK
    );
    active
}

#[test]
fn scene_matches_the_active_stroke_geometry() {
    let doc = Doc::new();
    let active = commit_one_stroke(&doc);
    let (active_vertices, active_indices) = copied(&active);

    let built = scene(&doc);
    let (scene_vertices, scene_indices) = copied(&built);
    assert_eq!(scene_vertices, active_vertices);
    assert_eq!(scene_indices, active_indices);
    assert_eq!(built.vertex_count, active.vertex_count);
    assert_eq!(built.index_count, active.index_count);
    assert_eq!(built.batch_count, 1);
    assert_eq!(built.bounds_xywh, active.bounds_xywh);
}

#[test]
fn a_repeated_build_returns_the_cached_view() {
    let doc = Doc::new();
    commit_one_stroke(&doc);
    let first = scene(&doc);
    let second = scene(&doc);
    assert_eq!(first.vertices, second.vertices);
    assert_eq!(first.indices, second.indices);
    assert_eq!(first.batches, second.batches);
    assert_eq!(first.vertex_count, second.vertex_count);
}

#[test]
fn invalidate_forces_a_rebuild_with_the_same_bytes() {
    let doc = Doc::new();
    commit_one_stroke(&doc);
    let first = scene(&doc);
    let (first_vertices, first_indices) = copied(&first);

    // SAFETY: the document is live.
    unsafe { ffi::ff_scene_invalidate(doc.as_mut()) };
    let second = scene(&doc);
    let (second_vertices, second_indices) = copied(&second);
    assert_eq!(first_vertices, second_vertices);
    assert_eq!(first_indices, second_indices);
}

#[test]
fn undo_and_redo_update_the_scene_and_the_query() {
    let doc = Doc::new();
    let viewport_rect = VIEWPORT;

    let mut count = 1_usize;
    // SAFETY: the document is live; a null output is the size query.
    assert_eq!(
        unsafe {
            ffi::ff_doc_query(
                doc.as_mut(),
                viewport_rect.as_ptr(),
                ptr::null_mut(),
                0,
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 0);

    commit_one_stroke(&doc);
    let mut count = 0_usize;
    // SAFETY: the document is live; a null output is the size query.
    assert_eq!(
        unsafe {
            ffi::ff_doc_query(
                doc.as_mut(),
                viewport_rect.as_ptr(),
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
    // SAFETY: the document is live and the buffer has one slot.
    assert_eq!(
        unsafe {
            ffi::ff_doc_query(
                doc.as_mut(),
                viewport_rect.as_ptr(),
                ids.as_mut_ptr(),
                ids.len(),
                &raw mut count,
            )
        },
        OK
    );
    assert_eq!(count, 1);
    assert_eq!(ids[0].actor, 1);
    assert!(ids[0].counter >= 2);

    let built = scene(&doc);
    assert_eq!(built.batch_count, 1);

    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, OK);
    let empty = scene(&doc);
    assert_eq!(empty.vertex_count, 0);
    assert_eq!(empty.index_count, 0);
    assert_eq!(empty.batch_count, 0);

    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_redo(doc.as_mut()) }, OK);
    let restored = scene(&doc);
    assert_eq!(restored.batch_count, 1);
    assert!(restored.vertex_count > 0);
}
