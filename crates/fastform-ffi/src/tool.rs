//! The tool ABI (`design/48 §1.5`, `design/49 §4`): one borrowed-document
//! session, the T0 eraser and the T0 selection tool.
//!
//! An [`FfTool`] borrows its [`FfDoc`] for the whole session and is the only
//! owner of that borrow: it stores the document pointer, id, generation and
//! owner thread, while `ff_tool_update` takes no document pointer. One session
//! is active per document; any mutation path returns `Protocol` while it is
//! live, and a foreign generation change makes `update`/`end` return
//! `Conflict`. Consumed handles are retired into the borrowed document so a
//! repeated call reports `Protocol` instead of touching freed memory.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;
use std::thread::{self, ThreadId};

use fastform_api::{
    DocView, DocumentId, EraseMode, ErrorCode, PluginIdRef, Rect, Sample, SelectMode, Selection,
    ToolError, Vertex, encode_change_set,
};
use fastform_compose::RegistryBrushResolver;
use fastform_compose::eraser as registry_eraser;
use fastform_core::ApplyError;
use fastform_core::tools::eraser::{EraserSession, plan_pixel_to_change_set, plan_to_change_set};
use fastform_core::tools::selection::T0SelectionSession;

use crate::scene::{FfDrawBatch, FfGeometryView, write_view};
use crate::{DocHandle, FfDoc, FfObjId, FfStatus, cbor_code};

/// The tool id of the T0 eraser registered by the plugin.
const ERASER_ID: &str = "com.fastform.eraser";
/// The default hit tolerance in points (`design/48 §4.4`).
const DEFAULT_TOLERANCE: f32 = 8.0;
/// The preview path cap (`design/49 §9`).
const MAX_PATH: usize = 512;
/// The preview id cap (`design/49 §9`).
const MAX_PREVIEW_HITS: usize = 256;
/// The `FfSelection` id cap (`design/49 §9`).
const MAX_SELECTION_IDS: usize = 256;
/// The `FfSelection` handle cap (`design/49 §9`).
const MAX_SELECTION_HANDLES: usize = 8;

/// The opaque tool handle.
///
/// Like [`crate::FfDoc`] and [`crate::FfEdit`] it has no `#[repr(C)]`: it
/// only crosses the ABI behind a pointer, so cbindgen emits a forward
/// declaration.
pub struct FfTool {
    /// Keeps the type zero-sized and non-constructible from C.
    _private: [u8; 0],
}

impl std::fmt::Debug for FfTool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FfTool")
    }
}

/// Which tool the session drives (`design/49 §4`).
#[allow(
    non_camel_case_types,
    reason = "`design/49 §4` freezes the C enumerator names `FF_TOOL_*`"
)]
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FfToolKind {
    /// The T0 object-level eraser.
    FF_TOOL_ERASER = 0,
    /// The T0 selection tool.
    FF_TOOL_SELECTION = 1,
}

/// Selection gesture modes (`design/49 §4`).
#[allow(
    non_camel_case_types,
    reason = "`design/49 §4` freezes the C enumerator names `FF_SELECT_*`"
)]
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FfSelectMode {
    /// Tap: hit-test the topmost object.
    FF_SELECT_TAP = 0,
    /// Marquee: rectangular selection.
    FF_SELECT_MARQUEE = 1,
    /// Lasso: polygon selection.
    FF_SELECT_LASSO = 2,
}

/// The eight directional handle kinds (`design/49 §4`).
#[allow(
    non_camel_case_types,
    reason = "`design/49 §4` freezes the C enumerator names `FF_HANDLE_*`"
)]
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FfHandleKind {
    /// North midpoint.
    FF_HANDLE_N = 0,
    /// North-east corner.
    FF_HANDLE_NE = 1,
    /// East midpoint.
    FF_HANDLE_E = 2,
    /// South-east corner.
    FF_HANDLE_SE = 3,
    /// South midpoint.
    FF_HANDLE_S = 4,
    /// South-west corner.
    FF_HANDLE_SW = 5,
    /// West midpoint.
    FF_HANDLE_W = 6,
    /// North-west corner.
    FF_HANDLE_NW = 7,
}

/// The tool session parameters, 16 bytes (`design/49 §4`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FfToolParams {
    /// `FfSelectMode`; must be `0` for the eraser.
    pub selection_mode: u32,
    /// `0` = object (M4 only); other values are `InvalidArgument`.
    pub eraser_mode: u32,
    /// Hit tolerance in points; `0` selects the default `8.0`.
    pub tolerance: f32,
    /// Reserved; must be `0`.
    pub reserved: u32,
}

/// The M5 tool session parameters, 32 bytes (`design/50 §5.5`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FfToolParamsV2 {
    /// Structure version; must be `1`.
    pub struct_version: u32,
    /// `FfSelectMode`; eraser -> `0`.
    pub selection_mode: u32,
    /// `0` object | `1` split | `2` mask.
    pub eraser_mode: u32,
    /// Pixel: `1.0±0.001`; object: `0.0`.
    pub eraser_strength: f32,
    /// Pixel: `0` -> `8.0`, else `[0.5, 128]` pt; object/selection: `0.0`.
    pub eraser_radius: f32,
    /// Selection/object: `0` -> `8.0`, `(0, 128]` pt; pixel: `0.0`.
    pub tolerance: f32,
    /// Reserved; must be `[0, 0]`.
    pub reserved: [u32; 2],
}

/// A borrowed per-frame tool preview, 40 bytes (`design/49 §4`).
///
/// The pointers borrow the tool handle's storage and are valid until the next
/// `ff_tool_update`, `ff_tool_end` or `ff_tool_cancel`. The caller never frees
/// them; after `end`/`cancel` the `valid` field of the last written struct is
/// cleared to `0`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfToolPreview {
    /// Borrowed preview path; null/0 for the eraser.
    pub path: *const Sample,
    /// Number of path samples (`<= 512`).
    pub path_count: usize,
    /// Borrowed hit-test ids (`<= 256`).
    pub hit_ids: *const FfObjId,
    /// Number of hit ids.
    pub hit_count: usize,
    /// `1` while the preview is current, else `0`.
    pub valid: u32,
    /// Must be `0`.
    pub reserved: u32,
}

impl Default for FfToolPreview {
    fn default() -> Self {
        Self {
            path: ptr::null(),
            path_count: 0,
            hit_ids: ptr::null(),
            hit_count: 0,
            valid: 0,
            reserved: 0,
        }
    }
}

/// One selection handle, 16 bytes (`design/49 §4`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FfSelectionHandle {
    /// `FfHandleKind`.
    pub kind: u32,
    /// Must be `0`.
    pub reserved: u32,
    /// World-space handle x.
    pub x: f32,
    /// World-space handle y.
    pub y: f32,
}

/// The selection result, 4280 bytes (`design/49 §4`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfSelection {
    /// Structure version; `1`.
    pub struct_version: u32,
    /// Number of selected ids (`<= 256`).
    pub id_count: u32,
    /// The selected ids.
    pub ids: [FfObjId; 256],
    /// Number of handles (`<= 8`).
    pub handle_count: u32,
    /// Must be `0`.
    pub reserved: u32,
    /// The handles.
    pub handles: [FfSelectionHandle; 8],
    /// World-space AABB as `[x, y, w, h]`.
    pub bounds_world: [f32; 4],
    /// `Mat2x3` as `[a, b, tx, c, d, ty]`.
    pub transform: [f32; 6],
}

impl Default for FfSelection {
    fn default() -> Self {
        Self {
            struct_version: 0,
            id_count: 0,
            ids: [FfObjId::default(); 256],
            handle_count: 0,
            reserved: 0,
            handles: [FfSelectionHandle::default(); 8],
            bounds_world: [0.0; 4],
            transform: [0.0; 6],
        }
    }
}

/// One live tool session variant.
enum ToolSession {
    /// The T0 eraser.
    Eraser {
        /// The registered eraser implementation.
        eraser: &'static dyn fastform_api::Eraser,
        /// The accumulated gesture hits.
        state: EraserSession,
        /// The hit tolerance in document units.
        tolerance: f32,
    },
    /// The T0 selection tool.
    Selection {
        /// The gesture mode.
        mode: SelectMode,
        /// The hit tolerance in document units.
        tolerance: f32,
        /// The session, created on the first sample of the gesture.
        session: Option<T0SelectionSession>,
    },
}

/// The state behind one `FfTool` handle.
pub(crate) struct ToolHandle {
    /// The borrowed document handle.
    doc: *mut FfDoc,
    /// The borrowed document id observed at begin.
    doc_id: DocumentId,
    /// The generation observed at begin.
    doc_generation: u64,
    /// The thread that created the handle.
    owner: ThreadId,
    /// The session state.
    session: ToolSession,
    /// True after `end` success or `cancel`.
    consumed: bool,
    /// True after an `end` planning/building error; only `cancel` remains.
    end_failed: bool,
    /// True after a caught panic at the boundary.
    poisoned: bool,
    /// The last preview struct written to the host, if any.
    preview_out: Option<*mut FfToolPreview>,
    /// Preview path storage.
    preview_path: Vec<Sample>,
    /// Preview hit id storage.
    preview_hits: Vec<FfObjId>,
    /// Cached encoded eraser change set.
    cached_encoded: Option<Vec<u8>>,
    /// Preview geometry vertices.
    geometry_vertices: Vec<Vertex>,
    /// Preview geometry indices.
    geometry_indices: Vec<u32>,
    /// Preview geometry batches.
    geometry_batches: Vec<FfDrawBatch>,
    /// Preview geometry bounds.
    geometry_bounds: fastform_api::Rect,
}

impl std::fmt::Debug for ToolHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolHandle")
            .field("doc_id", &self.doc_id.as_bytes())
            .field("doc_generation", &self.doc_generation)
            .field("consumed", &self.consumed)
            .field("poisoned", &self.poisoned)
            .finish_non_exhaustive()
    }
}

impl ToolHandle {
    /// Rejects a call from a thread other than the creating one.
    fn ensure_thread(&self) {
        assert!(
            self.owner == thread::current().id(),
            "FfTool called from a different thread"
        );
    }

    /// Clears the previous preview storage and invalidates the host copy.
    fn invalidate_preview(&mut self) {
        if let Some(out) = self.preview_out.take()
            && !out.is_null()
        {
            // SAFETY: the host keeps the out-struct alive until the next tool
            // call by the borrowed-view contract.
            unsafe { ptr::write(out, FfToolPreview::default()) };
        }
        self.preview_path.clear();
        self.preview_hits.clear();
    }

    /// Rebuilds the borrowed preview geometry from the preview path.
    fn rebuild_geometry(&mut self) {
        self.geometry_vertices.clear();
        self.geometry_indices.clear();
        self.geometry_batches.clear();
        self.geometry_bounds = fastform_api::Rect::new(0.0, 0.0, 0.0, 0.0);
        let count = self.preview_path.len();
        if count < 2 {
            return;
        }
        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for sample in &self.preview_path {
            left = left.min(sample.x);
            top = top.min(sample.y);
            right = right.max(sample.x);
            bottom = bottom.max(sample.y);
            self.geometry_vertices.push(Vertex {
                pos: [sample.x, sample.y],
                width: 1.0,
                uv: [0.0, 0.0],
                color: 0xFFFF_FFFF,
            });
        }
        for index in 0..count - 1 {
            let start = u32::try_from(index).unwrap_or(u32::MAX);
            let end = u32::try_from(index + 1).unwrap_or(u32::MAX);
            self.geometry_indices.push(start);
            self.geometry_indices.push(end);
        }
        self.geometry_batches.push(FfDrawBatch {
            index_start: 0,
            index_count: u32::try_from(self.geometry_indices.len()).unwrap_or(u32::MAX),
            z: 0,
            pipeline: 0,
        });
        self.geometry_bounds =
            fastform_api::Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    }
}

/// Starts one tool session on `doc`.
///
/// The session borrows `doc` until `ff_tool_end` succeeds or `ff_tool_cancel`
/// consumes it. Only one session may be active per document. On success `*out`
/// holds the new handle; on failure it is null.
///
/// # Safety
///
/// `doc` must be a live handle, `params` must point to a readable
/// [`FfToolParams`], and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_tool_begin(
    doc: *mut FfDoc,
    kind: FfToolKind,
    params: *const FfToolParams,
    out: *mut *mut FfTool,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if params.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `params` is readable by the contract above.
    let raw = unsafe { *params };
    let (mode, tolerance) = match validate_params(kind, raw) {
        Ok(values) => values,
        Err(code) => return code as FfStatus,
    };
    let eraser = if kind == FfToolKind::FF_TOOL_ERASER {
        match registry_eraser(PluginIdRef(ERASER_ID)) {
            Some(eraser) => Some(eraser),
            None => return ErrorCode::Unsupported as FfStatus,
        }
    } else {
        None
    };
    let spec = match kind {
        FfToolKind::FF_TOOL_ERASER => ToolSpec::Object { tolerance },
        FfToolKind::FF_TOOL_SELECTION => ToolSpec::Selection { mode, tolerance },
    };
    crate::with_doc(doc, false, |handle| {
        let pointer = allocate_tool(doc, handle, spec, eraser);
        handle.tool_active = true;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = pointer };
        Ok(())
    })
}

/// Feeds one batch of samples to the session and writes a borrowed preview.
///
/// On success `*out` describes the current preview, whose arrays are borrowed
/// from the tool until the next update/end/cancel. On failure the previous
/// preview is invalidated.
///
/// # Safety
///
/// `tool` must be a live handle, `samples` must point to `count` readable
/// samples (or be null when `count` is zero), and `out` must be writable.
#[allow(
    clippy::too_many_lines,
    reason = "the update arms share the preview write and validation; splitting would obscure the lifetime"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_tool_update(
    tool: *mut FfTool,
    samples: *const Sample,
    count: usize,
    out: *mut FfToolPreview,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let Some(handle) = (unsafe { tool_handle_mut(tool) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.consumed || handle.end_failed {
            return Err(ErrorCode::Protocol);
        }
        let doc = handle.doc;
        let doc_id = handle.doc_id;
        let generation = handle.doc_generation;
        let owner = handle.owner;
        handle.invalidate_preview();
        if count > 0 && samples.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees `count` readable samples.
        let input: &[Sample] = if count == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(samples, count) }
        };
        if input
            .iter()
            .any(|sample| !sample.x.is_finite() || !sample.y.is_finite())
        {
            return Err(ErrorCode::InvalidArgument);
        }
        check_doc(doc, doc_id, generation, owner)?;
        // SAFETY: the borrow guard keeps the document alive, and the check
        // above proved generation and thread agreement.
        let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };

        match &mut handle.session {
            ToolSession::Eraser {
                eraser,
                state,
                tolerance,
            } => {
                if state.is_pixel() {
                    state
                        .update_pixel(&doc_handle.document, input, &RegistryBrushResolver)
                        .map_err(ApplyError::code)?;
                    handle.preview_hits = state
                        .hits()
                        .iter()
                        .take(MAX_PREVIEW_HITS)
                        .map(|hit| FfObjId::from(hit.id))
                        .collect();
                } else {
                    let hits = state.update(*eraser, &doc_handle.document, input, *tolerance);
                    handle.preview_hits = hits
                        .iter()
                        .take(MAX_PREVIEW_HITS)
                        .map(|hit| FfObjId::from(hit.id))
                        .collect();
                }
            }
            ToolSession::Selection {
                mode,
                tolerance,
                session,
            } => {
                let preview = match session {
                    Some(session) => session.update_samples(input),
                    None => {
                        if input.is_empty() {
                            fastform_api::SelectionPreview {
                                path: None,
                                count: 0,
                                valid: true,
                            }
                        } else {
                            let mut started = T0SelectionSession::begin(
                                &doc_handle.document,
                                *mode,
                                *tolerance,
                                input[0],
                            )
                            .map_err(tool_error_code)?;
                            let preview = started.update_samples(&input[1..]);
                            *session = Some(started);
                            preview
                        }
                    }
                };
                handle.preview_path = match preview.path {
                    Some(path) => {
                        let mut path = path;
                        path.truncate(MAX_PATH);
                        path
                    }
                    None => Vec::new(),
                };
                if let Some(session) = session.as_ref() {
                    handle.preview_hits = session
                        .preview_ids()
                        .iter()
                        .take(MAX_PREVIEW_HITS)
                        .map(|id| FfObjId::from(*id))
                        .collect();
                }
            }
        }
        handle.rebuild_geometry();
        let preview = FfToolPreview {
            path: if handle.preview_path.is_empty() {
                ptr::null()
            } else {
                handle.preview_path.as_ptr()
            },
            path_count: handle.preview_path.len(),
            hit_ids: if handle.preview_hits.is_empty() {
                ptr::null()
            } else {
                handle.preview_hits.as_ptr()
            },
            hit_count: handle.preview_hits.len(),
            valid: 1,
            reserved: 0,
        };
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, preview) };
        handle.preview_out = Some(out);
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_tool(tool);
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Finishes the gesture.
///
/// For the eraser the call is a size query while `cs` is null or `cap` is too
/// small: it returns [`ErrorCode::BufferFull`], writes the required size and
/// keeps the handle. A retry with enough room writes the canonical `ChangeSet`
/// and consumes the handle. For selection there is no change set: the call
/// fills `out_selection`, writes `written = 0` and consumes the handle at
/// once.
///
/// # Safety
///
/// `tool` must be a live handle, `cs` must be null or point to `cap` writable
/// bytes, `written` must be writable, and `out_selection` must be null or
/// writable.
#[allow(
    clippy::too_many_lines,
    reason = "the end entry point keeps the guard, size query, wrote-once rule and both session variants in one place"
)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_tool_end(
    tool: *mut FfTool,
    cs: *mut u8,
    cap: usize,
    written: *mut usize,
    out_selection: *mut FfSelection,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = 0 };
        let Some(handle) = (unsafe { tool_handle_mut(tool) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.consumed || handle.end_failed {
            return Err(ErrorCode::Protocol);
        }
        handle.invalidate_preview();
        handle.geometry_vertices.clear();
        handle.geometry_indices.clear();
        handle.geometry_batches.clear();
        let doc = handle.doc;
        let doc_id = handle.doc_id;
        let generation = handle.doc_generation;
        let owner = handle.owner;
        let outcome = (|| -> Result<(), ErrorCode> {
            check_doc(doc, doc_id, generation, owner)?;
            // SAFETY: the borrow guard keeps the document alive, and `check_doc`
            // proved thread and generation agreement.
            let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };
            match &mut handle.session {
                ToolSession::Eraser { eraser, state, .. } => {
                    if handle.cached_encoded.is_none() {
                        let plan = if state.is_pixel() {
                            state
                                .plan_pixel(*eraser, &doc_handle.document)
                                .map_err(tool_error_code)?
                        } else {
                            state.plan(*eraser)
                        };
                        let change = if let Some(mode) = state.pixel_mode() {
                            plan_pixel_to_change_set(
                                &mut doc_handle.document,
                                &plan,
                                mode,
                                &RegistryBrushResolver,
                            )
                            .map_err(ApplyError::code)?
                        } else {
                            plan_to_change_set(&mut doc_handle.document, &plan)
                                .map_err(ApplyError::code)?
                        };
                        let bytes = encode_change_set(&change).map_err(cbor_code)?;
                        handle.cached_encoded = Some(bytes);
                    }
                    let Some(bytes) = handle.cached_encoded.as_ref() else {
                        return Err(ErrorCode::Internal);
                    };
                    let needed = bytes.len();
                    // SAFETY: `written` is non-null and writable.
                    unsafe { *written = needed };
                    if cs.is_null() || cap < needed {
                        return Err(ErrorCode::BufferFull);
                    }
                    // SAFETY: `cs` points to at least `cap >= needed` writable bytes.
                    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), cs, needed) };
                    if !out_selection.is_null() {
                        // SAFETY: `out_selection` is writable.
                        unsafe { ptr::write(out_selection, empty_selection()) };
                    }
                    handle.consumed = true;
                    Ok(())
                }
                ToolSession::Selection { session, .. } => {
                    if out_selection.is_null() {
                        return Err(ErrorCode::InvalidArgument);
                    }
                    let selection = match session.as_ref() {
                        Some(session) => session.selection_result().map_err(tool_error_code)?,
                        None => Selection {
                            objects: Vec::new(),
                            bounds: fastform_api::Rect::new(0.0, 0.0, 0.0, 0.0),
                            handles: Vec::new(),
                            transform: fastform_api::Mat2x3::IDENTITY,
                        },
                    };
                    let converted = convert_selection(&selection)?;
                    drop(session.take());
                    // SAFETY: `out_selection` is writable.
                    unsafe { ptr::write(out_selection, converted) };
                    // SAFETY: `written` is writable.
                    unsafe { *written = 0 };
                    handle.consumed = true;
                    Ok(())
                }
            }
        })();
        match outcome {
            Ok(()) => Ok(()),
            Err(code) => {
                if code != ErrorCode::BufferFull {
                    handle.end_failed = true;
                }
                Err(code)
            }
        }
    }));
    match result {
        Ok(Ok(())) => {
            // SAFETY: the handle was marked consumed exactly once above.
            unsafe { retire_tool(tool) };
            ErrorCode::Ok as FfStatus
        }
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_tool(tool);
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Discards the session and consumes the handle without producing a change.
///
/// Passing null is a no-op.
///
/// # Safety
///
/// `tool` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_tool_cancel(tool: *mut FfTool) {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `tool` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { tool_handle_mut(tool) }) else {
            return false;
        };
        handle.ensure_thread();
        if handle.consumed {
            return false;
        }
        if let ToolSession::Selection {
            session: Some(session),
            ..
        } = &mut handle.session
        {
            session.abort();
        }
        handle.consumed = true;
        handle.invalidate_preview();
        handle.geometry_vertices.clear();
        handle.geometry_indices.clear();
        handle.geometry_batches.clear();
        true
    }));
    match result {
        Ok(true) => {
            // SAFETY: the handle was marked consumed exactly once above.
            unsafe { retire_tool(tool) };
        }
        Ok(false) => {}
        Err(_) => poison_tool(tool),
    }
}

/// Returns the borrowed preview geometry of the tool session.
///
/// The view is valid until the next `update`, `end` or `cancel`; the caller
/// never frees it.
///
/// # Safety
///
/// `tool` must be a live handle and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_tool_geometry(
    tool: *const FfTool,
    out: *mut FfGeometryView,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `tool` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { tool_handle_ref(tool) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.consumed || handle.end_failed {
            return Err(ErrorCode::Protocol);
        }
        check_doc(
            handle.doc,
            handle.doc_id,
            handle.doc_generation,
            handle.owner,
        )?;
        // SAFETY: `out` is writable by the contract above.
        unsafe {
            write_view(
                &handle.geometry_vertices,
                &handle.geometry_indices,
                &handle.geometry_batches,
                handle.geometry_bounds,
                out,
            );
        }
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_tool(tool.cast_mut());
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Validates the tool kind and parameters, resolving the default tolerance.
fn validate_params(kind: FfToolKind, params: FfToolParams) -> Result<(SelectMode, f32), ErrorCode> {
    if params.reserved != 0 || params.eraser_mode != 0 {
        return Err(ErrorCode::InvalidArgument);
    }
    if !params.tolerance.is_finite() || params.tolerance < 0.0 {
        return Err(ErrorCode::InvalidArgument);
    }
    let tolerance = if params.tolerance == 0.0 {
        DEFAULT_TOLERANCE
    } else {
        params.tolerance
    };
    let mode = match kind {
        FfToolKind::FF_TOOL_ERASER => {
            if params.selection_mode != 0 {
                return Err(ErrorCode::InvalidArgument);
            }
            SelectMode::Tap
        }
        FfToolKind::FF_TOOL_SELECTION => match params.selection_mode {
            0 => SelectMode::Tap,
            1 => SelectMode::Marquee,
            2 => SelectMode::Lasso,
            _ => return Err(ErrorCode::InvalidArgument),
        },
    };
    Ok((mode, tolerance))
}

/// A fully validated session request shared by v1 and v2 begin.
#[derive(Clone, Copy)]
enum ToolSpec {
    /// Object-level eraser (`M4`).
    Object {
        /// The hit tolerance in document units.
        tolerance: f32,
    },
    /// Selection tool (`M4`).
    Selection {
        /// The gesture mode.
        mode: SelectMode,
        /// The hit tolerance in document units.
        tolerance: f32,
    },
    /// Pixel eraser (`M5`).
    Pixel {
        /// `Split` or `Mask`.
        mode: EraseMode,
        /// The eraser radius in document points.
        radius: f32,
    },
}

/// Allocates one tool handle for a validated session.
fn allocate_tool(
    doc: *mut FfDoc,
    handle: &DocHandle,
    spec: ToolSpec,
    eraser: Option<&'static dyn fastform_api::Eraser>,
) -> *mut FfTool {
    let session = match spec {
        ToolSpec::Object { tolerance } => ToolSession::Eraser {
            eraser: eraser.expect("the eraser registry was checked"),
            state: EraserSession::new(),
            tolerance,
        },
        ToolSpec::Selection { mode, tolerance } => ToolSession::Selection {
            mode,
            tolerance,
            session: None,
        },
        ToolSpec::Pixel { mode, radius } => ToolSession::Eraser {
            eraser: eraser.expect("the eraser registry was checked"),
            state: EraserSession::new_pixel(mode, radius),
            tolerance: 0.0,
        },
    };
    let tool = Box::new(ToolHandle {
        doc,
        doc_id: handle.document.header().document_id,
        doc_generation: handle.document.generation(),
        owner: thread::current().id(),
        session,
        consumed: false,
        end_failed: false,
        poisoned: false,
        preview_out: None,
        preview_path: Vec::new(),
        preview_hits: Vec::new(),
        cached_encoded: None,
        geometry_vertices: Vec::new(),
        geometry_indices: Vec::new(),
        geometry_batches: Vec::new(),
        geometry_bounds: fastform_api::Rect::new(0.0, 0.0, 0.0, 0.0),
    });
    Box::into_raw(tool).cast::<FfTool>()
}

/// Validates the v2 parameters and resolves defaults (`design/50 §5.5`).
fn validate_v2_params(kind: FfToolKind, params: &FfToolParamsV2) -> Result<ToolSpec, ErrorCode> {
    if params.struct_version != 1 || params.reserved != [0, 0] {
        return Err(ErrorCode::InvalidArgument);
    }
    match kind {
        FfToolKind::FF_TOOL_SELECTION => {
            if params.eraser_mode != 0
                || params.eraser_strength != 0.0
                || params.eraser_radius != 0.0
            {
                return Err(ErrorCode::InvalidArgument);
            }
            let mode = match params.selection_mode {
                0 => SelectMode::Tap,
                1 => SelectMode::Marquee,
                2 => SelectMode::Lasso,
                _ => return Err(ErrorCode::InvalidArgument),
            };
            Ok(ToolSpec::Selection {
                mode,
                tolerance: validate_v2_tolerance(params.tolerance)?,
            })
        }
        FfToolKind::FF_TOOL_ERASER => match params.eraser_mode {
            0 => {
                if params.selection_mode != 0
                    || params.eraser_strength != 0.0
                    || params.eraser_radius != 0.0
                {
                    return Err(ErrorCode::InvalidArgument);
                }
                Ok(ToolSpec::Object {
                    tolerance: validate_v2_tolerance(params.tolerance)?,
                })
            }
            1 | 2 => {
                if params.selection_mode != 0 || params.tolerance != 0.0 {
                    return Err(ErrorCode::InvalidArgument);
                }
                let radius = validate_v2_radius(params.eraser_radius)?;
                let strength = params.eraser_strength;
                if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
                    return Err(ErrorCode::InvalidArgument);
                }
                if (strength - 1.0).abs() > 0.001 {
                    return Err(ErrorCode::Unsupported);
                }
                let mode = if params.eraser_mode == 1 {
                    EraseMode::Split
                } else {
                    EraseMode::Mask { strength }
                };
                Ok(ToolSpec::Pixel { mode, radius })
            }
            _ => Err(ErrorCode::InvalidArgument),
        },
    }
}

/// Resolves the selection/object tolerance (`0` -> `8.0`, else `(0, 128]`).
fn validate_v2_tolerance(tolerance: f32) -> Result<f32, ErrorCode> {
    if !tolerance.is_finite() || tolerance < 0.0 || tolerance > 128.0 {
        return Err(ErrorCode::InvalidArgument);
    }
    Ok(if tolerance == 0.0 {
        DEFAULT_TOLERANCE
    } else {
        tolerance
    })
}

/// Resolves the pixel radius (`0` -> `8.0`, else `[0.5, 128]`).
fn validate_v2_radius(radius: f32) -> Result<f32, ErrorCode> {
    if !radius.is_finite() {
        return Err(ErrorCode::InvalidArgument);
    }
    if radius == 0.0 {
        return Ok(DEFAULT_TOLERANCE);
    }
    if !(0.5..=128.0).contains(&radius) {
        return Err(ErrorCode::InvalidArgument);
    }
    Ok(radius)
}

/// Checks the borrow guard against the live document.
fn check_doc(
    doc: *mut FfDoc,
    doc_id: DocumentId,
    generation: u64,
    owner: ThreadId,
) -> Result<(), ErrorCode> {
    if doc.is_null() {
        return Err(ErrorCode::Protocol);
    }
    // SAFETY: the borrow guard keeps the document alive for the session.
    let handle = unsafe { &*doc.cast::<DocHandle>() };
    handle.ensure_thread();
    if thread::current().id() != owner {
        return Err(ErrorCode::Protocol);
    }
    if handle.poisoned {
        return Err(ErrorCode::Poisoned);
    }
    if !handle.tool_active {
        return Err(ErrorCode::Protocol);
    }
    if handle.document.header().document_id != doc_id {
        return Err(ErrorCode::Conflict);
    }
    if handle.document.generation() != generation {
        return Err(ErrorCode::Conflict);
    }
    Ok(())
}

/// Retires one consumed handle into the borrowed document.
///
/// # Safety
///
/// `tool` must be a non-null consumed handle that has not been retired yet.
unsafe fn retire_tool(tool: *mut FfTool) {
    if tool.is_null() {
        return;
    }
    // SAFETY: the pointer came from `Box::into_raw(ToolHandle)` and is not
    // referenced by any live borrow when this is called.
    let boxed = unsafe { Box::from_raw(tool.cast::<ToolHandle>()) };
    let doc = boxed.doc;
    if doc.is_null() {
        drop(boxed);
        return;
    }
    // SAFETY: the document outlives the borrowed tool by contract.
    let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };
    doc_handle.tool_active = false;
    doc_handle.retired_tools.push(boxed);
}

/// Sets the poisoned flag on a live tool handle.
fn poison_tool(tool: *mut FfTool) {
    if tool.is_null() {
        return;
    }
    // SAFETY: the pointer was valid inside the guarded closure.
    unsafe { (*tool.cast::<ToolHandle>()).poisoned = true };
}

/// Returns the handle behind `tool`, or `None` for null.
///
/// # Safety
///
/// `tool` must be null or a live handle.
unsafe fn tool_handle_mut<'a>(tool: *mut FfTool) -> Option<&'a mut ToolHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { (tool.cast::<ToolHandle>()).as_mut() }
}

/// Returns the handle behind `tool`, or `None` for null.
///
/// # Safety
///
/// `tool` must be null or a live handle.
unsafe fn tool_handle_ref<'a>(tool: *const FfTool) -> Option<&'a ToolHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { (tool.cast::<ToolHandle>()).as_ref() }
}

/// Maps a selection tool error onto the stable status codes.
fn tool_error_code(error: ToolError) -> ErrorCode {
    match error {
        ToolError::InvalidArgument => ErrorCode::InvalidArgument,
        ToolError::LimitExceeded => ErrorCode::LimitExceeded,
        ToolError::Unsupported => ErrorCode::Unsupported,
        ToolError::Internal => ErrorCode::Internal,
    }
}

/// Builds the empty selection result written for eraser sessions.
fn empty_selection() -> FfSelection {
    FfSelection {
        struct_version: 1,
        transform: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        ..FfSelection::default()
    }
}

/// Converts a core selection result into the C result.
fn convert_selection(selection: &Selection) -> Result<FfSelection, ErrorCode> {
    if selection.objects.len() > MAX_SELECTION_IDS
        || selection.handles.len() > MAX_SELECTION_HANDLES
    {
        return Err(ErrorCode::LimitExceeded);
    }
    let mut out = empty_selection();
    out.id_count = u32::try_from(selection.objects.len()).map_err(|_| ErrorCode::LimitExceeded)?;
    for (slot, id) in selection.objects.iter().enumerate() {
        out.ids[slot] = FfObjId::from(*id);
    }
    out.handle_count =
        u32::try_from(selection.handles.len()).map_err(|_| ErrorCode::LimitExceeded)?;
    for (slot, handle) in selection.handles.iter().enumerate() {
        out.handles[slot] = FfSelectionHandle {
            kind: handle.kind as u32,
            reserved: 0,
            x: handle.position.x,
            y: handle.position.y,
        };
    }
    let Rect { x, y, w, h } = selection.bounds;
    out.bounds_world = [x, y, w, h];
    out.transform = selection.transform.m;
    Ok(out)
}

/// Starts one M5 tool session (`ff_tool_begin_v2`, module-local until M5a-05).
///
/// # Safety
///
/// `doc` must be a live handle, `params` must point to a readable
/// [`FfToolParamsV2`], and `out` must be writable.
#[allow(
    dead_code,
    reason = "the M5 symbol stays module-local until the ABI promotion in M5a-05"
)]
pub(crate) unsafe extern "C" fn ff_tool_begin_v2(
    doc: *mut FfDoc,
    kind: FfToolKind,
    params: *const FfToolParamsV2,
    out: *mut *mut FfTool,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if params.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `params` is readable by the contract above.
    let raw = unsafe { *params };
    begin_v2_inner(doc, kind, &raw, None, out)
}

/// Internal entry point shared by the C symbol and module tests.
fn begin_v2_inner(
    doc: *mut FfDoc,
    kind: FfToolKind,
    params: &FfToolParamsV2,
    eraser_override: Option<&'static dyn fastform_api::Eraser>,
    out: *mut *mut FfTool,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the caller's contract.
    unsafe { *out = ptr::null_mut() };
    let spec = match validate_v2_params(kind, params) {
        Ok(spec) => spec,
        Err(code) => return code as FfStatus,
    };
    let eraser = match kind {
        FfToolKind::FF_TOOL_ERASER => {
            let resolved = match eraser_override {
                Some(eraser) => Some(eraser),
                None => registry_eraser(PluginIdRef(ERASER_ID)),
            };
            let Some(eraser) = resolved else {
                return ErrorCode::Unsupported as FfStatus;
            };
            if let ToolSpec::Pixel { mode, .. } = &spec
                && !eraser.supports_pixel(*mode)
            {
                return ErrorCode::Unsupported as FfStatus;
            }
            Some(eraser)
        }
        FfToolKind::FF_TOOL_SELECTION => None,
    };
    crate::with_doc(doc, false, |handle| {
        let pointer = allocate_tool(doc, handle, spec, eraser);
        handle.tool_active = true;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = pointer };
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::mem::{align_of, size_of};
    use std::ptr;

    use super::*;
    use fastform_api::{
        ActorId, ActorRecord, Color, DecodedDocument, DocumentHeader, DocumentId, EditPlan,
        EraseMode, Eraser as ApiEraser, EraserId, Hit, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op,
        OrderKey, Payload, PluginId, PluginRef, PrefixVersion, Probe, Rect, Sample, StrokePayload,
        StrokeStyle, decode_change_set,
    };
    use fastform_core::Document;

    const OK: FfStatus = 0;
    const INVALID_ARGUMENT: FfStatus = 2;
    const UNSUPPORTED: FfStatus = 3;
    const LIMIT_EXCEEDED: FfStatus = 4;
    const BUFFER_FULL: FfStatus = 11;
    const PROTOCOL: FfStatus = 13;

    const BRUSH_ID: &str = "com.fastform.brush.pencil";

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn id(counter: u64) -> ObjId {
        ObjId::new(actor(), counter).expect("valid object id")
    }

    fn ff_id(counter: u64) -> FfObjId {
        FfObjId { actor: 1, counter }
    }

    fn key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
    }

    fn header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([9; 16]),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: actor(),
                name: None,
                color: None,
                next_counter: 1_000_000,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        }
    }

    fn sample(x: f32, y: f32, t_micros: u64) -> Sample {
        Sample::new(x, y, 0.5, 0.0, 0.0, t_micros)
    }

    fn brush_ref() -> PluginRef {
        PluginRef {
            id: PluginId::new(BRUSH_ID).expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        }
    }

    fn unknown_brush_ref() -> PluginRef {
        PluginRef {
            id: PluginId::new("com.example.unknown").expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        }
    }

    fn bounds_for(samples: &[Sample]) -> Rect {
        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for point in samples {
            left = left.min(point.x);
            top = top.min(point.y);
            right = right.max(point.x);
            bottom = bottom.max(point.y);
        }
        Rect::new(left, top, right - left, bottom - top)
    }

    fn stroke_record(
        counter: u64,
        pos: &str,
        samples: Vec<Sample>,
        size: f32,
        brush: PluginRef,
    ) -> ObjectRecord {
        let bounds = bounds_for(&samples);
        ObjectRecord {
            id: id(counter),
            parent: ObjId::ROOT,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds,
            payload: Payload::Stroke(StrokePayload {
                brush,
                seed: 7,
                samples,
                style: StrokeStyle {
                    size,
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

    /// An owned FFI document handle backed by a decoded fixture.
    struct TestDoc(*mut FfDoc);

    impl TestDoc {
        fn open(objects: Vec<ObjectRecord>) -> Self {
            let decoded = DecodedDocument {
                header: header(),
                objects,
                tombstones: Vec::new(),
                resources: Vec::new(),
                unknown: Vec::new(),
            };
            let document = Document::from_decoded(decoded, Vec::new()).expect("fixture opens");
            Self(crate::allocate_doc_handle(document))
        }

        fn as_mut(&self) -> *mut FfDoc {
            self.0
        }

        fn generation(&self) -> u64 {
            // SAFETY: the handle is live.
            unsafe { crate::ff_doc_generation(self.0) }
        }

        fn object_count(&self) -> u64 {
            // SAFETY: the handle is live.
            unsafe { crate::ff_doc_object_count(self.0) }
        }
    }

    impl Drop for TestDoc {
        fn drop(&mut self) {
            // SAFETY: the fixture owns one handle and frees it once.
            unsafe { crate::ff_doc_free(self.0) };
        }
    }

    fn pixel_params(mode: u32) -> FfToolParamsV2 {
        FfToolParamsV2 {
            struct_version: 1,
            selection_mode: 0,
            eraser_mode: mode,
            eraser_strength: 1.0,
            eraser_radius: 0.0,
            tolerance: 0.0,
            reserved: [0, 0],
        }
    }

    fn selection_params(mode: u32, tolerance: f32) -> FfToolParamsV2 {
        FfToolParamsV2 {
            struct_version: 1,
            selection_mode: mode,
            eraser_mode: 0,
            eraser_strength: 0.0,
            eraser_radius: 0.0,
            tolerance,
            reserved: [0, 0],
        }
    }

    fn object_params(tolerance: f32) -> FfToolParamsV2 {
        FfToolParamsV2 {
            struct_version: 1,
            selection_mode: 0,
            eraser_mode: 0,
            eraser_strength: 0.0,
            eraser_radius: 0.0,
            tolerance,
            reserved: [0, 0],
        }
    }

    fn begin_v2_kind(
        doc: &TestDoc,
        kind: FfToolKind,
        params: &FfToolParamsV2,
        eraser: Option<&'static dyn ApiEraser>,
    ) -> Result<*mut FfTool, FfStatus> {
        let mut out = ptr::null_mut();
        let status = begin_v2_inner(doc.as_mut(), kind, params, eraser, &raw mut out);
        if status == OK {
            assert!(!out.is_null());
            Ok(out)
        } else {
            assert!(out.is_null(), "a failed begin must not return a handle");
            Err(status)
        }
    }

    fn begin_pixel(
        doc: &TestDoc,
        params: &FfToolParamsV2,
        eraser: Option<&'static dyn ApiEraser>,
    ) -> Result<*mut FfTool, FfStatus> {
        begin_v2_kind(doc, FfToolKind::FF_TOOL_ERASER, params, eraser)
    }

    fn update_into(tool: *mut FfTool, samples: &[Sample], preview: &mut FfToolPreview) -> FfStatus {
        // SAFETY: `tool` and `preview` are live and the slice is valid.
        unsafe {
            ff_tool_update(
                tool,
                if samples.is_empty() {
                    ptr::null()
                } else {
                    samples.as_ptr()
                },
                samples.len(),
                preview,
            )
        }
    }

    fn update(tool: *mut FfTool, samples: &[Sample]) -> (FfStatus, FfToolPreview) {
        let mut preview = FfToolPreview::default();
        let status = update_into(tool, samples, &mut preview);
        (status, preview)
    }

    fn preview_hit_ids(preview: &FfToolPreview) -> Vec<FfObjId> {
        if preview.hit_count == 0 {
            return Vec::new();
        }
        assert!(!preview.hit_ids.is_null());
        // SAFETY: `hit_ids` holds `hit_count` readable ids until the next call.
        unsafe { std::slice::from_raw_parts(preview.hit_ids, preview.hit_count) }.to_vec()
    }

    fn end_raw(tool: *mut FfTool, cs: *mut u8, cap: usize) -> (FfStatus, usize) {
        let mut written = 0_usize;
        // SAFETY: `tool` is live; `written` and optional buffer are valid.
        let status = unsafe { ff_tool_end(tool, cs, cap, &raw mut written, ptr::null_mut()) };
        (status, written)
    }

    fn end_with_retry(tool: *mut FfTool) -> (FfStatus, Vec<u8>) {
        let (status, needed) = end_raw(tool, ptr::null_mut(), 0);
        if status != BUFFER_FULL {
            return (status, Vec::new());
        }
        assert!(needed > 0);
        let mut buffer = vec![0_u8; needed];
        let mut written = 0_usize;
        // SAFETY: the buffer is writable and large enough; `written` is writable.
        let status = unsafe {
            ff_tool_end(
                tool,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
                ptr::null_mut(),
            )
        };
        if status == OK {
            assert_eq!(written, needed);
            buffer.truncate(written);
        }
        (status, buffer)
    }

    struct NoPixelEraser;

    impl ApiEraser for NoPixelEraser {
        fn id(&self) -> EraserId {
            EraserId("com.example.nopixel")
        }

        fn hit_test(&self, _doc: &dyn DocView, _probe: Probe) -> Vec<Hit> {
            Vec::new()
        }

        fn plan(&self, _hits: &[Hit], _mode: EraseMode) -> EditPlan {
            EditPlan {
                ops: Vec::new(),
                confidence: 0.0,
            }
        }
    }

    static NO_PIXEL_ERASER: NoPixelEraser = NoPixelEraser;

    struct FailingEraser;

    impl ApiEraser for FailingEraser {
        fn id(&self) -> EraserId {
            EraserId("com.example.failing")
        }

        fn hit_test(&self, _doc: &dyn DocView, _probe: Probe) -> Vec<Hit> {
            Vec::new()
        }

        fn plan(&self, _hits: &[Hit], _mode: EraseMode) -> EditPlan {
            EditPlan {
                ops: Vec::new(),
                confidence: 0.0,
            }
        }

        fn supports_pixel(&self, mode: EraseMode) -> bool {
            matches!(mode, EraseMode::Split | EraseMode::Mask { .. })
        }

        fn plan_pixel(
            &self,
            _doc: &dyn DocView,
            _hits: &[Hit],
            _path: &[Sample],
            _mode: EraseMode,
            _radius: f32,
        ) -> Result<EditPlan, ToolError> {
            Err(ToolError::Unsupported)
        }
    }

    static FAILING_ERASER: FailingEraser = FailingEraser;

    #[test]
    fn eraser_begin_pixel_mode_requires_supports_pixel() {
        let doc = TestDoc::open(Vec::new());
        for mode in [1_u32, 2] {
            let params = pixel_params(mode);
            assert_eq!(
                begin_pixel(&doc, &params, Some(&NO_PIXEL_ERASER)).unwrap_err(),
                ErrorCode::Unsupported as FfStatus
            );
        }
        // The same fake rejects pixel plan execution only through begin.
        let mut out = ptr::null_mut();
        let params = pixel_params(1);
        let status = unsafe {
            ff_tool_begin_v2(
                doc.as_mut(),
                FfToolKind::FF_TOOL_ERASER,
                &raw const params,
                &raw mut out,
            )
        };
        assert_eq!(status, OK, "the real registry eraser supports pixel modes");
        unsafe { ff_tool_cancel(out) };
    }

    #[test]
    fn pixel_eraser_skips_missing_brush_in_ffi() {
        let doc = TestDoc::open(vec![stroke_record(
            2,
            "A",
            vec![
                sample(5.0, -2.0, 0),
                sample(5.0, 0.0, 1),
                sample(5.0, 2.0, 2),
            ],
            2.0,
            unknown_brush_ref(),
        )]);
        let tool = begin_pixel(&doc, &pixel_params(1), None).expect("pixel begin");
        let (status, preview) = update(tool, &[sample(0.0, 0.0, 3), sample(10.0, 0.0, 4)]);
        assert_eq!(status, OK);
        assert_eq!(preview.valid, 1);
        assert_eq!(preview.path_count, 0);
        assert_eq!(preview_hit_ids(&preview), Vec::new());

        let (status, bytes) = end_with_retry(tool);
        assert_eq!(status, OK);
        let change = decode_change_set(&bytes).expect("change set decodes");
        assert!(
            change.ops.is_empty(),
            "missing-brush strokes are never planned"
        );
        // Applying the empty set leaves generation and objects untouched.
        // SAFETY: doc and bytes are live.
        assert_eq!(
            unsafe { crate::ff_doc_apply(doc.as_mut(), bytes.as_ptr(), bytes.len()) },
            OK
        );
        assert_eq!(doc.generation(), 0);
        assert_eq!(doc.object_count(), 1);
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one table-driven test covers every validated v2 field"
    )]
    fn tool_begin_v2_rejects_invalid_eraser_values() {
        assert_eq!(size_of::<FfToolParamsV2>(), 32);
        assert_eq!(align_of::<FfToolParamsV2>(), 4);
        let doc = TestDoc::open(Vec::new());

        let check_ok = |kind: FfToolKind, params: FfToolParamsV2| {
            let tool = begin_v2_kind(&doc, kind, &params, None)
                .unwrap_or_else(|code| panic!("valid params {kind:?} {params:?}: {code}"));
            // SAFETY: the handle is live and cancelled once.
            unsafe { ff_tool_cancel(tool) };
        };
        let check_err = |kind: FfToolKind, params: FfToolParamsV2, expected: FfStatus| {
            assert_eq!(
                begin_v2_kind(&doc, kind, &params, None).unwrap_err(),
                expected,
                "kind={kind:?} params={params:?}"
            );
        };

        let mut out = ptr::null_mut();
        // SAFETY: null pointers are the deliberate test input.
        assert_eq!(
            unsafe {
                ff_tool_begin_v2(
                    doc.as_mut(),
                    FfToolKind::FF_TOOL_ERASER,
                    ptr::null(),
                    &raw mut out,
                )
            },
            INVALID_ARGUMENT
        );
        assert!(out.is_null());
        let params = pixel_params(1);
        // SAFETY: null pointers are the deliberate test input.
        assert_eq!(
            unsafe {
                ff_tool_begin_v2(
                    doc.as_mut(),
                    FfToolKind::FF_TOOL_ERASER,
                    &raw const params,
                    ptr::null_mut(),
                )
            },
            INVALID_ARGUMENT
        );

        for mut params in [
            pixel_params(1),
            selection_params(0, 0.0),
            object_params(0.0),
        ] {
            params.struct_version = 2;
            check_err(FfToolKind::FF_TOOL_ERASER, params, INVALID_ARGUMENT);
        }
        for mut params in [
            pixel_params(1),
            selection_params(0, 0.0),
            object_params(0.0),
        ] {
            params.reserved = [1, 0];
            check_err(FfToolKind::FF_TOOL_ERASER, params, INVALID_ARGUMENT);
        }
        for mut params in [
            pixel_params(1),
            selection_params(0, 0.0),
            object_params(0.0),
        ] {
            params.reserved = [0, 1];
            check_err(FfToolKind::FF_TOOL_ERASER, params, INVALID_ARGUMENT);
        }

        // Invalid mode values.
        for mode in [3_u32, 4, 99] {
            check_err(
                FfToolKind::FF_TOOL_ERASER,
                pixel_params(mode),
                INVALID_ARGUMENT,
            );
        }

        // Selection validation.
        for tolerance in [0.0_f32, 1.0, 128.0] {
            check_ok(
                FfToolKind::FF_TOOL_SELECTION,
                selection_params(0, tolerance),
            );
        }
        for tolerance in [-1.0_f32, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 129.0] {
            check_err(
                FfToolKind::FF_TOOL_SELECTION,
                selection_params(0, tolerance),
                INVALID_ARGUMENT,
            );
        }
        for mode in [0_u32, 1, 2] {
            check_ok(FfToolKind::FF_TOOL_SELECTION, selection_params(mode, 0.0));
        }
        check_err(
            FfToolKind::FF_TOOL_SELECTION,
            selection_params(3, 0.0),
            INVALID_ARGUMENT,
        );
        let mut sel_with_eraser_mode = selection_params(0, 0.0);
        sel_with_eraser_mode.eraser_mode = 1;
        check_err(
            FfToolKind::FF_TOOL_SELECTION,
            sel_with_eraser_mode,
            INVALID_ARGUMENT,
        );
        let mut sel_with_strength = selection_params(0, 0.0);
        sel_with_strength.eraser_strength = 1.0;
        check_err(
            FfToolKind::FF_TOOL_SELECTION,
            sel_with_strength,
            INVALID_ARGUMENT,
        );
        let mut sel_with_radius = selection_params(0, 0.0);
        sel_with_radius.eraser_radius = 8.0;
        check_err(
            FfToolKind::FF_TOOL_SELECTION,
            sel_with_radius,
            INVALID_ARGUMENT,
        );

        // Object eraser validation.
        for tolerance in [0.0_f32, 1.0, 128.0] {
            check_ok(FfToolKind::FF_TOOL_ERASER, object_params(tolerance));
        }
        for tolerance in [-0.5_f32, f32::NAN, f32::INFINITY, 129.0] {
            check_err(
                FfToolKind::FF_TOOL_ERASER,
                object_params(tolerance),
                INVALID_ARGUMENT,
            );
        }
        let mut obj_selection_mode = object_params(0.0);
        obj_selection_mode.selection_mode = 1;
        check_err(
            FfToolKind::FF_TOOL_ERASER,
            obj_selection_mode,
            INVALID_ARGUMENT,
        );
        let mut obj_strength = object_params(0.0);
        obj_strength.eraser_strength = 1.0;
        check_err(FfToolKind::FF_TOOL_ERASER, obj_strength, INVALID_ARGUMENT);
        let mut obj_radius = object_params(0.0);
        obj_radius.eraser_radius = 8.0;
        check_err(FfToolKind::FF_TOOL_ERASER, obj_radius, INVALID_ARGUMENT);

        // Pixel validation for Split and Mask.
        for mode in [1_u32, 2] {
            let mut params = pixel_params(mode);
            params.eraser_radius = 0.0;
            check_ok(FfToolKind::FF_TOOL_ERASER, params);
            for radius in [0.5_f32, 1.0, 128.0] {
                let mut params = pixel_params(mode);
                params.eraser_radius = radius;
                check_ok(FfToolKind::FF_TOOL_ERASER, params);
            }
            for strength in [0.9995_f32, 1.0] {
                let mut params = pixel_params(mode);
                params.eraser_strength = strength;
                check_ok(FfToolKind::FF_TOOL_ERASER, params);
            }
            let mut bad_selection = pixel_params(mode);
            bad_selection.selection_mode = 1;
            check_err(FfToolKind::FF_TOOL_ERASER, bad_selection, INVALID_ARGUMENT);
            for tolerance in [8.0_f32, 0.0001, -1.0, f32::NAN] {
                let mut params = pixel_params(mode);
                params.tolerance = tolerance;
                check_err(FfToolKind::FF_TOOL_ERASER, params, INVALID_ARGUMENT);
            }
            for radius in [0.4_f32, 128.1, -1.0, f32::NAN, f32::INFINITY] {
                let mut params = pixel_params(mode);
                params.eraser_radius = radius;
                check_err(FfToolKind::FF_TOOL_ERASER, params, INVALID_ARGUMENT);
            }
            for strength in [
                -0.1_f32,
                1.01,
                1.1,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
            ] {
                let mut params = pixel_params(mode);
                params.eraser_strength = strength;
                check_err(FfToolKind::FF_TOOL_ERASER, params, INVALID_ARGUMENT);
            }
            for strength in [0.0_f32, 0.5, 0.99] {
                let mut params = pixel_params(mode);
                params.eraser_strength = strength;
                check_err(FfToolKind::FF_TOOL_ERASER, params, UNSUPPORTED);
            }
        }
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one guard-matrix test exercises every session-blocked API"
    )]
    fn tool_begin_v2_borrows_document_and_blocks_mutations() {
        let doc = TestDoc::open(vec![
            stroke_record(
                2,
                "A",
                vec![sample(0.0, 0.0, 0), sample(10.0, 0.0, 1)],
                2.0,
                brush_ref(),
            ),
            stroke_record(
                3,
                "B",
                vec![sample(20.0, 0.0, 0), sample(30.0, 0.0, 1)],
                2.0,
                brush_ref(),
            ),
        ]);
        let generation = doc.generation();

        let delete_id = ff_id(2);
        let mut edit: *mut crate::FfEdit = ptr::null_mut();
        // SAFETY: doc and id are live; edit pointer is writable.
        assert_eq!(
            unsafe {
                crate::ff_edit_delete(
                    doc.as_mut(),
                    (&raw const delete_id).cast(),
                    1,
                    &raw mut edit,
                )
            },
            OK
        );
        assert!(!edit.is_null());

        let brush = crate::FfBrushParams {
            size: 4.0,
            opacity: 1.0,
            color: 0xff00_0000,
            reserved: 0,
        };
        let mut stroke: *mut crate::FfStroke = ptr::null_mut();
        // SAFETY: params and out are valid.
        assert_eq!(
            unsafe { crate::ff_stroke_begin(&raw const brush, ptr::null(), 0, 7, &raw mut stroke) },
            OK
        );
        let pushed = [sample(1.0, 1.0, 1_000), sample(2.0, 2.0, 2_000)];
        // SAFETY: stroke and sample slice are live.
        assert_eq!(
            unsafe { crate::ff_stroke_push(stroke, pushed.as_ptr(), pushed.len()) },
            OK
        );

        let tool = begin_pixel(&doc, &pixel_params(1), None).expect("pixel v2 session starts");

        let empty = crate::empty_change_set();
        // SAFETY: the handle and byte slice are valid.
        assert_eq!(
            unsafe { crate::ff_doc_apply(doc.as_mut(), empty.as_ptr(), empty.len()) },
            PROTOCOL
        );
        // SAFETY: the handle is live.
        assert_eq!(unsafe { crate::ff_doc_undo(doc.as_mut()) }, PROTOCOL);
        // SAFETY: the handle is live.
        assert_eq!(unsafe { crate::ff_doc_redo(doc.as_mut()) }, PROTOCOL);

        let mut refused: *mut crate::FfEdit = ptr::null_mut();
        let refused_id = ff_id(3);
        // SAFETY: doc and id are live; refused pointer is writable.
        assert_eq!(
            unsafe {
                crate::ff_edit_delete(
                    doc.as_mut(),
                    (&raw const refused_id).cast(),
                    1,
                    &raw mut refused,
                )
            },
            PROTOCOL
        );
        assert!(refused.is_null());
        // SAFETY: the pre-existing edit handle is live.
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, PROTOCOL);

        let mut written = 0_usize;
        // SAFETY: doc and stroke are live; written is writable.
        assert_eq!(
            unsafe {
                crate::ff_stroke_finish(doc.as_mut(), stroke, ptr::null_mut(), 0, &raw mut written)
            },
            PROTOCOL
        );
        // SAFETY: doc and written are live.
        assert_eq!(
            unsafe { crate::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut written) },
            PROTOCOL
        );

        let viewport = [0.0_f32, 0.0, 100.0, 100.0];
        let mut scene: crate::FfSceneView = unsafe { std::mem::zeroed() };
        // SAFETY: doc, viewport and scene are valid.
        assert_eq!(
            unsafe { crate::ff_scene_build_v2(doc.as_mut(), viewport.as_ptr(), &raw mut scene) },
            PROTOCOL
        );
        let mut hits = [ff_id(2); 1];
        let mut hit_count = 0_usize;
        // SAFETY: doc and outputs are valid.
        assert_eq!(
            unsafe {
                crate::ff_doc_hit_test(
                    doc.as_mut(),
                    5.0,
                    5.0,
                    8.0,
                    hits.as_mut_ptr(),
                    hits.len(),
                    &raw mut hit_count,
                )
            },
            PROTOCOL
        );
        let new_id = [9_u8; 16];
        let mut cloned: *mut FfDoc = ptr::null_mut();
        // SAFETY: doc, id and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_clone(doc.as_mut(), new_id.as_ptr(), &raw mut cloned) },
            PROTOCOL
        );
        assert!(cloned.is_null());
        let resource = [0_u8; 32];
        let mut buffer = [0_u8; 8];
        let mut resource_written = 0_usize;
        // SAFETY: doc, id, buffer and output are valid.
        assert_eq!(
            unsafe {
                crate::ff_resource_read(
                    doc.as_mut(),
                    resource.as_ptr(),
                    0,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut resource_written,
                )
            },
            PROTOCOL
        );

        // Pure reads stay available and do not mutate the document.
        assert_eq!(doc.generation(), generation);
        assert_eq!(doc.object_count(), 2);
        let mut bounds = [0.0_f32; 4];
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_bounds(doc.as_mut(), bounds.as_mut_ptr()) },
            OK
        );
        let mut history: crate::FfHistoryView = unsafe { std::mem::zeroed() };
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_history(doc.as_mut(), &raw mut history) },
            OK
        );
        assert_eq!(history.generation, generation);
        let mut info: crate::FfObjInfo = unsafe { std::mem::zeroed() };
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_object_info(doc.as_mut(), ff_id(2), &raw mut info) },
            OK
        );
        let zero_info = unsafe { std::mem::zeroed::<crate::FfObjInfo>() };
        let mut infos = [zero_info; 2];
        let ids = [ff_id(2), ff_id(3)];
        let mut infos_written = 0_usize;
        let mut missing = 0_usize;
        // SAFETY: doc, ids and outputs are valid.
        assert_eq!(
            unsafe {
                crate::ff_doc_object_infos(
                    doc.as_mut(),
                    ids.as_ptr(),
                    ids.len(),
                    infos.as_mut_ptr(),
                    infos.len(),
                    &raw mut infos_written,
                    &raw mut missing,
                )
            },
            OK
        );
        assert_eq!(infos_written, 2);
        let root = FfObjId {
            actor: 0,
            counter: 0,
        };
        let mut child_ids = [ff_id(0); 2];
        let mut child_count = 0_usize;
        // SAFETY: doc and outputs are valid.
        assert_eq!(
            unsafe {
                crate::ff_doc_children(
                    doc.as_mut(),
                    root,
                    child_ids.as_mut_ptr(),
                    child_ids.len(),
                    &raw mut child_count,
                )
            },
            OK
        );
        assert_eq!(child_count, 2);
        let mut selection_bounds = [0.0_f32; 4];
        // SAFETY: doc, ids and out are valid.
        assert_eq!(
            unsafe {
                crate::ff_doc_selection_bounds(
                    doc.as_mut(),
                    ids.as_ptr(),
                    ids.len(),
                    selection_bounds.as_mut_ptr(),
                )
            },
            OK
        );
        let mut query_ids = [ff_id(0); 2];
        let mut query_count = 0_usize;
        // SAFETY: doc, viewport and outputs are valid.
        assert_eq!(
            unsafe {
                crate::ff_doc_query(
                    doc.as_mut(),
                    viewport.as_ptr(),
                    query_ids.as_mut_ptr(),
                    query_ids.len(),
                    &raw mut query_count,
                )
            },
            OK
        );
        let mut replica: crate::FfReplica = unsafe { std::mem::zeroed() };
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_replica(doc.as_mut(), &raw mut replica) },
            OK
        );
        assert_eq!(doc.generation(), generation);
        assert_eq!(doc.object_count(), 2);

        // Cancel releases the guard; the pre-existing edit is still usable.
        // SAFETY: the session handle is live and cancelled once.
        unsafe { crate::ff_tool_cancel(tool) };
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, OK);
        assert_eq!(doc.object_count(), 1);
        // SAFETY: the stroke handle is still live after the refused finish.
        unsafe { crate::ff_stroke_abort(stroke) };
        // SAFETY: the stroke handle is freed once.
        unsafe { crate::ff_stroke_free(stroke) };
    }

    #[test]
    fn tool_end_v2_size_query_does_not_consume() {
        let doc = TestDoc::open(vec![stroke_record(
            2,
            "A",
            vec![
                sample(5.0, -2.0, 0),
                sample(5.0, 0.0, 1),
                sample(5.0, 2.0, 2),
            ],
            2.0,
            brush_ref(),
        )]);
        let tool = begin_pixel(&doc, &pixel_params(1), None).expect("pixel begin");
        let (status, preview) = update(tool, &[sample(0.0, 0.0, 3), sample(10.0, 0.0, 4)]);
        assert_eq!(status, OK);
        assert_eq!(preview.valid, 1);
        assert_eq!(preview.path_count, 0, "eraser preview carries no path");
        assert!(preview.path.is_null());
        assert_eq!(preview_hit_ids(&preview), vec![ff_id(2)]);

        let mut first = 0_usize;
        let mut second = 0_usize;
        // SAFETY: the handle is live and both counters are writable.
        assert_eq!(
            unsafe { ff_tool_end(tool, ptr::null_mut(), 0, &raw mut first, ptr::null_mut()) },
            BUFFER_FULL
        );
        assert!(first > 0);
        // SAFETY: the handle is live and both counters are writable.
        assert_eq!(
            unsafe { ff_tool_end(tool, ptr::null_mut(), 0, &raw mut second, ptr::null_mut()) },
            BUFFER_FULL
        );
        assert_eq!(
            first, second,
            "the size query is stable and keeps the handle"
        );

        let mut tiny = [0xAA_u8; 4];
        let mut small = 0_usize;
        // SAFETY: the small buffer is writable and must stay untouched.
        assert_eq!(
            unsafe {
                ff_tool_end(
                    tool,
                    tiny.as_mut_ptr(),
                    tiny.len(),
                    &raw mut small,
                    ptr::null_mut(),
                )
            },
            BUFFER_FULL
        );
        assert_eq!(small, first);
        assert_eq!(tiny, [0xAA_u8; 4]);

        let mut buffer = vec![0_u8; first];
        let mut written = 0_usize;
        // SAFETY: the buffer is large enough; written is writable.
        assert_eq!(
            unsafe {
                ff_tool_end(
                    tool,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                    ptr::null_mut(),
                )
            },
            OK
        );
        assert_eq!(written, first);
        buffer.truncate(written);
        let change = decode_change_set(&buffer).expect("change set decodes");
        assert_eq!(change.ops.len(), 4, "one Remove and three Add fragments");
        assert!(matches!(change.ops[0], Op::Remove { id: removed } if removed == id(2)));
        let adds = change
            .ops
            .iter()
            .filter(|op| matches!(op, Op::Add { .. }))
            .count();
        assert_eq!(adds, 3);

        // The handle is consumed.
        let (status, _) = update(tool, &[sample(0.0, 0.0, 9)]);
        assert_eq!(status, PROTOCOL);
        let (status, _) = end_raw(tool, ptr::null_mut(), 0);
        assert_eq!(status, PROTOCOL);

        // SAFETY: doc and bytes are live; the session released the guard.
        assert_eq!(
            unsafe { crate::ff_doc_apply(doc.as_mut(), buffer.as_ptr(), buffer.len()) },
            OK
        );
        assert_eq!(doc.object_count(), 3);
        assert_eq!(doc.generation(), 1);
    }

    #[test]
    fn tool_end_v2_error_sets_end_failed_blocks_update() {
        let doc = TestDoc::open(Vec::new());
        let tool = begin_pixel(&doc, &pixel_params(1), Some(&FAILING_ERASER)).expect("begin");
        let (status, preview) = update(tool, &[sample(1.0, 1.0, 0)]);
        assert_eq!(status, OK);
        assert_eq!(preview.valid, 1);

        let (status, written) = end_raw(tool, ptr::null_mut(), 0);
        assert_eq!(status, UNSUPPORTED);
        assert_eq!(written, 0);

        let (status, preview) = update(tool, &[sample(2.0, 2.0, 1)]);
        assert_eq!(status, PROTOCOL);
        assert_eq!(preview.valid, 0);
        let mut geometry: crate::FfGeometryView = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is live and geometry is writable.
        assert_eq!(
            unsafe { ff_tool_geometry(tool, &raw mut geometry) },
            PROTOCOL
        );
        let (status, written) = end_raw(tool, ptr::null_mut(), 0);
        assert_eq!(status, PROTOCOL);
        assert_eq!(written, 0);

        // Cancel consumes the failed handle; a repeat cancel is a no-op.
        // SAFETY: the handle is live and cancelled once.
        unsafe { ff_tool_cancel(tool) };
        // SAFETY: repeated cancel is documented as a no-op.
        unsafe { ff_tool_cancel(tool) };
        let (status, _) = update(tool, &[sample(3.0, 3.0, 2)]);
        assert_eq!(status, PROTOCOL);
        assert_eq!(doc.generation(), 0);
        assert_eq!(doc.object_count(), 0);
    }

    #[test]
    fn tool_update_path_limit_is_atomic() {
        let doc = TestDoc::open(vec![stroke_record(
            2,
            "A",
            vec![sample(0.0, 0.0, 0), sample(10.0, 0.0, 1)],
            2.0,
            brush_ref(),
        )]);
        let tool = begin_pixel(&doc, &pixel_params(1), None).expect("pixel begin");
        let batch: Vec<Sample> = (0..fastform_core::tools::eraser::MAX_PIXEL_PATH)
            .map(|index| sample(0.0, 0.0, u64::try_from(index).expect("fits")))
            .collect();
        let mut preview = FfToolPreview::default();
        assert_eq!(update_into(tool, &batch, &mut preview), OK);
        assert_eq!(preview.valid, 1);
        assert_eq!(preview.path_count, 0);
        {
            // SAFETY: the tool handle is live.
            let handle = unsafe { tool_handle_mut(tool) }.expect("tool handle");
            match &handle.session {
                ToolSession::Eraser { state, .. } => {
                    assert_eq!(
                        state.path().len(),
                        fastform_core::tools::eraser::MAX_PIXEL_PATH
                    );
                }
                ToolSession::Selection { .. } => panic!("pixel session is an eraser"),
            }
        }

        let extra = [sample(1.0, 1.0, 9_999)];
        assert_eq!(
            update_into(tool, &extra, &mut preview),
            LIMIT_EXCEEDED,
            "the 4097th sample is rejected"
        );
        assert_eq!(preview.valid, 0, "the previous preview is invalidated");
        {
            // SAFETY: the tool handle is live.
            let handle = unsafe { tool_handle_mut(tool) }.expect("tool handle");
            match &handle.session {
                ToolSession::Eraser { state, .. } => {
                    assert_eq!(
                        state.path().len(),
                        fastform_core::tools::eraser::MAX_PIXEL_PATH,
                        "the rejected batch does not grow the path"
                    );
                }
                ToolSession::Selection { .. } => panic!("pixel session is an eraser"),
            }
        }
        assert_eq!(doc.generation(), 0);
        assert_eq!(doc.object_count(), 1);
        // SAFETY: the session handle is live and cancelled once.
        unsafe { ff_tool_cancel(tool) };
    }
}
