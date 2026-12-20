//! Read-only resource ABI (`design/48 §1.9`, `design/49 §6`).
//!
//! The core stores immutable content-addressed resources; this module exposes
//! their metadata and chunked bytes to the host. The core never decodes image
//! bytes, so `width` and `height` are always zero in the ABI and the host
//! fills them in its own copy after decoding. Nothing here adds resources.

use std::ptr;
use std::slice;

use fastform_api::{ErrorCode, ResourceError, ResourceId, ResourceView};

use crate::scene::copy_fixed_string;
use crate::{FfDoc, FfStatus, with_doc_session_blocked};

/// The largest byte count one [`ff_resource_read`] call returns.
const MAX_READ_CHUNK: u64 = 64 * 1024;

/// Metadata of one stored resource (`design/48 §1.9`, `design/49 §6`),
/// 120 bytes.
///
/// `media_type` and `size` come from the core; `width` and `height` are zero
/// because the core does not decode images. The host fills them in its own
/// copy after `ImageIO` decoding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfResourceMeta {
    /// The content address of the resource.
    pub id: [u8; 32],
    /// The UTF-8 media type; `media_type_len` is authoritative.
    pub media_type: [u8; 64],
    /// The valid byte length of `media_type`.
    pub media_type_len: u32,
    /// The byte length of the resource.
    pub size: u64,
    /// Image width; always `0` from the core.
    pub width: u32,
    /// Image height; always `0` from the core.
    pub height: u32,
}

/// Writes the metadata of the resource `id` into `out`.
///
/// A missing resource returns [`ErrorCode::NotFound`] and leaves `out`
/// unchanged.
///
/// # Safety
///
/// `doc` must be a live handle, `id` must point to 32 readable bytes, and
/// `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_resource_meta(
    doc: *const FfDoc,
    id: *const u8,
    out: *mut FfResourceMeta,
) -> FfStatus {
    with_doc_session_blocked(doc.cast_mut(), |handle| {
        if id.is_null() || out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees 32 readable bytes behind `id`.
        let mut raw = [0_u8; 32];
        unsafe { ptr::copy_nonoverlapping(id, raw.as_mut_ptr(), raw.len()) };
        let resource = ResourceId::new(raw);
        let meta = handle
            .document
            .resource_meta(resource)
            .ok_or(ErrorCode::NotFound)?;
        let mut view = FfResourceMeta {
            id: raw,
            media_type: [0; 64],
            media_type_len: 0,
            size: meta.size,
            width: 0,
            height: 0,
        };
        copy_fixed_string(
            meta.media_type.as_str(),
            &mut view.media_type,
            &mut view.media_type_len,
        );
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, view) };
        Ok(())
    })
}

/// Reads one chunk of the resource `id` starting at `offset` into `buf`.
///
/// One call returns at most 64 KiB; the required chunk is
/// `min(64 KiB, size - offset)` and is reported in `*written`. When `buf` is
/// null or `cap` is smaller than the required chunk, nothing is written and
/// [`ErrorCode::BufferFull`] is returned so the host can retry. A missing
/// resource or an `offset >= size` returns [`ErrorCode::NotFound`].
///
/// # Safety
///
/// `doc` must be a live handle, `id` must point to 32 readable bytes,
/// `buf` must be null or point to `cap` writable bytes, and `written` must be
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_resource_read(
    doc: *const FfDoc,
    id: *const u8,
    offset: u64,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    with_doc_session_blocked(doc.cast_mut(), |handle| {
        if id.is_null() || written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if buf.is_null() && cap > 0 {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = 0 };
        // SAFETY: the caller guarantees 32 readable bytes behind `id`.
        let mut raw = [0_u8; 32];
        unsafe { ptr::copy_nonoverlapping(id, raw.as_mut_ptr(), raw.len()) };
        let resource = ResourceId::new(raw);
        let meta = handle
            .document
            .resource_meta(resource)
            .ok_or(ErrorCode::NotFound)?;
        if offset >= meta.size {
            return Err(ErrorCode::NotFound);
        }
        let remaining = meta.size - offset;
        let chunk = remaining.min(MAX_READ_CHUNK);
        let required = usize::try_from(chunk).map_err(|_| ErrorCode::LimitExceeded)?;
        if buf.is_null() || cap < required {
            // SAFETY: `written` is non-null and writable.
            unsafe { *written = required };
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `buf` points to `cap >= required` writable bytes and
        // `required > 0` because `offset < size`.
        let destination = unsafe { slice::from_raw_parts_mut(buf, required) };
        let read = handle
            .document
            .read(resource, offset, destination)
            .map_err(|error| match error {
                ResourceError::Missing | ResourceError::OutOfRange => ErrorCode::NotFound,
                ResourceError::Io => ErrorCode::Internal,
            })?;
        // SAFETY: `written` is non-null and writable.
        unsafe { *written = read };
        Ok(())
    })
}
