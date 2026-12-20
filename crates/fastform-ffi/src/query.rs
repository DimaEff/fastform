//! Document creation and the spatial query (`design/46 §7.3`).
//!
//! `ff_doc_new` is the only way to create a document in M2: the host supplies
//! the document id, the actor and the sidecar counters, so the core never
//! reads a clock or generates randomness. `ff_doc_query` returns the live
//! object ids whose world bounds intersect a rectangle, sorted by id.

use std::ptr;
use std::thread;

use fastform_api::{ActorId, ActorRecord, DocumentHeader, DocumentId, ErrorCode, ObjId, Rect};
use fastform_core::{ApplyError, Document};

use crate::{DocHandle, FfDoc, FfStatus, catch_status, with_doc_pure_read};

/// A document object id in the C ABI: `(actor, counter)`, 16 bytes.
///
/// The pair is the frozen layout of [`fastform_api::ObjId`]; the explicit POD
/// keeps the generated header free of the sentinel macros cbindgen would emit
/// for the Rust type. The size equality is asserted by the C header and by
/// [`ff_doc_query`]'s tests.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FfObjId {
    /// The actor that issued the id.
    pub actor: u64,
    /// The per-actor counter.
    pub counter: u64,
}

impl From<ObjId> for FfObjId {
    fn from(id: ObjId) -> Self {
        Self {
            actor: id.actor().get(),
            counter: id.counter(),
        }
    }
}

/// Creates an empty document owned by `actor`.
///
/// `document_id`, `actor`, `next_seq` and `next_op` come from the replica
/// sidecar (`design/45 §4.1`). On success `*out` holds the new handle; on any
/// failure it is null. The caller owns the handle and must release it with
/// [`crate::ff_doc_free`].
///
/// # Safety
///
/// `document_id` must point to 16 readable bytes, and `out` must be a valid
/// writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_new(
    document_id: *const u8,
    actor: u64,
    next_seq: u64,
    next_op: u64,
    out: *mut *mut FfDoc,
) -> FfStatus {
    catch_status(|| {
        if document_id.is_null() || out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = ptr::null_mut() };
        let Some(actor) = ActorId::new(actor) else {
            return Err(ErrorCode::InvalidArgument);
        };
        // SAFETY: the caller guarantees 16 readable bytes.
        let mut bytes = [0_u8; 16];
        unsafe { ptr::copy_nonoverlapping(document_id, bytes.as_mut_ptr(), bytes.len()) };
        let header = DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new(bytes),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: actor,
                name: None,
                color: None,
                next_counter: 2,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        };
        let document = Document::new(header, actor, next_seq, next_op).map_err(ApplyError::code)?;
        let handle = Box::new(DocHandle {
            document,
            scene: crate::scene::SceneCache::new(),
            poisoned: false,
            owner: thread::current().id(),
            retired_edits: Vec::new(),
            tool_active: false,
            retired_tools: Vec::new(),
            resource_active: false,
            retired_resource_writers: Vec::new(),
        });
        // SAFETY: `out` is a valid writable pointer checked above.
        unsafe { *out = Box::into_raw(handle).cast::<FfDoc>() };
        Ok(())
    })
}

/// Writes the live object ids that intersect `rect_xywh` into `out`.
///
/// The result is sorted by id. `*count` always receives the number of matches,
/// including on [`ErrorCode::BufferFull`]: when `out` is null or `cap` is too
/// small nothing is written and the host can retry with the reported size.
///
/// # Safety
///
/// `doc` must be a live handle; `rect_xywh` must point to four readable
/// `float`s; `out` must be null or point to `cap` writable [`FfObjId`]s; and
/// `count` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_doc_query(
    doc: *mut FfDoc,
    rect_xywh: *const f32,
    out: *mut FfObjId,
    cap: usize,
    count: *mut usize,
) -> FfStatus {
    with_doc_pure_read(doc, |handle| {
        if rect_xywh.is_null() || count.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `count` is writable and `rect_xywh` has four floats by the
        // contract above.
        unsafe { *count = 0 };
        // SAFETY: the caller guarantees four readable floats.
        let values = unsafe { std::slice::from_raw_parts(rect_xywh, 4) };
        let rect = Rect::new(values[0], values[1], values[2], values[3]);
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.w.is_finite()
            || !rect.h.is_finite()
            || rect.w < 0.0
            || rect.h < 0.0
        {
            return Err(ErrorCode::InvalidArgument);
        }
        let ids = handle.document.query(rect);
        // SAFETY: `count` is writable by the contract above.
        unsafe { *count = ids.len() };
        if out.is_null() || cap < ids.len() {
            return if ids.is_empty() {
                Ok(())
            } else {
                Err(ErrorCode::BufferFull)
            };
        }
        for (slot, id) in ids.into_iter().enumerate() {
            // SAFETY: `out` points to at least `cap >= ids.len()` writable
            // slots and `slot` is below that count.
            unsafe { out.add(slot).write(FfObjId::from(id)) };
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn ff_obj_id_matches_the_frozen_layout() {
        assert_eq!(size_of::<FfObjId>(), 16);
        assert_eq!(size_of::<ObjId>(), 16);
        let actor = ActorId::new(7).expect("actor is valid");
        let id = ObjId::new(actor, 42).expect("counter is valid");
        assert_eq!(
            FfObjId::from(id),
            FfObjId {
                actor: 7,
                counter: 42
            }
        );
    }

    #[test]
    fn new_document_rejects_a_zero_actor() {
        let document_id = [3_u8; 16];
        let mut out = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        let status = unsafe { ff_doc_new(document_id.as_ptr(), 0, 1, 2, &raw mut out) };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
        assert!(out.is_null());
    }

    #[test]
    fn new_document_is_empty_and_queryable() {
        let document_id = [3_u8; 16];
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        let status = unsafe { ff_doc_new(document_id.as_ptr(), 1, 1, 2, &raw mut pointer) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        assert!(!pointer.is_null());

        let rect = [0.0_f32, 0.0, 100.0, 100.0];
        let mut count = 1_usize;
        // SAFETY: the handle is live and the buffers are valid.
        let status =
            unsafe { ff_doc_query(pointer, rect.as_ptr(), ptr::null_mut(), 0, &raw mut count) };
        assert_eq!(status, ErrorCode::Ok as FfStatus);
        assert_eq!(count, 0);

        // SAFETY: the handle came from `ff_doc_new` and is freed once.
        unsafe { crate::ff_doc_free(pointer) };
    }

    #[test]
    fn query_rejects_a_non_finite_rect() {
        let document_id = [3_u8; 16];
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        unsafe { ff_doc_new(document_id.as_ptr(), 1, 1, 2, &raw mut pointer) };
        let rect = [f32::NAN, 0.0, 10.0, 10.0];
        let mut count = 0_usize;
        // SAFETY: the handle is live and the buffers are valid.
        let status =
            unsafe { ff_doc_query(pointer, rect.as_ptr(), ptr::null_mut(), 0, &raw mut count) };
        assert_eq!(status, ErrorCode::InvalidArgument as FfStatus);
        // SAFETY: the handle came from `ff_doc_new` and is freed once.
        unsafe { crate::ff_doc_free(pointer) };
    }
}
