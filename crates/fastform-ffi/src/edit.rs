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
    DocView, ErrorCode, GeometryBuf, MAX_CHANGESET_BYTES, MAX_OPAQUE_BYTES, MAX_STYLE_SIZE, ObjId,
    ObjectRecord, PluginRef, Rect, Sample, StrokePayload, StrokeStyle, Vertex, encode_change_set,
    replay_stroke,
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
        if doc_handle.tool_active {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use fastform_api::{
        ActorId, ActorRecord, BrushInfo, BrushParams, BrushResult, BrushStroke, Color,
        CommonBrushParams, CostHint, DocumentHeader, DocumentId, FrameStats, GeometryBuf,
        MAX_OPAQUE_BYTES, Mat2x3, ObjId, ObjectRecord, Op, Payload, PluginId, Rect, Sample,
        StrokeStyle, Vertex, encode_document, rect_under, replay_stroke,
    };
    use fastform_compose::{RegistryBrushResolver, brush_engine};
    use fastform_core::{Document, StrokeCommit, StrokeExtra};

    use crate::style::FfStrokeStyle;

    const OK: FfStatus = 0;
    const INVALID_ARGUMENT: FfStatus = 2;
    const LIMIT_EXCEEDED: FfStatus = 4;
    const NOT_FOUND: FfStatus = 8;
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
}
