//! The edit ABI (`design/48 §1.4`, `design/49 §3`): one cached `ChangeSet`
//! per constructor, commit-only apply and cached diagnostic bytes.
//!
//! Constructors validate the request, build the semantic `ChangeSet` in
//! `fastform-core` exactly once and keep its canonical CBOR. `ff_edit_commit`
//! is the only apply for an edit: it checks that the document generation did
//! not move since the constructor and then applies the cached set once.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;
use std::thread::{self, ThreadId};

use fastform_api::{
    BrushEngine, BrushError, BrushParams, BrushResolver, ChangeSet, Color, CommonBrushParams,
    DocView, ErrorCode, GeometryBuf, MAX_CHANGESET_BYTES, MAX_OPAQUE_BYTES, MAX_STYLE_SIZE,
    MediaType, ObjId, ObjectRecord, PluginRef, Rect, ResourceId, Sample, Sampling, StrokePayload,
    StrokeStyle, Vertex, encode_change_set, replay_stroke,
};
use fastform_compose::{RegistryBrushResolver, brush_engine, brush_version};
use fastform_core::{
    ApplyError, Arrange, Document, StrokeExtra, StrokeStyleUpdate, Transform, TransformKind,
};

use crate::style::FfStrokeStyle;

use crate::{DocHandle, FfDoc, FfObjId, FfStatus, cbor_code, with_doc};

/// A semantic transform record, 36 bytes (`design/49 §3`).
///
/// `kind`: `0` translate, `1` scale, `2` rotate, `3` similarity.
/// `pivot_x`/`pivot_y` are a world point, not a rectangle. The active kind
/// reads only its own fields; finite unused values are ignored, while any
/// non-finite field is [`ErrorCode::InvalidArgument`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfTransform {
    /// `0` translate | `1` scale | `2` rotate | `3` similarity.
    pub kind: u32,
    /// Horizontal translation for translate and similarity.
    pub dx: f32,
    /// Vertical translation for translate and similarity.
    pub dy: f32,
    /// Horizontal scale for scale.
    pub sx: f32,
    /// Vertical scale for scale.
    pub sy: f32,
    /// Uniform scale for similarity.
    pub scale: f32,
    /// Rotation angle in radians for rotate and similarity.
    pub angle_rad: f32,
    /// World-space pivot x for scale, rotate and similarity.
    pub pivot_x: f32,
    /// World-space pivot y for scale, rotate and similarity.
    pub pivot_y: f32,
}

/// A sibling arrange operation (`design/49 §3`).
#[allow(
    non_camel_case_types,
    reason = "`design/49 §3` freezes the C enumerator names `FF_ARRANGE_*`"
)]
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FfArrange {
    /// Move each selected sibling one step towards the top.
    FF_ARRANGE_FORWARD = 0,
    /// Move each selected sibling one step towards the bottom.
    FF_ARRANGE_BACKWARD = 1,
    /// Move the selected set to the top.
    FF_ARRANGE_FRONT = 2,
    /// Move the selected set to the bottom.
    FF_ARRANGE_BACK = 3,
}

/// The opaque edit handle.
///
/// Like [`crate::FfDoc`] it has no `#[repr(C)]`: it only crosses the ABI
/// behind a pointer, so cbindgen emits a forward declaration.
pub struct FfEdit {
    /// Keeps the type zero-sized and non-constructible from C.
    _private: [u8; 0],
}

impl std::fmt::Debug for FfEdit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FfEdit")
    }
}

/// The state behind one `FfEdit` handle.
///
/// Consumed handles are retired into the borrowed document so a repeated
/// commit or cancel reports [`ErrorCode::Protocol`] instead of reading freed
/// memory; the document drops them when it is freed.
pub(crate) struct EditHandle {
    /// The borrowed document handle.
    doc: *mut FfDoc,
    /// The generation observed by the constructor.
    base_generation: u64,
    /// The cached change set, dropped once the handle is consumed.
    change_set: Option<ChangeSet>,
    /// The canonical CBOR of the cached set for diagnostics and retries.
    encoded: Vec<u8>,
    /// True after a successful commit or cancel.
    consumed: bool,
    /// True after a failed commit; repeated commit is `Protocol`.
    commit_failed: bool,
    /// Set when a panic was caught at the boundary.
    poisoned: bool,
    /// The thread that created the handle.
    owner: ThreadId,
}

impl EditHandle {
    /// Rejects a call from a thread other than the creating one.
    fn ensure_thread(&self) {
        assert!(
            self.owner == thread::current().id(),
            "FfEdit called from a different thread"
        );
    }
}

/// Creates a cascading delete edit.
///
/// On success `*out` holds the new handle; on any failure it is null.
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids;
/// `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_delete(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    let ids = match unsafe { read_ids(ids, count) } {
        Ok(ids) => ids,
        Err(code) => return code as FfStatus,
    };
    with_doc(doc, false, |handle| {
        let change = handle
            .document
            .edit_delete(&ids)
            .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Creates one semantic transform edit.
///
/// On success `*out` holds the new handle; on any failure it is null.
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids;
/// `transform` must be readable; `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_transform(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    transform: *const FfTransform,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if transform.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `transform` is readable by the contract above.
    let raw = unsafe { *transform };
    let value = match convert_transform(raw) {
        Ok(value) => value,
        Err(code) => return code as FfStatus,
    };
    let ids = match unsafe { read_ids(ids, count) } {
        Ok(ids) => ids,
        Err(code) => return code as FfStatus,
    };
    with_doc(doc, false, |handle| {
        let change = handle
            .document
            .edit_transform(&ids, &value)
            .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Creates one sibling reorder edit.
///
/// On success `*out` holds the new handle; on any failure it is null.
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids;
/// `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_reorder(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    op: FfArrange,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    let ids = match unsafe { read_ids(ids, count) } {
        Ok(ids) => ids,
        Err(code) => return code as FfStatus,
    };
    let arrange = convert_arrange(op);
    with_doc(doc, false, |handle| {
        let change = handle
            .document
            .edit_reorder(&ids, arrange)
            .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Creates a group edit; `out_group` is optional and receives the new id.
///
/// On success `*out` holds the new handle; on any failure it is null and
/// `out_group` is untouched.
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids;
/// `out_group` must be null or writable; `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_group(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    out_group: *mut FfObjId,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    let ids = match unsafe { read_ids(ids, count) } {
        Ok(ids) => ids,
        Err(code) => return code as FfStatus,
    };
    with_doc(doc, false, |handle| {
        let (change, group) = handle.document.edit_group(&ids).map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        if !out_group.is_null() {
            // SAFETY: `out_group` is writable by the contract above.
            unsafe { *out_group = FfObjId::from(group) };
        }
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Creates an ungroup edit for `group`.
///
/// On success `*out` holds the new handle; on any failure it is null.
///
/// # Safety
///
/// `doc` must be a live handle; `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_ungroup(
    doc: *mut FfDoc,
    group: FfObjId,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    let Some(group) = convert_id(group) else {
        return ErrorCode::NotFound as FfStatus;
    };
    with_doc(doc, false, |handle| {
        let change = handle
            .document
            .edit_ungroup(group)
            .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Creates one stroke restyle edit.
///
/// The raw `FfStrokeStyle` is validated and converted into a
/// [`StrokeStyleUpdate`]; each target is replayed through its brush to
/// recompute the parent-space bounds. On success `*out` holds the new edit
/// handle; on any failure it stays null.
///
/// # Safety
///
/// `doc` must be null or a live handle; `ids` must point to `count` readable
/// ids; `style` must point to a readable [`crate::style::FfStrokeStyle`]; `out`
/// must be writable.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_edit_restyle(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    style: *const FfStrokeStyle,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if style.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `style` is readable by the contract above.
    let raw = unsafe { *style };
    let update = match convert_style(raw) {
        Ok(update) => update,
        Err(code) => return code as FfStatus,
    };
    if count == 0 || ids.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    if count > MAX_RESTYLE_IDS {
        return ErrorCode::LimitExceeded as FfStatus;
    }
    let ids = match unsafe { read_ids(ids, count) } {
        Ok(ids) => ids,
        Err(code) => return code as FfStatus,
    };
    with_doc(doc, false, |handle| {
        let change = restyle_change_set(
            &mut handle.document,
            &ids,
            &update,
            &RegistryBrushResolver,
            &registered_engine,
        )
        .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// The largest number of stroke ids one restyle may name.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
const MAX_RESTYLE_IDS: usize = 256;

/// The largest replay geometry buffer, in vertices (`design/50 §6.1`).
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
const MAX_REPLAY_VERTICES: usize = 1_048_576;

/// The deterministic first replay geometry capacity.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
const INITIAL_REPLAY_VERTICES: usize = 65_536;

/// The ABI version of [`FfStrokeStyle`].
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
const STROKE_STYLE_VERSION: u32 = 1;

/// A zero vertex used to size the replay geometry buffers.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
const EMPTY_VERTEX: Vertex = Vertex {
    pos: [0.0; 2],
    width: 0.0,
    uv: [0.0; 2],
    color: 0,
};

/// Converts the raw C style into a validated core style update.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn convert_style(raw: FfStrokeStyle) -> Result<StrokeStyleUpdate, ErrorCode> {
    if raw.struct_version != STROKE_STYLE_VERSION || raw.reserved != 0 {
        return Err(ErrorCode::InvalidArgument);
    }
    if !raw.size.is_finite() || raw.size <= 0.0 || raw.size > MAX_STYLE_SIZE {
        return Err(ErrorCode::InvalidArgument);
    }
    if !raw.opacity.is_finite() || !(0.0..=1.0).contains(&raw.opacity) {
        return Err(ErrorCode::InvalidArgument);
    }
    if raw.extra.is_null() && raw.extra_len > 0 {
        return Err(ErrorCode::InvalidArgument);
    }
    if raw.extra_len > MAX_OPAQUE_BYTES {
        return Err(ErrorCode::LimitExceeded);
    }
    let extra = if raw.extra.is_null() {
        StrokeExtra::Preserve
    } else if raw.extra_len == 0 {
        StrokeExtra::Replace(Vec::new())
    } else {
        // SAFETY: `raw.extra` points to `raw.extra_len` readable bytes.
        let bytes = unsafe { slice::from_raw_parts(raw.extra, raw.extra_len) };
        StrokeExtra::Replace(bytes.to_vec())
    };
    Ok(StrokeStyleUpdate {
        size: raw.size,
        opacity: raw.opacity,
        color: Color(raw.color),
        extra,
    })
}

/// Resolves a brush reference against the static registry by exact id+version.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn registered_engine(brush: &PluginRef) -> Option<&'static dyn BrushEngine> {
    let key = fastform_api::PluginIdRef(brush.id.as_str());
    let engine = brush_engine(key)?;
    (brush_version(key) == Some(brush.version)).then_some(engine)
}

/// Builds a restyle change set through the shared core callback seam.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn restyle_change_set(
    document: &mut Document,
    ids: &[ObjId],
    update: &StrokeStyleUpdate,
    resolver: &dyn BrushResolver,
    engine_for: &dyn Fn(&PluginRef) -> Option<&'static dyn BrushEngine>,
) -> Result<ChangeSet, ApplyError> {
    let mut validated_brush: Option<PluginRef> = None;
    let mut replay = |_record: &ObjectRecord,
                      payload: &StrokePayload,
                      style: &StrokeStyle|
     -> Result<Rect, ApplyError> {
        let engine = engine_for(&payload.brush).ok_or(ApplyError::Unsupported)?;
        if let StrokeExtra::Replace(bytes) = &update.extra
            && !bytes.is_empty()
            && validated_brush.as_ref() != Some(&payload.brush)
        {
            crate::brush::validate_extra_bytes(engine.info().params_schema, &style.extra)
                .map_err(style_error)?;
            validated_brush = Some(payload.brush.clone());
        }
        replay_local_bounds(engine, payload.seed, &payload.samples, style)
    };
    document.edit_restyle(ids, update, resolver, &mut replay)
}

/// Maps schema validation errors onto the core `ApplyError` codes.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn style_error(code: ErrorCode) -> ApplyError {
    match code {
        ErrorCode::InvalidArgument => ApplyError::InvalidArgument,
        ErrorCode::LimitExceeded => ApplyError::LimitExceeded { limit: "style" },
        other => ApplyError::from(other),
    }
}

/// Replays one stroke through `replay_stroke` and returns its local bounds.
///
/// `BufferFull` retries replay deterministically with capacity
/// `max(2 * current, required)` up to [`MAX_REPLAY_VERTICES`]; the retry never
/// changes the resulting bounds because every attempt is a fresh stroke.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn replay_local_bounds(
    engine: &'static dyn BrushEngine,
    seed: u64,
    samples: &[Sample],
    style: &StrokeStyle,
) -> Result<Rect, ApplyError> {
    let params = BrushParams {
        common: CommonBrushParams {
            size: style.size,
            opacity: style.opacity,
            color: style.color.0,
            _reserved: 0,
        },
        extra: &style.extra,
    };
    let mut capacity = INITIAL_REPLAY_VERTICES;
    loop {
        let index_capacity = capacity
            .checked_mul(3)
            .and_then(|value| value.checked_add(64))
            .ok_or(ApplyError::LimitExceeded {
                limit: "replay_vertices",
            })?;
        let mut vertices = vec![EMPTY_VERTEX; capacity];
        let mut indices = vec![0_u32; index_capacity];
        let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
        match replay_stroke(engine, params, seed, samples, &mut geometry) {
            Ok(result) => return Ok(result.bounds),
            Err(BrushError::BufferFull(required)) => {
                let required = usize::try_from(required).unwrap_or(usize::MAX);
                let next = capacity.saturating_mul(2).max(required);
                if next > MAX_REPLAY_VERTICES || next <= capacity {
                    return Err(ApplyError::LimitExceeded {
                        limit: "replay_vertices",
                    });
                }
                capacity = next;
            }
            Err(error) => return Err(map_brush_error(error)),
        }
    }
}

/// Maps a brush failure onto the core error code.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn map_brush_error(error: BrushError) -> ApplyError {
    match error {
        BrushError::Unsupported => ApplyError::Unsupported,
        BrushError::BufferFull(_) => ApplyError::LimitExceeded {
            limit: "replay_vertices",
        },
        BrushError::LimitExceeded { .. } => ApplyError::LimitExceeded { limit: "replay" },
        BrushError::BadParams(_) => ApplyError::InvalidArgument,
        BrushError::Internal(_) => ApplyError::Internal,
    }
}

/// Writes the cached diagnostic bytes of `edit`.
///
/// The size query is stable and never rebuilds the change set. The bytes are
/// diagnostic/logging only and must not be applied with `ff_doc_apply`; doing
/// so bumps the generation and makes the following commit `Conflict`.
///
/// # Safety
///
/// `edit` must be a live handle; `buf` must be null or point to `cap`
/// writable bytes; `written` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_change_set(
    edit: *const FfEdit,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = 0 };
        let Some(handle) = (unsafe { edit_ref(edit) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.consumed {
            return Err(ErrorCode::Protocol);
        }
        if !handle.doc.is_null() {
            // SAFETY: `doc` is a live handle because the edit borrows it.
            let doc_handle = unsafe { &*handle.doc.cast::<DocHandle>() };
            doc_handle.ensure_thread();
            if doc_handle.tool_active || doc_handle.resource_active {
                return Err(ErrorCode::Protocol);
            }
        }
        let required = handle.encoded.len();
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = required };
        if buf.is_null() || cap < required {
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `buf` points to at least `cap >= required` writable bytes.
        unsafe { ptr::copy_nonoverlapping(handle.encoded.as_ptr(), buf, required) };
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_edit(edit.cast_mut());
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Applies the cached change set once and consumes the handle.
///
/// A generation change since the constructor returns [`ErrorCode::Conflict`]
/// and applies nothing; the handle remains valid only for diagnostics and
/// [`ff_edit_cancel`], and a repeated commit returns [`ErrorCode::Protocol`].
///
/// # Safety
///
/// `edit` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_commit(edit: *mut FfEdit) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let Some(handle) = (unsafe { edit_mut(edit) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.consumed || handle.commit_failed {
            return Err(ErrorCode::Protocol);
        }
        if handle.doc.is_null() {
            handle.commit_failed = true;
            return Err(ErrorCode::Protocol);
        }
        // SAFETY: `doc` is a live handle because the edit borrows it.
        let doc_handle = unsafe { &mut *handle.doc.cast::<DocHandle>() };
        doc_handle.ensure_thread();
        if doc_handle.poisoned {
            handle.commit_failed = true;
            return Err(ErrorCode::Poisoned);
        }
        if doc_handle.tool_active || doc_handle.resource_active {
            return Err(ErrorCode::Protocol);
        }
        let generation = doc_handle.document.generation();
        if generation != handle.base_generation {
            handle.commit_failed = true;
            return Err(ErrorCode::Conflict);
        }
        let Some(change_set) = handle.change_set.as_ref() else {
            handle.commit_failed = true;
            return Err(ErrorCode::Protocol);
        };
        match doc_handle.document.apply(change_set) {
            Ok(_inverse) => {
                handle.consumed = true;
                handle.change_set = None;
                Ok(())
            }
            Err(error) => {
                handle.commit_failed = true;
                Err(error.code())
            }
        }
    }));
    match result {
        Ok(Ok(())) => {
            // SAFETY: the handle is still allocated and consumed once.
            unsafe { retire_edit(edit) };
            ErrorCode::Ok as FfStatus
        }
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_edit(edit);
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Discards the edit without applying anything and consumes the handle.
///
/// Passing null is a no-op.
///
/// # Safety
///
/// `edit` must be null or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_edit_cancel(edit: *mut FfEdit) {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `edit` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { edit_mut(edit) }) else {
            return false;
        };
        handle.ensure_thread();
        if handle.consumed {
            return false;
        }
        handle.consumed = true;
        handle.change_set = None;
        true
    }));
    match result {
        Ok(true) => {
            // SAFETY: the handle was consumed exactly once above.
            unsafe { retire_edit(edit) };
        }
        Ok(false) => {}
        Err(_) => poison_edit(edit),
    }
}

/// Builds one handle and caches the canonical diagnostics bytes.
fn allocate_edit(
    doc: *mut FfDoc,
    base_generation: u64,
    change_set: ChangeSet,
) -> Result<*mut FfEdit, ErrorCode> {
    let encoded = encode_change_set(&change_set).map_err(cbor_code)?;
    if encoded.len() > MAX_CHANGESET_BYTES {
        return Err(ErrorCode::LimitExceeded);
    }
    let handle = Box::new(EditHandle {
        doc,
        base_generation,
        change_set: Some(change_set),
        encoded,
        consumed: false,
        commit_failed: false,
        poisoned: false,
        owner: thread::current().id(),
    });
    Ok(Box::into_raw(handle).cast::<FfEdit>())
}

/// Moves a consumed handle into the borrowed document's retired list.
///
/// # Safety
///
/// `edit` must be a live, consumed handle that is not retired yet.
unsafe fn retire_edit(edit: *mut FfEdit) {
    if edit.is_null() {
        return;
    }
    // SAFETY: the pointer came from `Box::into_raw(EditHandle)` and is not
    // referenced by any live borrow when this is called.
    let boxed = unsafe { Box::from_raw(edit.cast::<EditHandle>()) };
    let doc = boxed.doc;
    if doc.is_null() {
        drop(boxed);
        return;
    }
    // SAFETY: the document outlives the borrowed edit by contract.
    let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };
    doc_handle.retired_edits.push(boxed);
}

/// Sets the poisoned flag on a non-null edit handle.
fn poison_edit(edit: *mut FfEdit) {
    if !edit.is_null() {
        // SAFETY: the pointer is a live handle while the boundary unwinds.
        unsafe { (*edit.cast::<EditHandle>()).poisoned = true };
    }
}

/// Returns the handle behind `edit`, or `None` for null.
///
/// # Safety
///
/// `edit` must be null or a live handle.
unsafe fn edit_ref<'a>(edit: *const FfEdit) -> Option<&'a EditHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { (edit.cast::<EditHandle>()).as_ref() }
}

/// Returns the handle behind `edit`, or `None` for null.
///
/// # Safety
///
/// `edit` must be null or a live handle.
unsafe fn edit_mut<'a>(edit: *mut FfEdit) -> Option<&'a mut EditHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { (edit.cast::<EditHandle>()).as_mut() }
}

/// Reads and validates a raw id array.
///
/// # Safety
///
/// `ids` must point to `count` readable ids when non-null.
unsafe fn read_ids(ids: *const FfObjId, count: usize) -> Result<Vec<ObjId>, ErrorCode> {
    if count == 0 {
        return Err(ErrorCode::InvalidArgument);
    }
    if ids.is_null() {
        return Err(ErrorCode::InvalidArgument);
    }
    if count > (isize::MAX as usize) / core::mem::size_of::<FfObjId>() {
        return Err(ErrorCode::LimitExceeded);
    }
    // SAFETY: the caller guarantees `count` readable ids.
    let input = unsafe { slice::from_raw_parts(ids, count) };
    let mut result = Vec::with_capacity(count);
    for raw in input {
        let Some(id) = convert_id(*raw) else {
            return Err(ErrorCode::NotFound);
        };
        result.push(id);
    }
    Ok(result)
}

/// Converts a C object id; `None` covers the non-canonical sentinel forms.
fn convert_id(value: FfObjId) -> Option<ObjId> {
    if value.actor == 0 {
        match value.counter {
            0 => Some(ObjId::ROOT),
            1 => Some(ObjId::NONE),
            _ => None,
        }
    } else {
        let actor = fastform_api::ActorId::new(value.actor)?;
        ObjId::new(actor, value.counter)
    }
}

/// Converts a C transform into the core semantic transform.
fn convert_transform(raw: FfTransform) -> Result<Transform, ErrorCode> {
    let kind = match raw.kind {
        0 => TransformKind::Translate,
        1 => TransformKind::Scale,
        2 => TransformKind::Rotate,
        3 => TransformKind::Similarity,
        _ => return Err(ErrorCode::InvalidArgument),
    };
    Ok(Transform {
        kind,
        dx: raw.dx,
        dy: raw.dy,
        sx: raw.sx,
        sy: raw.sy,
        scale: raw.scale,
        angle_rad: raw.angle_rad,
        pivot_x: raw.pivot_x,
        pivot_y: raw.pivot_y,
    })
}

/// Converts the C arrange enum into the core arrange operation.
fn convert_arrange(op: FfArrange) -> Arrange {
    match op {
        FfArrange::FF_ARRANGE_FORWARD => Arrange::Forward,
        FfArrange::FF_ARRANGE_BACKWARD => Arrange::Backward,
        FfArrange::FF_ARRANGE_FRONT => Arrange::Front,
        FfArrange::FF_ARRANGE_BACK => Arrange::Back,
    }
}

/// The `Embedded` insert spec (`design/50 §8.3`), 172 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FfEmbeddedInsert {
    /// Structure version; must be `1`.
    pub struct_version: u32,
    /// UTF-8 media type bytes; `media_type_len` is authoritative.
    pub media_type: [u8; 64],
    /// The valid length of `media_type`, 1..=64.
    pub media_type_len: u32,
    /// The main resource content address.
    pub resource_id: [u8; 32],
    /// Must be `1`.
    pub has_resource: u32,
    /// The poster content address; used when `has_poster == 1`.
    pub poster_id: [u8; 32],
    /// `0` or `1`.
    pub has_poster: u32,
    /// Natural width and height in pixels.
    pub natural_wh: [u32; 2],
    /// Frame in root coordinates as `[x, y, w, h]`.
    pub frame_xywh: [f32; 4],
    /// Must be `0`.
    pub reserved: u32,
}

/// The largest allowed insert frame side, in points.
const MAX_INSERT_SIDE_PT: f32 = 8192.0;

/// The largest allowed insert frame area, in square points.
const MAX_INSERT_AREA_PT2: f32 = 16_777_216.0;

/// Creates one `Image` insert edit (`design/50 §8.3`).
///
/// M5a-04 keeps the symbol crate-private without the exported C attribute
/// until M5a-05 promotes it.
///
/// # Safety
///
/// `doc` must be a live handle; the id and numeric pointers must be readable;
/// `out_id` may be null; `out` must be writable.
#[allow(
    dead_code,
    reason = "M5a-04 keeps the private insert ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_edit_insert_image(
    doc: *mut FfDoc,
    resource_id: *const u8,
    natural_wh: *const u32,
    frame_xywh: *const f32,
    sampling: u32,
    out_id: *mut FfObjId,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if resource_id.is_null() || natural_wh.is_null() || frame_xywh.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    let mut raw_id = [0_u8; 32];
    // SAFETY: the caller guarantees 32 readable bytes behind `resource_id`.
    unsafe { ptr::copy_nonoverlapping(resource_id, raw_id.as_mut_ptr(), raw_id.len()) };
    let resource = ResourceId::new(raw_id);
    // SAFETY: the caller guarantees two readable `u32`s.
    let natural_slice = unsafe { slice::from_raw_parts(natural_wh, 2) };
    let natural = [natural_slice[0], natural_slice[1]];
    // SAFETY: the caller guarantees four readable `f32`s.
    let frame_slice = unsafe { slice::from_raw_parts(frame_xywh, 4) };
    let frame = match validate_insert_common(
        natural,
        [
            frame_slice[0],
            frame_slice[1],
            frame_slice[2],
            frame_slice[3],
        ],
    ) {
        Ok(frame) => frame,
        Err(code) => return code as FfStatus,
    };
    let sampling = match sampling {
        0 => Sampling::Nearest,
        1 => Sampling::Linear,
        2 => Sampling::Mipmap,
        _ => return ErrorCode::InvalidArgument as FfStatus,
    };
    with_doc(doc, false, |handle| {
        let (change, object_id) = handle
            .document
            .edit_insert_image(resource, natural, frame, sampling)
            .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        if !out_id.is_null() {
            // SAFETY: `out_id` is writable by the contract above.
            unsafe { *out_id = FfObjId::from(object_id) };
        }
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Creates one `Embedded` insert edit (`design/50 §8.3`).
///
/// M5a-04 keeps the symbol crate-private without the exported C attribute
/// until M5a-05 promotes it.
///
/// # Safety
///
/// `doc` must be a live handle; `spec` must point to a readable
/// [`FfEmbeddedInsert`]; `out_id` may be null; `out` must be writable.
#[allow(
    dead_code,
    reason = "M5a-04 keeps the private insert ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_edit_insert_embedded(
    doc: *mut FfDoc,
    spec: *const FfEmbeddedInsert,
    out_id: *mut FfObjId,
    out: *mut *mut FfEdit,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if spec.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `spec` is readable by the contract above.
    let raw = unsafe { *spec };
    if raw.struct_version != 1 || raw.has_resource != 1 || raw.has_poster > 1 || raw.reserved != 0 {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    let Ok(media_len) = usize::try_from(raw.media_type_len) else {
        return ErrorCode::InvalidArgument as FfStatus;
    };
    if media_len == 0 || media_len > 64 {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    let Ok(media_text) = core::str::from_utf8(&raw.media_type[..media_len]) else {
        return ErrorCode::InvalidArgument as FfStatus;
    };
    let Some(media_type) = MediaType::new(media_text) else {
        return ErrorCode::InvalidArgument as FfStatus;
    };
    let frame = match validate_insert_common(raw.natural_wh, raw.frame_xywh) {
        Ok(frame) => frame,
        Err(code) => return code as FfStatus,
    };
    let resource = ResourceId::new(raw.resource_id);
    let poster = (raw.has_poster == 1).then(|| ResourceId::new(raw.poster_id));
    let natural = raw.natural_wh;
    with_doc(doc, false, |handle| {
        let (change, object_id) = handle
            .document
            .edit_insert_embedded(media_type, resource, natural, poster, frame)
            .map_err(ApplyError::code)?;
        let base = handle.document.generation();
        let edit = allocate_edit(doc, base, change)?;
        if !out_id.is_null() {
            // SAFETY: `out_id` is writable by the contract above.
            unsafe { *out_id = FfObjId::from(object_id) };
        }
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = edit };
        Ok(())
    })
}

/// Validates the common insert natural/frame values and builds the frame.
fn validate_insert_common(natural: [u32; 2], frame: [f32; 4]) -> Result<Rect, ErrorCode> {
    if !(1..=65_535).contains(&natural[0]) || !(1..=65_535).contains(&natural[1]) {
        return Err(ErrorCode::InvalidArgument);
    }
    if frame.iter().any(|value| !value.is_finite()) {
        return Err(ErrorCode::InvalidArgument);
    }
    let width = frame[2];
    let height = frame[3];
    if width <= 0.0
        || height <= 0.0
        || width > MAX_INSERT_SIDE_PT
        || height > MAX_INSERT_SIDE_PT
        || width * height > MAX_INSERT_AREA_PT2
    {
        return Err(ErrorCode::InvalidArgument);
    }
    Ok(Rect::new(frame[0], frame[1], width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use fastform_api::{
        ActorId, ActorRecord, BrushInfo, BrushParams, BrushResult, BrushStroke, Color,
        CommonBrushParams, CostHint, DocumentHeader, DocumentId, FrameStats, GeometryBuf,
        MAX_OPAQUE_BYTES, Mat2x3, MediaType, ObjId, ObjectRecord, Op, Payload, PluginId, Rect,
        ResourceId, Sample, Sampling, StrokeStyle, Vertex, encode_document, rect_under,
        replay_stroke,
    };
    use fastform_compose::{RegistryBrushResolver, brush_engine};
    use fastform_core::{Document, StrokeCommit, StrokeExtra};

    use crate::style::FfStrokeStyle;

    const OK: FfStatus = 0;
    const INVALID_ARGUMENT: FfStatus = 2;
    const UNSUPPORTED: FfStatus = 3;
    const LIMIT_EXCEEDED: FfStatus = 4;
    const NOT_FOUND: FfStatus = 8;
    const BUFFER_FULL: FfStatus = 11;
    const PROTOCOL: FfStatus = 13;
    const PENCIL_ID: &str = "com.fastform.brush.pencil";
    const PENCIL_VERSION: (u16, u16, u16) = (0, 1, 0);

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn ff_id(counter: u64) -> FfObjId {
        FfObjId { actor: 1, counter }
    }

    fn plugin(id: &str, version: (u16, u16, u16)) -> PluginRef {
        PluginRef {
            id: PluginId::new(id).expect("valid plugin id"),
            version: fastform_api::PrefixVersion::new(version.0, version.1, version.2),
        }
    }

    fn pencil() -> PluginRef {
        plugin(PENCIL_ID, PENCIL_VERSION)
    }

    fn header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([7; 16]),
            generation: 0,
            lamport: 0,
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
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "test sample coordinates are small integer indices converted to f32"
    )]
    fn samples(count: usize) -> Vec<Sample> {
        (0..count)
            .map(|index| {
                let x = index as f32 * 0.5;
                let y = (index % 17) as f32 * 0.25;
                Sample::new(x, y, 0.5, 0.0, 0.0, index as u64)
            })
            .collect()
    }

    fn style(size: f32, opacity: f32, color: u32, extra: Vec<u8>) -> StrokeStyle {
        StrokeStyle {
            size,
            color: Color(color),
            opacity,
            extra,
        }
    }

    fn document_with_stroke(
        brush: PluginRef,
        stroke_style: &StrokeStyle,
        stroke_samples: &[Sample],
    ) -> (Document, ObjId) {
        let mut document = Document::new(header(), actor(), 1, 2).expect("document opens");
        let change = document
            .build_stroke_change(&StrokeCommit {
                brush,
                seed: 7,
                samples: stroke_samples,
                style: stroke_style,
                bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            })
            .expect("stroke change builds");
        let object_id = match &change.ops[0] {
            Op::Add { object } => object.id,
            other => panic!("expected one Add, got {other:?}"),
        };
        document.apply(&change).expect("stroke change applies");
        (document, object_id)
    }

    struct OwnedDoc(*mut FfDoc);

    impl OwnedDoc {
        fn open(document: Document) -> Self {
            Self(crate::allocate_doc_handle(document))
        }

        fn handle(&self) -> &crate::DocHandle {
            // SAFETY: the fixture owns a live handle for its whole lifetime.
            unsafe { &*self.0.cast::<crate::DocHandle>() }
        }

        fn objects(&self) -> Vec<ObjectRecord> {
            self.handle().document.to_decoded().0.objects
        }

        fn snapshot(&self) -> (Vec<u8>, u64) {
            let decoded = self.handle().document.to_decoded().0;
            (
                encode_document(&decoded).expect("document encodes"),
                self.handle().document.generation(),
            )
        }
    }

    impl Drop for OwnedDoc {
        fn drop(&mut self) {
            // SAFETY: the fixture owns the handle and frees it once.
            unsafe { crate::ff_doc_free(self.0) };
        }
    }

    fn raw_style(
        size: f32,
        opacity: f32,
        color: u32,
        extra: *const u8,
        extra_len: usize,
    ) -> FfStrokeStyle {
        FfStrokeStyle {
            struct_version: 1,
            size,
            opacity,
            color,
            extra,
            extra_len,
            reserved: 0,
        }
    }

    fn call_restyle(
        doc: &OwnedDoc,
        ids: &[FfObjId],
        raw: &FfStrokeStyle,
    ) -> Result<*mut FfEdit, FfStatus> {
        let mut out = ptr::null_mut();
        // SAFETY: the fixture owns the document and all pointers are valid.
        let status = unsafe { ff_edit_restyle(doc.0, ids.as_ptr(), ids.len(), raw, &raw mut out) };
        if status == OK {
            assert!(!out.is_null());
            Ok(out)
        } else {
            assert!(out.is_null(), "failed restyle leaves *out null");
            Err(status)
        }
    }

    fn commit(edit: *mut FfEdit) {
        // SAFETY: the edit handle came from a successful constructor.
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, OK);
    }

    fn stroke_style_of(objects: &[ObjectRecord], object_id: ObjId) -> (StrokeStyle, Rect) {
        let record = objects
            .iter()
            .find(|record| record.id == object_id)
            .expect("stroke exists");
        let Payload::Stroke(stroke) = &record.payload else {
            panic!("stroke payload expected");
        };
        (stroke.style.clone(), record.bounds)
    }

    fn canonical_map(entries: &[(&str, cbor2::Value)]) -> Vec<u8> {
        let map = cbor2::Value::Map(
            entries
                .iter()
                .map(|(key, value)| (cbor2::Value::Text((*key).to_owned()), value.clone()))
                .collect(),
        );
        cbor2::to_canonical_vec(&map).expect("canonical map encodes")
    }

    fn registered_engine(brush: &PluginRef) -> Option<&'static dyn BrushEngine> {
        let key = fastform_api::PluginIdRef(brush.id.as_str());
        let engine = brush_engine(key)?;
        (fastform_compose::brush_version(key) == Some(brush.version)).then_some(engine)
    }

    #[test]
    fn restyle_extra_clear_and_null_preserve_semantics() {
        let extra = vec![0xa1, 0x61, b'a', 0x01];
        let stroke_samples = samples(5);
        let (document, stroke_id) = document_with_stroke(
            pencil(),
            &style(4.0, 1.0, 0xff00_0000, extra.clone()),
            &stroke_samples,
        );
        let doc = OwnedDoc::open(document);
        let before_objects = doc.objects();
        let (before_style, before_bounds) = stroke_style_of(&before_objects, stroke_id);

        // NULL + len 0 preserves the existing extra bytes.
        let preserve = raw_style(6.0, 0.5, 0x1122_3344, ptr::null(), 0);
        let edit = call_restyle(&doc, &[FfObjId::from(stroke_id)], &preserve)
            .expect("preserve restyle builds");
        commit(edit);
        let objects = doc.objects();
        let (new_style, new_bounds) = stroke_style_of(&objects, stroke_id);
        assert_eq!(new_style.size, 6.0);
        assert_eq!(new_style.opacity, 0.5);
        assert_eq!(new_style.color, Color(0x1122_3344));
        assert_eq!(new_style.extra, extra, "extra bytes stay byte-identical");
        assert_ne!(new_bounds, before_bounds, "bounds are recomputed");
        let before_record = &before_objects[0];
        let after_record = &objects[0];
        assert_eq!(before_record.transform, after_record.transform);
        assert_eq!(before_style.size, 4.0);

        // Non-null + len 0 clears the extra bytes.
        let dummy = [0_u8; 1];
        let clear = raw_style(4.0, 1.0, 0xff00_0000, dummy.as_ptr(), 0);
        let edit =
            call_restyle(&doc, &[FfObjId::from(stroke_id)], &clear).expect("clear restyle builds");
        commit(edit);
        let objects = doc.objects();
        let (cleared, _) = stroke_style_of(&objects, stroke_id);
        assert_eq!(cleared.extra, Vec::<u8>::new());

        // NULL + positive len is InvalidArgument and leaves the document alone.
        let before = doc.snapshot();
        let invalid = raw_style(4.0, 1.0, 0xff00_0000, ptr::null(), 1);
        assert_eq!(
            call_restyle(&doc, &[FfObjId::from(stroke_id)], &invalid),
            Err(INVALID_ARGUMENT)
        );
        assert_eq!(doc.snapshot(), before);
    }

    #[test]
    fn restyle_extra_replace_validates_schema_and_canonical_cbor() {
        let stroke_samples = samples(5);
        let (document, stroke_id) = document_with_stroke(
            pencil(),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &stroke_samples,
        );
        let doc = OwnedDoc::open(document);
        let before = doc.snapshot();
        let ids = [FfObjId::from(stroke_id)];

        let bad_schema = canonical_map(&[("w_min_ratio", cbor2::Value::from(2.0_f32))]);
        let unknown_key = canonical_map(&[("not_a_pencil_param", cbor2::Value::from(1.0_f32))]);
        let non_canonical = vec![0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02];
        for bad in [bad_schema, unknown_key, non_canonical] {
            let raw = raw_style(4.0, 1.0, 0xff00_0000, bad.as_ptr(), bad.len());
            assert_eq!(call_restyle(&doc, &ids, &raw), Err(INVALID_ARGUMENT));
            assert_eq!(doc.snapshot(), before);
        }
        let oversize = vec![0_u8; MAX_OPAQUE_BYTES + 1];
        let raw = raw_style(4.0, 1.0, 0xff00_0000, oversize.as_ptr(), oversize.len());
        assert_eq!(call_restyle(&doc, &ids, &raw), Err(LIMIT_EXCEEDED));
        assert_eq!(doc.snapshot(), before);

        let valid = canonical_map(&[("w_min_ratio", cbor2::Value::from(0.5_f32))]);
        let raw = raw_style(5.0, 0.75, 0x0102_0304, valid.as_ptr(), valid.len());
        let edit = call_restyle(&doc, &ids, &raw).expect("valid replace builds");
        commit(edit);
        let (new_style, _) = stroke_style_of(&doc.objects(), stroke_id);
        assert_eq!(new_style.size, 5.0);
        assert_eq!(new_style.opacity, 0.75);
        assert_eq!(new_style.color, Color(0x0102_0304));
        assert_eq!(new_style.extra, valid);
    }

    #[test]
    fn restyle_limits_and_invalid_style_rejected_without_mutation() {
        let stroke_samples = samples(5);
        let (document, stroke_id) = document_with_stroke(
            pencil(),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &stroke_samples,
        );
        let doc = OwnedDoc::open(document);
        let before = doc.snapshot();
        let ids = [FfObjId::from(stroke_id)];
        let mut out = ptr::null_mut();

        let valid = raw_style(4.0, 1.0, 0xff00_0000, ptr::null(), 0);
        assert_eq!(call_restyle(&doc, &[], &valid), Err(INVALID_ARGUMENT));
        // SAFETY: the null ids pointer with a positive count is invalid.
        assert_eq!(
            unsafe { ff_edit_restyle(doc.0, ptr::null(), 1, &raw const valid, &raw mut out) },
            INVALID_ARGUMENT
        );
        assert!(out.is_null());
        let many = vec![FfObjId::from(stroke_id); 257];
        assert_eq!(call_restyle(&doc, &many, &valid), Err(LIMIT_EXCEEDED));
        // SAFETY: null style is invalid.
        assert_eq!(
            unsafe { ff_edit_restyle(doc.0, ids.as_ptr(), ids.len(), ptr::null(), &raw mut out) },
            INVALID_ARGUMENT
        );
        assert!(out.is_null());

        let mut invalid_styles = vec![
            FfStrokeStyle {
                struct_version: 2,
                ..raw_style(4.0, 1.0, 0, ptr::null(), 0)
            },
            FfStrokeStyle {
                reserved: 1,
                ..raw_style(4.0, 1.0, 0, ptr::null(), 0)
            },
            raw_style(0.0, 1.0, 0, ptr::null(), 0),
            raw_style(-1.0, 1.0, 0, ptr::null(), 0),
            raw_style(f32::NAN, 1.0, 0, ptr::null(), 0),
            raw_style(1024.5, 1.0, 0, ptr::null(), 0),
            raw_style(4.0, -0.1, 0, ptr::null(), 0),
            raw_style(4.0, 1.1, 0, ptr::null(), 0),
            raw_style(4.0, f32::NAN, 0, ptr::null(), 0),
        ];
        let dummy = [0_u8; 1];
        invalid_styles.push(raw_style(4.0, 1.0, 0, ptr::null(), 1));
        for raw in invalid_styles {
            assert_eq!(call_restyle(&doc, &ids, &raw), Err(INVALID_ARGUMENT));
            assert_eq!(doc.snapshot(), before);
        }
        let oversize = vec![0_u8; MAX_OPAQUE_BYTES + 1];
        let raw = raw_style(4.0, 1.0, 0, oversize.as_ptr(), oversize.len());
        assert_eq!(call_restyle(&doc, &ids, &raw), Err(LIMIT_EXCEEDED));
        assert_eq!(doc.snapshot(), before);
        let raw = raw_style(4.0, 1.0, 0, dummy.as_ptr(), 0);
        assert_eq!(call_restyle(&doc, &[ff_id(9_999)], &raw), Err(NOT_FOUND));
        assert_eq!(doc.snapshot(), before);
    }

    #[test]
    fn restyle_replay_matches_canonical_replay() {
        let stroke_samples = samples(600);
        let (mut document, stroke_id) = document_with_stroke(
            pencil(),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &stroke_samples,
        );
        let update = StrokeStyleUpdate {
            size: 7.0,
            opacity: 0.6,
            color: Color(0x1122_3344),
            extra: StrokeExtra::Preserve,
        };
        let engine =
            brush_engine(fastform_api::PluginIdRef(PENCIL_ID)).expect("pencil brush is registered");
        let params = BrushParams {
            common: CommonBrushParams {
                size: 7.0,
                opacity: 0.6,
                color: 0x1122_3344,
                _reserved: 0,
            },
            extra: &[],
        };
        let mut vertices = vec![
            Vertex {
                pos: [0.0; 2],
                width: 0.0,
                uv: [0.0; 2],
                color: 0,
            };
            262_144
        ];
        let mut indices = vec![0_u32; 786_432];
        let mut geometry = GeometryBuf::new(&mut vertices, &mut indices);
        let expected = replay_stroke(engine, params, 7, &stroke_samples, &mut geometry)
            .expect("manual canonical replay succeeds");
        assert!(expected.bounds.w > 0.0 && expected.bounds.h >= 0.0);

        let change = restyle_change_set(
            &mut document,
            &[stroke_id],
            &update,
            &RegistryBrushResolver,
            &registered_engine,
        )
        .expect("restyle builds");
        assert_eq!(change.ops.len(), 1);
        match &change.ops[0] {
            Op::Modify { id: target, patch } => {
                assert_eq!(*target, stroke_id);
                assert_eq!(
                    patch.fields[0],
                    fastform_api::FieldPatch::StrokeStyle(StrokeStyle {
                        size: 7.0,
                        color: Color(0x1122_3344),
                        opacity: 0.6,
                        extra: Vec::new(),
                    })
                );
                assert_eq!(
                    patch.fields[1],
                    fastform_api::FieldPatch::Bounds(rect_under(Mat2x3::IDENTITY, expected.bounds))
                );
            }
            other => panic!("expected one Modify, got {other:?}"),
        }
        document.apply(&change).expect("restyle applies");
        let decoded = document.to_decoded().0;
        let Payload::Stroke(stroke) = &decoded.objects[0].payload else {
            panic!("stroke expected");
        };
        assert_eq!(stroke.style.size, 7.0);
        assert_eq!(stroke.style.opacity, 0.6);
        assert_eq!(stroke.style.color, Color(0x1122_3344));
        assert_eq!(decoded.objects[0].bounds, expected.bounds);
    }

    static CHUNKS_480: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static CHUNKS_0: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static RESTYLE_CALLS: AtomicUsize = AtomicUsize::new(0);
    static ENGINE_480: FakeEngine = FakeEngine {
        max_samples: 480,
        chunks: &CHUNKS_480,
    };
    static ENGINE_0: FakeEngine = FakeEngine {
        max_samples: 0,
        chunks: &CHUNKS_0,
    };

    fn fake_brush(max_samples: u32) -> PluginRef {
        let id = if max_samples == 0 {
            "com.example.fake0"
        } else {
            "com.example.fake480"
        };
        plugin(id, (1, 0, 0))
    }

    struct FakeEngine {
        max_samples: u32,
        chunks: &'static Mutex<Vec<usize>>,
    }

    impl BrushEngine for FakeEngine {
        fn id(&self) -> fastform_api::PluginIdRef<'_> {
            fastform_api::PluginIdRef(if self.max_samples == 0 {
                "com.example.fake0"
            } else {
                "com.example.fake480"
            })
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
                max_samples_per_call: self.max_samples,
                restyle_is_cheap: false,
                allocates_in_push: false,
            }
        }

        fn create(
            &self,
            _params: &BrushParams<'_>,
            _seed: u64,
        ) -> Result<Box<dyn BrushStroke>, fastform_api::BrushError> {
            Ok(Box::new(FakeStroke {
                chunks: self.chunks,
                samples: Vec::new(),
            }))
        }
    }

    struct FakeStroke {
        chunks: &'static Mutex<Vec<usize>>,
        samples: Vec<Sample>,
    }

    impl BrushStroke for FakeStroke {
        fn push(
            &mut self,
            batch: &[Sample],
            _out: &mut GeometryBuf<'_>,
        ) -> Result<FrameStats, fastform_api::BrushError> {
            self.chunks
                .lock()
                .expect("recording mutex")
                .push(batch.len());
            self.samples.extend_from_slice(batch);
            Ok(FrameStats {
                vertices_appended: 0,
                cpu_micros: 0,
            })
        }

        fn restyle(&mut self, _out: &mut GeometryBuf<'_>) -> Result<(), fastform_api::BrushError> {
            RESTYLE_CALLS.fetch_add(1, Ordering::SeqCst);
            Err(fastform_api::BrushError::Unsupported)
        }

        fn finish(self: Box<Self>) -> Result<BrushResult, fastform_api::BrushError> {
            let mut left = f32::INFINITY;
            let mut top = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            let mut bottom = f32::NEG_INFINITY;
            for sample in &self.samples {
                left = left.min(sample.x);
                top = top.min(sample.y);
                right = right.max(sample.x);
                bottom = bottom.max(sample.y);
            }
            let bounds = if self.samples.is_empty() {
                Rect::new(0.0, 0.0, 0.0, 0.0)
            } else {
                Rect::new(
                    left - 2.0,
                    top - 2.0,
                    right - left + 4.0,
                    bottom - top + 4.0,
                )
            };
            Ok(BrushResult {
                bounds,
                sample_count: u32::try_from(self.samples.len()).unwrap_or(u32::MAX),
                vertex_count: 0,
            })
        }

        fn abort(&mut self) {
            self.samples.clear();
        }
    }

    fn fake_engine_for(brush: &PluginRef) -> Option<&'static dyn BrushEngine> {
        if *brush == fake_brush(480) {
            Some(&ENGINE_480)
        } else if *brush == fake_brush(0) {
            Some(&ENGINE_0)
        } else {
            None
        }
    }

    #[test]
    fn restyle_replay_chunks_at_480_for_pencil_and_1_for_zero_hint() {
        let update = StrokeStyleUpdate {
            size: 5.0,
            opacity: 1.0,
            color: Color(0xff00_0000),
            extra: StrokeExtra::Preserve,
        };
        let resolver = |_brush: &PluginRef| true;

        CHUNKS_480.lock().expect("recording mutex").clear();
        let stroke_samples = samples(1000);
        let (mut document, stroke_id) = document_with_stroke(
            fake_brush(480),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &stroke_samples,
        );
        let change = restyle_change_set(
            &mut document,
            &[stroke_id],
            &update,
            &resolver,
            &fake_engine_for,
        )
        .expect("480-hint restyle builds");
        assert_eq!(change.ops.len(), 1);
        let chunks = CHUNKS_480.lock().expect("recording mutex").clone();
        assert_eq!(chunks, vec![480, 480, 40, 0]);
        assert!(chunks.iter().take(chunks.len() - 1).all(|&len| len <= 480));

        // Five thousand samples stay within the advertised batch maximum.
        CHUNKS_480.lock().expect("recording mutex").clear();
        let stroke_samples = samples(5_000);
        let (mut document, stroke_id) = document_with_stroke(
            fake_brush(480),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &stroke_samples,
        );
        restyle_change_set(
            &mut document,
            &[stroke_id],
            &update,
            &resolver,
            &fake_engine_for,
        )
        .expect("5k restyle builds");
        let chunks = CHUNKS_480.lock().expect("recording mutex").clone();
        assert_eq!(chunks.last().copied(), Some(0));
        assert_eq!(chunks[..chunks.len() - 1].iter().sum::<usize>(), 5_000);
        assert!(chunks.iter().take(chunks.len() - 1).all(|&len| len <= 480));
        let expected_chunks = 5_000_usize.div_ceil(480) + 1;
        assert_eq!(chunks.len(), expected_chunks);

        // A zero hint sends one sample per push, never a 480 fallback.
        CHUNKS_0.lock().expect("recording mutex").clear();
        let (mut document, stroke_id) = document_with_stroke(
            fake_brush(0),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &samples(3),
        );
        restyle_change_set(
            &mut document,
            &[stroke_id],
            &update,
            &resolver,
            &fake_engine_for,
        )
        .expect("zero-hint restyle builds");
        assert_eq!(*CHUNKS_0.lock().expect("recording mutex"), vec![1, 1, 1, 0]);
    }

    #[test]
    fn restyle_does_not_use_brush_restyle() {
        RESTYLE_CALLS.store(0, Ordering::SeqCst);
        CHUNKS_480.lock().expect("recording mutex").clear();
        let (mut document, stroke_id) = document_with_stroke(
            fake_brush(480),
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &samples(8),
        );
        let update = StrokeStyleUpdate {
            size: 6.0,
            opacity: 0.5,
            color: Color(0x0102_0304),
            extra: StrokeExtra::Preserve,
        };
        let resolver = |_brush: &PluginRef| true;
        let change = restyle_change_set(
            &mut document,
            &[stroke_id],
            &update,
            &resolver,
            &fake_engine_for,
        )
        .expect("replay restyle succeeds even when brush restyle is unsupported");
        assert_eq!(RESTYLE_CALLS.load(Ordering::SeqCst), 0);
        assert!(!CHUNKS_480.lock().expect("recording mutex").is_empty());
        document.apply(&change).expect("restyle applies");
        let decoded = document.to_decoded().0;
        let (new_style, _) = stroke_style_of(&decoded.objects, stroke_id);
        assert_eq!(new_style.size, 6.0);
        assert_eq!(new_style.opacity, 0.5);
        assert_eq!(new_style.color, Color(0x0102_0304));
    }

    fn resource_document(specs: &[(&str, Vec<u8>)]) -> (OwnedDoc, Vec<ResourceId>) {
        let mut document = Document::new(header(), actor(), 1, 2).expect("document opens");
        let mut ids = Vec::with_capacity(specs.len());
        for (media, bytes) in specs {
            let media = MediaType::new(media).expect("valid media type");
            let id = document
                .add_resource(media, bytes.clone())
                .expect("resource adds");
            ids.push(id);
        }
        (OwnedDoc::open(document), ids)
    }

    fn open_bytes(bytes: &[u8]) -> OwnedDoc {
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffer is valid for the duration of the call.
        let status = unsafe { crate::ff_doc_create(bytes.as_ptr(), bytes.len(), &raw mut pointer) };
        assert_eq!(status, OK);
        assert!(!pointer.is_null());
        OwnedDoc(pointer)
    }

    fn save_doc(doc: &OwnedDoc) -> Vec<u8> {
        let mut written = 0_usize;
        // SAFETY: doc and written are valid; the size query allows a null buffer.
        assert_eq!(
            unsafe { crate::ff_doc_save(doc.0, ptr::null_mut(), 0, &raw mut written) },
            BUFFER_FULL
        );
        let mut buffer = vec![0_u8; written];
        // SAFETY: buffer has `written` writable bytes.
        assert_eq!(
            unsafe {
                crate::ff_doc_save(doc.0, buffer.as_mut_ptr(), buffer.len(), &raw mut written)
            },
            OK
        );
        buffer.truncate(written);
        buffer
    }

    fn insert_image(
        doc: &OwnedDoc,
        resource: &[u8; 32],
        natural: [u32; 2],
        frame: [f32; 4],
        sampling: u32,
    ) -> (FfStatus, *mut FfEdit, FfObjId) {
        let mut out_id = FfObjId {
            actor: 0,
            counter: 0xBAD,
        };
        let mut out: *mut FfEdit = ptr::null_mut();
        // SAFETY: doc and all pointers are valid.
        let status = unsafe {
            ff_edit_insert_image(
                doc.0,
                resource.as_ptr(),
                natural.as_ptr(),
                frame.as_ptr(),
                sampling,
                &raw mut out_id,
                &raw mut out,
            )
        };
        if status == OK {
            assert!(!out.is_null());
        } else {
            assert!(out.is_null(), "failed insert leaves *out null");
            assert_eq!(
                out_id,
                FfObjId {
                    actor: 0,
                    counter: 0xBAD,
                },
                "failed insert does not write out_id"
            );
        }
        (status, out, out_id)
    }

    fn embedded_spec(
        media: &str,
        resource: &ResourceId,
        natural: [u32; 2],
        frame: [f32; 4],
    ) -> FfEmbeddedInsert {
        let mut spec = FfEmbeddedInsert {
            struct_version: 1,
            media_type: [0; 64],
            media_type_len: u32::try_from(media.len()).expect("fits"),
            resource_id: *resource.as_bytes(),
            has_resource: 1,
            poster_id: [0; 32],
            has_poster: 0,
            natural_wh: natural,
            frame_xywh: frame,
            reserved: 0,
        };
        spec.media_type[..media.len()].copy_from_slice(media.as_bytes());
        spec
    }

    fn insert_embedded(
        doc: &OwnedDoc,
        spec: &FfEmbeddedInsert,
    ) -> (FfStatus, *mut FfEdit, FfObjId) {
        let mut out_id = FfObjId {
            actor: 0,
            counter: 0xBAD,
        };
        let mut out: *mut FfEdit = ptr::null_mut();
        // SAFETY: doc and all pointers are valid.
        let status = unsafe { ff_edit_insert_embedded(doc.0, spec, &raw mut out_id, &raw mut out) };
        if status == OK {
            assert!(!out.is_null());
        } else {
            assert!(out.is_null(), "failed insert leaves *out null");
            assert_eq!(
                out_id,
                FfObjId {
                    actor: 0,
                    counter: 0xBAD,
                },
                "failed insert does not write out_id"
            );
        }
        (status, out, out_id)
    }

    #[test]
    fn insert_image_undo_removes_object_keeps_resource_and_redo_restores_id() {
        let (doc, resources) = resource_document(&[("image/png", b"png-image".to_vec())]);
        let resource = resources[0];
        let generation = doc.handle().document.generation();
        let frame = [10.0_f32, 20.0, 100.0, 50.0];
        let (status, edit, out_id) = insert_image(&doc, resource.as_bytes(), [64, 32], frame, 1);
        assert_eq!(status, OK);
        assert_eq!(
            doc.handle().document.generation(),
            generation,
            "constructor does not mutate the document"
        );
        assert_eq!(doc.objects().len(), 0);

        // SAFETY: the edit handle came from a successful constructor.
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, OK);
        assert_eq!(doc.handle().document.generation(), generation + 1);
        let objects = doc.objects();
        assert_eq!(objects.len(), 1);
        assert_eq!(FfObjId::from(objects[0].id), out_id);
        assert_eq!(objects[0].parent, ObjId::ROOT);
        assert_eq!(objects[0].transform, Mat2x3::IDENTITY);
        assert_eq!(objects[0].bounds, Rect::new(10.0, 20.0, 100.0, 50.0));
        assert!(objects[0].ext.is_empty());
        let Payload::Image(image) = &objects[0].payload else {
            panic!("image payload expected");
        };
        assert_eq!(image.resource, resource);
        assert_eq!(image.natural, [64, 32]);
        assert_eq!(image.sampling, Sampling::Linear);
        // SAFETY: the consumed edit handle is still live.
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, PROTOCOL);

        // Undo removes the object; the resource remains as an orphan.
        // SAFETY: the document is live.
        assert_eq!(unsafe { crate::ff_doc_undo(doc.0) }, OK);
        assert_eq!(doc.objects().len(), 0);
        assert!(
            doc.handle().document.resource_meta(resource).is_some(),
            "undo keeps the resource"
        );
        assert_eq!(doc.handle().document.to_decoded().0.resources.len(), 1);

        // Redo restores the same id and keeps a single resource.
        // SAFETY: the document is live.
        assert_eq!(unsafe { crate::ff_doc_redo(doc.0) }, OK);
        let objects = doc.objects();
        assert_eq!(objects.len(), 1);
        assert_eq!(FfObjId::from(objects[0].id), out_id);
        assert_eq!(objects[0].bounds, Rect::new(10.0, 20.0, 100.0, 50.0));
        assert_eq!(doc.handle().document.to_decoded().0.resources.len(), 1);
        let Payload::Image(image) = &objects[0].payload else {
            panic!("image payload expected");
        };
        assert_eq!(image.resource, resource);
        assert_eq!(image.sampling, Sampling::Linear);
    }

    #[test]
    fn insert_image_rejects_missing_resource_and_bad_inputs() {
        let (doc, resources) = resource_document(&[
            ("application/pdf", b"%PDF-main".to_vec()),
            ("image/png", b"png-image".to_vec()),
        ]);
        let pdf = resources[0];
        let png = resources[1];
        let missing = ResourceId::new([0x55; 32]);
        let before = doc.snapshot();
        let natural = [64_u32, 32];
        let frame = [0.0_f32, 0.0, 100.0, 100.0];

        let mut out_id = FfObjId {
            actor: 0,
            counter: 0xBAD,
        };
        let mut out: *mut FfEdit = ptr::null_mut();
        // SAFETY: null out is rejected.
        assert_eq!(
            unsafe {
                ff_edit_insert_image(
                    doc.0,
                    png.as_bytes().as_ptr(),
                    natural.as_ptr(),
                    frame.as_ptr(),
                    1,
                    &raw mut out_id,
                    ptr::null_mut(),
                )
            },
            INVALID_ARGUMENT
        );
        for (resource_id, natural_ptr, frame_ptr) in [
            (ptr::null(), natural.as_ptr(), frame.as_ptr()),
            (png.as_bytes().as_ptr(), ptr::null(), frame.as_ptr()),
            (png.as_bytes().as_ptr(), natural.as_ptr(), ptr::null()),
        ] {
            // SAFETY: each pointer is null or valid for the documented length.
            let status = unsafe {
                ff_edit_insert_image(
                    doc.0,
                    resource_id,
                    natural_ptr,
                    frame_ptr,
                    1,
                    &raw mut out_id,
                    &raw mut out,
                )
            };
            assert_eq!(status, INVALID_ARGUMENT);
            assert!(out.is_null());
            assert_eq!(
                out_id,
                FfObjId {
                    actor: 0,
                    counter: 0xBAD
                }
            );
        }

        assert_eq!(
            insert_image(&doc, missing.as_bytes(), natural, frame, 1).0,
            NOT_FOUND
        );
        assert_eq!(
            insert_image(&doc, pdf.as_bytes(), natural, frame, 1).0,
            UNSUPPORTED
        );
        for bad_natural in [[0, 10], [10, 0], [65_536, 10], [10, 65_536]] {
            assert_eq!(
                insert_image(&doc, png.as_bytes(), bad_natural, frame, 1).0,
                INVALID_ARGUMENT
            );
        }
        for bad_frame in [
            [f32::NAN, 0.0, 10.0, 10.0],
            [0.0, f32::INFINITY, 10.0, 10.0],
            [0.0, 0.0, 0.0, 10.0],
            [0.0, 0.0, 10.0, 0.0],
            [0.0, 0.0, -1.0, 10.0],
            [0.0, 0.0, 8192.5, 10.0],
            [0.0, 0.0, 10.0, 8192.5],
            [0.0, 0.0, 5000.0, 4000.0],
        ] {
            assert_eq!(
                insert_image(&doc, png.as_bytes(), natural, bad_frame, 1).0,
                INVALID_ARGUMENT
            );
        }
        assert_eq!(
            insert_image(&doc, png.as_bytes(), natural, frame, 3).0,
            INVALID_ARGUMENT
        );
        assert_eq!(doc.snapshot(), before, "failed inserts do not mutate");
        assert_eq!(doc.objects().len(), 0);
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "the validation table keeps all flag, media and poster cases together"
    )]
    fn insert_embedded_flags_reserved_and_media_validation() {
        assert_eq!(std::mem::size_of::<FfEmbeddedInsert>(), 172);
        assert_eq!(std::mem::align_of::<FfEmbeddedInsert>(), 4);

        let (doc, resources) = resource_document(&[
            ("application/pdf", b"%PDF-main".to_vec()),
            ("image/webp", b"webp-poster".to_vec()),
            ("application/octet-stream", b"no".to_vec()),
            ("image/png", vec![0_u8; 1_048_577]),
        ]);
        let main = resources[0];
        let poster = resources[1];
        let non_image = resources[2];
        let big_poster = resources[3];
        let missing = ResourceId::new([0x44; 32]);
        let before = doc.snapshot();
        let base = embedded_spec(
            "application/pdf",
            &main,
            [100, 50],
            [0.0, 0.0, 200.0, 100.0],
        );

        let mut out_id = FfObjId {
            actor: 0,
            counter: 0xBAD,
        };
        let mut out: *mut FfEdit = ptr::null_mut();
        // SAFETY: null spec is rejected.
        assert_eq!(
            unsafe { ff_edit_insert_embedded(doc.0, ptr::null(), &raw mut out_id, &raw mut out) },
            INVALID_ARGUMENT
        );
        assert!(out.is_null());
        // SAFETY: null out is rejected.
        assert_eq!(
            unsafe {
                ff_edit_insert_embedded(doc.0, &raw const base, &raw mut out_id, ptr::null_mut())
            },
            INVALID_ARGUMENT
        );
        assert_eq!(
            out_id,
            FfObjId {
                actor: 0,
                counter: 0xBAD
            }
        );

        let mut bad_version = base;
        bad_version.struct_version = 2;
        let mut bad_resource_flag = base;
        bad_resource_flag.has_resource = 0;
        let mut missing_resource_flag = base;
        missing_resource_flag.has_resource = 2;
        let mut bad_poster_flag = base;
        bad_poster_flag.has_poster = 2;
        let mut bad_reserved = base;
        bad_reserved.reserved = 1;
        let mut empty_media = base;
        empty_media.media_type_len = 0;
        let mut long_media = base;
        long_media.media_type_len = 65;
        let mut invalid_utf8 = base;
        invalid_utf8.media_type[0] = 0xff;
        let mut bad_media = base;
        let bad_text = b"Application/PDF";
        bad_media.media_type = [0; 64];
        bad_media.media_type[..bad_text.len()].copy_from_slice(bad_text);
        bad_media.media_type_len = u32::try_from(bad_text.len()).expect("fits");
        let mut missing_main = base;
        missing_main.resource_id = *missing.as_bytes();

        for (index, spec) in [
            bad_version,
            bad_resource_flag,
            missing_resource_flag,
            bad_poster_flag,
            bad_reserved,
            empty_media,
            long_media,
            invalid_utf8,
            bad_media,
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                insert_embedded(&doc, spec).0,
                INVALID_ARGUMENT,
                "flags/media case {index}"
            );
        }
        assert_eq!(insert_embedded(&doc, &missing_main).0, NOT_FOUND);

        let mut poster_missing = base;
        poster_missing.has_poster = 1;
        poster_missing.poster_id = *missing.as_bytes();
        assert_eq!(insert_embedded(&doc, &poster_missing).0, NOT_FOUND);

        let mut poster_non_image = base;
        poster_non_image.has_poster = 1;
        poster_non_image.poster_id = *non_image.as_bytes();
        assert_eq!(insert_embedded(&doc, &poster_non_image).0, UNSUPPORTED);

        let mut poster_oversize = base;
        poster_oversize.has_poster = 1;
        poster_oversize.poster_id = *big_poster.as_bytes();
        assert_eq!(insert_embedded(&doc, &poster_oversize).0, LIMIT_EXCEEDED);

        let mut valid_poster = base;
        valid_poster.has_poster = 1;
        valid_poster.poster_id = *poster.as_bytes();
        let mut bad_natural = valid_poster;
        bad_natural.natural_wh = [0, 10];
        assert_eq!(insert_embedded(&doc, &bad_natural).0, INVALID_ARGUMENT);
        let mut bad_frame = valid_poster;
        bad_frame.frame_xywh = [0.0, 0.0, 9000.0, 10.0];
        assert_eq!(insert_embedded(&doc, &bad_frame).0, INVALID_ARGUMENT);

        assert_eq!(doc.snapshot(), before, "failed inserts do not mutate");
        assert_eq!(doc.objects().len(), 0);
    }

    #[test]
    fn insert_embedded_with_poster_and_roundtrip() {
        let (doc, resources) = resource_document(&[
            ("application/pdf", b"%PDF-main".to_vec()),
            ("image/webp", b"webp-poster".to_vec()),
        ]);
        let main = resources[0];
        let poster = resources[1];
        let frame = [5.0_f32, 6.0, 300.0, 200.0];
        let mut spec = embedded_spec("application/pdf", &main, [120, 80], frame);
        spec.has_poster = 1;
        spec.poster_id = *poster.as_bytes();
        let (status, edit, out_id) = insert_embedded(&doc, &spec);
        assert_eq!(status, OK);
        // SAFETY: the edit handle came from a successful constructor.
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, OK);

        let objects = doc.objects();
        assert_eq!(objects.len(), 1);
        assert_eq!(FfObjId::from(objects[0].id), out_id);
        assert_eq!(objects[0].bounds, Rect::new(5.0, 6.0, 300.0, 200.0));
        let Payload::Embedded(embedded) = &objects[0].payload else {
            panic!("embedded payload expected");
        };
        assert_eq!(embedded.media_type.as_str(), "application/pdf");
        assert_eq!(embedded.resource, main);
        assert_eq!(embedded.poster, Some(poster));
        assert!(embedded.provider.is_none());
        assert_eq!(embedded.settings.len(), 0);
        assert_eq!(embedded.natural, [120, 80]);

        let mut info: crate::FfObjInfo = unsafe { std::mem::zeroed() };
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_object_info(doc.0, out_id, &raw mut info) },
            OK
        );
        assert_eq!(info.kind, 3, "embedded");
        assert_eq!(info.has_resource, 1);
        assert_eq!(info.resource_id, *main.as_bytes());
        assert_eq!(info.has_poster, 1);
        assert_eq!(info.poster_id, *poster.as_bytes());
        assert_eq!(info.natural_wh, [120, 80]);
        assert_eq!(
            &info.media_type[..info.media_type_len as usize],
            b"application/pdf"
        );

        let saved = save_doc(&doc);
        let reopened = open_bytes(&saved);
        let mut reopened_info: crate::FfObjInfo = unsafe { std::mem::zeroed() };
        // SAFETY: the reopened doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_object_info(reopened.0, out_id, &raw mut reopened_info) },
            OK
        );
        assert_eq!(reopened_info.kind, 3);
        assert_eq!(reopened_info.has_resource, 1);
        assert_eq!(reopened_info.resource_id, *main.as_bytes());
        assert_eq!(reopened_info.has_poster, 1);
        assert_eq!(reopened_info.poster_id, *poster.as_bytes());
        assert_eq!(reopened_info.natural_wh, [120, 80]);
        assert_eq!(
            save_doc(&reopened),
            saved,
            "save-open-save is byte-identical"
        );
    }
}
