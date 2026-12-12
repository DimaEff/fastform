//! Frame assembly: tree traversal, draw batches and deterministic z-order.
//!
//! The caller passes the sorted candidate list a spatial query produced.
//! `build` walks the document tree from its root depth-first and includes an
//! object only when it is present in that list, so draw order always comes
//! from `children` (that is, `(pos, actor, counter)`) and never from the
//! query order. Adjacent objects with the same pipeline and texture share one
//! [`DrawBatch`].

use fastform_api::{DocView, ObjId, ResourceId, Vertex};
use fastform_math::{Rect, max, min};

use crate::mesh::Mesh;

/// Vertex capacity of a default frame.
pub const FRAME_VERTICES: usize = 262_144;
/// Index capacity of a default frame.
pub const FRAME_INDICES: usize = 393_216;
/// Batch capacity of a default frame.
pub const FRAME_BATCHES: usize = 4_096;

/// The shader pipeline a batch is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineKind {
    /// Untextured, vertex-coloured triangles.
    Solid,
}

/// One contiguous draw call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawBatch {
    /// The pipeline state.
    pub pipeline: PipelineKind,
    /// The texture bound for the batch; `None` in M2.
    pub texture: Option<ResourceId>,
    /// The first vertex of the batch.
    pub vertex_start: u32,
    /// The number of vertices in the batch.
    pub vertex_count: u32,
    /// The first index of the batch.
    pub index_start: u32,
    /// The number of indices in the batch.
    pub index_count: u32,
    /// The draw order; batches are sorted by it and drawn in that order.
    pub z: u32,
}

/// One frame's worth of geometry and batches.
///
/// The host allocates a frame once and reuses it: [`build`] clears it and
/// fills it without allocating while the capacity lasts.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// All vertices of the frame, grouped by batch.
    pub vertices: Vec<Vertex>,
    /// All indices of the frame, grouped by batch and relative to `vertices`.
    pub indices: Vec<u32>,
    /// The batches in draw order.
    pub batches: Vec<DrawBatch>,
    /// The axis-aligned bounds of every frame vertex.
    pub bounds: Rect,
}

/// The frame buffer is full.
///
/// The frame holds whatever was appended before the overflow; the caller
/// decides whether to drop the frame or grow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameFull;

impl Frame {
    /// Creates a frame with room for `vertices`, `indices` and `batches`.
    #[must_use]
    pub fn with_capacity(vertices: usize, indices: usize, batches: usize) -> Self {
        Self {
            vertices: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(indices),
            batches: Vec::with_capacity(batches),
            bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    /// Empties the frame while keeping its storage.
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.batches.clear();
        self.bounds = Rect::new(0.0, 0.0, 0.0, 0.0);
    }

    /// Appends one vertex and widens the frame bounds.
    fn push_vertex(&mut self, vertex: Vertex) {
        if self.vertices.is_empty() {
            self.bounds = Rect::new(vertex.pos[0], vertex.pos[1], 0.0, 0.0);
        } else {
            let bounds = self.bounds;
            let left = min(bounds.x, vertex.pos[0]);
            let top = min(bounds.y, vertex.pos[1]);
            let right = max(bounds.x + bounds.w, vertex.pos[0]);
            let bottom = max(bounds.y + bounds.h, vertex.pos[1]);
            self.bounds = Rect::new(left, top, right - left, bottom - top);
        }
        self.vertices.push(vertex);
    }
}

/// A source of prepared meshes, one per object.
///
/// `render` does not know about brushes: the host builds meshes through the
/// plugin and stores them in its cache, which implements this trait.
pub trait MeshSource {
    /// Returns the mesh of `id`, or `None` when the object is not drawable.
    fn mesh(&self, id: ObjId) -> Option<&Mesh>;
}

/// Fills `frame` with the visible objects of `doc`, in tree order.
///
/// `visible` is the sorted list a spatial query returned; it is treated as a
/// membership test only. An object is drawn when it is in `visible`, whether
/// or not its parent is: a group outside the viewport must not hide a child
/// inside it.
///
/// # Errors
///
/// Returns [`FrameFull`] when the frame's vertex, index or batch capacity is
/// exhausted. The frame then holds the prefix that fit.
pub fn build(
    frame: &mut Frame,
    doc: &dyn DocView,
    meshes: &dyn MeshSource,
    visible: &[ObjId],
) -> Result<(), FrameFull> {
    frame.clear();
    let mut z = 0_u32;
    visit(frame, doc, meshes, visible, doc.root(), &mut z)
}

/// Depth-first traversal from `id`; the parent is appended before its children.
fn visit(
    frame: &mut Frame,
    doc: &dyn DocView,
    meshes: &dyn MeshSource,
    visible: &[ObjId],
    id: ObjId,
    z: &mut u32,
) -> Result<(), FrameFull> {
    if id != doc.root()
        && visible.binary_search(&id).is_ok()
        && let Some(mesh) = meshes.mesh(id)
    {
        append_mesh(frame, mesh, *z)?;
        *z = z.checked_add(1).ok_or(FrameFull)?;
    }
    for &child in doc.children(id) {
        visit(frame, doc, meshes, visible, child, z)?;
    }
    Ok(())
}

/// Appends one mesh and merges it into the last batch when the state matches.
fn append_mesh(frame: &mut Frame, mesh: &Mesh, z: u32) -> Result<(), FrameFull> {
    if mesh.vertices.is_empty() {
        return Ok(());
    }

    let vertex_count = u32::try_from(mesh.vertices.len()).map_err(|_| FrameFull)?;
    let index_count = u32::try_from(mesh.indices.len()).map_err(|_| FrameFull)?;
    if frame.vertices.len() + mesh.vertices.len() > frame.vertices.capacity()
        || frame.indices.len() + mesh.indices.len() > frame.indices.capacity()
    {
        return Err(FrameFull);
    }
    let base = u32::try_from(frame.vertices.len()).map_err(|_| FrameFull)?;
    if mesh
        .indices
        .iter()
        .any(|&index| index.checked_add(base).is_none())
    {
        return Err(FrameFull);
    }

    // M2 has a single pipeline and no textures; the comparison is written
    // out so a second pipeline only has to change this pair.
    let pipeline = PipelineKind::Solid;
    let texture: Option<ResourceId> = None;
    match frame.batches.last_mut() {
        Some(batch) if batch.pipeline == pipeline && batch.texture == texture => {
            batch.vertex_count = batch
                .vertex_count
                .checked_add(vertex_count)
                .ok_or(FrameFull)?;
            batch.index_count = batch
                .index_count
                .checked_add(index_count)
                .ok_or(FrameFull)?;
        }
        _ => {
            if frame.batches.len() >= frame.batches.capacity() {
                return Err(FrameFull);
            }
            frame.batches.push(DrawBatch {
                pipeline,
                texture,
                vertex_start: base,
                vertex_count,
                index_start: u32::try_from(frame.indices.len()).map_err(|_| FrameFull)?,
                index_count,
                z,
            });
        }
    }

    for &vertex in &mesh.vertices {
        frame.push_vertex(vertex);
    }
    for &index in &mesh.indices {
        frame.indices.push(index + base);
    }
    Ok(())
}
