#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

//! Behavioural tests of the Task 3 replica ABI (`design/48 §1.10`,
//! `design/49 §7`): sidecar counters, fresh actors without a sidecar and the
//! clone transformation.

use std::collections::BTreeMap;
use std::mem::size_of;
use std::ptr;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocumentHeader, DocumentId, GroupPayload, ImagePayload,
    Mat2x3, MediaType, ObjId, ObjStamp, ObjectRecord, OrderKey, Payload, Rect, ResourceBytes,
    ResourceMeta, Sampling, decode_change_set, decode_container, encode_container,
};
use fastform_ffi as ffi;
use ffi::{FfHistoryView, FfObjId, FfReplica, FfStatus, FfTransform};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const MALFORMED: FfStatus = 10;
const BUFFER_FULL: FfStatus = 11;

const DOCUMENT_ID: [u8; 16] = [7; 16];

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// An object id for actor 1.
fn id(counter: u64) -> ObjId {
    ObjId::new(actor(), counter).expect("valid object id")
}

/// The C form of an object id for actor 1.
fn ff_id(counter: u64) -> FfObjId {
    FfObjId { actor: 1, counter }
}

/// An owned document handle.
struct Doc(*mut ffi::FfDoc);

impl Doc {
    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut ffi::FfDoc {
        self.0
    }

    /// Returns the read-only raw handle.
    fn as_ptr(&self) -> *const ffi::FfDoc {
        self.0
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        unsafe { ffi::ff_doc_free(self.0) };
    }
}

/// A zeroed replica POD.
fn zero_replica() -> FfReplica {
    FfReplica {
        actor: 0,
        next_seq: 0,
        next_op: 0,
    }
}

/// Reads `ff_doc_replica` and asserts success.
fn replica_of(doc: &Doc) -> FfReplica {
    let mut value = zero_replica();
    // SAFETY: the handle is live and `value` is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_replica(doc.as_ptr(), &raw mut value) },
        OK
    );
    value
}

/// Opens a document through `ff_doc_create_ex`.
fn create_ex(bytes: &[u8], replica: Option<&FfReplica>) -> (FfStatus, *mut ffi::FfDoc) {
    let replica_ptr = replica.map_or(ptr::null(), ptr::from_ref);
    let mut pointer = ptr::null_mut();
    // SAFETY: the bytes are valid and the out pointer is writable.
    let status = unsafe {
        ffi::ff_doc_create_ex(bytes.as_ptr(), bytes.len(), replica_ptr, &raw mut pointer)
    };
    (status, pointer)
}

/// Saves a document through the size query and retry.
fn save(doc: &Doc) -> Vec<u8> {
    let mut written = 0_usize;
    // SAFETY: the handle is live and `written` is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_ptr(), ptr::null_mut(), 0, &raw mut written) },
        BUFFER_FULL
    );
    assert!(written > 0);
    let mut bytes = vec![0_u8; written];
    let mut out = 0_usize;
    // SAFETY: the buffer is writable and large enough.
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_ptr(), bytes.as_mut_ptr(), bytes.len(), &raw mut out) },
        OK
    );
    assert_eq!(out, written);
    bytes
}

/// Reads the cached diagnostic bytes of an edit handle.
fn change_set_bytes(edit: *mut ffi::FfEdit) -> Vec<u8> {
    let mut written = 0_usize;
    // SAFETY: the edit handle is live and `written` is writable.
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut written) },
        BUFFER_FULL
    );
    assert!(written > 0);
    let mut bytes = vec![0_u8; written];
    let mut out = 0_usize;
    // SAFETY: the buffer is writable and large enough.
    assert_eq!(
        unsafe { ffi::ff_edit_change_set(edit, bytes.as_mut_ptr(), bytes.len(), &raw mut out) },
        OK
    );
    assert_eq!(out, written);
    bytes
}

/// Reads the history view.
fn history(doc: &Doc) -> FfHistoryView {
    let mut view = FfHistoryView {
        can_undo: 0,
        can_redo: 0,
        undo_depth: 0,
        redo_depth: 0,
        generation: 0,
    };
    // SAFETY: the document is live and the view is writable.
    assert_eq!(
        unsafe { ffi::ff_doc_history(doc.as_ptr(), &raw mut view) },
        OK
    );
    view
}

/// A fixture order key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group record at `pos`.
fn group_record(object_id: ObjId, parent: ObjId, pos: &str, bounds: Rect) -> ObjectRecord {
    ObjectRecord {
        id: object_id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 0,
            actor: actor(),
        },
        transform: Mat2x3::IDENTITY,
        bounds,
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// A header with actor 1 and room for object counters.
fn header(next_counter: u64, generation: u64, lamport: u64) -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new(DOCUMENT_ID),
        generation,
        lamport,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor(),
            name: None,
            color: None,
            next_counter,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

/// Encodes one decoded document and its resource chunks.
fn container(decoded: &DecodedDocument, resources: &[ResourceBytes]) -> Vec<u8> {
    encode_container(decoded, resources).expect("fixture container encodes")
}

/// A container with one group object `(1, 2)`.
fn one_group_container() -> Vec<u8> {
    let decoded = DecodedDocument {
        header: header(3, 0, 0),
        objects: vec![group_record(
            id(2),
            ObjId::ROOT,
            "A",
            Rect::new(0.0, 0.0, 10.0, 20.0),
        )],
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    container(&decoded, &[])
}

/// The resource chunk of the frozen API container fixture.
fn fixture_resource() -> ResourceBytes {
    let fixture = decode_container(include_bytes!(
        "../../fastform-api/tests/fixtures/document.fastform"
    ))
    .expect("fixture container decodes");
    fixture
        .resources
        .into_iter()
        .next()
        .expect("fixture carries one resource")
}

#[test]
fn replica_roundtrip_preserves_actor_and_counters() {
    assert_eq!(size_of::<FfReplica>(), 24);

    let mut pointer = ptr::null_mut();
    // SAFETY: the id and out pointer are valid.
    let status = unsafe { ffi::ff_doc_new(DOCUMENT_ID.as_ptr(), 9, 11, 17, &raw mut pointer) };
    assert_eq!(status, OK);
    let doc = Doc(pointer);
    let first = replica_of(&doc);
    assert_eq!(
        first,
        FfReplica {
            actor: 9,
            next_seq: 11,
            next_op: 17,
        }
    );

    let bytes = save(&doc);
    let (status, reopened_ptr) = create_ex(&bytes, Some(&first));
    assert_eq!(status, OK);
    assert!(!reopened_ptr.is_null());
    let reopened = Doc(reopened_ptr);
    assert_eq!(replica_of(&reopened), first);

    // Null arguments are rejected without writing.
    let mut sink = zero_replica();
    // SAFETY: `sink` is writable; null is documented to fail.
    assert_eq!(
        unsafe { ffi::ff_doc_replica(ptr::null(), &raw mut sink) },
        INVALID_ARGUMENT
    );
    // SAFETY: the handle is live; null output is documented to fail.
    assert_eq!(
        unsafe { ffi::ff_doc_replica(doc.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    assert_eq!(sink, zero_replica());
}

#[test]
fn create_ex_from_sidecar_does_not_reset_next_seq_op() {
    let bytes = one_group_container();
    let sidecar = FfReplica {
        actor: 1,
        next_seq: 40,
        next_op: 50,
    };
    let (status, pointer) = create_ex(&bytes, Some(&sidecar));
    assert_eq!(status, OK);
    assert!(!pointer.is_null());
    let doc = Doc(pointer);
    assert_eq!(replica_of(&doc), sidecar);

    let ids = [ff_id(2)];
    let transform = FfTransform {
        kind: 0,
        dx: 2.0,
        dy: 3.0,
        sx: 0.0,
        sy: 0.0,
        scale: 0.0,
        angle_rad: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
    };
    let mut edit = ptr::null_mut();
    // SAFETY: the document is live and the arguments are valid.
    let status = unsafe {
        ffi::ff_edit_transform(
            doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            &raw const transform,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    let bytes = change_set_bytes(edit);
    let change = decode_change_set(&bytes).expect("change set decodes");
    assert_eq!(change.doc, DocumentId::new(DOCUMENT_ID));
    assert_eq!(change.tx.actor, actor());
    assert_eq!(change.tx.seq, sidecar.next_seq);
    assert_eq!(change.start_op, sidecar.next_op);
    // SAFETY: the edit handle is live and unconsumed.
    unsafe { ffi::ff_edit_cancel(edit) };
}

#[test]
fn create_ex_rejects_malformed_sidecar() {
    let valid = one_group_container();
    let valid_replica = FfReplica {
        actor: 1,
        next_seq: 2,
        next_op: 2,
    };
    let invalid = [
        FfReplica {
            actor: 0,
            next_seq: 1,
            next_op: 2,
        },
        FfReplica {
            actor: 1,
            next_seq: 0,
            next_op: 2,
        },
        FfReplica {
            actor: 1,
            next_seq: 1,
            next_op: 0,
        },
        FfReplica {
            actor: 1,
            next_seq: u64::MAX,
            next_op: 2,
        },
        FfReplica {
            actor: 1,
            next_seq: 1,
            next_op: u64::MAX,
        },
    ];
    for replica in invalid {
        let mut pointer = ptr::null_mut();
        // SAFETY: the bytes and replica are readable; `pointer` is writable.
        let status = unsafe {
            ffi::ff_doc_create_ex(
                valid.as_ptr(),
                valid.len(),
                &raw const replica,
                &raw mut pointer,
            )
        };
        assert_eq!(status, INVALID_ARGUMENT, "replica {replica:?}");
        assert!(pointer.is_null(), "replica {replica:?} produced a handle");
    }

    // Truncated and garbage containers are malformed, not a handle.
    for bytes in [&valid[..8], b"not a container".as_slice()] {
        let mut pointer = ptr::null_mut();
        // SAFETY: the bytes and replica are readable; `pointer` is writable.
        let status = unsafe {
            ffi::ff_doc_create_ex(
                bytes.as_ptr(),
                bytes.len(),
                &raw const valid_replica,
                &raw mut pointer,
            )
        };
        assert_eq!(status, MALFORMED);
        assert!(pointer.is_null());
    }
    let mut pointer = ptr::null_mut();
    // SAFETY: a null byte pointer with zero length is rejected by contract.
    let status = unsafe {
        ffi::ff_doc_create_ex(ptr::null(), 0, &raw const valid_replica, &raw mut pointer)
    };
    assert_eq!(status, MALFORMED);
    assert!(pointer.is_null());
    // SAFETY: a null output pointer is rejected before decoding.
    let status = unsafe {
        ffi::ff_doc_create_ex(
            valid.as_ptr(),
            valid.len(),
            &raw const valid_replica,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, INVALID_ARGUMENT);

    // Without a sidecar the replica is fresh: a new actor and 1/2 counters.
    let (status, pointer) = create_ex(&valid, None);
    assert_eq!(status, OK);
    assert!(!pointer.is_null());
    let fresh_doc = Doc(pointer);
    let fresh = replica_of(&fresh_doc);
    assert_ne!(fresh.actor, 1);
    assert_eq!(fresh.next_seq, 1);
    assert_eq!(fresh.next_op, 2);
}

#[test]
fn clone_assigns_new_document_id_and_resets_replica() {
    let mut pointer = ptr::null_mut();
    // SAFETY: the id and out pointer are valid.
    let status = unsafe { ffi::ff_doc_new(DOCUMENT_ID.as_ptr(), 9, 5, 9, &raw mut pointer) };
    assert_eq!(status, OK);
    let original = Doc(pointer);
    let original_replica = replica_of(&original);
    assert_eq!(
        original_replica,
        FfReplica {
            actor: 9,
            next_seq: 5,
            next_op: 9,
        }
    );

    let new_id = [0x22_u8; 16];
    let mut clone_ptr = ptr::null_mut();
    // SAFETY: the handle and id are valid; `clone_ptr` is writable.
    let status =
        unsafe { ffi::ff_doc_clone(original.as_ptr(), new_id.as_ptr(), &raw mut clone_ptr) };
    assert_eq!(status, OK);
    assert!(!clone_ptr.is_null());
    assert_ne!(clone_ptr, original.as_mut());
    let cloned = Doc(clone_ptr);

    let clone_replica = replica_of(&cloned);
    assert_eq!(clone_replica.next_seq, 1);
    assert_eq!(clone_replica.next_op, 2);
    assert_ne!(clone_replica.actor, 9);
    assert_ne!(clone_replica.actor, 0);

    let clone_bytes = save(&cloned);
    let decoded_clone = decode_container(&clone_bytes).expect("clone container decodes");
    assert_eq!(
        decoded_clone.document.header.document_id,
        DocumentId::new(new_id)
    );
    assert_eq!(decoded_clone.document.header.actors.len(), 2);
    assert!(
        decoded_clone.document.header.actors.iter().any(|record| {
            record.id.get() == original_replica.actor && record.next_counter == 2
        })
    );
    let fresh_record = decoded_clone
        .document
        .header
        .actors
        .iter()
        .find(|record| record.id.get() == clone_replica.actor)
        .expect("fresh actor record is in the header");
    assert_eq!(fresh_record.next_counter, 2);

    let clone_history = history(&cloned);
    assert_eq!(clone_history.can_undo, 0);
    assert_eq!(clone_history.undo_depth, 0);
    assert_eq!(clone_history.can_redo, 0);
    assert_eq!(clone_history.redo_depth, 0);

    // The source document is unchanged.
    assert_eq!(replica_of(&original), original_replica);
    let original_bytes = save(&original);
    let decoded_original = decode_container(&original_bytes).expect("original decodes");
    assert_eq!(
        decoded_original.document.header.document_id,
        DocumentId::new(DOCUMENT_ID)
    );

    // Invalid clone arguments leave `out` null.
    let mut out = ptr::dangling_mut::<ffi::FfDoc>();
    // SAFETY: null id is rejected before any read.
    let status = unsafe { ffi::ff_doc_clone(original.as_ptr(), ptr::null(), &raw mut out) };
    assert_eq!(status, INVALID_ARGUMENT);
    assert!(out.is_null());

    // SAFETY: a null output pointer is rejected.
    let status = unsafe { ffi::ff_doc_clone(original.as_ptr(), new_id.as_ptr(), ptr::null_mut()) };
    assert_eq!(status, INVALID_ARGUMENT);

    let mut out = ptr::dangling_mut::<ffi::FfDoc>();
    // SAFETY: a null source handle is rejected.
    let status = unsafe { ffi::ff_doc_clone(ptr::null(), new_id.as_ptr(), &raw mut out) };
    assert_eq!(status, INVALID_ARGUMENT);
    assert!(out.is_null());
}

#[test]
fn clone_preserves_objects_and_resources() {
    let resource = fixture_resource();
    let media = MediaType::new("application/octet-stream").expect("valid media type");
    let resource_meta = ResourceMeta {
        id: resource.id,
        media_type: media,
        size: resource.bytes.len() as u64,
        unknown: Vec::new(),
    };
    let parent = id(2);
    let child = id(3);
    let decoded = DecodedDocument {
        header: header(10, 3, 1),
        objects: vec![
            group_record(parent, ObjId::ROOT, "A", Rect::new(0.0, 0.0, 100.0, 80.0)),
            ObjectRecord {
                id: child,
                parent,
                pos: key("A"),
                at: ObjStamp {
                    lamport: 0,
                    actor: actor(),
                },
                transform: Mat2x3::IDENTITY,
                bounds: Rect::new(5.0, 6.0, 30.0, 20.0),
                payload: Payload::Image(ImagePayload {
                    resource: resource.id,
                    natural: [64, 32],
                    sampling: Sampling::Linear,
                    unknown: Vec::new(),
                }),
                ext: BTreeMap::new(),
                unknown: Vec::new(),
            },
        ],
        tombstones: Vec::new(),
        resources: vec![resource_meta.clone()],
        unknown: Vec::new(),
    };
    let bytes = container(&decoded, std::slice::from_ref(&resource));
    let sidecar = FfReplica {
        actor: 1,
        next_seq: 7,
        next_op: 9,
    };
    let (status, pointer) = create_ex(&bytes, Some(&sidecar));
    assert_eq!(status, OK);
    let original = Doc(pointer);

    let new_id = [0x55_u8; 16];
    let mut clone_ptr = ptr::null_mut();
    // SAFETY: the handle and id are valid; `clone_ptr` is writable.
    let status =
        unsafe { ffi::ff_doc_clone(original.as_ptr(), new_id.as_ptr(), &raw mut clone_ptr) };
    assert_eq!(status, OK);
    assert!(!clone_ptr.is_null());
    let cloned = Doc(clone_ptr);

    let clone_replica = replica_of(&cloned);
    assert_ne!(clone_replica.actor, sidecar.actor);
    assert_eq!(clone_replica.next_seq, 1);
    assert_eq!(clone_replica.next_op, 2);

    let clone_bytes = save(&cloned);
    assert_ne!(clone_bytes, bytes);
    let decoded_clone = decode_container(&clone_bytes).expect("clone container decodes");
    assert_eq!(
        decoded_clone.document.header.document_id,
        DocumentId::new(new_id)
    );
    assert_eq!(decoded_clone.document.header.generation, 3);
    assert_eq!(decoded_clone.document.objects, decoded.objects);
    assert_eq!(
        decoded_clone.document.resources,
        vec![resource_meta.clone()]
    );
    assert_eq!(decoded_clone.resources, vec![resource.clone()]);

    // The source document keeps its identity, objects and resources.
    let original_bytes = save(&original);
    let decoded_original = decode_container(&original_bytes).expect("original decodes");
    assert_eq!(
        decoded_original.document.header.document_id,
        DocumentId::new(DOCUMENT_ID)
    );
    assert_eq!(decoded_original.document.objects, decoded.objects);
    assert_eq!(decoded_original.document.resources, vec![resource_meta]);
    assert_eq!(decoded_original.resources, vec![resource]);
}
