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
    DocView, DocumentId, ErrorCode, PluginIdRef, Rect, Sample, SelectMode, Selection, ToolError,
    Vertex, encode_change_set,
};
use fastform_compose::eraser as registry_eraser;
use fastform_core::ApplyError;
use fastform_core::tools::eraser::{EraserSession, plan_to_change_set};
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
    crate::with_doc(doc, false, |handle| {
        let pointer = allocate_tool(doc, handle, kind, mode, tolerance, eraser);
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
        if handle.consumed {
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
                let hits = state.update(*eraser, &doc_handle.document, input, *tolerance);
                handle.preview_hits = hits
                    .iter()
                    .take(MAX_PREVIEW_HITS)
                    .map(|hit| FfObjId::from(hit.id))
                    .collect();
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
        if handle.consumed {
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
        check_doc(doc, doc_id, generation, owner)?;
        // SAFETY: the borrow guard keeps the document alive, and `check_doc`
        // proved thread and generation agreement.
        let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };
        match &mut handle.session {
            ToolSession::Eraser { eraser, state, .. } => {
                if handle.cached_encoded.is_none() {
                    let plan = state.plan(*eraser);
                    let change = plan_to_change_set(&mut doc_handle.document, &plan)
                        .map_err(ApplyError::code)?;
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
        if handle.consumed {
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

/// Allocates one tool handle for a validated session.
fn allocate_tool(
    doc: *mut FfDoc,
    handle: &DocHandle,
    kind: FfToolKind,
    mode: SelectMode,
    tolerance: f32,
    eraser: Option<&'static dyn fastform_api::Eraser>,
) -> *mut FfTool {
    let session = match kind {
        FfToolKind::FF_TOOL_ERASER => ToolSession::Eraser {
            eraser: eraser.expect("the eraser registry was checked"),
            state: EraserSession::new(),
            tolerance,
        },
        FfToolKind::FF_TOOL_SELECTION => ToolSession::Selection {
            mode,
            tolerance,
            session: None,
        },
    };
    let tool = Box::new(ToolHandle {
        doc,
        doc_id: handle.document.header().document_id,
        doc_generation: handle.document.generation(),
        owner: thread::current().id(),
        session,
        consumed: false,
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
