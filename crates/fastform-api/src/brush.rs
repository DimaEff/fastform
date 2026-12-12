//! The brush boundary: host-owned geometry, plugin-owned stroke state.
//!
//! A brush receives samples in batches, writes vertices into a host-owned
//! [`GeometryBuf`] and never reads a clock or allocates inside `push`. The
//! document stores samples, so the derived geometry can be recomputed by a
//! `restyle` without changing the document.

use alloc::boxed::Box;

use fastform_math::Rect;

use crate::geometry::{Sample, Vertex};
use crate::version::PluginIdRef;

/// The common appearance parameters passed to a brush.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CommonBrushParams {
    /// Stroke width in document units.
    pub size: f32,
    /// Opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// `RGBA8` color.
    pub color: u32,
    /// Reserved; must be zero.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "`design/45 §6` fixes the field name as `_reserved`"
    )]
    pub _reserved: u32,
}

/// The parameters of one brush instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushParams<'a> {
    /// The parameters every brush understands.
    pub common: CommonBrushParams,
    /// Brush-specific `CBOR`, opaque to the core.
    pub extra: &'a [u8],
}

/// Static information about a brush.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushInfo<'a> {
    /// The display name.
    pub name: &'a str,
    /// A 128×128 `PNG` icon.
    pub icon: &'a [u8],
    /// The `JSON Schema` of the `extra` parameters.
    pub params_schema: &'a str,
}

/// The metadata produced when a stroke finishes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushResult {
    /// The stroke bounds.
    pub bounds: Rect,
    /// The number of accepted samples.
    pub sample_count: u32,
    /// The number of produced vertices.
    pub vertex_count: u32,
}

/// The cost of a brush, used to decide whether a batch is safe to run.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CostHint {
    /// Approximate nanoseconds per sample.
    pub ns_per_sample: u32,
    /// The largest batch the brush accepts in one `push`.
    pub max_samples_per_call: u32,
    /// Whether `restyle` is cheap enough to run interactively.
    pub restyle_is_cheap: bool,
    /// Whether `push` allocates; allocation in the hot path is a red flag.
    pub allocates_in_push: bool,
}

/// Counters for one `push` call.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameStats {
    /// The number of vertices appended by this call.
    pub vertices_appended: u32,
    /// Host-measured CPU time in microseconds; the plugin writes zero.
    pub cpu_micros: u32,
}

/// A host-owned vertex and index buffer with bounded writes.
#[derive(Debug)]
pub struct GeometryBuf<'a> {
    vertices: &'a mut [Vertex],
    vertex_count: usize,
    indices: &'a mut [u32],
    index_count: usize,
}

impl<'a> GeometryBuf<'a> {
    /// Wraps host-owned storage.
    #[must_use]
    pub const fn new(vertices: &'a mut [Vertex], indices: &'a mut [u32]) -> Self {
        Self {
            vertices,
            vertex_count: 0,
            indices,
            index_count: 0,
        }
    }

    /// Appends one vertex.
    ///
    /// # Errors
    ///
    /// Returns [`BufferFull`] when the vertex buffer has no room left.
    pub fn push_vertex(&mut self, vertex: Vertex) -> Result<(), BufferFull> {
        let slot = self.vertices.get_mut(self.vertex_count).ok_or(BufferFull)?;
        *slot = vertex;
        self.vertex_count += 1;
        Ok(())
    }

    /// Appends one index.
    ///
    /// # Errors
    ///
    /// Returns [`BufferFull`] when the index buffer has no room left.
    pub fn push_index(&mut self, index: u32) -> Result<(), BufferFull> {
        let slot = self.indices.get_mut(self.index_count).ok_or(BufferFull)?;
        *slot = index;
        self.index_count += 1;
        Ok(())
    }

    /// Resets both written prefixes without releasing the storage.
    ///
    /// The host reuses one buffer across strokes: `clear` makes it look empty
    /// again while keeping the capacity the brush was given.
    pub fn clear(&mut self) {
        self.vertex_count = 0;
        self.index_count = 0;
    }

    /// Returns the vertices appended so far.
    #[must_use]
    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices[..self.vertex_count]
    }

    /// Returns the indices appended so far.
    #[must_use]
    pub fn indices(&self) -> &[u32] {
        &self.indices[..self.index_count]
    }

    /// Returns the whole vertex buffer for in-place updates.
    #[must_use]
    pub fn vertices_mut(&mut self) -> &mut [Vertex] {
        &mut self.vertices[..]
    }

    /// Returns the vertex capacity.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.vertices.len()
    }

    /// Returns the number of appended vertices.
    #[must_use]
    pub const fn used(&self) -> usize {
        self.vertex_count
    }
}

/// The host-owned vertex or index buffer is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferFull;

/// A brush as the host sees it: metadata plus a stroke factory.
pub trait BrushEngine: Send + Sync + 'static {
    /// Returns the plugin id.
    #[must_use]
    fn id(&self) -> PluginIdRef<'_>;

    /// Returns the static brush information.
    #[must_use]
    fn info(&self) -> BrushInfo<'_>;

    /// Returns the brush cost hint.
    #[must_use]
    fn cost_hint(&self) -> CostHint;

    /// Creates a stroke instance.
    ///
    /// # Errors
    ///
    /// Returns [`BrushError`] when the parameters are invalid or the brush
    /// cannot start.
    fn create(
        &self,
        params: &BrushParams<'_>,
        seed: u64,
    ) -> Result<Box<dyn BrushStroke>, BrushError>;
}

/// One live stroke.
pub trait BrushStroke: Send {
    /// Appends the geometry for a batch of samples.
    ///
    /// # Errors
    ///
    /// Returns [`BrushError::BufferFull`] when `out` has no room,
    /// [`BrushError::LimitExceeded`] when a stroke limit is exceeded and
    /// [`BrushError::BadParams`] for invalid parameters.
    fn push(
        &mut self,
        samples: &[Sample],
        out: &mut GeometryBuf<'_>,
    ) -> Result<FrameStats, BrushError>;

    /// Recomputes the geometry with the current parameters.
    ///
    /// # Errors
    ///
    /// Returns [`BrushError::BufferFull`] when `out` has no room and
    /// [`BrushError::BadParams`] for invalid parameters.
    fn restyle(&mut self, out: &mut GeometryBuf<'_>) -> Result<(), BrushError>;

    /// Finishes the stroke and returns its metadata.
    ///
    /// The host must call `push(&[])` as a flush before `finish`; the last
    /// geometry is written into the buffer of the last `push`.
    ///
    /// # Errors
    ///
    /// Returns [`BrushError::Internal`] when the host skipped the final flush
    /// and [`BrushError::BadParams`] for an invalid stroke.
    fn finish(self: Box<Self>) -> Result<BrushResult, BrushError>;

    /// Abandons the stroke without producing metadata.
    fn abort(&mut self);
}

/// Why a brush operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushError {
    /// The brush does not support the requested operation.
    Unsupported,
    /// The host buffer is full; the value is the missing vertex count.
    BufferFull(u32),
    /// A stroke or brush limit is exceeded; the message names the limit, for
    /// example `stroke_samples` or `stroke_length`.
    LimitExceeded { limit: &'static str },
    /// A parameter is invalid; the message names it.
    BadParams(&'static str),
    /// An internal brush invariant failed; the value is a brush-defined code.
    Internal(u32),
}
