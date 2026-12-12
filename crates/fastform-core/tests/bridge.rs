//! The single `DecodedDocument` bridge of `fastform-core`.

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, Base, ChangeSet, DecodedDocument, DocView, DocumentHeader, DocumentId,
    GroupPayload, Mat2x3, MediaType, ObjId, ObjStamp, Op, OrderKey, Origin, Payload, Rect,
    ResourceBytes, ResourceError, ResourceId, ResourceMeta, Tombstone, TxId,
};
use fastform_core::Document;

fn actor(value: u64) -> ActorId {
    ActorId::new(value).expect("nonzero actor")
}

fn record(actor_id: ActorId, next_counter: u64) -> ActorRecord {
    ActorRecord {
        id: actor_id,
        name: None,
        color: None,
        next_counter,
    }
}

fn header(actors: Vec<ActorRecord>) -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([7; 16]),
        generation: 4,
        lamport: 9,
        frontier: Vec::new(),
        actors,
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

fn object(id: ObjId, parent: ObjId, pos: &str) -> fastform_api::ObjectRecord {
    fastform_api::ObjectRecord {
        id,
        parent,
        pos: OrderKey::parse(pos.as_bytes()).expect("valid key"),
        at: ObjStamp {
            lamport: 3,
            actor: id.actor(),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect::new(0.0, 0.0, 10.0, 20.0),
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

fn decoded_fixture() -> (DecodedDocument, Vec<ResourceBytes>) {
    let first = actor(1);
    let second = actor(2);
    let child = ObjId::new(first, 3).expect("valid id");
    let parent = ObjId::new(first, 5).expect("valid id");
    let other = ObjId::new(second, 2).expect("valid id");
    let removed = ObjId::new(second, 9).expect("valid id");

    let low = ResourceId::new([3; 32]);
    let high = ResourceId::new([9; 32]);
    let media = MediaType::new("image/png").expect("valid media type");
    let decoded = DecodedDocument {
        header: header(vec![record(first, 6), record(second, 10)]),
        objects: vec![
            object(child, parent, "A"),
            object(parent, ObjId::ROOT, "A"),
            object(other, ObjId::ROOT, "A"),
        ],
        tombstones: vec![Tombstone {
            id: removed,
            at: ObjStamp {
                lamport: 2,
                actor: second,
            },
        }],
        resources: vec![
            ResourceMeta {
                id: low,
                media_type: media.clone(),
                size: 3,
                unknown: Vec::new(),
            },
            ResourceMeta {
                id: high,
                media_type: media,
                size: 1,
                unknown: Vec::new(),
            },
        ],
        unknown: vec![("x".to_owned(), vec![1, 2])],
    };
    let resources = vec![
        ResourceBytes {
            id: low,
            bytes: vec![1, 2, 3],
        },
        ResourceBytes {
            id: high,
            bytes: vec![9],
        },
    ];
    (decoded, resources)
}

#[test]
fn from_decoded_sorts_children_and_round_trips_bytes() {
    let (decoded, resources) = decoded_fixture();
    let doc = Document::from_decoded(decoded.clone(), resources.clone()).expect("decodes");

    let first = actor(1);
    let second = actor(2);
    let parent = ObjId::new(first, 5).expect("valid id");
    let child = ObjId::new(first, 3).expect("valid id");
    let other = ObjId::new(second, 2).expect("valid id");
    assert_eq!(doc.children(ObjId::ROOT), &[parent, other]);
    assert_eq!(doc.children(parent), &[child]);
    assert_eq!(doc.object_count(), 3);
    assert_eq!(doc.generation(), 4);
    assert_eq!(doc.parent(child), Some(parent));

    let (round_tripped_document, round_tripped_resources) = doc.to_decoded();
    assert_eq!(round_tripped_document, decoded);
    assert_eq!(round_tripped_resources, resources);
}

#[test]
fn resources_are_read_in_chunks() {
    let (decoded, resources) = decoded_fixture();
    let doc = Document::from_decoded(decoded, resources).expect("decodes");
    let present = ResourceId::new([3; 32]);
    let missing = ResourceId::new([1; 32]);
    let view = doc.resources();

    assert_eq!(view.len(present), Some(3));
    assert_eq!(view.len(missing), None);

    let mut buffer = [0_u8; 2];
    assert_eq!(view.read(present, 1, &mut buffer), Ok(2));
    assert_eq!(buffer, [2, 3]);
    assert_eq!(view.read(present, 3, &mut buffer), Ok(0));
    assert_eq!(
        view.read(present, 4, &mut buffer),
        Err(ResourceError::OutOfRange)
    );
    assert_eq!(
        view.read(missing, 0, &mut buffer),
        Err(ResourceError::Missing)
    );
}

#[test]
fn from_decoded_rejects_a_duplicate_object_id() {
    let (mut decoded, resources) = decoded_fixture();
    let duplicate = decoded.objects[0].clone();
    decoded.objects.push(duplicate);
    assert!(Document::from_decoded(decoded, resources).is_err());
}

#[test]
fn a_new_document_encodes_and_decodes_through_the_same_bridge() {
    let first = actor(1);
    let mut doc = Document::new(header(vec![record(first, 3)]), first, 1, 2).expect("new");
    let id = ObjId::new(first, 2).expect("valid id");
    let set = ChangeSet {
        schema: 1,
        doc: doc.header().document_id,
        tx: TxId {
            actor: first,
            seq: 1,
        },
        lamport: 1,
        base: Base {
            rev: doc.header().generation,
            deps: Vec::new(),
        },
        start_op: 2,
        origin: Origin::User,
        gesture: None,
        pre: Vec::new(),
        ops: vec![Op::Add {
            object: object(id, ObjId::ROOT, "A"),
        }],
        unknown: Vec::new(),
    };
    doc.apply(&set).expect("add applies");

    let (decoded, resources) = doc.to_decoded();
    assert_eq!(decoded.objects.len(), 1);
    assert_eq!(decoded.objects[0].id, id);
    assert_eq!(resources, Vec::new());

    let reloaded = Document::from_decoded(decoded, resources).expect("reloads");
    assert_eq!(reloaded.children(ObjId::ROOT), &[id]);
}
