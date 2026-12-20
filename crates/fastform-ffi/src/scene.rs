//! Scene assembly and the borrowed geometry view (`design/46 §4`, §7.3).
//!
//! `ff_scene_build` turns the document into one frame of draw batches. Meshes
//! are rebuilt through the brush only when their [`MeshKey`] changed, and the
//! frame itself is reused until the document generation or the viewport
//! changes. The returned [`FfGeometryView`] borrows the cached frame; the
//! caller must not free it and must treat it as valid only until the next
//! mutation or `ff_scene_build`.

use std::collections::BTreeSet;
use std::ptr;
use std::slice;

use fastform_api::{
    ActorId, BrushParams, CommonBrushParams, DocView, ErrorCode, GeometryBuf, Mat2x3, ObjId,
    ObjectRecord, Payload, PluginIdRef, Rect, ResourceId, StrokePayload, Vec2, Vertex,
    parent_world_for, rect_under, replay_stroke, world_transform_for,
};
use fastform_compose::brush_engine;
use fastform_core::Document;
use fastform_render::{
    FRAME_BATCHES, FRAME_INDICES, FRAME_ITEMS, FRAME_VERTICES, Frame, ItemInfo, ItemKind,
    ItemSource, Mesh, MeshBuilder, MeshCache, MeshKey, MeshSource, SceneFrame, StyleKey,
    build_scene,
};

use crate::stroke::{MAX_INDICES, MAX_VERTICES};
use crate::{DocHandle, FfDoc, FfObjId, FfStatus, with_doc_session_blocked};

/// One contiguous draw call in the C ABI (`design/46 §7.3`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfDrawBatch {
    /// The first index of the batch.
    pub index_start: u32,
    /// The number of indices in the batch.
    pub index_count: u32,
    /// The draw order.
    pub z: u32,
    /// The pipeline discriminator; `0` is `Solid`.
    pub pipeline: u32,
}

/// A borrowed view of prepared geometry (`design/46 §7.3`).
///
/// Every pointer borrows memory owned by the document or stroke handle. The
/// view is valid until the next mutation of that handle (or the next
/// `ff_scene_build` for the scene) and must never be freed by the caller.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FfGeometryView {
    /// The vertex array.
    pub vertices: *const Vertex,
    /// The number of vertices.
    pub vertex_count: usize,
    /// The index array.
    pub indices: *const u32,
    /// The number of indices.
    pub index_count: usize,
    /// The draw batches.
    pub batches: *const FfDrawBatch,
    /// The number of draw batches.
    pub batch_count: usize,
    /// The axis-aligned bounds as `[x, y, w, h]`.
    pub bounds_xywh: [f32; 4],
}

/// One per-object item of a v2 scene (`design/48 §1.8`, `design/49 §6`), 64
/// bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfSceneItem {
    /// The object the item belongs to.
    pub object_id: FfObjId,
    /// `0 drawn | 1 skipped_missing_brush | 2 placeholder | 3 unavailable`.
    pub kind: u32,
    /// The shader pipeline discriminator; `0` is `Solid`.
    pub pipeline: u32,
    /// Index into the view's textures, or `UINT32_MAX` when untextured.
    pub texture_index: u32,
    /// The item's draw order within the frame.
    pub z: u32,
    /// The first vertex of the item's mesh in the frame.
    pub vertex_start: u32,
    /// The number of vertices the item contributed.
    pub vertex_count: u32,
    /// The first index of the item's mesh in the frame.
    pub index_start: u32,
    /// The number of indices the item contributed.
    pub index_count: u32,
    /// The item's world-space bounds as `[x, y, w, h]`.
    pub bounds_world: [f32; 4],
}

/// One texture reference of a v2 scene (`design/48 §1.8`, `design/49 §6`),
/// 108 bytes.
///
/// `width` and `height` are zero from the core: the core never decodes image
/// bytes; the host fills them in its own copy after `ImageIO` decoding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfResourceRef {
    /// The content address of the resource.
    pub id: [u8; 32],
    /// The UTF-8 media type; `media_type_len` is authoritative.
    pub media_type: [u8; 64],
    /// The valid byte length of `media_type`.
    pub media_type_len: u32,
    /// Image width; always `0` from the core.
    pub width: u32,
    /// Image height; always `0` from the core.
    pub height: u32,
}

/// A borrowed v2 scene view (`design/48 §1.8`, `design/49 §6`), 112 bytes.
///
/// Every pointer borrows memory owned by the document handle. The view is
/// valid until the next mutation of that handle or the next
/// `ff_scene_build_v2`/`ff_scene_build_selection`; the caller copies what it
/// needs and never frees the arrays.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FfSceneView {
    /// The vertex array.
    pub vertices: *const Vertex,
    /// The number of vertices.
    pub vertex_count: usize,
    /// The index array.
    pub indices: *const u32,
    /// The number of indices.
    pub index_count: usize,
    /// The draw batches.
    pub batches: *const FfDrawBatch,
    /// The number of draw batches.
    pub batch_count: usize,
    /// The per-object items.
    pub items: *const FfSceneItem,
    /// The number of per-object items.
    pub item_count: usize,
    /// The texture references.
    pub textures: *const FfResourceRef,
    /// The number of texture references.
    pub texture_count: usize,
    /// The axis-aligned bounds as `[x, y, w, h]`.
    pub bounds_xywh: [f32; 4],
    /// The document generation the frame was built for.
    pub generation: u64,
    /// `1` when the host must upload all items, else `0`.
    pub full_rebuild: u32,
}

/// One converted item frame plus its scratch metadata.
struct ItemFrame {
    /// The geometry, items and textures from [`build_scene`].
    scene: SceneFrame,
    /// The C-ABI batches of the current frame.
    batches: Vec<FfDrawBatch>,
    /// The C-ABI items of the current frame.
    items: Vec<FfSceneItem>,
    /// The C-ABI texture references of the current frame.
    textures: Vec<FfResourceRef>,
}

impl ItemFrame {
    /// Creates an empty frame with room for a default scene.
    fn new() -> Self {
        Self {
            scene: SceneFrame::with_capacity(
                FRAME_VERTICES,
                FRAME_INDICES,
                FRAME_BATCHES,
                FRAME_ITEMS,
                1_024,
            ),
            batches: Vec::with_capacity(FRAME_BATCHES),
            items: Vec::with_capacity(FRAME_ITEMS),
            textures: Vec::with_capacity(1_024),
        }
    }
}

/// The committed v2 frame cache.
struct CommittedV2 {
    /// The cached frame and its converted arrays.
    output: ItemFrame,
    /// The generation the frame was built for, or `None` after invalidation.
    generation: Option<u64>,
    /// The viewport the frame was built for, as raw bits.
    view: [u32; 4],
}

/// The per-document cache behind `ff_scene_build` and `ff_scene_build_v2`.
pub(crate) struct SceneCache {
    /// The reused frame the view borrows.
    frame: Frame,
    /// The prepared meshes, keyed by object.
    cache: MeshCache,
    /// The C-ABI batches of the current frame.
    batches: Vec<FfDrawBatch>,
    /// The generation the frame was built for, or `None` after invalidation.
    generation: Option<u64>,
    /// The viewport the frame was built for, as raw bits.
    view: [u32; 4],
    /// The committed v2 frame cache.
    committed: CommittedV2,
    /// The selection sub-frame cache.
    selection: ItemFrame,
}

impl SceneCache {
    /// Creates an empty cache with the standard frame capacities.
    pub(crate) fn new() -> Self {
        Self {
            frame: Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, FRAME_BATCHES),
            cache: MeshCache::new(64 * 1024 * 1024),
            batches: Vec::with_capacity(FRAME_BATCHES),
            generation: None,
            view: [0; 4],
            committed: CommittedV2 {
                output: ItemFrame::new(),
                generation: None,
                view: [0; 4],
            },
            selection: ItemFrame::new(),
        }
    }
}

/// Implements [`Debug`] without dumping the frame.
impl std::fmt::Debug for SceneCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SceneCache")
            .field("generation", &self.generation)
            .field("view", &self.view)
            .field("meshes", &self.cache.len())
            .finish_non_exhaustive()
    }
}

/// Builds or returns the cached frame for the viewport `view_xywh`.
///
/// The frame is rebuilt only when the document generation or the viewport
/// changed since the last call (or after [`ff_scene_invalidate`]). The
/// returned view borrows the document handle.
///
/// # Safety
///
/// `doc` must be a live handle, `view_xywh` must point to four readable
/// `float`s, and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_scene_build(
    doc: *mut FfDoc,
    view_xywh: *const f32,
    out: *mut FfGeometryView,
) -> FfStatus {
    with_doc_session_blocked(doc, |handle| {
        if view_xywh.is_null() || out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees four readable floats.
        let values = unsafe { std::slice::from_raw_parts(view_xywh, 4) };
        let view = Rect::new(values[0], values[1], values[2], values[3]);
        if !view.x.is_finite()
            || !view.y.is_finite()
            || !view.w.is_finite()
            || !view.h.is_finite()
            || view.w < 0.0
            || view.h < 0.0
        {
            return Err(ErrorCode::InvalidArgument);
        }
        let bits = [
            view.x.to_bits(),
            view.y.to_bits(),
            view.w.to_bits(),
            view.h.to_bits(),
        ];

        let DocHandle {
            document, scene, ..
        } = handle;
        let generation = document.generation();
        if scene.generation == Some(generation) && scene.view == bits {
            // SAFETY: `out` is writable by the contract above.
            unsafe {
                write_view(
                    &scene.frame.vertices,
                    &scene.frame.indices,
                    &scene.batches,
                    scene.frame.bounds,
                    out,
                );
            }
            return Ok(());
        }

        let visible = document.query(view);
        let mut vertices = vec![EMPTY_VERTEX; MAX_VERTICES];
        let mut indices = vec![0_u32; MAX_INDICES];
        for id in &visible {
            let Some(record) = document.object(*id) else {
                continue;
            };
            let Payload::Stroke(stroke) = &record.payload else {
                continue;
            };
            // `design/46 §2.3`: the mesh is keyed and baked by the world
            // transform, so a `DrawBatch` never carries a matrix.
            let transform = world_transform_for(document, *id);
            let key = mesh_key(transform, stroke);
            let _ = scene.cache.get_or_build(*id, key, |builder| {
                build_stroke_mesh(stroke, transform, builder, &mut vertices, &mut indices);
            });
        }

        let SceneCache {
            frame,
            cache,
            batches,
            generation: cached_generation,
            view: cached_view,
            ..
        } = scene;
        fastform_render::build(frame, &*document, &SceneMeshes(&*cache), &visible)
            .map_err(|_| ErrorCode::BufferFull)?;

        batches.clear();
        batches.extend(frame.batches.iter().map(|batch| FfDrawBatch {
            index_start: batch.index_start,
            index_count: batch.index_count,
            z: batch.z,
            pipeline: pipeline_code(batch.pipeline),
        }));
        *cached_generation = Some(generation);
        *cached_view = bits;
        // SAFETY: `out` is writable by the contract above.
        unsafe { write_view(&frame.vertices, &frame.indices, batches, frame.bounds, out) };
        Ok(())
    })
}

/// Drops the cached frame so the next [`ff_scene_build`] rebuilds it.
///
/// The mesh cache is kept: rebuilding still compares each [`MeshKey`], so an
/// unchanged object does not rerun the brush.
///
/// # Safety
///
/// `doc` must be a live handle or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_scene_invalidate(doc: *mut FfDoc) {
    // Void entry point: an active session is a no-op, not a status.
    let _ = crate::with_doc_session_blocked(doc, |handle| {
        handle.scene.generation = None;
        handle.scene.committed.generation = None;
        Ok(())
    });
}

/// Builds or returns the cached v2 scene frame for the viewport `view_xywh`.
///
/// The committed frame, its per-object items and its texture references are
/// rebuilt only when the document generation or the viewport changed since
/// the last call (or after [`ff_scene_invalidate`]). The returned view borrows
/// the document handle and is valid until the next mutation,
/// `ff_scene_build_v2` or [`ff_scene_build_selection`].
///
/// # Safety
///
/// `doc` must be a live handle, `view_xywh` must point to four readable
/// `float`s, and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_scene_build_v2(
    doc: *mut FfDoc,
    view_xywh: *const f32,
    out: *mut FfSceneView,
) -> FfStatus {
    with_doc_session_blocked(doc, |handle| {
        if view_xywh.is_null() || out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees four readable floats.
        let values = unsafe { slice::from_raw_parts(view_xywh, 4) };
        let view = Rect::new(values[0], values[1], values[2], values[3]);
        if !view.x.is_finite()
            || !view.y.is_finite()
            || !view.w.is_finite()
            || !view.h.is_finite()
            || view.w < 0.0
            || view.h < 0.0
        {
            return Err(ErrorCode::InvalidArgument);
        }
        let bits = [
            view.x.to_bits(),
            view.y.to_bits(),
            view.w.to_bits(),
            view.h.to_bits(),
        ];

        let DocHandle {
            document, scene, ..
        } = handle;
        let generation = document.generation();
        if scene.committed.generation == Some(generation) && scene.committed.view == bits {
            let output = &scene.committed.output;
            // SAFETY: `out` is writable by the contract above.
            unsafe { write_scene(output, generation, 0, out) };
            return Ok(());
        }

        let visible = document.query(view);
        let full_rebuild = u32::from(!visible.is_empty());
        let SceneCache {
            cache, committed, ..
        } = scene;
        rebuild_item_frame(&mut committed.output, document, cache, &visible)?;
        committed.generation = Some(generation);
        committed.view = bits;

        // SAFETY: `out` is writable by the contract above.
        unsafe { write_scene(&committed.output, generation, full_rebuild, out) };
        Ok(())
    })
}

/// Writes the object ids changed since `since_generation` into `out`.
///
/// `*full_rebuild` is `1` when the host must rebuild the whole frame (a
/// structural change, a journal gap or too many changed ids), else `0`.
/// `*count` receives the full changed count, including on `BufferFull`; when
/// `out` is null or `cap` is too small nothing is written.
///
/// # Safety
///
/// `doc` must be a live handle; `out` must be null or point to `cap`
/// writable ids; `count` and `full_rebuild` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_scene_dirty(
    doc: *mut FfDoc,
    since_generation: u64,
    out: *mut FfObjId,
    cap: usize,
    count: *mut usize,
    full_rebuild: *mut u32,
) -> FfStatus {
    with_doc_session_blocked(doc, |handle| {
        if count.is_null() || full_rebuild.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: both pointers are writable by the contract above.
        unsafe {
            *count = 0;
            *full_rebuild = 0;
        }
        let report = handle.document.dirty_since(since_generation);
        let needed = report.changed.len();
        // SAFETY: both pointers are writable by the contract above.
        unsafe {
            *count = needed;
            *full_rebuild = u32::from(report.full_rebuild);
        }
        if needed == 0 {
            return Ok(());
        }
        if out.is_null() || cap < needed {
            return Err(ErrorCode::BufferFull);
        }
        for (index, id) in report.changed.iter().enumerate() {
            // SAFETY: `out` has `cap >= needed` writable slots and `index` is
            // below that count.
            unsafe { out.add(index).write(FfObjId::from(*id)) };
        }
        Ok(())
    })
}

/// Builds the selection sub-frame for `ids` with their current world
/// transforms (`design/48 §1.8`).
///
/// Only selected live objects and the descendants of selected groups are
/// included; missing ids are skipped, never `NotFound`. The document is not
/// mutated: its generation and saved bytes stay identical. The returned view
/// is borrowed like [`ff_scene_build_v2`].
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids (or
/// be null when `count` is zero); `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_scene_build_selection(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    out: *mut FfSceneView,
) -> FfStatus {
    with_doc_session_blocked(doc, |handle| {
        if out.is_null() || (count > 0 && ids.is_null()) {
            return Err(ErrorCode::InvalidArgument);
        }
        let mut selected = BTreeSet::new();
        if count > 0 {
            // SAFETY: the caller guarantees `count` readable ids.
            let input = unsafe { slice::from_raw_parts(ids, count) };
            for &raw in input {
                if let Some(id) = object_id(raw) {
                    selected.insert(id);
                }
            }
        }
        let DocHandle {
            document, scene, ..
        } = handle;
        let generation = document.generation();
        let visible = selected_visible(document, &selected);
        let full_rebuild = u32::from(!visible.is_empty());
        let SceneCache {
            cache, selection, ..
        } = scene;
        rebuild_item_frame(selection, document, cache, &visible)?;
        // SAFETY: `out` is writable by the contract above.
        unsafe { write_scene(&*selection, generation, full_rebuild, out) };
        Ok(())
    })
}

/// Presentation class of one object for the v2 assembler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemClass {
    /// The item is drawn; the payload may carry a texture resource.
    Drawn,
    /// A stroke whose brush is not registered.
    SkippedMissingBrush,
    /// The host draws a generic placeholder.
    Placeholder,
    /// The payload is unavailable.
    Unavailable,
    /// A group has no item of its own.
    Group,
}

/// Classifies one record against the installed brushes and stored resources.
fn classify(document: &Document, record: &ObjectRecord) -> ItemClass {
    match &record.payload {
        Payload::Stroke(stroke) => {
            if brush_engine(PluginIdRef(stroke.brush.id.as_str())).is_some() {
                ItemClass::Drawn
            } else {
                ItemClass::SkippedMissingBrush
            }
        }
        Payload::Image(image) => {
            if document.resource_meta(image.resource).is_some() {
                ItemClass::Drawn
            } else {
                ItemClass::Placeholder
            }
        }
        Payload::Embedded(embedded) => {
            let has_poster = embedded
                .poster
                .is_some_and(|poster| document.resource_meta(poster).is_some());
            let has_resource = document.resource_meta(embedded.resource).is_some();
            if has_poster || has_resource {
                ItemClass::Drawn
            } else {
                ItemClass::Placeholder
            }
        }
        Payload::Plugin(_) => ItemClass::Placeholder,
        Payload::Unavailable(_) => ItemClass::Unavailable,
        Payload::Group(_) => ItemClass::Group,
    }
}

/// Returns the texture resource a drawn payload references, if any.
///
/// An embedded object prefers its persisted poster; without one it falls back
/// to its main resource.
fn item_texture(document: &Document, payload: &Payload) -> Option<ResourceId> {
    match payload {
        Payload::Image(image) if document.resource_meta(image.resource).is_some() => {
            Some(image.resource)
        }
        Payload::Embedded(embedded) => {
            if let Some(poster) = embedded.poster
                && document.resource_meta(poster).is_some()
            {
                Some(poster)
            } else if document.resource_meta(embedded.resource).is_some() {
                Some(embedded.resource)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The source of item descriptions for [`build_scene`].
struct SceneItems<'a> {
    /// The document being assembled.
    document: &'a Document,
}

impl ItemSource for SceneItems<'_> {
    fn item(&self, id: ObjId) -> Option<ItemInfo> {
        let record = self.document.object(id)?;
        let kind = match classify(self.document, record) {
            ItemClass::Group => return None,
            ItemClass::Drawn => ItemKind::Drawn,
            ItemClass::SkippedMissingBrush => ItemKind::SkippedMissingBrush,
            ItemClass::Placeholder => ItemKind::Placeholder,
            ItemClass::Unavailable => ItemKind::Unavailable,
        };
        let texture = if kind == ItemKind::Drawn {
            item_texture(self.document, &record.payload)
        } else {
            None
        };
        let parent_world = parent_world_for(self.document, id);
        let bounds_world = rect_under(parent_world, record.bounds);
        Some(ItemInfo {
            kind,
            texture,
            bounds_world,
        })
    }
}

/// Builds the meshes a v2 frame needs and fills `output`.
fn rebuild_item_frame(
    output: &mut ItemFrame,
    document: &Document,
    cache: &mut MeshCache,
    visible: &[ObjId],
) -> Result<(), ErrorCode> {
    let mut vertices = vec![EMPTY_VERTEX; MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    for id in visible {
        let Some(record) = document.object(*id) else {
            continue;
        };
        if classify(document, record) != ItemClass::Drawn {
            continue;
        }
        let Payload::Stroke(stroke) = &record.payload else {
            continue;
        };
        let transform = world_transform_for(document, *id);
        let key = mesh_key(transform, stroke);
        let _ = cache.get_or_build(*id, key, |builder| {
            build_stroke_mesh(stroke, transform, builder, &mut vertices, &mut indices);
        });
    }

    let source = SceneItems { document };
    let meshes = SceneMeshes(cache);
    build_scene(&mut output.scene, document, &meshes, &source, visible)
        .map_err(|_| ErrorCode::BufferFull)?;

    let ItemFrame {
        scene,
        batches,
        items,
        textures,
        ..
    } = output;
    batches.clear();
    batches.extend(scene.frame.batches.iter().map(|batch| FfDrawBatch {
        index_start: batch.index_start,
        index_count: batch.index_count,
        z: batch.z,
        pipeline: pipeline_code(batch.pipeline),
    }));
    items.clear();
    items.extend(scene.items.iter().map(|item| FfSceneItem {
        object_id: FfObjId::from(item.object_id),
        kind: item_kind_code(item.kind),
        pipeline: pipeline_code(item.pipeline),
        texture_index: item.texture_index.unwrap_or(u32::MAX),
        z: item.z,
        vertex_start: item.vertex_start,
        vertex_count: item.vertex_count,
        index_start: item.index_start,
        index_count: item.index_count,
        bounds_world: [
            item.bounds_world.x,
            item.bounds_world.y,
            item.bounds_world.w,
            item.bounds_world.h,
        ],
    }));
    textures.clear();
    for resource in &scene.textures {
        let mut texture = FfResourceRef {
            id: *resource.as_bytes(),
            media_type: [0; 64],
            media_type_len: 0,
            width: 0,
            height: 0,
        };
        if let Some(meta) = document.resource_meta(*resource) {
            copy_fixed_string(
                meta.media_type.as_str(),
                &mut texture.media_type,
                &mut texture.media_type_len,
            );
        }
        textures.push(texture);
    }
    Ok(())
}

/// Writes the v2 arrays of `output` into the caller's view, using null
/// pointers for empty arrays.
///
/// # Safety
///
/// `out` must be a valid writable pointer.
unsafe fn write_scene(
    output: &ItemFrame,
    generation: u64,
    full_rebuild: u32,
    out: *mut FfSceneView,
) {
    let frame = &output.scene.frame;
    let view = FfSceneView {
        vertices: slice_pointer(&frame.vertices),
        vertex_count: frame.vertices.len(),
        indices: slice_pointer(&frame.indices),
        index_count: frame.indices.len(),
        batches: slice_pointer(&output.batches),
        batch_count: output.batches.len(),
        items: slice_pointer(&output.items),
        item_count: output.items.len(),
        textures: slice_pointer(&output.textures),
        texture_count: output.textures.len(),
        bounds_xywh: [
            frame.bounds.x,
            frame.bounds.y,
            frame.bounds.w,
            frame.bounds.h,
        ],
        generation,
        full_rebuild,
    };
    // SAFETY: the caller guarantees `out` is writable.
    unsafe { ptr::write(out, view) };
}

/// Returns `slice`'s pointer, or null when it is empty.
fn slice_pointer<T>(values: &[T]) -> *const T {
    if values.is_empty() {
        ptr::null()
    } else {
        values.as_ptr()
    }
}

/// Maps a render item kind onto its C discriminator.
fn item_kind_code(kind: ItemKind) -> u32 {
    match kind {
        ItemKind::Drawn => 0,
        ItemKind::SkippedMissingBrush => 1,
        ItemKind::Placeholder => 2,
        ItemKind::Unavailable => 3,
    }
}

/// Copies at most `buffer.len()` bytes of `source` on a UTF-8 boundary.
///
/// The buffer is expected to be zeroed by the caller so trailing bytes stay
/// zero.
pub(crate) fn copy_fixed_string(source: &str, buffer: &mut [u8], length: &mut u32) {
    let mut end = source.len().min(buffer.len());
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    buffer[..end].copy_from_slice(&source.as_bytes()[..end]);
    *length = u32::try_from(end).unwrap_or(u32::MAX);
}

/// Converts a C object id; `None` covers non-canonical sentinel forms.
fn object_id(value: FfObjId) -> Option<ObjId> {
    if value.actor == 0 {
        match value.counter {
            0 => Some(ObjId::ROOT),
            1 => Some(ObjId::NONE),
            _ => None,
        }
    } else {
        let actor = ActorId::new(value.actor)?;
        ObjId::new(actor, value.counter)
    }
}

/// Returns the sorted ids of selected live objects and the descendants of
/// selected groups.
fn selected_visible(document: &Document, selected: &BTreeSet<ObjId>) -> Vec<ObjId> {
    fn walk(
        document: &dyn DocView,
        id: ObjId,
        inherited: bool,
        selected: &BTreeSet<ObjId>,
        out: &mut Vec<ObjId>,
    ) {
        let active = inherited || selected.contains(&id);
        if id != document.root() && active && document.object(id).is_some() {
            out.push(id);
        }
        for &child in document.children(id) {
            walk(document, child, active, selected, out);
        }
    }
    let mut out = Vec::new();
    walk(document, document.root(), false, selected, &mut out);
    out.sort_unstable();
    out
}

/// Writes `vertices`, `indices` and `batches` into the caller's view.
///
/// # Safety
///
/// `out` must be a valid writable pointer.
pub(crate) unsafe fn write_view(
    vertices: &[Vertex],
    indices: &[u32],
    batches: &[FfDrawBatch],
    bounds: Rect,
    out: *mut FfGeometryView,
) {
    let view = FfGeometryView {
        vertices: vertices.as_ptr(),
        vertex_count: vertices.len(),
        indices: indices.as_ptr(),
        index_count: indices.len(),
        batches: batches.as_ptr(),
        batch_count: batches.len(),
        bounds_xywh: [bounds.x, bounds.y, bounds.w, bounds.h],
    };
    // SAFETY: the caller guarantees `out` is writable.
    unsafe { ptr::write(out, view) };
}

/// Maps a render pipeline onto its C discriminator.
fn pipeline_code(pipeline: fastform_render::PipelineKind) -> u32 {
    match pipeline {
        fastform_render::PipelineKind::Solid => 0,
    }
}

/// The source of cached meshes for [`fastform_render::build`].
struct SceneMeshes<'a>(&'a MeshCache);

impl MeshSource for SceneMeshes<'_> {
    fn mesh(&self, id: ObjId) -> Option<&Mesh> {
        self.0.get(id)
    }
}

/// A zero vertex used to size the scratch geometry buffers.
const EMPTY_VERTEX: Vertex = Vertex {
    pos: [0.0; 2],
    width: 0.0,
    uv: [0.0; 2],
    color: 0,
};

/// The cache key of a stroke object, in document space (`design/46 §2.3`).
fn mesh_key(transform: Mat2x3, stroke: &StrokePayload) -> MeshKey {
    MeshKey {
        transform: transform.m.map(f32::to_bits),
        style: StyleKey {
            size_bits: stroke.style.size.to_bits(),
            color: stroke.style.color.0,
            opacity_bits: stroke.style.opacity.to_bits(),
        },
        sample_count: u32::try_from(stroke.samples.len()).unwrap_or(u32::MAX),
        extra_hash: fnv1a(&stroke.style.extra),
    }
}

/// Rebuilds one stroke mesh through the registered brush and bakes
/// `transform` into every emitted vertex position.
///
/// A brush failure leaves the builder empty: a broken stroke disappears from
/// the frame instead of poisoning it. The identity transform skips the bake so
/// its bytes stay exactly what the brush emitted.
fn build_stroke_mesh(
    stroke: &StrokePayload,
    transform: Mat2x3,
    builder: &mut MeshBuilder,
    vertices: &mut [Vertex],
    indices: &mut [u32],
) {
    let Some(engine) = brush_engine(PluginIdRef(stroke.brush.id.as_str())) else {
        return;
    };
    let params = BrushParams {
        common: CommonBrushParams {
            size: stroke.style.size,
            opacity: stroke.style.opacity,
            color: stroke.style.color.0,
            _reserved: 0,
        },
        extra: &stroke.style.extra,
    };
    let mut geometry = GeometryBuf::new(vertices, indices);
    if replay_stroke(engine, params, stroke.seed, &stroke.samples, &mut geometry).is_err() {
        return;
    }
    if transform != Mat2x3::IDENTITY {
        let used = geometry.used();
        for vertex in &mut geometry.vertices_mut()[..used] {
            let point = transform.transform_point(Vec2::new(vertex.pos[0], vertex.pos[1]));
            vertex.pos = [point.x, point.y];
        }
    }
    let _ = builder.append_geometry(&geometry);
}

/// FNV-1a of the opaque brush parameters.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use fastform_api::{
        ActorRecord, DecodedDocument, DocumentHeader, DocumentId, EmbeddedPayload, ImagePayload,
        MediaType, OrderKey, ResourceBytes, ResourceMeta, Sampling,
    };

    use super::*;

    fn test_actor() -> ActorId {
        ActorId::new(1).expect("valid actor")
    }

    fn test_id(counter: u64) -> ObjId {
        ObjId::new(test_actor(), counter).expect("valid id")
    }

    fn test_key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
    }

    fn test_header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([5; 16]),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: test_actor(),
                name: None,
                color: None,
                next_counter: 1_000,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        }
    }

    fn test_resource(media: &str, bytes: &[u8]) -> (ResourceMeta, ResourceBytes) {
        let id = ResourceId::new(*blake3::hash(bytes).as_bytes());
        let meta = ResourceMeta {
            id,
            media_type: MediaType::new(media).expect("valid media type"),
            size: u64::try_from(bytes.len()).expect("fits"),
            unknown: Vec::new(),
        };
        (
            meta,
            ResourceBytes {
                id,
                bytes: bytes.to_vec(),
            },
        )
    }

    fn test_object(counter: u64, pos: &str, payload: Payload) -> ObjectRecord {
        ObjectRecord {
            id: test_id(counter),
            parent: ObjId::ROOT,
            pos: test_key(pos),
            at: fastform_api::ObjStamp {
                lamport: 0,
                actor: test_actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
            payload,
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    struct OwnedDoc(*mut FfDoc);

    impl OwnedDoc {
        fn open(objects: Vec<ObjectRecord>, resources: Vec<(ResourceMeta, ResourceBytes)>) -> Self {
            let (metas, blobs): (Vec<_>, Vec<_>) = resources.into_iter().unzip();
            let decoded = DecodedDocument {
                header: test_header(),
                objects,
                tombstones: Vec::new(),
                resources: metas,
                unknown: Vec::new(),
            };
            let document = Document::from_decoded(decoded, blobs).expect("document opens");
            Self(crate::allocate_doc_handle(document))
        }
    }

    impl Drop for OwnedDoc {
        fn drop(&mut self) {
            // SAFETY: the fixture owns the handle and frees it once.
            unsafe { crate::ff_doc_free(self.0) };
        }
    }

    fn build_scene(doc: &OwnedDoc) -> (Vec<FfSceneItem>, Vec<FfResourceRef>) {
        let viewport = [0.0_f32, 0.0, 1_000.0, 1_000.0];
        let mut view: FfSceneView = unsafe { std::mem::zeroed() };
        // SAFETY: the document is live and the viewport/out are valid.
        assert_eq!(
            unsafe { crate::ff_scene_build_v2(doc.0, viewport.as_ptr(), &raw mut view) },
            ErrorCode::Ok as FfStatus
        );
        let items = if view.item_count == 0 {
            Vec::new()
        } else {
            // SAFETY: the view borrows `item_count` items from the document.
            unsafe { slice::from_raw_parts(view.items, view.item_count) }.to_vec()
        };
        let textures = if view.texture_count == 0 {
            Vec::new()
        } else {
            // SAFETY: the view borrows `texture_count` refs from the document.
            unsafe { slice::from_raw_parts(view.textures, view.texture_count) }.to_vec()
        };
        (items, textures)
    }

    fn embedded_payload(resource: ResourceId, poster: Option<ResourceId>) -> Payload {
        Payload::Embedded(EmbeddedPayload {
            media_type: MediaType::new("image/png").expect("valid media type"),
            provider: None,
            resource,
            natural: [10, 10],
            poster,
            settings: Vec::new(),
            unknown: Vec::new(),
        })
    }

    #[test]
    fn embedded_without_poster_renders_placeholder_not_texture() {
        let (main_meta, main_blob) = test_resource("image/png", b"main-png-bytes");
        let (poster_meta, poster_blob) = test_resource("image/png", b"poster-png-bytes");
        let main_id = main_meta.id;
        let poster_id = poster_meta.id;
        let objects = vec![
            test_object(2, "A", embedded_payload(main_id, None)),
            test_object(3, "B", embedded_payload(main_id, Some(poster_id))),
        ];
        let doc = OwnedDoc::open(
            objects,
            vec![(main_meta, main_blob), (poster_meta, poster_blob)],
        );
        let (items, textures) = build_scene(&doc);
        assert_eq!(items.len(), 2);

        let without_poster = items
            .iter()
            .find(|item| item.object_id == FfObjId::from(test_id(2)))
            .expect("embedded without poster has an item");
        assert_eq!(without_poster.kind, 2, "placeholder, not a texture");
        assert_eq!(without_poster.texture_index, u32::MAX);
        assert_eq!(without_poster.vertex_count, 0);
        assert_eq!(without_poster.index_count, 0);

        let with_poster = items
            .iter()
            .find(|item| item.object_id == FfObjId::from(test_id(3)))
            .expect("embedded with poster has an item");
        assert_eq!(with_poster.kind, 0, "drawn");
        assert_eq!(with_poster.texture_index, 0);

        assert_eq!(textures.len(), 1);
        assert_eq!(textures[0].id, *poster_id.as_bytes());
        assert_ne!(
            textures[0].id,
            *main_id.as_bytes(),
            "the main resource must not be used as a fallback texture"
        );
    }

    #[test]
    fn scene_textures_only_for_referenced_resources() {
        let (image_meta, image_blob) = test_resource("image/png", b"image-a");
        let (poster_meta, poster_blob) = test_resource("image/webp", b"poster-b");
        let (main_meta, main_blob) = test_resource("application/pdf", b"main-c");
        let (unused_main_meta, unused_main_blob) = test_resource("image/png", b"main-d");
        let (orphan_meta, orphan_blob) = test_resource("image/png", b"orphan-e");
        let image_id = image_meta.id;
        let poster_id = poster_meta.id;
        let main_id = main_meta.id;
        let unused_main_id = unused_main_meta.id;
        let orphan_id = orphan_meta.id;
        let objects = vec![
            test_object(
                2,
                "A",
                Payload::Image(ImagePayload {
                    resource: image_id,
                    natural: [10, 10],
                    sampling: Sampling::Linear,
                    unknown: Vec::new(),
                }),
            ),
            test_object(3, "B", embedded_payload(main_id, Some(poster_id))),
            test_object(4, "C", embedded_payload(unused_main_id, None)),
        ];
        let doc = OwnedDoc::open(
            objects,
            vec![
                (image_meta, image_blob),
                (poster_meta, poster_blob),
                (main_meta, main_blob),
                (unused_main_meta, unused_main_blob),
                (orphan_meta, orphan_blob),
            ],
        );
        let (items, textures) = build_scene(&doc);
        assert_eq!(items.len(), 3);
        let image = items
            .iter()
            .find(|item| item.object_id == FfObjId::from(test_id(2)))
            .expect("image item");
        assert_eq!(image.texture_index, 0);
        let with_poster = items
            .iter()
            .find(|item| item.object_id == FfObjId::from(test_id(3)))
            .expect("embedded item");
        assert_eq!(with_poster.kind, 0);
        let without_poster = items
            .iter()
            .find(|item| item.object_id == FfObjId::from(test_id(4)))
            .expect("embedded without poster item");
        assert_eq!(without_poster.kind, 2);

        let mut texture_ids: Vec<[u8; 32]> = textures.iter().map(|texture| texture.id).collect();
        texture_ids.sort_unstable();
        let mut expected = vec![*image_id.as_bytes(), *poster_id.as_bytes()];
        expected.sort_unstable();
        assert_eq!(texture_ids, expected);
        assert!(
            textures
                .iter()
                .all(|texture| texture.id != *orphan_id.as_bytes())
        );

        // The orphan resource stays available through meta/read.
        let mut meta: crate::FfResourceMeta = unsafe { std::mem::zeroed() };
        // SAFETY: the document, id and out are valid.
        assert_eq!(
            unsafe { crate::ff_resource_meta(doc.0, orphan_id.as_bytes().as_ptr(), &raw mut meta) },
            ErrorCode::Ok as FfStatus
        );
        assert_eq!(
            &meta.media_type[..meta.media_type_len as usize],
            b"image/png"
        );
        assert_eq!(meta.size, 8);
        let mut buffer = [0_u8; 16];
        let mut written = 0_usize;
        // SAFETY: the document, id, buffer and output are valid.
        assert_eq!(
            unsafe {
                crate::ff_resource_read(
                    doc.0,
                    orphan_id.as_bytes().as_ptr(),
                    0,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            },
            ErrorCode::Ok as FfStatus
        );
        assert_eq!(&buffer[..written], b"orphan-e");
    }

    #[test]
    fn fnv1a_is_stable() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn an_empty_cache_reports_no_meshes() {
        let cache = SceneCache::new();
        assert_eq!(cache.cache.len(), 0);
        assert_eq!(cache.generation, None);
    }

    #[test]
    fn invalidating_an_invalid_handle_is_safe() {
        // SAFETY: null is explicitly allowed.
        unsafe { ff_scene_invalidate(ptr::null_mut()) };
    }
}
