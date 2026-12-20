#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

//! Behavioural tests of the Task 6 scene v2 ABI (`design/48 §1.8`,
//! `design/49 §6`): per-item scene assembly, dirty ranges, selection
//! sub-frame, empty/missing cases, determinism and the host proxy budget.

use std::collections::BTreeMap;
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::slice;

use fastform_api::{
    ActorId, ActorRecord, Color, DecodedDocument, DocumentHeader, DocumentId, GroupPayload,
    ImagePayload, Mat2x3, MediaType, ObjId, ObjStamp, ObjectRecord, OrderKey, Payload, PluginId,
    PluginRef, PrefixVersion, Rect, ResourceBytes, ResourceId, ResourceMeta, Sample, Sampling,
    StrokePayload, StrokeStyle, Vertex, encode_container,
};
use fastform_ffi as ffi;
use ffi::{
    FfBrushParams, FfDrawBatch, FfHistoryView, FfObjId, FfObjInfo, FfResourceRef, FfSceneItem,
    FfSceneView, FfStatus, FfTransform,
};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const BUFFER_FULL: FfStatus = 11;

/// The default viewport used by the scene tests.
const VIEWPORT: [f32; 4] = [0.0, 0.0, 1_000.0, 1_000.0];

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

/// Returns the document generation.
fn generation_of(doc: &Doc) -> u64 {
    // SAFETY: the fixture owns a live handle.
    unsafe { ffi::ff_doc_generation(doc.as_mut()) }
}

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

/// A base-62 fixture key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A single sample at `(x, y)`.
fn sample(x: f32, y: f32) -> Sample {
    Sample::new(x, y, 0.5, 0.0, 0.0, 1_000)
}

/// The common pencil parameters.
fn stroke_params() -> FfBrushParams {
    FfBrushParams {
        size: 4.0,
        opacity: 1.0,
        color: 0xff00_0000,
        reserved: 0,
    }
}

/// Returns the root children as C ids.
fn root_children(doc: &Doc) -> Vec<FfObjId> {
    let root = FfObjId {
        actor: 0,
        counter: 0,
    };
    let mut count = 0_usize;
    // SAFETY: the document is live; a null output is the size query.
    let status =
        unsafe { ffi::ff_doc_children(doc.as_mut(), root, ptr::null_mut(), 0, &raw mut count) };
    if count == 0 {
        assert_eq!(status, OK);
        return Vec::new();
    }
    assert_eq!(status, BUFFER_FULL);
    let mut out = vec![FfObjId::default(); count];
    let mut written = 0_usize;
    // SAFETY: the buffer has `count` slots and `written` is writable.
    let status = unsafe {
        ffi::ff_doc_children(
            doc.as_mut(),
            root,
            out.as_mut_ptr(),
            out.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, count);
    out
}

/// Commits one pencil stroke with `samples` into `doc` and returns its id.
fn commit_stroke(doc: &Doc, samples: &[Sample], seed: u64) -> FfObjId {
    let params = stroke_params();
    let mut stroke = ptr::null_mut();
    // SAFETY: the buffers are valid for the duration of the call.
    let status =
        unsafe { ffi::ff_stroke_begin(&raw const params, ptr::null(), 0, seed, &raw mut stroke) };
    assert_eq!(status, OK);
    assert!(!stroke.is_null());
    // SAFETY: the handle is live and the sample array is valid.
    assert_eq!(
        unsafe { ffi::ff_stroke_push(stroke, samples.as_ptr(), samples.len()) },
        OK
    );
    // SAFETY: the handle is live.
    assert_eq!(unsafe { ffi::ff_stroke_flush(stroke) }, OK);

    let mut needed = 0_usize;
    // SAFETY: the handles are live; a null buffer is the size query.
    let status =
        unsafe { ffi::ff_stroke_finish(doc.as_mut(), stroke, ptr::null_mut(), 0, &raw mut needed) };
    assert_eq!(status, BUFFER_FULL);
    let mut change_set = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: both handles are live and the buffer is writable.
    let status = unsafe {
        ffi::ff_stroke_finish(
            doc.as_mut(),
            stroke,
            change_set.as_mut_ptr(),
            change_set.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, needed);
    // SAFETY: the document is live and the change set is complete.
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut(), change_set.as_ptr(), written) },
        OK
    );
    // SAFETY: the committed handle is still owned by the caller.
    unsafe { ffi::ff_stroke_free(stroke) };
    *root_children(doc)
        .last()
        .expect("the committed stroke is a child")
}

/// Applies a translate edit to `object` and commits it.
fn translate(doc: &Doc, object: FfObjId, dx: f32, dy: f32) {
    let transform = FfTransform {
        kind: 0,
        dx,
        dy,
        sx: 0.0,
        sy: 0.0,
        scale: 0.0,
        angle_rad: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
    };
    let mut edit = ptr::null_mut();
    // SAFETY: the document and transform are live.
    let status = unsafe {
        ffi::ff_edit_transform(
            doc.as_mut(),
            &raw const object,
            1,
            &raw const transform,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
}

/// Queries every live id intersecting the viewport.
fn query_ids(doc: &Doc) -> Vec<FfObjId> {
    let mut count = 0_usize;
    // SAFETY: the document is live; a null output is the size query.
    let status = unsafe {
        ffi::ff_doc_query(
            doc.as_mut(),
            VIEWPORT.as_ptr(),
            ptr::null_mut(),
            0,
            &raw mut count,
        )
    };
    if count == 0 {
        assert_eq!(status, OK);
        return Vec::new();
    }
    assert_eq!(status, BUFFER_FULL);
    let mut out = vec![FfObjId::default(); count];
    // SAFETY: the buffer has `count` slots.
    let status = unsafe {
        ffi::ff_doc_query(
            doc.as_mut(),
            VIEWPORT.as_ptr(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut count,
        )
    };
    assert_eq!(status, OK);
    out.truncate(count);
    out
}

/// An empty v2 view with null borrowed pointers.
fn empty_view() -> FfSceneView {
    FfSceneView {
        vertices: ptr::null(),
        vertex_count: 0,
        indices: ptr::null(),
        index_count: 0,
        batches: ptr::null(),
        batch_count: 0,
        items: ptr::null(),
        item_count: 0,
        textures: ptr::null(),
        texture_count: 0,
        bounds_xywh: [0.0; 4],
        generation: 0,
        full_rebuild: 0,
    }
}

/// Builds the scene v2 view for `viewport`.
fn build_v2(doc: &Doc, viewport: &[f32; 4]) -> FfSceneView {
    let mut view = empty_view();
    // SAFETY: the document is live and `view` is writable.
    let status = unsafe { ffi::ff_scene_build_v2(doc.as_mut(), viewport.as_ptr(), &raw mut view) };
    assert_eq!(status, OK);
    view
}

/// Copies a borrowed array from a view.
fn copy_array<T: Copy>(pointer: *const T, count: usize) -> Vec<T> {
    if count == 0 || pointer.is_null() {
        return Vec::new();
    }
    // SAFETY: the view borrows `count` readable elements for the call.
    unsafe { slice::from_raw_parts(pointer, count) }.to_vec()
}

/// Copies the view's items.
fn items_of(view: &FfSceneView) -> Vec<FfSceneItem> {
    copy_array(view.items, view.item_count)
}

/// Copies the view's textures.
fn textures_of(view: &FfSceneView) -> Vec<FfResourceRef> {
    copy_array(view.textures, view.texture_count)
}

/// Copies the view's batches.
fn batches_of(view: &FfSceneView) -> Vec<FfDrawBatch> {
    copy_array(view.batches, view.batch_count)
}

/// Copies the view's vertices.
fn vertices_of(view: &FfSceneView) -> Vec<Vertex> {
    copy_array(view.vertices, view.vertex_count)
}

/// Copies the view's indices.
fn indices_of(view: &FfSceneView) -> Vec<u32> {
    copy_array(view.indices, view.index_count)
}

/// Reinterprets a slice of plain POD values as raw bytes.
fn bytes_of<T: Copy>(values: &[T]) -> &[u8] {
    // SAFETY: `T` is a `repr(C)` POD used in the ABI with no uninitialized
    // bytes; the slice is readable for its whole length.
    unsafe { slice::from_raw_parts(values.as_ptr().cast::<u8>(), std::mem::size_of_val(values)) }
}

/// Reads the history view of `doc`.
fn history(doc: &Doc) -> FfHistoryView {
    let mut view = MaybeUninit::<FfHistoryView>::zeroed();
    // SAFETY: the document is live and the out pointer is writable.
    let status = unsafe { ffi::ff_doc_history(doc.as_mut(), view.as_mut_ptr()) };
    assert_eq!(status, OK);
    // SAFETY: `ff_doc_history` initialized the view on success.
    unsafe { view.assume_init() }
}

/// Reads `FfObjInfo` of one live object.
fn object_info(doc: &Doc, object: FfObjId) -> FfObjInfo {
    let mut info = MaybeUninit::<FfObjInfo>::zeroed();
    // SAFETY: the document is live and the out pointer is writable.
    let status = unsafe { ffi::ff_doc_object_info(doc.as_mut(), object, info.as_mut_ptr()) };
    assert_eq!(status, OK);
    // SAFETY: `ff_doc_object_info` initialized the view on success.
    unsafe { info.assume_init() }
}

/// Saves the document bytes.
fn save_bytes(doc: &Doc) -> Vec<u8> {
    let mut needed = 0_usize;
    // SAFETY: the document is live; a null buffer is the size query.
    let status = unsafe { ffi::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut needed) };
    assert_eq!(status, BUFFER_FULL);
    let mut bytes = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the buffer has `needed` writable bytes.
    let status = unsafe {
        ffi::ff_doc_save(
            doc.as_mut(),
            bytes.as_mut_ptr(),
            bytes.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, needed);
    bytes
}

/// Calls `ff_scene_dirty` from `since` and returns the ids and full flag.
fn dirty(doc: &Doc, since: u64) -> (Vec<FfObjId>, u32) {
    let mut count = 0_usize;
    let mut full = 0_u32;
    // SAFETY: the document is live; null output is the size query.
    let status = unsafe {
        ffi::ff_scene_dirty(
            doc.as_mut(),
            since,
            ptr::null_mut(),
            0,
            &raw mut count,
            &raw mut full,
        )
    };
    if count == 0 {
        assert_eq!(status, OK);
        return (Vec::new(), full);
    }
    assert_eq!(status, BUFFER_FULL);
    let mut out = vec![FfObjId::default(); count];
    let mut written = 0_usize;
    // SAFETY: the buffer has `count` slots.
    let status = unsafe {
        ffi::ff_scene_dirty(
            doc.as_mut(),
            since,
            out.as_mut_ptr(),
            out.len(),
            &raw mut written,
            &raw mut full,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, count);
    (out, full)
}

/// Builds one stroke record.
fn stroke_record(
    object_id: ObjId,
    parent: ObjId,
    pos: &str,
    transform: Mat2x3,
    bounds: Rect,
    brush: &str,
    samples: Vec<Sample>,
) -> ObjectRecord {
    ObjectRecord {
        id: object_id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 1,
            actor: actor(),
        },
        transform,
        bounds,
        payload: Payload::Stroke(StrokePayload {
            brush: PluginRef {
                id: PluginId::new(brush).expect("valid brush id"),
                version: PrefixVersion::new(0, 1, 0),
            },
            seed: 7,
            samples,
            style: StrokeStyle {
                size: 4.0,
                color: Color(0xff00_0000),
                opacity: 1.0,
                extra: Vec::new(),
            },
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// Encodes a container with actor 1 and the supplied objects and resources.
fn container_with(
    objects: Vec<ObjectRecord>,
    resources: Vec<ResourceMeta>,
    blobs: &[ResourceBytes],
) -> Vec<u8> {
    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([9; 16]),
        generation: 0,
        lamport: 1,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor(),
            name: None,
            color: None,
            next_counter: 1_000,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    };
    let decoded = DecodedDocument {
        header,
        objects,
        tombstones: Vec::new(),
        resources,
        unknown: Vec::new(),
    };
    encode_container(&decoded, blobs).expect("fixture container encodes")
}

/// The bytes of the small image resource.
const IMAGE_BYTES: &[u8] = b"PNG!";

/// The content address of the image resource.
fn image_id() -> ResourceId {
    ResourceId::new(*blake3::hash(IMAGE_BYTES).as_bytes())
}

/// A small image resource and its meta.
fn image_resource() -> (ResourceMeta, ResourceBytes) {
    let bytes = IMAGE_BYTES.to_vec();
    let id = image_id();
    let meta = ResourceMeta {
        id,
        media_type: MediaType::new("image/png").expect("valid media type"),
        size: bytes.len() as u64,
        unknown: Vec::new(),
    };
    (meta, ResourceBytes { id, bytes })
}

/// An unreferenced resource: stored in the document but not referenced by any
/// live object, so it must not appear in scene textures.
fn orphan_resource() -> (ResourceMeta, ResourceBytes) {
    let bytes = b"ORPHAN".to_vec();
    let id = ResourceId::new(*blake3::hash(&bytes).as_bytes());
    let meta = ResourceMeta {
        id,
        media_type: MediaType::new("application/octet-stream").expect("valid media type"),
        size: bytes.len() as u64,
        unknown: Vec::new(),
    };
    (meta, ResourceBytes { id, bytes })
}

/// The mixed fixture: missing brush, pencil stroke, group with a pencil child
/// and an image-backed resource.
fn mixed_fixture() -> Vec<u8> {
    let group = id(4);
    let (meta, blob) = image_resource();
    let (orphan_meta, orphan_blob) = orphan_resource();
    let objects = vec![
        stroke_record(
            id(2),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
            "com.fastform.brush.gone",
            vec![sample(20.0, 20.0)],
        ),
        stroke_record(
            id(3),
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(40.0, 40.0, 20.0, 20.0),
            "com.fastform.brush.pencil",
            vec![sample(50.0, 50.0)],
        ),
        ObjectRecord {
            id: group,
            parent: ObjId::ROOT,
            pos: key("C"),
            at: ObjStamp {
                lamport: 1,
                actor: actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
            payload: Payload::Group(GroupPayload {
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        },
        stroke_record(
            id(5),
            group,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(10.0, 10.0, 50.0, 50.0),
            "com.fastform.brush.pencil",
            vec![sample(30.0, 30.0)],
        ),
        ObjectRecord {
            id: id(6),
            parent: ObjId::ROOT,
            pos: key("D"),
            at: ObjStamp {
                lamport: 1,
                actor: actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds: Rect::new(200.0, 200.0, 50.0, 50.0),
            payload: Payload::Image(ImagePayload {
                resource: image_id(),
                natural: [64, 32],
                sampling: Sampling::Linear,
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        },
    ];
    container_with(objects, vec![meta, orphan_meta], &[blob, orphan_blob])
}

#[test]
fn scene_v2_items_match_objects_and_batches() {
    let doc = Doc::new();
    let first = commit_stroke(&doc, &[sample(10.0, 10.0)], 7);
    let second = commit_stroke(&doc, &[sample(60.0, 60.0)], 8);
    let ids = query_ids(&doc);
    assert_eq!(ids.len(), 2);

    let view = build_v2(&doc, &VIEWPORT);
    assert_eq!(view.generation, generation_of(&doc));
    assert_eq!(view.full_rebuild, 1);
    let items = items_of(&view);
    let indices = indices_of(&view);
    assert_eq!(items.len(), 2);
    assert_eq!(view.item_count, ids.len());

    let batches = batches_of(&view);
    assert_eq!(
        batches.len(),
        1,
        "both strokes share one pipeline and texture"
    );
    assert_eq!(batches[0].pipeline, 0);
    assert_eq!(batches[0].index_count as usize, view.index_count);
    assert_eq!(batches[0].index_start, 0);

    let mut total_vertices = 0_u32;
    let mut total_indices = 0_u32;
    for (index, item) in items.iter().enumerate() {
        assert_eq!(item.kind, 0, "drawn");
        assert_eq!(item.pipeline, 0, "solid");
        assert_eq!(item.texture_index, u32::MAX);
        assert_eq!(item.z, u32::try_from(index).expect("small item index"));
        assert!(item.object_id == first || item.object_id == second);
        assert!(item.vertex_count > 0 && item.index_count > 0);
        let vertex_start = item.vertex_start as usize;
        let index_start = item.index_start as usize;
        assert!(vertex_start + item.vertex_count as usize <= view.vertex_count);
        assert!(index_start + item.index_count as usize <= view.index_count);
        for &value in &indices[index_start..index_start + item.index_count as usize] {
            assert!(
                value >= item.vertex_start && value < item.vertex_start + item.vertex_count,
                "item indices stay inside the item's vertex range"
            );
        }
        let info = object_info(&doc, item.object_id);
        assert_eq!(item.bounds_world, info.bounds_world);
        total_vertices += item.vertex_count;
        total_indices += item.index_count;
    }
    assert_eq!(total_vertices as usize, view.vertex_count);
    assert_eq!(total_indices as usize, view.index_count);
    assert_eq!(textures_of(&view).len(), 0);
}

#[test]
fn dirty_reports_only_changed_ids() {
    let doc = Doc::new();
    let first = commit_stroke(&doc, &[sample(10.0, 10.0)], 7);
    let _second = commit_stroke(&doc, &[sample(60.0, 60.0)], 8);
    let baseline = generation_of(&doc);

    translate(&doc, first, 5.0, 0.0);
    let (changed, full_rebuild) = dirty(&doc, baseline);
    assert_eq!(full_rebuild, 0);
    assert_eq!(changed, vec![first]);

    let current = generation_of(&doc);
    let (changed, full_rebuild) = dirty(&doc, current);
    assert_eq!(changed.len(), 0);
    assert_eq!(full_rebuild, 0);

    // Undo of the same modification reports the same object and stays
    // non-structural.
    // SAFETY: the document is live.
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut()) }, OK);
    let (changed, full_rebuild) = dirty(&doc, current);
    assert_eq!(full_rebuild, 0);
    assert_eq!(changed, vec![first]);
}

#[test]
fn dirty_forces_full_rebuild_on_structural_change() {
    let doc = Doc::new();
    let first = commit_stroke(&doc, &[sample(10.0, 10.0)], 7);
    let baseline = generation_of(&doc);

    let second = commit_stroke(&doc, &[sample(60.0, 60.0)], 8);
    let (_changed, full_rebuild) = dirty(&doc, baseline);
    assert_eq!(full_rebuild, 1, "adding an object is structural");

    let baseline = generation_of(&doc);
    let mut edit = ptr::null_mut();
    // SAFETY: the document is live and the id array is valid.
    let status = unsafe { ffi::ff_edit_delete(doc.as_mut(), &raw const second, 1, &raw mut edit) };
    assert_eq!(status, OK);
    // SAFETY: the edit handle is live.
    assert_eq!(unsafe { ffi::ff_edit_commit(edit) }, OK);
    let (_changed, full_rebuild) = dirty(&doc, baseline);
    assert_eq!(full_rebuild, 1, "removing an object is structural");
    assert_eq!(root_children(&doc), vec![first]);
}

#[test]
fn skipped_missing_brush_keeps_frame_alive() {
    let doc = Doc::from_bytes(&mixed_fixture());
    let view = build_v2(&doc, &VIEWPORT);
    let items = items_of(&view);
    assert_eq!(
        items.len(),
        4,
        "three strokes plus the image, no group item"
    );

    let missing = items
        .iter()
        .find(|item| item.object_id == ff_id(2))
        .expect("missing-brush stroke has an item");
    assert_eq!(missing.kind, 1, "skipped_missing_brush");
    assert_eq!(missing.vertex_count, 0);
    assert_eq!(missing.index_count, 0);
    assert_eq!(missing.texture_index, u32::MAX);
    assert_eq!(missing.bounds_world, [0.0, 0.0, 20.0, 20.0]);

    let normal = items
        .iter()
        .find(|item| item.object_id == ff_id(3))
        .expect("the pencil stroke draws");
    assert_eq!(normal.kind, 0);
    assert!(normal.vertex_count > 0 && normal.index_count > 0);

    assert!(view.vertex_count >= normal.vertex_count as usize);
    assert!(!batches_of(&view).is_empty(), "the rest of the frame draws");
    assert!(view.vertex_count > 0);
}

#[test]
fn empty_scene_returns_zero_lengths_and_zero_bounds() {
    let doc = Doc::new();
    let view = build_v2(&doc, &VIEWPORT);
    assert_eq!(view.vertex_count, 0);
    assert_eq!(view.index_count, 0);
    assert_eq!(view.batch_count, 0);
    assert_eq!(view.item_count, 0);
    assert_eq!(view.texture_count, 0);
    assert_eq!(view.bounds_xywh, [0.0; 4]);
    assert_eq!(view.full_rebuild, 0);
    assert_eq!(view.generation, generation_of(&doc));

    let mut selection = empty_view();
    // SAFETY: the document is live and the out view is writable.
    let status =
        unsafe { ffi::ff_scene_build_selection(doc.as_mut(), ptr::null(), 0, &raw mut selection) };
    assert_eq!(status, OK);
    assert_eq!(selection.vertex_count, 0);
    assert_eq!(selection.index_count, 0);
    assert_eq!(selection.batch_count, 0);
    assert_eq!(selection.item_count, 0);
    assert_eq!(selection.texture_count, 0);
    assert_eq!(selection.bounds_xywh, [0.0; 4]);
    assert_eq!(selection.full_rebuild, 0);
}

#[test]
fn selection_subframe_skips_missing_ids() {
    let doc = Doc::new();
    let present = commit_stroke(&doc, &[sample(10.0, 10.0)], 7);
    let _other = commit_stroke(&doc, &[sample(60.0, 60.0)], 8);
    let missing = FfObjId {
        actor: 1,
        counter: 9_999,
    };
    let malformed = FfObjId {
        actor: 0,
        counter: 7,
    };

    let ids = [present, missing, malformed];
    let mut view = empty_view();
    // SAFETY: the document is live and the id array is valid.
    let status = unsafe {
        ffi::ff_scene_build_selection(doc.as_mut(), ids.as_ptr(), ids.len(), &raw mut view)
    };
    assert_eq!(status, OK);
    let items = items_of(&view);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].object_id, present);
    assert_eq!(items[0].kind, 0);
    assert!(items[0].vertex_count > 0);
    assert_eq!(view.vertex_count, items[0].vertex_count as usize);
    assert_eq!(view.index_count, items[0].index_count as usize);

    let mut empty = empty_view();
    // SAFETY: the document is live and the id array is valid.
    let status = unsafe {
        ffi::ff_scene_build_selection(doc.as_mut(), &raw const missing, 1, &raw mut empty)
    };
    assert_eq!(status, OK);
    assert_eq!(empty.item_count, 0);
    assert_eq!(empty.vertex_count, 0);
    assert_eq!(empty.index_count, 0);
    assert_eq!(empty.batch_count, 0);
    assert_eq!(empty.bounds_xywh, [0.0; 4]);
    assert_eq!(empty.full_rebuild, 0);
}

#[test]
fn selection_includes_group_children_with_world_transforms() {
    let group = id(2);
    let child = id(3);
    let other = id(4);
    let transform = Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]);
    let objects = vec![
        ObjectRecord {
            id: group,
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 1,
                actor: actor(),
            },
            transform,
            bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
            payload: Payload::Group(GroupPayload {
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        },
        stroke_record(
            child,
            group,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 100.0, 100.0),
            "com.fastform.brush.pencil",
            vec![sample(10.0, 10.0), sample(40.0, 40.0)],
        ),
        stroke_record(
            other,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
            "com.fastform.brush.pencil",
            vec![sample(5.0, 5.0)],
        ),
    ];
    let doc = Doc::from_bytes(&container_with(objects, Vec::new(), &[]));

    let full = build_v2(&doc, &VIEWPORT);
    let full_items = items_of(&full);
    let full_child = full_items
        .iter()
        .find(|item| item.object_id == ff_id(3))
        .expect("child item in the committed frame");
    let full_vertices = vertices_of(&full);
    let expected = full_vertices[full_child.vertex_start as usize
        ..(full_child.vertex_start + full_child.vertex_count) as usize]
        .to_vec();

    let group_id = FfObjId::from(group);
    let mut selection = empty_view();
    // SAFETY: the document is live and the id is valid.
    let status = unsafe {
        ffi::ff_scene_build_selection(doc.as_mut(), &raw const group_id, 1, &raw mut selection)
    };
    assert_eq!(status, OK);
    let items = items_of(&selection);
    assert_eq!(items.len(), 1, "selecting a group yields its child");
    assert_eq!(items[0].object_id, ff_id(3));
    assert_eq!(items[0].bounds_world, [100.0, 50.0, 100.0, 100.0]);
    assert_eq!(vertices_of(&selection), expected);
    assert!(expected.iter().all(|vertex| vertex.pos[0] >= 100.0));
}

#[test]
fn selection_subframe_does_not_mutate_document() {
    let doc = Doc::new();
    let first = commit_stroke(&doc, &[sample(10.0, 10.0)], 7);
    let _second = commit_stroke(&doc, &[sample(60.0, 60.0)], 8);
    let generation = generation_of(&doc);
    let bytes = save_bytes(&doc);
    let history_before = history(&doc);

    let ids = [first];
    let mut selection = empty_view();
    // SAFETY: the document is live and the id array is valid.
    let status = unsafe {
        ffi::ff_scene_build_selection(doc.as_mut(), ids.as_ptr(), ids.len(), &raw mut selection)
    };
    assert_eq!(status, OK);
    assert!(selection.item_count > 0);
    assert_eq!(generation_of(&doc), generation);
    assert_eq!(save_bytes(&doc), bytes);
    assert_eq!(history(&doc), history_before);

    let committed = build_v2(&doc, &VIEWPORT);
    assert_eq!(committed.generation, generation);
    assert_eq!(committed.item_count, 2, "the committed frame stays whole");
}

#[test]
fn scene_items_are_deterministic() {
    let bytes = mixed_fixture();
    let first_doc = Doc::from_bytes(&bytes);
    let second_doc = Doc::from_bytes(&bytes);
    let first = build_v2(&first_doc, &VIEWPORT);
    let second = build_v2(&second_doc, &VIEWPORT);

    let first_items = items_of(&first);
    let second_items = items_of(&second);
    assert_eq!(bytes_of(&first_items), bytes_of(&second_items));
    assert_eq!(
        bytes_of(&batches_of(&first)),
        bytes_of(&batches_of(&second))
    );
    assert_eq!(
        bytes_of(&vertices_of(&first)),
        bytes_of(&vertices_of(&second))
    );
    assert_eq!(indices_of(&first), indices_of(&second));
    assert_eq!(
        bytes_of(&textures_of(&first)),
        bytes_of(&textures_of(&second))
    );
    assert_eq!(first.bounds_xywh, second.bounds_xywh);

    let textures = textures_of(&first);
    assert_eq!(textures.len(), 1);
    assert_eq!(textures[0].id, *image_id().as_bytes());
    assert_eq!(
        &textures[0].media_type[..textures[0].media_type_len as usize],
        b"image/png"
    );
    assert_eq!(textures[0].width, 0);
    assert_eq!(textures[0].height, 0);
    let image = first_items
        .iter()
        .find(|item| item.object_id == ff_id(6))
        .expect("image item");
    assert_eq!(image.kind, 0);
    assert_eq!(image.texture_index, 0);
    assert_eq!(image.vertex_count, 0);
    assert_eq!(image.index_count, 0);

    // SAFETY: the document is live.
    unsafe { ffi::ff_scene_invalidate(first_doc.as_mut()) };
    let rebuilt = build_v2(&first_doc, &VIEWPORT);
    assert_eq!(bytes_of(&items_of(&rebuilt)), bytes_of(&first_items));
    assert_eq!(
        bytes_of(&vertices_of(&rebuilt)),
        bytes_of(&vertices_of(&first))
    );
}

#[test]
fn scene_v2_invalid_arguments_are_invalid_argument() {
    let doc = Doc::new();
    let mut view = empty_view();
    // SAFETY: the arguments are deliberately invalid.
    let status =
        unsafe { ffi::ff_scene_build_v2(ptr::null_mut(), VIEWPORT.as_ptr(), &raw mut view) };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the viewport is null.
    let status = unsafe { ffi::ff_scene_build_v2(doc.as_mut(), ptr::null(), &raw mut view) };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the out pointer is null.
    let status =
        unsafe { ffi::ff_scene_build_v2(doc.as_mut(), VIEWPORT.as_ptr(), ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);
    let negative = [0.0_f32, 0.0, -10.0, 10.0];
    // SAFETY: the viewport has a negative width.
    let status = unsafe { ffi::ff_scene_build_v2(doc.as_mut(), negative.as_ptr(), &raw mut view) };
    assert_eq!(status, INVALID_ARGUMENT);

    let id = FfObjId {
        actor: 1,
        counter: 2,
    };
    // SAFETY: the id is valid but the out pointer is null.
    let status =
        unsafe { ffi::ff_scene_build_selection(doc.as_mut(), &raw const id, 1, ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: count is nonzero and the id array is null.
    let status =
        unsafe { ffi::ff_scene_build_selection(doc.as_mut(), ptr::null(), 1, &raw mut view) };
    assert_eq!(status, INVALID_ARGUMENT);
    // SAFETY: the count pointer is null.
    let status = unsafe {
        ffi::ff_scene_dirty(
            doc.as_mut(),
            0,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);
}

#[test]
fn scene_v2_pods_match_design_49_size() {
    assert_eq!(size_of::<FfSceneItem>(), 64);
    assert_eq!(size_of::<FfResourceRef>(), 108);
    assert_eq!(size_of::<FfSceneView>(), 112);
    assert_eq!(size_of::<FfDrawBatch>(), 16);
}

#[test]
#[ignore = "device-only budget; host run is a proxy (cargo test --release -- --ignored)"]
fn scene_build_v2_budget_16_7ms_10k() {
    const BUDGET_NS: u64 = 16_700_000;
    const STROKES: usize = 10_000;
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

    // `cap_segments: 2` keeps one single-sample disc at 5 vertices and 12
    // indices so 10 000 strokes fit the default frame capacities.
    let extra = vec![
        0xA1, 0x6C, b'c', b'a', b'p', b'_', b's', b'e', b'g', b'm', b'e', b'n', b't', b's', 0x02,
    ];
    let mut objects = Vec::with_capacity(STROKES);
    for index in 0..STROKES {
        let mut value = index;
        let mut bytes = [b'0'; 4];
        for slot in bytes.iter_mut().rev() {
            *slot = ALPHABET[value % ALPHABET.len()];
            value /= ALPHABET.len();
        }
        let pos = OrderKey::parse(&bytes).expect("four base-62 digits form a key");
        let x = f32::from(u16::try_from(index % 100).expect("small column")) * 10.0;
        let y = f32::from(u16::try_from(index / 100).expect("small row")) * 10.0;
        let mut record = stroke_record(
            id(2 + index as u64),
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(x, y, 4.0, 4.0),
            "com.fastform.brush.pencil",
            vec![sample(x + 2.0, y + 2.0)],
        );
        record.pos = pos;
        if let Payload::Stroke(stroke) = &mut record.payload {
            stroke.style.extra.clone_from(&extra);
        }
        objects.push(record);
    }
    let container = container_with(objects, Vec::new(), &[]);
    let doc = Doc::from_bytes(&container);

    let mut viewport = [0.0_f32, 0.0, 4_000.0, 4_000.0];
    let first = build_v2(&doc, &viewport);
    assert_eq!(
        first.item_count, STROKES,
        "the warm build covers every stroke"
    );

    let mut durations = Vec::with_capacity(100);
    for step in 0..100_u32 {
        let step_f = f32::from(u16::try_from(step).expect("small step"));
        viewport[2] = 4_000.0 + step_f * 0.5;
        let start = std::time::Instant::now();
        let view = build_v2(&doc, &viewport);
        durations.push(u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX));
        assert_eq!(view.item_count, STROKES);
    }
    durations.sort_unstable();
    let p95 = durations[94];
    println!(
        "scene_build_v2 p95={p95}ns budget={BUDGET_NS}ns (host proxy, target={}; device gate is the Metal trace)",
        std::env::consts::ARCH
    );
    assert!(
        p95 <= BUDGET_NS,
        "ff_scene_build_v2 p95 {p95}ns exceeds the {BUDGET_NS}ns budget on the host proxy"
    );
}

#[test]
fn scene_item_bounds_world_uses_parent_transform_only() {
    let objects = vec![
        ObjectRecord {
            id: id(2),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 1,
                actor: actor(),
            },
            transform: Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
            payload: Payload::Group(GroupPayload {
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        },
        stroke_record(
            id(3),
            id(2),
            "A",
            Mat2x3::new([2.0, 0.0, 0.0, 0.0, 2.0, 0.0]),
            Rect::new(0.0, 0.0, 20.0, 20.0),
            "com.fastform.brush.pencil",
            vec![sample(10.0, 10.0)],
        ),
        stroke_record(
            id(4),
            ObjId::ROOT,
            "B",
            Mat2x3::new([2.0, 0.0, 5.0, 0.0, 3.0, 7.0]),
            Rect::new(0.0, 0.0, 20.0, 20.0),
            "com.fastform.brush.pencil",
            vec![sample(10.0, 10.0)],
        ),
    ];
    let doc = Doc::from_bytes(&container_with(objects, Vec::new(), &[]));
    let view = build_v2(&doc, &VIEWPORT);
    let items = items_of(&view);

    let grouped = items
        .iter()
        .find(|item| item.object_id == ff_id(3))
        .expect("child item");
    assert_eq!(grouped.bounds_world, [100.0, 50.0, 20.0, 20.0]);

    let rooted = items
        .iter()
        .find(|item| item.object_id == ff_id(4))
        .expect("root item");
    assert_eq!(rooted.bounds_world, [0.0, 0.0, 20.0, 20.0]);
}
