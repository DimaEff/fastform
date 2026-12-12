//! Scene assembly and the borrowed geometry view (`design/46 §4`, §7.3).
//!
//! `ff_scene_build` turns the document into one frame of draw batches. Meshes
//! are rebuilt through the brush only when their [`MeshKey`] changed, and the
//! frame itself is reused until the document generation or the viewport
//! changes. The returned [`FfGeometryView`] borrows the cached frame; the
//! caller must not free it and must treat it as valid only until the next
//! mutation or `ff_scene_build`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use fastform_api::{
    BrushParams, CommonBrushParams, DocView, ErrorCode, GeometryBuf, Mat2x3, ObjId, Payload,
    PluginIdRef, Rect, StrokePayload, Vec2, Vertex,
};
use fastform_compose::brush_engine;
use fastform_render::{
    FRAME_BATCHES, FRAME_INDICES, FRAME_VERTICES, Frame, Mesh, MeshBuilder, MeshCache, MeshKey,
    MeshSource, StyleKey,
};

use crate::stroke::{MAX_INDICES, MAX_VERTICES};
use crate::{DocHandle, FfDoc, FfStatus, with_doc};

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

/// The per-document cache behind `ff_scene_build`.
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
    with_doc(doc, true, |handle| {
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
            let transform = world_transform(document, *id);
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
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `doc` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { crate::handle_mut(doc) }) else {
            return;
        };
        handle.scene.generation = None;
    }));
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

/// Composes the transform from `id`'s object space to document space.
///
/// Every record stores the transform to its parent, so the world transform is
/// the parent chain composed from the root down (`design/46 §2.3`). `ROOT`
/// carries no record and contributes nothing.
fn world_transform(document: &dyn DocView, id: ObjId) -> Mat2x3 {
    let mut chain = Vec::new();
    let mut current = id;
    while current != document.root() {
        let Some(record) = document.object(current) else {
            break;
        };
        chain.push(record.transform);
        match document.parent(current) {
            Some(parent) => current = parent,
            None => break,
        }
    }
    let mut world = Mat2x3::IDENTITY;
    for transform in chain.iter().rev() {
        world = world.compose(*transform);
    }
    world
}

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
    let Ok(mut brush) = engine.create(&params, stroke.seed) else {
        return;
    };
    let chunk = usize::try_from(engine.cost_hint().max_samples_per_call)
        .unwrap_or(usize::MAX)
        .max(1);
    let mut geometry = GeometryBuf::new(vertices, indices);
    for batch in stroke.samples.chunks(chunk) {
        if brush.push(batch, &mut geometry).is_err() {
            return;
        }
    }
    if brush.push(&[], &mut geometry).is_err() {
        return;
    }
    if brush.finish().is_err() {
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
    use super::*;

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
