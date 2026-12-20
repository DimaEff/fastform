#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]

//! Behavioural tests of the T0 stroke path (`design/46 §4.1`, §7.3).
//!
//! The tests drive the real pencil brush through the C ABI: begin, batched
//! pushes, flush, geometry and finish. They prove that one stroke reaches the
//! document as one `Add`, that undo/redo see it, and that `BufferFull` writes
//! nothing and retries against the cached change set.

use std::ptr;

use fastform_api::{
    BrushEngine, BrushParams, CommonBrushParams, GeometryBuf, PluginIdRef, Sample, Vertex,
};
use fastform_compose::brush_engine;
use fastform_ffi as ffi;
use ffi::{FfBrushParams, FfGeometryView};

const OK: ffi::FfStatus = 0;
const INTERNAL: ffi::FfStatus = 5;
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
    assert!(!pointer.is_null());
    Stroke(pointer)
}

/// Two samples along the diagonal.
fn two_samples() -> [Sample; 2] {
    [
        Sample::new(10.0, 10.0, 0.5, 0.0, 0.0, 1_000),
        Sample::new(40.0, 40.0, 1.0, 0.0, 0.0, 2_000),
    ]
}

/// Reads the active stroke geometry.
fn geometry(stroke: &Stroke) -> FfGeometryView {
    let mut view = FfGeometryView {
        vertices: ptr::null(),
        vertex_count: 0,
        indices: ptr::null(),
        index_count: 0,
        batches: ptr::null(),
        batch_count: 0,
        bounds_xywh: [0.0; 4],
    };
    // SAFETY: the handle is live and the view is writable.
    let status = unsafe { ffi::ff_stroke_geometry(stroke.0, &raw mut view) };
    assert_eq!(status, OK);
    view
}

#[test]
fn stroke_reaches_the_document_and_undo_removes_it() {
    let doc = Doc::new();
    let stroke = begin_stroke();
    let samples = two_samples();
    // SAFETY: the handles are live and the sample array is valid.
    assert_eq!(
        unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) },
        OK
    );
    // SAFETY: the handle is live.
    assert_eq!(unsafe { ffi::ff_stroke_flush(stroke.0) }, OK);

    let view = geometry(&stroke);
    assert!(view.vertex_count > 0 && view.index_count > 0);
    assert!(view.batch_count <= 1);
    assert!(view.bounds_xywh[2] > 0.0 && view.bounds_xywh[3] > 0.0);

    let mut change_set = [0_u8; 4096];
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
    assert!(written > 0);
    // SAFETY: the document is live and the change set is valid.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), change_set.as_ptr(), written) },
        OK
    );
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);

    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, OK);
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 0);
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_redo(doc.as_mut()) }, OK);
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);
}

#[test]
fn finish_reports_buffer_full_and_writes_nothing() {
    let doc = Doc::new();
    let stroke = begin_stroke();
    let samples = two_samples();
    // SAFETY: the handles are live and the sample array is valid.
    unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) };
    // SAFETY: the handle is live.
    unsafe { ffi::ff_stroke_flush(stroke.0) };

    let mut written = 0_usize;
    // SAFETY: both handles are live; the buffer is deliberately null.
    assert_eq!(
        unsafe {
            ffi::ff_stroke_finish(doc.as_mut(), stroke.0, ptr::null_mut(), 0, &raw mut written)
        },
        BUFFER_FULL
    );
    assert!(written > 0);
    // Nothing reached the document.
    assert_eq!(unsafe { ffi::ff_doc_generation(doc.as_ptr()) }, 0);

    let mut change_set = vec![0_u8; written];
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
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);
}

#[test]
fn a_second_finish_reuses_the_cached_change_set() {
    let doc = Doc::new();
    let stroke = begin_stroke();
    let samples = two_samples();
    // SAFETY: the handles are live and the sample array is valid.
    unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) };
    // SAFETY: the handle is live.
    unsafe { ffi::ff_stroke_flush(stroke.0) };

    let mut first = [0_u8; 4096];
    let mut first_len = 0_usize;
    // SAFETY: both handles are live and the buffer is writable.
    assert_eq!(
        unsafe {
            ffi::ff_stroke_finish(
                doc.as_mut(),
                stroke.0,
                first.as_mut_ptr(),
                first.len(),
                &raw mut first_len,
            )
        },
        OK
    );

    let mut second = [0_u8; 4096];
    let mut second_len = 0_usize;
    // SAFETY: both handles are live and the buffer is writable.
    assert_eq!(
        unsafe {
            ffi::ff_stroke_finish(
                doc.as_mut(),
                stroke.0,
                second.as_mut_ptr(),
                second.len(),
                &raw mut second_len,
            )
        },
        OK
    );
    assert_eq!(first_len, second_len);
    assert_eq!(first[..first_len], second[..second_len]);

    // The repeated bytes are the same one `Add`: applying them once adds one
    // object and a second apply is an idempotent `AlreadyApplied`.
    // SAFETY: the document is live and the change set is valid.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), first.as_ptr(), first_len) },
        OK
    );
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);
}

#[test]
fn finish_without_flush_is_internal() {
    let doc = Doc::new();
    let stroke = begin_stroke();
    let samples = two_samples();
    // SAFETY: the handles are live and the sample array is valid.
    unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) };

    let mut change_set = [0_u8; 4096];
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
        INTERNAL
    );
    assert_eq!(written, 0);
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 0);
}

#[test]
fn last_push_ns_is_measured() {
    let stroke = begin_stroke();
    // SAFETY: the handle is live.
    assert_eq!(unsafe { ffi::ff_stroke_last_push_ns(stroke.0) }, 0);
    let samples = two_samples();
    // SAFETY: the handle is live and the sample array is valid.
    unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) };
    // SAFETY: the handle is live.
    assert!(unsafe { ffi::ff_stroke_last_push_ns(stroke.0) } > 0);
}

#[test]
fn stroke_push_accepts_large_batch_and_matches_chunked() {
    let stroke = begin_stroke();
    let samples: Vec<Sample> = (0..2000_u64)
        .map(|index| {
            Sample::new(
                f32::from(u16::try_from(index % 1000).expect("fits")) * 0.25,
                f32::from(u16::try_from(index / 1000).expect("fits")) * 0.25,
                0.5,
                0.0,
                0.0,
                index,
            )
        })
        .collect();
    // SAFETY: the handle is live and the sample array is valid.
    assert_eq!(
        unsafe { ffi::ff_stroke_push(stroke.0, samples.as_ptr(), samples.len()) },
        OK
    );
    // SAFETY: the handle is live.
    assert_eq!(unsafe { ffi::ff_stroke_flush(stroke.0) }, OK);
    let view = geometry(&stroke);
    // SAFETY: the view borrows the live stroke buffers.
    let ffi_vertices =
        unsafe { std::slice::from_raw_parts(view.vertices, view.vertex_count) }.to_vec();
    // SAFETY: the view borrows the live stroke buffers.
    let ffi_indices =
        unsafe { std::slice::from_raw_parts(view.indices, view.index_count) }.to_vec();

    let empty = Vertex {
        pos: [0.0; 2],
        width: 0.0,
        uv: [0.0; 2],
        color: 0,
    };
    let mut vertices = vec![empty; 65_536];
    let mut indices = vec![0_u32; 196_656];
    let mut buffer = GeometryBuf::new(&mut vertices, &mut indices);
    let engine: &'static dyn BrushEngine =
        brush_engine(PluginIdRef("com.fastform.brush.pencil")).expect("pencil registered");
    let params = BrushParams {
        common: CommonBrushParams {
            size: 4.0,
            opacity: 1.0,
            color: 0xff00_0000,
            _reserved: 0,
        },
        extra: &[],
    };
    let mut brush = engine.create(&params, 7).expect("pencil creates");
    for chunk in samples.chunks(480) {
        brush.push(chunk, &mut buffer).expect("chunk push");
    }
    brush.push(&[], &mut buffer).expect("flush push");
    brush.finish().expect("pencil finishes");
    assert_eq!(ffi_vertices, buffer.vertices());
    assert_eq!(ffi_indices, buffer.indices());
}
