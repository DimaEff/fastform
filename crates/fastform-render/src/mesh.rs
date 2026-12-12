//! Meshes: bounded copies of brush geometry with transforms already baked.
//!
//! A [`MeshBuilder`] owns the storage a mesh is built into. Appending never
//! grows it: when the host shows up with more geometry than fits, the builder
//! keeps the prefix it has already copied and reports [`MeshFull`]. That is
//! the difference between a slow frame and a panic in the middle of a stroke.

use fastform_api::{GeometryBuf, Vertex};
use fastform_math::{Rect, max, min};

/// The geometry of one drawable object, in document space.
///
/// Vertices are already transformed: the cache key includes the object
/// transform, so a batch carries no matrix and neighbouring batches merge.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    /// The vertices in the order the brush emitted them.
    pub vertices: Vec<Vertex>,
    /// Triangle indices into `vertices`, relative to this mesh.
    pub indices: Vec<u32>,
    /// The axis-aligned bounds of `vertices`.
    pub bounds: Rect,
}

/// The geometry buffer is full.
///
/// The builder stops writing and keeps everything it copied before the
/// overflow; the caller decides whether to drop the stroke or retry larger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshFull;

/// Bounded storage for one mesh.
///
/// The builder is created once with the largest stroke it must hold and is
/// reused via [`MeshBuilder::clear`]; [`MeshBuilder::append_geometry`] never
/// allocates.
#[derive(Debug)]
pub struct MeshBuilder {
    mesh: Mesh,
}

impl MeshBuilder {
    /// Creates a builder that holds at most `vertices` and `indices`.
    #[must_use]
    pub fn with_capacity(vertices: usize, indices: usize) -> Self {
        Self {
            mesh: Mesh {
                vertices: Vec::with_capacity(vertices),
                indices: Vec::with_capacity(indices),
                bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            },
        }
    }

    /// Empties the builder while keeping its storage.
    pub fn clear(&mut self) {
        self.mesh.vertices.clear();
        self.mesh.indices.clear();
        self.mesh.bounds = Rect::new(0.0, 0.0, 0.0, 0.0);
    }

    /// Copies the written prefix of `geometry`, offsetting its indices.
    ///
    /// Indices are shifted by the number of vertices already in the mesh, so
    /// several strokes can share one mesh. On overflow the prefix that still
    /// fits is kept, indices are offset only for vertices that were copied,
    /// and [`MeshFull`] is returned.
    ///
    /// # Errors
    ///
    /// Returns [`MeshFull`] when the vertex or index capacity is exhausted or
    /// when an index cannot be represented after the shift.
    pub fn append_geometry(&mut self, geometry: &GeometryBuf<'_>) -> Result<(), MeshFull> {
        let base = u32::try_from(self.mesh.vertices.len()).map_err(|_| MeshFull)?;

        let vertex_room = self.mesh.vertices.capacity() - self.mesh.vertices.len();
        let vertex_prefix = geometry.vertices().len().min(vertex_room);
        for &vertex in &geometry.vertices()[..vertex_prefix] {
            self.push_vertex(vertex);
        }
        if vertex_prefix < geometry.vertices().len() {
            return Err(MeshFull);
        }

        let index_room = self.mesh.indices.capacity() - self.mesh.indices.len();
        let index_prefix = geometry.indices().len().min(index_room);
        for &index in &geometry.indices()[..index_prefix] {
            let Some(shifted) = index.checked_add(base) else {
                return Err(MeshFull);
            };
            self.mesh.indices.push(shifted);
        }
        if index_prefix < geometry.indices().len() {
            return Err(MeshFull);
        }
        Ok(())
    }

    /// Returns the mesh built so far.
    #[must_use]
    pub const fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    /// Releases unused capacity and returns the mesh.
    #[must_use]
    pub(crate) fn into_mesh(mut self) -> Mesh {
        self.mesh.vertices.shrink_to_fit();
        self.mesh.indices.shrink_to_fit();
        self.mesh
    }

    /// Appends one vertex and widens the bounds.
    fn push_vertex(&mut self, vertex: Vertex) {
        if self.mesh.vertices.is_empty() {
            self.mesh.bounds = Rect::new(vertex.pos[0], vertex.pos[1], 0.0, 0.0);
        } else {
            let bounds = self.mesh.bounds;
            let left = min(bounds.x, vertex.pos[0]);
            let top = min(bounds.y, vertex.pos[1]);
            let right = max(bounds.x + bounds.w, vertex.pos[0]);
            let bottom = max(bounds.y + bounds.h, vertex.pos[1]);
            self.mesh.bounds = Rect::new(left, top, right - left, bottom - top);
        }
        self.mesh.vertices.push(vertex);
    }
}
