//! The T0 stroke path (`design/46 §4.1`, §7.3).
//!
//! One [`FfStroke`] owns the brush instance, the raw samples and the
//! pre-allocated geometry buffers, so `ff_stroke_push` only sequences a
//! direct trait call: no WASM, no per-point allocation. `ff_stroke_finish`
//! builds the one `Add` change set through the core, encodes it as canonical
//! CBOR and caches it, so a `BufferFull` retry never recomputes the id, the
//! transaction or the lamport time.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;
use std::thread::{self, ThreadId};
use std::time::Instant;

use fastform_api::{
    BrushEngine, BrushError, BrushParams, BrushStroke, ChangeSet, Color, CommonBrushParams,
    ErrorCode, GeometryBuf, MAX_OPAQUE_BYTES, PluginId, PluginIdRef, PluginRef, PrefixVersion,
    Rect, Sample, StrokeStyle, Vertex, encode_change_set, replay_chunk_size,
};
use fastform_compose::brush_engine;
use fastform_core::{ApplyError, StrokeCommit};

use crate::scene::{FfDrawBatch, FfGeometryView, write_view};
use crate::{FfDoc, FfStatus, catch_status, cbor_code};

/// The largest accepted stroke, in samples (`design/46 §3.2`).
pub(crate) const MAX_STROKE_SAMPLES: usize = 16_384;

/// The vertex capacity of one stroke's geometry buffer (`design/46 §3.2`).
pub(crate) const MAX_VERTICES: usize = 65_536;

/// The index capacity of one stroke's geometry buffer (`design/46 §3.2`).
pub(crate) const MAX_INDICES: usize = 196_656;

/// The only brush registered in M2 (`design/46 §3.1`).
const PENCIL_ID: &str = "com.fastform.brush.pencil";

/// The exact plugin version recorded in the stroke payload.
///
/// `BrushEngine` exposes the id but not the version, so the FFI adapter keeps
/// the version from `plugins/brush-pencil/plugin.toml`. A second brush must
/// expose its version through the trait instead of growing this table.
const PENCIL_VERSION: PrefixVersion = PrefixVersion::new(0, 1, 0);

/// The common stroke parameters in the C ABI (`design/46 §7.3`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfBrushParams {
    /// Stroke width in document units.
    pub size: f32,
    /// Opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// `RGBA8` color.
    pub color: u32,
    /// Reserved; must be zero.
    pub reserved: u32,
}

/// The opaque stroke handle.
///
/// Like [`FfDoc`] it has no `#[repr(C)]`: it only crosses the ABI behind a
/// pointer, so cbindgen emits a forward declaration.
pub struct FfStroke {
    /// Keeps the type zero-sized and non-constructible from C.
    _private: [u8; 0],
}

impl std::fmt::Debug for FfStroke {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FfStroke")
    }
}

/// One live stroke and its FFI-only state.
struct StrokeHandle {
    /// The brush instance; `None` after `finish` or `abort`.
    stroke: Option<Box<dyn BrushStroke>>,
    /// The engine, kept for its id at commit time.
    engine: &'static dyn BrushEngine,
    /// The deterministic seed handed to the brush.
    seed: u64,
    /// The style stored in the document payload.
    style: StrokeStyle,
    /// The raw samples accepted by the brush.
    samples: Vec<Sample>,
    /// The pre-allocated geometry buffers.
    buffers: StrokeBuffers,
    /// The single C-ABI batch of the active geometry.
    batches: [FfDrawBatch; 1],
    /// Whether [`Self::batches`] is visible.
    batch_count: usize,
    /// The duration of the last `push`, in nanoseconds.
    last_push_ns: u64,
    /// The change set built once by `finish`.
    cached_change: Option<ChangeSet>,
    /// Set when a panic was caught on the boundary.
    poisoned: bool,
    /// The status of a failed push; the stroke stays spoiled until `abort`.
    spoiled: Option<ErrorCode>,
    /// The thread that created the handle.
    owner: ThreadId,
}

impl StrokeHandle {
    /// Creates a stroke handle around a fresh brush instance.
    fn new(
        stroke: Box<dyn BrushStroke>,
        engine: &'static dyn BrushEngine,
        seed: u64,
        style: StrokeStyle,
    ) -> Self {
        Self {
            stroke: Some(stroke),
            engine,
            seed,
            style,
            samples: Vec::with_capacity(MAX_STROKE_SAMPLES),
            buffers: StrokeBuffers::new(),
            batches: [FfDrawBatch {
                index_start: 0,
                index_count: 0,
                z: 0,
                pipeline: 0,
            }],
            batch_count: 0,
            last_push_ns: 0,
            cached_change: None,
            poisoned: false,
            spoiled: None,
            owner: thread::current().id(),
        }
    }

    /// Rejects a call from a thread other than the creating one.
    fn ensure_thread(&self) {
        assert!(
            self.owner == thread::current().id(),
            "FfStroke called from a different thread"
        );
    }

    /// Refreshes the single C-ABI batch after a geometry mutation.
    fn refresh_batch(&mut self) -> Result<(), ErrorCode> {
        let index_count = u32::try_from(self.buffers.geometry.indices().len())
            .map_err(|_| ErrorCode::Internal)?;
        self.batches[0].index_count = index_count;
        self.batch_count = usize::from(index_count > 0);
        Ok(())
    }
}

/// The geometry storage of one stroke.
///
/// The buffers are boxed separately so that [`GeometryBuf`] can keep its
/// written-prefix counters across calls. The `'static` slice is created once
/// from an allocation the boxes own for the whole handle lifetime; the boxes
/// are declared after the buffer so they outlive it in drop order.
struct StrokeBuffers {
    /// The host-owned geometry buffer, persistent across pushes.
    geometry: GeometryBuf<'static>,
    /// The vertex backing storage.
    #[allow(
        dead_code,
        reason = "the box only owns the allocation `geometry` borrows; it is never read directly"
    )]
    vertices: Box<[Vertex]>,
    /// The index backing storage.
    #[allow(
        dead_code,
        reason = "the box only owns the allocation `geometry` borrows; it is never read directly"
    )]
    indices: Box<[u32]>,
}

impl StrokeBuffers {
    /// Allocates the maximum geometry of one stroke.
    fn new() -> Self {
        let mut vertices = vec![EMPTY_VERTEX; MAX_VERTICES].into_boxed_slice();
        let mut indices = vec![0_u32; MAX_INDICES].into_boxed_slice();
        // SAFETY: the boxes own stable allocations for the handle lifetime and
        // are never reallocated. The slices are not used after the boxes are
        // dropped: the `geometry` field is dropped first and has no `Drop`.
        let vertex_slice: &'static mut [Vertex] =
            unsafe { slice::from_raw_parts_mut(vertices.as_mut_ptr(), vertices.len()) };
        // SAFETY: same argument as above for the index allocation.
        let index_slice: &'static mut [u32] =
            unsafe { slice::from_raw_parts_mut(indices.as_mut_ptr(), indices.len()) };
        Self {
            geometry: GeometryBuf::new(vertex_slice, index_slice),
            vertices,
            indices,
        }
    }
}

/// A zero vertex used to size the geometry buffers.
const EMPTY_VERTEX: Vertex = Vertex {
    pos: [0.0; 2],
    width: 0.0,
    uv: [0.0; 2],
    color: 0,
};

/// Starts one stroke.
///
/// `params` carries the common appearance; `extra` is the opaque brush
/// parameter map. The brush is the registered T0 pencil (`design/46 §3.1`).
/// On success `*out` holds the new handle; on failure it is null.
///
/// # Safety
///
/// `params` must point to a readable [`FfBrushParams`]; `extra` must point to
/// `extra_len` readable bytes (or be null when the length is zero); `out` must
/// be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_begin(
    params: *const FfBrushParams,
    extra: *const u8,
    extra_len: usize,
    seed: u64,
    out: *mut *mut FfStroke,
) -> FfStatus {
    catch_status(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `out` is writable by the contract above.
        unsafe { *out = ptr::null_mut() };
        if params.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `params` is readable by the contract above.
        let params = unsafe { *params };
        if params.reserved != 0
            || !params.size.is_finite()
            || params.size <= 0.0
            || !params.opacity.is_finite()
            || !(0.0..=1.0).contains(&params.opacity)
        {
            return Err(ErrorCode::InvalidArgument);
        }
        if extra_len > MAX_OPAQUE_BYTES {
            return Err(ErrorCode::LimitExceeded);
        }
        if extra_len > 0 && extra.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees `extra_len` readable bytes when non-null.
        let extra_bytes: &[u8] = if extra_len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(extra, extra_len) }
        };
        let engine = brush_engine(PluginIdRef(PENCIL_ID)).ok_or(ErrorCode::Unsupported)?;
        let brush_params = BrushParams {
            common: CommonBrushParams {
                size: params.size,
                opacity: params.opacity,
                color: params.color,
                _reserved: 0,
            },
            extra: extra_bytes,
        };
        let stroke = engine
            .create(&brush_params, seed)
            .map_err(brush_error_code)?;
        let style = StrokeStyle {
            size: params.size,
            color: Color(params.color),
            opacity: params.opacity,
            extra: extra_bytes.to_vec(),
        };
        let handle = Box::new(StrokeHandle::new(stroke, engine, seed, style));
        // SAFETY: `out` is writable by the contract above.
        unsafe { *out = Box::into_raw(handle).cast::<FfStroke>() };
        Ok(())
    })
}

/// Pushes one batch of samples into the stroke.
///
/// The samples are copied into the document payload only after the brush
/// accepted them. A zero length is the same as [`ff_stroke_flush`].
///
/// # Safety
///
/// `stroke` must be a live handle; `samples` must point to `count` readable
/// [`Sample`]s (or be null when `count` is zero).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_push(
    stroke: *mut FfStroke,
    samples: *const Sample,
    count: usize,
) -> FfStatus {
    with_stroke(stroke, |handle| {
        if let Some(code) = handle.spoiled {
            return Err(code);
        }
        if count > 0 && samples.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if count > MAX_STROKE_SAMPLES.saturating_sub(handle.samples.len()) {
            handle.spoiled = Some(ErrorCode::LimitExceeded);
            return Err(ErrorCode::LimitExceeded);
        }
        // SAFETY: the caller guarantees `count` readable samples.
        let input: &[Sample] = if count == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(samples, count) }
        };
        let started = Instant::now();
        let result = push_into(handle, input);
        // The host, not the plugin, measures CPU time (`design/46 §3.6`).
        handle.last_push_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        result.map_err(|error| spoil(handle, error))?;
        handle.samples.extend_from_slice(input);
        handle.refresh_batch()
    })
}

/// Flushes the stroke tail (`push(&[])`) before [`ff_stroke_finish`].
///
/// # Safety
///
/// `stroke` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_flush(stroke: *mut FfStroke) -> FfStatus {
    with_stroke(stroke, |handle| {
        if let Some(code) = handle.spoiled {
            return Err(code);
        }
        let started = Instant::now();
        let result = push_into(handle, &[]);
        handle.last_push_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        result.map_err(|error| spoil(handle, error))?;
        handle.refresh_batch()
    })
}

/// Calls the brush with `input`, borrowing the persistent geometry buffer.
///
/// Non-empty input is split into `replay_chunk_size(engine.cost_hint())`
/// batches; an empty input is the flush (`push(&[])`).
fn push_into(handle: &mut StrokeHandle, input: &[Sample]) -> Result<(), BrushError> {
    let StrokeHandle {
        stroke,
        engine,
        buffers,
        ..
    } = handle;
    let Some(stroke) = stroke.as_mut() else {
        return Err(BrushError::Internal(1));
    };
    if input.is_empty() {
        return stroke.push(&[], &mut buffers.geometry).map(|_stats| ());
    }
    let chunk = replay_chunk_size(engine.cost_hint());
    for batch in input.chunks(chunk) {
        stroke.push(batch, &mut buffers.geometry).map(|_stats| ())?;
    }
    Ok(())
}

/// Marks a stroke spoiled and returns the mapped status.
fn spoil(handle: &mut StrokeHandle, error: BrushError) -> ErrorCode {
    let code = brush_error_code(error);
    handle.spoiled = Some(code);
    code
}

/// Returns the borrowed geometry of the active stroke.
///
/// The view is valid until the next `push`, `flush`, `finish` or `free` of the
/// same stroke. The caller never frees it.
///
/// # Safety
///
/// `stroke` must be a live handle and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_geometry(
    stroke: *const FfStroke,
    out: *mut FfGeometryView,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `stroke` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { stroke_handle_ref(stroke) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        let vertices = handle.buffers.geometry.vertices();
        let indices = handle.buffers.geometry.indices();
        let bounds = vertex_bounds(vertices);
        // SAFETY: `out` is writable by the contract above.
        unsafe {
            write_view(
                vertices,
                indices,
                &handle.batches[..handle.batch_count],
                bounds,
                out,
            );
        }
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => ErrorCode::Poisoned as FfStatus,
    }
}

/// Returns the duration of the last `push` in nanoseconds.
///
/// Returns zero for a null handle and for a stroke that has not pushed yet.
///
/// # Safety
///
/// `stroke` must be null or a live handle.
#[unsafe(no_mangle)]
#[must_use]
pub unsafe extern "C" fn ff_stroke_last_push_ns(stroke: *const FfStroke) -> u64 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `stroke` is null or a live handle by the contract above.
        unsafe { stroke_handle_ref(stroke) }.map_or(0, |handle| handle.last_push_ns)
    }))
    .unwrap_or(0)
}

/// Finishes the stroke and writes its canonical-CBOR `ChangeSet`.
///
/// The change set is built and cached on the first call. When `cs_buf` is null
/// or `cap` is too small the function returns [`ErrorCode::BufferFull`],
/// writes the required size to `*written` and writes no bytes; a retry with a
/// large enough buffer returns the same change set without recomputing the
/// object id, the transaction or the lamport time.
///
/// # Safety
///
/// `doc` and `stroke` must be live handles, `cs_buf` must be null or point to
/// `cap` writable bytes, and `written` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_finish(
    doc: *mut FfDoc,
    stroke: *mut FfStroke,
    cs_buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is writable by the contract above.
        unsafe { *written = 0 };
        // SAFETY: `doc` and `stroke` are live handles by the contract above.
        let (Some(doc_handle), Some(handle)) = (unsafe { crate::handle_mut(doc) }, unsafe {
            stroke_handle_mut(stroke)
        }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        doc_handle.ensure_thread();
        handle.ensure_thread();
        if doc_handle.poisoned || handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if doc_handle.tool_active || doc_handle.resource_active {
            return Err(ErrorCode::Protocol);
        }
        if let Some(code) = handle.spoiled {
            return Err(code);
        }
        if handle.cached_change.is_none() {
            let brush_stroke = handle.stroke.take().ok_or(ErrorCode::Internal)?;
            let result = brush_stroke.finish().map_err(brush_error_code)?;
            let brush = plugin_ref(handle.engine)?;
            let change = {
                let commit = StrokeCommit {
                    brush,
                    seed: handle.seed,
                    samples: &handle.samples,
                    style: &handle.style,
                    bounds: result.bounds,
                };
                doc_handle
                    .document
                    .build_stroke_change(&commit)
                    .map_err(ApplyError::code)?
            };
            handle.cached_change = Some(change);
        }
        let change = handle.cached_change.as_ref().ok_or(ErrorCode::Internal)?;
        let bytes = encode_change_set(change).map_err(cbor_code)?;
        // SAFETY: `written` is writable by the contract above.
        unsafe { *written = bytes.len() };
        if cs_buf.is_null() || cap < bytes.len() {
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `cs_buf` points to at least `cap >= bytes.len()` bytes.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), cs_buf, bytes.len()) };
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_stroke(stroke);
            if !doc.is_null() {
                // SAFETY: the pointer was valid inside the closure.
                unsafe { (*doc.cast::<crate::DocHandle>()).poisoned = true };
            }
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Abandons the stroke without producing a change set.
///
/// The handle stays valid and must still be released with
/// [`ff_stroke_free`]. Passing null is a no-op.
///
/// # Safety
///
/// `stroke` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_abort(stroke: *mut FfStroke) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `stroke` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { stroke_handle_mut(stroke) }) else {
            return;
        };
        if let Some(mut brush) = handle.stroke.take() {
            brush.abort();
        }
    }));
}

/// Frees a stroke handle.
///
/// Passing null is a no-op. The handle must not be used after this call,
/// including after a successful [`ff_stroke_finish`].
///
/// # Safety
///
/// `stroke` must be a handle returned by [`ff_stroke_begin`] that has not been
/// freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_stroke_free(stroke: *mut FfStroke) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if stroke.is_null() {
            return;
        }
        // SAFETY: the caller guarantees a live boxed `StrokeHandle`; the box
        // owns it again and drops it exactly once.
        let mut handle = unsafe { Box::from_raw(stroke.cast::<StrokeHandle>()) };
        if let Some(mut brush) = handle.stroke.take() {
            brush.abort();
        }
        drop(handle);
    }));
}

/// Runs a status-returning stroke body, enforcing the thread and panic rules.
fn with_stroke(
    stroke: *mut FfStroke,
    body: impl FnOnce(&mut StrokeHandle) -> Result<(), ErrorCode>,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `stroke` is null or a live handle by the caller's contract.
        let Some(handle) = (unsafe { stroke_handle_mut(stroke) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        body(handle)
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_stroke(stroke);
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Sets the poisoned flag on a non-null stroke handle.
fn poison_stroke(stroke: *mut FfStroke) {
    if !stroke.is_null() {
        // SAFETY: the pointer was valid inside the guarded closure.
        unsafe { (*stroke.cast::<StrokeHandle>()).poisoned = true };
    }
}

/// Returns the handle behind `stroke`, or `None` for null.
///
/// # Safety
///
/// `stroke` must be null or a live handle.
unsafe fn stroke_handle_ref<'a>(stroke: *const FfStroke) -> Option<&'a StrokeHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { (stroke.cast::<StrokeHandle>()).as_ref() }
}

/// Returns the handle behind `stroke`, or `None` for null.
///
/// # Safety
///
/// `stroke` must be null or a live handle created by [`ff_stroke_begin`].
unsafe fn stroke_handle_mut<'a>(stroke: *mut FfStroke) -> Option<&'a mut StrokeHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { (stroke.cast::<StrokeHandle>()).as_mut() }
}

/// Builds the plugin reference recorded in the stroke payload.
fn plugin_ref(engine: &'static dyn BrushEngine) -> Result<PluginRef, ErrorCode> {
    let id = PluginId::new(engine.id().as_str()).ok_or(ErrorCode::Internal)?;
    Ok(PluginRef {
        id,
        version: PENCIL_VERSION,
    })
}

/// Maps a brush error onto the stable codes.
fn brush_error_code(error: BrushError) -> ErrorCode {
    match error {
        BrushError::Unsupported => ErrorCode::Unsupported,
        BrushError::BufferFull(_) => ErrorCode::BufferFull,
        BrushError::LimitExceeded { .. } => ErrorCode::LimitExceeded,
        BrushError::BadParams(_) => ErrorCode::InvalidArgument,
        BrushError::Internal(_) => ErrorCode::Internal,
    }
}

/// The axis-aligned bounds of the emitted vertices.
fn vertex_bounds(vertices: &[Vertex]) -> Rect {
    let Some(first) = vertices.first() else {
        return Rect::new(0.0, 0.0, 0.0, 0.0);
    };
    let (mut left, mut top) = (first.pos[0], first.pos[1]);
    let (mut right, mut bottom) = (left, top);
    for vertex in &vertices[1..] {
        left = left.min(vertex.pos[0]);
        top = top.min(vertex.pos[1]);
        right = right.max(vertex.pos[0]);
        bottom = bottom.max(vertex.pos[1]);
    }
    Rect::new(left, top, right - left, bottom - top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastform_api::{BrushInfo, BrushResult, CostHint, FrameStats};

    /// A sample with finite fields.
    fn sample(t_micros: u64) -> Sample {
        Sample::new(10.0, 10.0, 0.5, 0.0, 0.0, t_micros)
    }

    /// A brush that panics on `push`, to prove the boundary catches it.
    struct PanicStroke;

    impl BrushStroke for PanicStroke {
        fn push(
            &mut self,
            _samples: &[Sample],
            _out: &mut GeometryBuf<'_>,
        ) -> Result<FrameStats, BrushError> {
            panic!("brush panic");
        }

        fn restyle(&mut self, _out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
            Err(BrushError::Unsupported)
        }

        fn finish(self: Box<Self>) -> Result<BrushResult, BrushError> {
            Err(BrushError::Internal(1))
        }

        fn abort(&mut self) {}
    }

    /// A brush engine wrapper used only to hand a panicking stroke to the FFI.
    struct TestEngine;

    impl BrushEngine for TestEngine {
        fn id(&self) -> PluginIdRef<'_> {
            PluginIdRef(PENCIL_ID)
        }

        fn info(&self) -> BrushInfo<'_> {
            BrushInfo {
                name: "Test",
                icon: &[],
                params_schema: "{}",
            }
        }

        fn cost_hint(&self) -> CostHint {
            CostHint {
                ns_per_sample: 1,
                max_samples_per_call: 1,
                restyle_is_cheap: false,
                allocates_in_push: false,
            }
        }

        fn create(
            &self,
            _params: &BrushParams<'_>,
            _seed: u64,
        ) -> Result<Box<dyn BrushStroke>, BrushError> {
            Ok(Box::new(PanicStroke))
        }
    }

    /// The real pencil engine from the registry.
    fn pencil() -> &'static dyn BrushEngine {
        brush_engine(PluginIdRef(PENCIL_ID)).expect("the pencil brush is registered")
    }

    /// A style that accepts the test samples.
    fn style() -> StrokeStyle {
        StrokeStyle {
            size: 4.0,
            color: Color(0xff00_0000),
            opacity: 1.0,
            extra: Vec::new(),
        }
    }

    /// Starts a real pencil stroke through the ABI.
    fn begin() -> *mut FfStroke {
        let params = FfBrushParams {
            size: 4.0,
            opacity: 1.0,
            color: 0xff00_0000,
            reserved: 0,
        };
        let mut out = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        let status = unsafe { ff_stroke_begin(&raw const params, ptr::null(), 0, 7, &raw mut out) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        assert!(!out.is_null());
        out
    }

    #[test]
    fn panic_is_reported_as_poisoned_and_does_not_cross_the_boundary() {
        static ENGINE: TestEngine = TestEngine;
        let handle = Box::new(StrokeHandle::new(
            Box::new(PanicStroke),
            &ENGINE,
            7,
            style(),
        ));
        let pointer = Box::into_raw(handle).cast::<FfStroke>();
        let samples = [sample(1)];
        // SAFETY: the handle is live and the sample array is valid.
        let status = unsafe { ff_stroke_push(pointer, samples.as_ptr(), samples.len()) };
        assert_eq!(status, ErrorCode::Poisoned as FfStatus);
        // SAFETY: the handle came from `Box::into_raw` and is freed once.
        unsafe { ff_stroke_free(pointer) };
    }

    #[test]
    fn nan_sample_is_invalid_argument_and_does_not_poison() {
        let stroke = begin();
        let samples = [Sample::new(f32::NAN, 0.0, 1.0, 0.0, 0.0, 1)];
        // SAFETY: the handle is live and the sample array is valid.
        let status = unsafe { ff_stroke_push(stroke, samples.as_ptr(), 1) };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
        // A spoiled stroke keeps reporting its failure, but never `Poisoned`.
        // SAFETY: the handle is live.
        let status = unsafe { ff_stroke_flush(stroke) };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
        // SAFETY: the handle came from `ff_stroke_begin` and is freed once.
        unsafe { ff_stroke_free(stroke) };
    }

    #[test]
    fn finish_with_null_doc_is_invalid_argument() {
        let stroke = begin();
        let samples = [sample(1)];
        // SAFETY: the handle is live and the sample array is valid.
        unsafe { ff_stroke_push(stroke, samples.as_ptr(), 1) };
        // SAFETY: the handle is live; the doc pointer is deliberately null.
        let status = unsafe { ff_stroke_flush(stroke) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        let mut written = 0_usize;
        let mut buffer = [0_u8; 16];
        // SAFETY: the stroke is live; the doc is deliberately null.
        let status = unsafe {
            ff_stroke_finish(
                ptr::null_mut(),
                stroke,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
        assert_eq!(written, 0);
        // SAFETY: the handle came from `ff_stroke_begin` and is freed once.
        unsafe { ff_stroke_free(stroke) };
    }

    #[test]
    fn push_with_null_samples_is_invalid_argument() {
        let stroke = begin();
        // SAFETY: the handle is live; the sample pointer is deliberately null.
        let status = unsafe { ff_stroke_push(stroke, ptr::null(), 1) };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
        // SAFETY: the handle is live.
        unsafe { ff_stroke_abort(stroke) };
        // SAFETY: the handle came from `ff_stroke_begin` and is freed once.
        unsafe { ff_stroke_free(stroke) };
    }

    #[test]
    fn geometry_before_any_push_is_empty() {
        let stroke = begin();
        let mut view = FfGeometryView {
            vertices: ptr::null(),
            vertex_count: 1,
            indices: ptr::null(),
            index_count: 1,
            batches: ptr::null(),
            batch_count: 1,
            bounds_xywh: [1.0; 4],
        };
        // SAFETY: the handle is live and the view is writable.
        let status = unsafe { ff_stroke_geometry(stroke, &raw mut view) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        assert_eq!(view.vertex_count, 0);
        assert_eq!(view.index_count, 0);
        assert_eq!(view.batch_count, 0);
        assert_eq!(view.bounds_xywh, [0.0; 4]);
        assert_eq!(unsafe { ff_stroke_last_push_ns(stroke) }, 0);
        // SAFETY: the handle came from `ff_stroke_begin` and is freed once.
        unsafe { ff_stroke_free(stroke) };
    }

    #[test]
    fn null_handle_reads_report_zero() {
        // SAFETY: null is explicitly allowed.
        assert_eq!(unsafe { ff_stroke_last_push_ns(ptr::null()) }, 0);
        let mut view = FfGeometryView {
            vertices: ptr::null(),
            vertex_count: 1,
            indices: ptr::null(),
            index_count: 1,
            batches: ptr::null(),
            batch_count: 1,
            bounds_xywh: [1.0; 4],
        };
        // SAFETY: null is explicitly allowed.
        let status = unsafe { ff_stroke_geometry(ptr::null(), &raw mut view) };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
    }

    #[test]
    fn the_registry_engine_matches_the_constant_id() {
        assert_eq!(pencil().id().as_str(), PENCIL_ID);
        assert_eq!(
            plugin_ref(pencil()).expect("the id is valid"),
            PluginRef {
                id: PluginId::new(PENCIL_ID).expect("the id is valid"),
                version: PENCIL_VERSION,
            }
        );
    }
    static RECORDED_CHUNKS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

    struct RecordingStroke;

    impl BrushStroke for RecordingStroke {
        fn push(
            &mut self,
            samples: &[Sample],
            _out: &mut GeometryBuf<'_>,
        ) -> Result<FrameStats, BrushError> {
            RECORDED_CHUNKS
                .lock()
                .expect("recording mutex")
                .push(samples.len());
            Ok(FrameStats {
                vertices_appended: 0,
                cpu_micros: 0,
            })
        }

        fn restyle(&mut self, _out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
            Err(BrushError::Unsupported)
        }

        fn finish(self: Box<Self>) -> Result<BrushResult, BrushError> {
            Ok(BrushResult {
                bounds: Rect::new(0.0, 0.0, 1.0, 1.0),
                sample_count: 1000,
                vertex_count: 0,
            })
        }

        fn abort(&mut self) {}
    }

    struct RecordingEngine;

    impl BrushEngine for RecordingEngine {
        fn id(&self) -> PluginIdRef<'_> {
            PluginIdRef(PENCIL_ID)
        }

        fn info(&self) -> BrushInfo<'_> {
            BrushInfo {
                name: "Recording",
                icon: &[],
                params_schema: "{}",
            }
        }

        fn cost_hint(&self) -> CostHint {
            CostHint {
                ns_per_sample: 1,
                max_samples_per_call: 480,
                restyle_is_cheap: false,
                allocates_in_push: false,
            }
        }

        fn create(
            &self,
            _params: &BrushParams<'_>,
            _seed: u64,
        ) -> Result<Box<dyn BrushStroke>, BrushError> {
            Ok(Box::new(RecordingStroke))
        }
    }

    static RECORDING_ENGINE: RecordingEngine = RecordingEngine;

    fn geometry_view(stroke: *mut FfStroke) -> FfGeometryView {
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
        let status = unsafe { ff_stroke_geometry(stroke, &raw mut view) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        view
    }

    #[test]
    fn stroke_push_chunks_at_max_samples_per_call() {
        RECORDED_CHUNKS.lock().expect("recording mutex").clear();
        let handle = Box::new(StrokeHandle::new(
            Box::new(RecordingStroke),
            &RECORDING_ENGINE,
            7,
            style(),
        ));
        let pointer = Box::into_raw(handle).cast::<FfStroke>();
        let samples: Vec<Sample> = (0..1000_u64)
            .map(|index| {
                Sample::new(
                    f32::from(u16::try_from(index % 500).expect("fits")),
                    0.0,
                    0.5,
                    0.0,
                    0.0,
                    index,
                )
            })
            .collect();
        // SAFETY: the handle is live and the sample array is valid.
        let status = unsafe { ff_stroke_push(pointer, samples.as_ptr(), samples.len()) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        assert_eq!(
            *RECORDED_CHUNKS.lock().expect("recording mutex"),
            vec![480, 480, 40]
        );
        // SAFETY: the handle is live.
        assert_eq!(
            unsafe { ff_stroke_flush(pointer) },
            ErrorCode::Ok as FfStatus
        );
        assert_eq!(
            *RECORDED_CHUNKS.lock().expect("recording mutex"),
            vec![480, 480, 40, 0]
        );
        // SAFETY: the handle came from `Box::into_raw` and is freed once.
        unsafe { ff_stroke_free(pointer) };

        // Geometry from one 1000-sample FFI call equals a manual 480-chunked
        // pencil replay with a separate flush.
        let real = begin();
        let samples: Vec<Sample> = (0..1000_u64)
            .map(|index| {
                Sample::new(
                    f32::from(u16::try_from(index % 500).expect("fits")) * 0.25,
                    f32::from(u16::try_from(index / 500).expect("fits")) * 0.25,
                    0.5,
                    0.0,
                    0.0,
                    index,
                )
            })
            .collect();
        // SAFETY: the handle is live and the sample array is valid.
        assert_eq!(
            unsafe { ff_stroke_push(real, samples.as_ptr(), samples.len()) },
            ErrorCode::Ok as FfStatus
        );
        // SAFETY: the handle is live.
        assert_eq!(unsafe { ff_stroke_flush(real) }, ErrorCode::Ok as FfStatus);
        let view = geometry_view(real);
        // SAFETY: the view borrows live stroke buffers for this handle.
        let ffi_vertices =
            unsafe { slice::from_raw_parts(view.vertices, view.vertex_count) }.to_vec();
        // SAFETY: the view borrows live stroke buffers for this handle.
        let ffi_indices = unsafe { slice::from_raw_parts(view.indices, view.index_count) }.to_vec();

        let mut plain_vertices = vec![EMPTY_VERTEX; MAX_VERTICES];
        let mut plain_indices = vec![0_u32; MAX_INDICES];
        let mut buffer = GeometryBuf::new(&mut plain_vertices, &mut plain_indices);
        let engine = pencil();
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
        // SAFETY: the handle came from `ff_stroke_begin` and is freed once.
        unsafe { ff_stroke_free(real) };
    }
}
