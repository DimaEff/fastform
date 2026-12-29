//! The single `DecodedDocument` bridge of `fastform-core`.

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, Base, ChangeSet, DecodedDocument, DocView, DocumentHeader, DocumentId,
    GroupPayload, Mat2x3, MediaType, ObjId, ObjStamp, Op, OrderKey, Origin, Payload, Rect,
    ResourceBytes, ResourceError, ResourceId, ResourceMeta, Tombstone, TxId,
};
use fastform_core::{ApplyError, Document, Replica};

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

fn empty_decoded(actors: Vec<ActorRecord>) -> (DecodedDocument, Vec<ResourceBytes>) {
    let decoded = DecodedDocument {
        header: header(actors),
        objects: Vec::new(),
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    (decoded, Vec::new())
}

fn document_id(first: u64, last: u64) -> DocumentId {
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&first.to_be_bytes());
    bytes[8..].copy_from_slice(&last.to_be_bytes());
    DocumentId::new(bytes)
}

fn replica_sidecar_counters_are_validated_at_every_boundary() {
    assert_eq!(
        Replica::from_sidecar(0, 1, 2),
        Err(ApplyError::InvalidArgument)
    );
    let invalid_pairs = [
        (0, 2),
        (1, 0),
        (u64::MAX, 2),
        (1, u64::MAX),
        (0, 0),
        (u64::MAX, u64::MAX),
    ];
    for (next_seq, next_op) in invalid_pairs {
        assert_eq!(
            Replica::from_sidecar(3, next_seq, next_op),
            Err(ApplyError::InvalidArgument),
            "sidecar ({next_seq}, {next_op})"
        );
        let replica = Replica {
            actor: actor(3),
            next_seq,
            next_op,
        };
        assert_eq!(
            replica.validate(),
            Err(ApplyError::InvalidArgument),
            "direct validate ({next_seq}, {next_op})"
        );
    }

    let valid = Replica::from_sidecar(3, 1, 2).expect("valid sidecar");
    assert_eq!(valid.actor, actor(3));
    assert_eq!(valid.next_seq, 1);
    assert_eq!(valid.next_op, 2);
    assert_eq!(valid.validate(), Ok(()));
    let boundary = Replica {
        actor: actor(3),
        next_seq: u64::MAX - 1,
        next_op: u64::MAX - 1,
    };
    assert_eq!(boundary.validate(), Ok(()));

    let (decoded, resources) = empty_decoded(vec![record(actor(1), 2)]);
    let invalid = Replica {
        actor: actor(1),
        next_seq: 0,
        next_op: 2,
    };
    match Document::create_ex(decoded, resources, Some(invalid)) {
        Err(error) => assert_eq!(error, ApplyError::InvalidArgument),
        Ok(_) => panic!("an invalid sidecar must be rejected"),
    }
}

fn fresh_replica_derives_its_actor_from_both_document_id_halves() {
    // All-zero id: the zero seed is replaced by 1.
    let (mut decoded, resources) = empty_decoded(Vec::new());
    decoded.header.document_id = document_id(0, 0);
    let doc = Document::create_ex(decoded, resources, None).expect("creates");
    assert_eq!(doc.replica().actor, actor(1));
    assert_eq!(doc.replica().next_seq, Replica::FIRST_SEQ);
    assert_eq!(doc.replica().next_op, Replica::FIRST_OP);

    // Seed 5 with a zero tail stays 5; only the zero seed becomes 1.
    let (mut decoded, resources) = empty_decoded(Vec::new());
    decoded.header.document_id = document_id(5, 0);
    let doc = Document::create_ex(decoded, resources, None).expect("creates");
    assert_eq!(doc.replica().actor, actor(5));

    // `seed ^= tail.rotate_left(17)`: choosing the rotated tail equal to the
    // seed cancels the seed to zero, which becomes 1.
    let tail = 7_u64.rotate_right(17);
    let (mut decoded, resources) = empty_decoded(Vec::new());
    decoded.header.document_id = document_id(7, tail);
    let doc = Document::create_ex(decoded, resources, None).expect("creates");
    assert_eq!(doc.replica().actor, actor(1));
}

fn fresh_replica_skips_an_actor_already_present_in_the_header() {
    // Seed 1 collides with actor 2 only after one increment.
    let (mut decoded, resources) = empty_decoded(vec![record(actor(2), 2)]);
    decoded.header.document_id = document_id(1, 0);
    let doc = Document::create_ex(decoded, resources, None).expect("creates");
    assert_eq!(doc.replica().actor, actor(1));
    let header = doc.to_decoded().0.header;
    assert_eq!(header.actors.len(), 2);
    assert!(header.actors.iter().any(|record| record.id == actor(1)));

    // Seed `u64::MAX` collides and wraps to zero, which must become 1.
    let (mut decoded, resources) = empty_decoded(vec![record(actor(u64::MAX), 2)]);
    decoded.header.document_id = document_id(u64::MAX, 0);
    let doc = Document::create_ex(decoded, resources, None).expect("creates");
    assert_eq!(doc.replica().actor, actor(1));
    let ids: Vec<u64> = doc
        .to_decoded()
        .0
        .header
        .actors
        .iter()
        .map(|record| record.id.get())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&1));
    assert!(ids.contains(&u64::MAX));
}

fn ensure_actor_reuses_an_existing_record_and_adds_a_missing_one() {
    let (decoded, resources) = empty_decoded(vec![record(actor(1), 2), record(actor(2), 3)]);
    let sidecar = Replica {
        actor: actor(1),
        next_seq: 1,
        next_op: 2,
    };
    let doc = Document::create_ex(decoded, resources, Some(sidecar)).expect("creates");
    let actors = doc.to_decoded().0.header.actors;
    assert_eq!(actors.len(), 2, "an existing actor is not duplicated");
    let owner = actors
        .iter()
        .find(|record| record.id == actor(1))
        .expect("existing actor");
    assert_eq!(owner.next_counter, 2);

    let (decoded, resources) = empty_decoded(vec![record(actor(1), 2)]);
    let sidecar = Replica {
        actor: actor(3),
        next_seq: 1,
        next_op: 2,
    };
    let doc = Document::create_ex(decoded, resources, Some(sidecar)).expect("creates");
    let actors = doc.to_decoded().0.header.actors;
    let added = actors
        .iter()
        .find(|record| record.id == actor(3))
        .expect("the sidecar actor is added to the header");
    assert_eq!(added.next_counter, 2);
}

fn ensure_actor_starts_the_counter_above_existing_objects_and_tombstones() {
    let first = actor(1);
    let third = actor(3);
    let fourth = actor(4);
    let live_other = ObjId::new(first, 50).expect("valid id");
    let live_third = ObjId::new(third, 7).expect("valid id");
    let removed_other = ObjId::new(fourth, 9).expect("valid id");
    let decoded = DecodedDocument {
        header: header(vec![record(first, 51)]),
        objects: vec![
            object(live_other, ObjId::ROOT, "A"),
            object(live_third, ObjId::ROOT, "B"),
        ],
        tombstones: vec![Tombstone {
            id: removed_other,
            at: ObjStamp {
                lamport: 2,
                actor: fourth,
            },
        }],
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    let sidecar = Replica {
        actor: third,
        next_seq: 1,
        next_op: 2,
    };
    let doc = Document::create_ex(decoded, Vec::new(), Some(sidecar)).expect("creates");
    let actors = doc.to_decoded().0.header.actors;
    let added = actors
        .iter()
        .find(|record| record.id == third)
        .expect("the sidecar actor is added");
    assert_eq!(
        added.next_counter, 8,
        "the counter continues above actor 3's highest live id"
    );
}
#[test]
fn added_mutation_guard_cases() {
    ensure_actor_reuses_an_existing_record_and_adds_a_missing_one();
    ensure_actor_starts_the_counter_above_existing_objects_and_tombstones();
    fresh_replica_derives_its_actor_from_both_document_id_halves();
    fresh_replica_skips_an_actor_already_present_in_the_header();
    replica_sidecar_counters_are_validated_at_every_boundary();
}
