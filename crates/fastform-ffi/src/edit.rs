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

use fastform_api::{ChangeSet, DocView, ErrorCode, MAX_CHANGESET_BYTES, ObjId, encode_change_set};
use fastform_core::{ApplyError, Arrange, Transform, TransformKind};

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
