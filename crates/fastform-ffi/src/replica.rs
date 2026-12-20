//! Replica sidecar and clone ABI (`design/48 §1.10`, `design/49 §7`).
//!
//! `replica.json` is a host-side sidecar, never part of the `.fastform`
//! format: `ff_doc_create_ex` accepts its fields as a 24-byte POD,
//! `ff_doc_replica` hands them back for the next save, and `ff_doc_clone`
//! re-encodes the document under a new `DocumentId` with a fresh replica.

use std::ptr;
use std::slice;

use fastform_api::{DocumentId, ErrorCode, decode_container};
use fastform_core::{ApplyError, Document, Replica};

use crate::{
    FfDoc, FfStatus, allocate_doc_handle, catch_status, container_code, with_doc_pure_read,
    with_doc_session_blocked,
};

/// The replica identity and counters carried by `replica.json`, 24 bytes
/// (`design/49 §7`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfReplica {
    /// The local actor that issues this replica's change sets; never `0`.
    pub actor: u64,
    /// The next local transaction sequence number; starts at `1`.
    pub next_seq: u64,
    /// The next local operation counter; starts at `2`.
    pub next_op: u64,
}

/// Opens a `.fastform` container with an optional replica sidecar.
///
/// `bytes` is copied before the function returns. With a non-null `replica`
/// the local actor and both counters come from the sidecar; with a null
/// sidecar the document receives a fresh actor, the `1/2` counters, and a
/// warning on stderr, because reopening without the sidecar cannot continue
/// the old `(seq, start_op)` sequence. On success `*out` holds the new handle;
/// on any failure it is null. The caller owns the handle and must release it
/// with [`crate::ff_doc_free`].
///
/// An invalid sidecar (`actor == 0`, a zero counter, or a counter at
/// `u64::MAX`) returns [`ErrorCode::InvalidArgument`]; malformed container
/// bytes return [`ErrorCode::Malformed`] and never produce a handle.
///
/// # Safety
///
/// `bytes` must point to `len` readable bytes (or be null when `len` is
/// zero), `replica` must be null or point to a readable [`FfReplica`], and
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_create_ex(
    bytes: *const u8,
    len: usize,
    replica: *const FfReplica,
    out: *mut *mut FfDoc,
) -> FfStatus {
    catch_status(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = ptr::null_mut() };
        if bytes.is_null() {
            return if len == 0 {
                Err(ErrorCode::Malformed)
            } else {
                Err(ErrorCode::InvalidArgument)
            };
        }
        if len > isize::MAX as usize {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees `len` readable bytes.
        let input = unsafe { slice::from_raw_parts(bytes, len) };
        let container = decode_container(input).map_err(container_code)?;
        let replica = if replica.is_null() {
            None
        } else {
            // SAFETY: the caller guarantees a readable `FfReplica`.
            let raw = unsafe { *replica };
            Some(
                Replica::from_sidecar(raw.actor, raw.next_seq, raw.next_op)
                    .map_err(ApplyError::code)?,
            )
        };
        let document = Document::create_ex(container.document, container.resources, replica)
            .map_err(ApplyError::code)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = allocate_doc_handle(document) };
        Ok(())
    })
}

/// Writes the current replica identity and counters into `out`.
///
/// The host writes these values to `replica.json`; they are not stored in
/// the `.fastform` container.
///
/// # Safety
///
/// `doc` must be a live handle and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_replica(doc: *const FfDoc, out: *mut FfReplica) -> FfStatus {
    with_doc_pure_read(doc.cast_mut(), |handle| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let replica = handle.document.replica();
        let value = FfReplica {
            actor: replica.actor.get(),
            next_seq: replica.next_seq,
            next_op: replica.next_op,
        };
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, value) };
        Ok(())
    })
}

/// Re-encodes the document under `new_document_id` and a fresh replica.
///
/// Objects, tombstones and resource bytes are preserved; the local history
/// is empty; the fresh replica has a new actor and `1/2` counters. On success
/// `*out` holds the new handle; on any failure it is null. The source handle
/// is unchanged and remains owned by the caller.
///
/// # Safety
///
/// `doc` must be a live handle, `new_document_id` must point to 16 readable
/// bytes, and `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_clone(
    doc: *const FfDoc,
    new_document_id: *const u8,
    out: *mut *mut FfDoc,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    if new_document_id.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    let mut bytes = [0_u8; 16];
    // SAFETY: `new_document_id` points to 16 readable bytes by contract.
    unsafe { ptr::copy_nonoverlapping(new_document_id, bytes.as_mut_ptr(), bytes.len()) };
    let new_id = DocumentId::new(bytes);
    with_doc_session_blocked(doc.cast_mut(), |handle| {
        let document = handle.document.clone(new_id).map_err(ApplyError::code)?;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = allocate_doc_handle(document) };
        Ok(())
    })
}
