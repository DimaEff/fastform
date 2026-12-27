//! The brush boundary: host-owned geometry, plugin-owned stroke state.
//!
//! A brush receives samples in batches, writes vertices into a host-owned
//! [`GeometryBuf`] and never reads a clock or allocates inside `push`. The
//! document stores samples, so the derived geometry can be recomputed by a
//! `restyle` without changing the document.

use alloc::boxed::Box;

use fastform_math::Rect;

use crate::geometry::{Sample, Vertex};
use crate::version::{PluginIdRef, PluginRef};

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

/// Resolves whether a stroke's brush is available to the core.
///
/// The core depends only on `api`/`math`, so it cannot read the brush
/// registry. Hosts pass a resolver (`RegistryBrushResolver` in `compose`, or
/// a closure in tests) where a tool or restyle needs it.
pub trait BrushResolver {
    /// True iff `brush` matches a registered brush id and exact version.
    fn resolves(&self, brush: &PluginRef) -> bool;
}

impl<F: Fn(&PluginRef) -> bool> BrushResolver for F {
    fn resolves(&self, brush: &PluginRef) -> bool {
        self(brush)
    }
}

/// The batch size for one brush `push`: `max_samples_per_call.max(1)`.
///
/// There is no separate `480` fallback: `0` yields one sample per call, while
/// the pencil advertises `480` itself.
#[must_use]
pub fn replay_chunk_size(cost_hint: CostHint) -> usize {
    usize::try_from(cost_hint.max_samples_per_call)
        .unwrap_or(usize::MAX)
        .max(1)
}

/// Replays a stroke through `engine`: create, chunked pushes, flush, finish.
///
/// The chunks follow [`replay_chunk_size`], the final `push(&[])` is the
/// flush, and any push error aborts the stroke and is returned unchanged
/// (including [`BrushError::BufferFull`] for a host retry).
///
/// # Errors
///
/// Returns the brush's create, push, flush or finish error.
pub fn replay_stroke(
    engine: &dyn BrushEngine,
    params: BrushParams<'_>,
    seed: u64,
    samples: &[Sample],
    vertices: &mut GeometryBuf<'_>,
) -> Result<BrushResult, BrushError> {
    let mut stroke = engine.create(&params, seed)?;
    let chunk = replay_chunk_size(engine.cost_hint());
    for batch in samples.chunks(chunk) {
        if let Err(error) = stroke.push(batch, vertices) {
            stroke.abort();
            return Err(error);
        }
    }
    if let Err(error) = stroke.push(&[], vertices) {
        stroke.abort();
        return Err(error);
    }
    stroke.finish()
}

#[cfg(test)]
mod tests {
    extern crate std;

    use alloc::boxed::Box;
    use std::sync::{Arc, Mutex};

    use super::{
        BrushEngine, BrushError, BrushInfo, BrushParams, BrushResolver, BrushResult, BrushStroke,
        CostHint, FrameStats, GeometryBuf, replay_chunk_size, replay_stroke,
    };
    use crate::geometry::{Sample, Vertex};
    use crate::version::{PluginId, PluginIdRef, PluginRef, PrefixVersion};

    #[derive(Clone, Debug, PartialEq)]
    struct CallLog {
        pushes: alloc::vec::Vec<usize>,
        finished: bool,
        aborted: bool,
    }

    struct FakeStroke {
        log: Arc<Mutex<CallLog>>,
        fail_on_call: Option<usize>,
        calls: usize,
        bounds: fastform_math::Rect,
    }

    impl BrushStroke for FakeStroke {
        fn push(
            &mut self,
            samples: &[Sample],
            _out: &mut GeometryBuf<'_>,
        ) -> Result<FrameStats, BrushError> {
            let call = self.calls;
            self.calls += 1;
            self.log
                .lock()
                .expect("log mutex")
                .pushes
                .push(samples.len());
            if self.fail_on_call == Some(call) {
                return Err(BrushError::BufferFull(7));
            }
            Ok(FrameStats {
                vertices_appended: 0,
                cpu_micros: 0,
            })
        }

        fn restyle(&mut self, _out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
            Err(BrushError::Unsupported)
        }

        fn finish(self: Box<Self>) -> Result<BrushResult, BrushError> {
            self.log.lock().expect("log mutex").finished = true;
            Ok(BrushResult {
                bounds: self.bounds,
                sample_count: 0,
                vertex_count: 0,
            })
        }

        fn abort(&mut self) {
            self.log.lock().expect("log mutex").aborted = true;
        }
    }

    struct FakeEngine {
        max_samples_per_call: u32,
        log: Arc<Mutex<CallLog>>,
        fail_on_call: Option<usize>,
    }

    impl BrushEngine for FakeEngine {
        fn id(&self) -> PluginIdRef<'_> {
            PluginIdRef("com.example.fake")
        }

        fn info(&self) -> BrushInfo<'_> {
            BrushInfo {
                name: "Fake",
                icon: &[],
                params_schema: "{}",
            }
        }

        fn cost_hint(&self) -> CostHint {
            CostHint {
                ns_per_sample: 1,
                max_samples_per_call: self.max_samples_per_call,
                restyle_is_cheap: false,
                allocates_in_push: false,
            }
        }

        fn create(
            &self,
            _params: &BrushParams<'_>,
            _seed: u64,
        ) -> Result<Box<dyn BrushStroke>, BrushError> {
            Ok(Box::new(FakeStroke {
                log: Arc::clone(&self.log),
                fail_on_call: self.fail_on_call,
                calls: 0,
                bounds: fastform_math::Rect::new(1.0, 2.0, 3.0, 4.0),
            }))
        }
    }

    fn samples(count: usize) -> alloc::vec::Vec<Sample> {
        (0..count)
            .map(|index| {
                Sample::new(
                    f32::from(u16::try_from(index).expect("small test index")),
                    0.0,
                    0.5,
                    0.0,
                    0.0,
                    0,
                )
            })
            .collect()
    }

    fn params() -> BrushParams<'static> {
        BrushParams {
            common: super::CommonBrushParams {
                size: 4.0,
                opacity: 1.0,
                color: 0,
                _reserved: 0,
            },
            extra: &[],
        }
    }

    fn run(engine: &FakeEngine, sample_count: usize) -> (CallLog, Result<BrushResult, BrushError>) {
        let mut vertices = [Vertex {
            pos: [0.0; 2],
            width: 0.0,
            uv: [0.0; 2],
            color: 0,
        }; 8];
        let mut indices = [0_u32; 16];
        let mut buffer = GeometryBuf::new(&mut vertices, &mut indices);
        let result = replay_stroke(engine, params(), 7, &samples(sample_count), &mut buffer);
        (engine.log.lock().expect("log mutex").clone(), result)
    }

    #[test]
    fn replay_stroke_chunks_by_max_samples_per_call() {
        let log = Arc::new(Mutex::new(CallLog {
            pushes: alloc::vec::Vec::new(),
            finished: false,
            aborted: false,
        }));
        let engine = FakeEngine {
            max_samples_per_call: 2,
            log: Arc::clone(&log),
            fail_on_call: None,
        };
        let (calls, result) = run(&engine, 5);
        assert_eq!(calls.pushes, alloc::vec![2, 2, 1, 0]);
        assert!(calls.finished);
        assert!(!calls.aborted);
        let bounds = result.expect("replay succeeds").bounds;
        assert_eq!(bounds, fastform_math::Rect::new(1.0, 2.0, 3.0, 4.0));
    }

    #[test]
    fn replay_stroke_zero_max_samples_per_call_chunks_by_one() {
        let log = Arc::new(Mutex::new(CallLog {
            pushes: alloc::vec::Vec::new(),
            finished: false,
            aborted: false,
        }));
        let engine = FakeEngine {
            max_samples_per_call: 0,
            log: Arc::clone(&log),
            fail_on_call: None,
        };
        assert_eq!(replay_chunk_size(engine.cost_hint()), 1);
        let (calls, result) = run(&engine, 3);
        assert_eq!(calls.pushes, alloc::vec![1, 1, 1, 0]);
        assert!(result.is_ok());
        assert!(calls.pushes.iter().all(|&len| len <= 1));
    }

    #[test]
    fn replay_stroke_flushes_and_aborts_on_error() {
        let log = Arc::new(Mutex::new(CallLog {
            pushes: alloc::vec::Vec::new(),
            finished: false,
            aborted: false,
        }));
        let engine = FakeEngine {
            max_samples_per_call: 2,
            log: Arc::clone(&log),
            fail_on_call: Some(1),
        };
        let (calls, result) = run(&engine, 4);
        assert_eq!(result, Err(BrushError::BufferFull(7)));
        assert_eq!(calls.pushes, alloc::vec![2, 2]);
        assert!(calls.aborted);
        assert!(!calls.finished);

        // A failure during the flush aborts as well and does not finish.
        let log = Arc::new(Mutex::new(CallLog {
            pushes: alloc::vec::Vec::new(),
            finished: false,
            aborted: false,
        }));
        let engine = FakeEngine {
            max_samples_per_call: 2,
            log: Arc::clone(&log),
            fail_on_call: Some(1),
        };
        let (calls, result) = run(&engine, 2);
        assert_eq!(result, Err(BrushError::BufferFull(7)));
        assert_eq!(calls.pushes, alloc::vec![2, 0]);
        assert!(calls.aborted);
        assert!(!calls.finished);
    }

    #[test]
    fn closure_brush_resolver_returns_the_closure_answer() {
        let brush = PluginRef {
            id: PluginId::new("com.example.brush").expect("valid plugin id"),
            version: PrefixVersion::new(1, 2, 3),
        };
        let other = PluginRef {
            id: PluginId::new("com.example.other").expect("valid plugin id"),
            version: PrefixVersion::new(1, 2, 3),
        };
        let resolver = |candidate: &PluginRef| candidate == &brush;
        assert!(BrushResolver::resolves(&resolver, &brush));
        assert!(!BrushResolver::resolves(&resolver, &other));
    }
}
