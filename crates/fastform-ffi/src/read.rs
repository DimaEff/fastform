//! The read ABI (`design/48 §1.3`, `design/49 §2`): history, object info(s),
//! children, topmost hit-test and selection bounds.
//!
//! Every entry point is a thin adapter over `fastform-core`: it validates
//! pointers and numeric arguments, reports sizes through the out-parameters
//! on `BufferFull`, and writes nothing on a failed buffer query.

use std::ptr;
use std::slice;

use fastform_api::{DocView, ErrorCode, ObjId, PluginIdRef, PrefixVersion, Vec2};
use fastform_compose::brush_engine;
use fastform_core::{ApplyError, ObjectInfo, ObjectKind, object_flags};

use crate::{FfDoc, FfObjId, FfStatus, with_doc_pure_read, with_doc_session_blocked};

/// The ABI version of `FfObjInfo`.
const OBJ_INFO_VERSION: u32 = 1;

/// The maximum number of ids accepted by `ff_doc_object_infos`.
const MAX_OBJECT_INFOS: usize = 4096;

/// A major/minor/patch version with an explicit pad, 8 bytes
/// (`design/49 §2`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfVersion {
    /// Major version.
    pub major: u16,
    /// Minor version.
    pub minor: u16,
    /// Patch version.
    pub patch: u16,
    /// Reserved, always zero.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "`design/49 §2` fixes the field name as `_pad`"
    )]
    pub _pad: u16,
}

/// A snapshot of the undo/redo stacks, 32 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfHistoryView {
    /// `1` when there is a gesture to undo, else `0`.
    pub can_undo: u32,
    /// `1` when there is a gesture to redo, else `0`.
    pub can_redo: u32,
    /// The number of undo entries.
    pub undo_depth: u64,
    /// The number of redo entries.
    pub redo_depth: u64,
    /// The current document generation.
    pub generation: u64,
}

/// One object's read model, 744 bytes (`design/48 §1.3`, `design/49 §2`).
///
/// `struct_version` is `1`. Strings are fixed UTF-8 buffers whose lengths are
/// authoritative; no NUL terminator is required and trailing bytes stay zero.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfObjInfo {
    /// The structure version; `1`.
    pub struct_version: u32,
    /// The object id.
    pub id: FfObjId,
    /// The parent id; `ROOT` for top-level objects.
    pub parent: FfObjId,
    /// `0 stroke | 1 image | 2 group | 3 embedded | 4 plugin | 5 unavailable`.
    pub kind: u32,
    /// Bit flags: `can_edit`, `can_resize`, `can_bind`, `available`,
    /// `missing_brush`, `truncated`.
    pub flags: u32,
    /// Bounds in parent coordinates as `[x, y, w, h]`.
    pub bounds_parent: [f32; 4],
    /// Bounds in world coordinates as `[x, y, w, h]`.
    pub bounds_world: [f32; 4],
    /// `Mat2x3` in parent coordinates as `[a, b, tx, c, d, ty]`.
    pub transform_parent: [f32; 6],
    /// The stroke brush id.
    pub brush_id: [u8; 96],
    /// The valid byte length of `brush_id`.
    pub brush_id_len: u32,
    /// The stroke brush version.
    pub brush_version: FfVersion,
    /// The embedded/plugin provider id.
    pub provider_id: [u8; 96],
    /// The valid byte length of `provider_id`.
    pub provider_id_len: u32,
    /// The embedded/plugin provider version.
    pub provider_version: FfVersion,
    /// The embedded media type.
    pub media_type: [u8; 64],
    /// The valid byte length of `media_type`.
    pub media_type_len: u32,
    /// The plugin type id as `<plugin>:<name>`.
    pub type_id: [u8; 128],
    /// The valid byte length of `type_id`.
    pub type_id_len: u32,
    /// The unavailable payload's original type.
    pub original_type: [u8; 128],
    /// The valid byte length of `original_type`.
    pub original_type_len: u32,
    /// `0 unknown-type | 1 provider-missing | 2 schema-mismatch`.
    pub unavailable_reason: u32,
    /// Natural width and height for image/embedded payloads.
    pub natural_wh: [u32; 2],
    /// The payload resource id, valid when `has_resource` is `1`.
    pub resource_id: [u8; 32],
    /// `1` when `resource_id` is valid, else `0`.
    pub has_resource: u32,
    /// The embedded poster id, valid when `has_poster` is `1`.
    pub poster_id: [u8; 32],
    /// `1` when `poster_id` is valid, else `0`.
    pub has_poster: u32,
    /// The plugin payload's data schema.
    pub schema: u32,
}

/// Writes the undo/redo stack state and generation into `out`.
///
/// # Safety
///
/// `doc` must be a live handle and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_history(doc: *const FfDoc, out: *mut FfHistoryView) -> FfStatus {
    with_doc_pure_read(doc.cast_mut(), |handle| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let state = handle.document.history_state();
        let view = FfHistoryView {
            can_undo: u32::from(state.can_undo),
            can_redo: u32::from(state.can_redo),
            undo_depth: state.undo_depth,
            redo_depth: state.redo_depth,
            generation: handle.document.generation(),
        };
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, view) };
        Ok(())
    })
}

/// Writes the read model of `id` into `out`.
///
/// A missing, invalid or tombstoned id returns [`ErrorCode::NotFound`] and
/// leaves `out` unchanged.
///
/// # Safety
///
/// `doc` must be a live handle and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_object_info(
    doc: *mut FfDoc,
    id: FfObjId,
    out: *mut FfObjInfo,
) -> FfStatus {
    with_doc_pure_read(doc, |handle| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let Some(object) = ff_obj_id(id) else {
            return Err(ErrorCode::NotFound);
        };
        let Some(info) = handle.document.object_info(object) else {
            return Err(ErrorCode::NotFound);
        };
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, info_to_c(&info)) };
        Ok(())
    })
}

/// Writes read models for every present id in `ids[0..count]` into `out`.
///
/// Missing ids are skipped; `*written` receives the number of present entries
/// and `*missing` the number of skipped ids. When `out` is null or `cap` is
/// smaller than the present count, nothing is written and
/// [`ErrorCode::BufferFull`] is returned with the full counts reported.
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids (or
/// be null when `count` is zero); `out` must be null or point to `cap`
/// writable slots; `written` and `missing` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_object_infos(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    out: *mut FfObjInfo,
    cap: usize,
    written: *mut usize,
    missing: *mut usize,
) -> FfStatus {
    with_doc_pure_read(doc, |handle| {
        if written.is_null() || missing.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if count > 0 && ids.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if count > MAX_OBJECT_INFOS {
            return Err(ErrorCode::LimitExceeded);
        }
        let mut infos = Vec::new();
        let mut missing_count = 0_usize;
        if count > 0 {
            // SAFETY: the caller guarantees `count` readable ids.
            let input = unsafe { slice::from_raw_parts(ids, count) };
            for &raw in input {
                let Some(object) = ff_obj_id(raw) else {
                    missing_count += 1;
                    continue;
                };
                let Some(info) = handle.document.object_info(object) else {
                    missing_count += 1;
                    continue;
                };
                infos.push(info_to_c(&info));
            }
        }
        let required = infos.len();
        // SAFETY: both count pointers are non-null and writable.
        unsafe {
            *written = required;
            *missing = missing_count;
        }
        if required == 0 {
            return Ok(());
        }
        if out.is_null() || cap < required {
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `out` has room for `required` entries and `infos` is a
        // readable slice of exactly that length.
        unsafe { ptr::copy_nonoverlapping(infos.as_ptr(), out, required) };
        Ok(())
    })
}

/// Writes the children of `parent` into `out`, sorted by `(pos, actor,
/// counter)`.
///
/// `*count` receives the full child count, including on `BufferFull`; when
/// `out` is null or `cap` is too small nothing is written.
///
/// # Safety
///
/// `doc` must be a live handle; `out` must be null or point to `cap`
/// writable ids; `count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_children(
    doc: *mut FfDoc,
    parent: FfObjId,
    out: *mut FfObjId,
    cap: usize,
    count: *mut usize,
) -> FfStatus {
    with_doc_pure_read(doc, |handle| {
        if count.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `count` is non-null and writable.
        unsafe { *count = 0 };
        let children = ff_obj_id(parent).map_or(&[][..], |id| handle.document.children(id));
        let needed = children.len();
        // SAFETY: `count` is non-null and writable.
        unsafe { *count = needed };
        if needed == 0 {
            return Ok(());
        }
        if out.is_null() || cap < needed {
            return Err(ErrorCode::BufferFull);
        }
        for (index, child) in children.iter().enumerate() {
            // SAFETY: `out` has `cap >= needed` writable slots and `index` is
            // below that count.
            unsafe { out.add(index).write(FfObjId::from(*child)) };
        }
        Ok(())
    })
}

/// Writes the live ids within `tolerance` of `(x, y)` into `out`, topmost
/// first.
///
/// `doc` is mutable because the lazy R-tree may need to rebuild before the
/// query. `*count` receives the full hit count, including on `BufferFull`;
/// when `out` is null or `cap` is too small nothing is written.
///
/// # Safety
///
/// `doc` must be a live handle; `out` must be null or point to `cap` writable
/// ids; `count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_hit_test(
    doc: *mut FfDoc,
    x: f32,
    y: f32,
    tolerance: f32,
    out: *mut FfObjId,
    cap: usize,
    count: *mut usize,
) -> FfStatus {
    with_doc_session_blocked(doc, |handle| {
        if count.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if !x.is_finite() || !y.is_finite() || !tolerance.is_finite() || tolerance < 0.0 {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `count` is non-null and writable.
        unsafe { *count = 0 };
        let hits = handle.document.hit_test(Vec2::new(x, y), tolerance);
        let needed = hits.len();
        // SAFETY: `count` is non-null and writable.
        unsafe { *count = needed };
        if needed == 0 {
            return Ok(());
        }
        if out.is_null() || cap < needed {
            return Err(ErrorCode::BufferFull);
        }
        for (index, id) in hits.iter().enumerate() {
            // SAFETY: `out` has `cap >= needed` writable slots and `index` is
            // below that count.
            unsafe { out.add(index).write(FfObjId::from(*id)) };
        }
        Ok(())
    })
}

/// Writes the world-space AABB union of `ids` as `[x, y, w, h]`.
///
/// All-or-nothing: any missing, invalid or tombstoned id returns
/// [`ErrorCode::NotFound`] and leaves `out_aabb` unchanged. An empty selection
/// writes four zeros.
///
/// # Safety
///
/// `doc` must be a live handle; `ids` must point to `count` readable ids (or
/// be null when `count` is zero); `out_aabb` must point to four writable
/// `float`s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_selection_bounds(
    doc: *mut FfDoc,
    ids: *const FfObjId,
    count: usize,
    out_aabb: *mut f32,
) -> FfStatus {
    with_doc_pure_read(doc, |handle| {
        if out_aabb.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if count > 0 && ids.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let mut objects = Vec::with_capacity(count);
        if count > 0 {
            // SAFETY: the caller guarantees `count` readable ids.
            let input = unsafe { slice::from_raw_parts(ids, count) };
            for &raw in input {
                let Some(object) = ff_obj_id(raw) else {
                    return Err(ErrorCode::NotFound);
                };
                objects.push(object);
            }
        }
        let bounds = handle
            .document
            .selection_bounds(&objects)
            .map_err(ApplyError::code)?;
        let values = [bounds.x, bounds.y, bounds.w, bounds.h];
        // SAFETY: `out_aabb` points to four writable floats by the contract.
        unsafe { ptr::copy_nonoverlapping(values.as_ptr(), out_aabb, values.len()) };
        Ok(())
    })
}

/// Converts a C object id; `None` covers the non-canonical sentinel forms.
fn ff_obj_id(value: FfObjId) -> Option<ObjId> {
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

/// Converts a core version into the C version.
fn version(value: PrefixVersion) -> FfVersion {
    FfVersion {
        major: value.major,
        minor: value.minor,
        patch: value.patch,
        _pad: 0,
    }
}

/// A fully zeroed `FfObjInfo`, valid because every field is plain data.
fn zeroed_info() -> FfObjInfo {
    // SAFETY: `FfObjInfo` contains only integers, floats and byte arrays, so
    // the all-zero bit pattern is a valid value.
    unsafe { std::mem::zeroed() }
}

/// Copies at most `buffer.len()` bytes of `source` on a UTF-8 boundary.
fn copy_string(source: &str, buffer: &mut [u8], length: &mut u32, truncated: &mut bool) {
    let mut end = source.len().min(buffer.len());
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    buffer[..end].copy_from_slice(&source.as_bytes()[..end]);
    *length = u32::try_from(end).unwrap_or(u32::MAX);
    if end < source.len() {
        *truncated = true;
    }
}

/// Maps the core read model into the fixed C layout.
fn info_to_c(info: &ObjectInfo) -> FfObjInfo {
    let mut out = zeroed_info();
    out.struct_version = OBJ_INFO_VERSION;
    out.id = info.id.into();
    out.parent = info.parent.into();
    out.kind = info.kind as u32;
    out.bounds_parent = [
        info.bounds_parent.x,
        info.bounds_parent.y,
        info.bounds_parent.w,
        info.bounds_parent.h,
    ];
    out.bounds_world = [
        info.bounds_world.x,
        info.bounds_world.y,
        info.bounds_world.w,
        info.bounds_world.h,
    ];
    out.transform_parent = info.transform_parent.m;
    let mut truncated = false;
    copy_string(
        &info.brush_id,
        &mut out.brush_id,
        &mut out.brush_id_len,
        &mut truncated,
    );
    out.brush_version = version(info.brush_version);
    copy_string(
        &info.provider_id,
        &mut out.provider_id,
        &mut out.provider_id_len,
        &mut truncated,
    );
    out.provider_version = version(info.provider_version);
    copy_string(
        &info.media_type,
        &mut out.media_type,
        &mut out.media_type_len,
        &mut truncated,
    );
    copy_string(
        &info.type_id,
        &mut out.type_id,
        &mut out.type_id_len,
        &mut truncated,
    );
    copy_string(
        &info.original_type,
        &mut out.original_type,
        &mut out.original_type_len,
        &mut truncated,
    );
    out.unavailable_reason = info.unavailable_reason;
    out.natural_wh = info.natural_wh;
    if let Some(resource) = info.resource_id {
        out.resource_id.copy_from_slice(resource.as_bytes());
        out.has_resource = 1;
    }
    if let Some(poster) = info.poster_id {
        out.poster_id.copy_from_slice(poster.as_bytes());
        out.has_poster = 1;
    }
    out.schema = info.schema;
    let mut flags = info.flags;
    if truncated {
        flags |= object_flags::TRUNCATED;
    }
    if info.kind == ObjectKind::Stroke
        && brush_engine(PluginIdRef(info.brush_id.as_str())).is_none()
    {
        flags |= object_flags::MISSING_BRUSH;
    }
    out.flags = flags;
    out
}
