//! `apply`, inversion, history and ordering rules of `fastform-core`.

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, Base, ChangeSet, Color, DocView, DocumentHeader, DocumentId, FieldPatch,
    GroupPayload, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Patch, Payload,
    PayloadPatch, PluginId, PluginRef, PrefixVersion, Rect, Sample, SampleMode, StrokePayload,
    StrokeStyle, TxId, decode_document, encode_document,
};
use fastform_core::{ApplyError, Document};
use proptest::prelude::*;

fn local() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

fn actor_record(actor: ActorId) -> ActorRecord {
    ActorRecord {
        id: actor,
        name: None,
        color: None,
        // `apply` rejects `id.counter() >= next_counter` (`design/46 §1.5`);
        // this fixture issues dense ids from `2`, so reserve a wide range.
        next_counter: 1_000_000,
    }
}

fn header(actors: Vec<ActorRecord>) -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([7; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors,
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

fn empty_doc() -> Document {
    Document::new(header(vec![actor_record(local())]), local(), 1, 2).expect("valid fixture header")
}

fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key is base-62")
}

fn group_object(id: ObjId, parent: ObjId, pos: &str) -> ObjectRecord {
    ObjectRecord {
        id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 1,
            actor: local(),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect::new(0.0, 0.0, 1.0, 1.0),
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

fn object(counter: u64, parent: ObjId, pos: &str) -> ObjectRecord {
    let id = ObjId::new(local(), counter).expect("counter is at least 2");
    group_object(id, parent, pos)
}

fn stroke_record(counter: u64, pos: &str, samples: Vec<Sample>) -> ObjectRecord {
    ObjectRecord {
        id: ObjId::new(local(), counter).expect("counter is at least 2"),
        parent: ObjId::ROOT,
        pos: key(pos),
        at: ObjStamp {
            lamport: 1,
            actor: local(),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect::new(0.0, 0.0, 1.0, 1.0),
        payload: Payload::Stroke(StrokePayload {
            brush: PluginRef {
                id: PluginId::new("com.example.brush").expect("a plugin id"),
                version: PrefixVersion::new(1, 0, 0),
            },
            seed: 7,
            samples,
            style: StrokeStyle {
                size: 2.0,
                color: Color(0x1122_3344),
                opacity: 1.0,
                extra: Vec::new(),
            },
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// The inverse of `at` is not defined: it is a last-write stamp, so a canonical
/// comparison ignores it and keeps the document content only.
fn canonical(doc: &Document) -> Vec<ObjectRecord> {
    let stamp = ObjStamp {
        lamport: 0,
        actor: local(),
    };
    doc.to_decoded()
        .0
        .objects
        .into_iter()
        .map(|mut record| {
            record.at = stamp;
            record
        })
        .collect()
}

fn change_set(doc: &Document, seq: u64, start_op: u64, ops: Vec<Op>) -> ChangeSet {
    change_set_with_origin(doc, seq, start_op, Origin::User, ops)
}

fn change_set_with_origin(
    doc: &Document,
    seq: u64,
    start_op: u64,
    origin: Origin,
    ops: Vec<Op>,
) -> ChangeSet {
    let lamport = doc
        .header()
        .frontier
        .iter()
        .map(|leaf| leaf.lamport)
        .max()
        .unwrap_or(0)
        + 1;
    ChangeSet {
        schema: 1,
        doc: doc.header().document_id,
        tx: TxId {
            actor: local(),
            seq,
        },
        lamport,
        base: Base {
            rev: doc.header().generation,
            deps: doc.header().frontier.clone(),
        },
        start_op,
        origin,
        gesture: None,
        pre: Vec::new(),
        ops,
        unknown: Vec::new(),
    }
}

#[test]
fn apply_then_inverse_restores_the_document() {
    let mut doc = empty_doc();
    let a = object(2, ObjId::ROOT, "A");
    let b = object(3, ObjId::ROOT, "B");
    let seed = change_set(
        &doc,
        1,
        2,
        vec![Op::Add { object: a.clone() }, Op::Add { object: b.clone() }],
    );
    doc.apply(&seed).expect("seed set applies");

    let before = canonical(&doc);
    let change = change_set(
        &doc,
        2,
        4,
        vec![
            Op::Modify {
                id: a.id,
                patch: Patch {
                    fields: vec![
                        FieldPatch::Transform(Mat2x3::new([2.0, 0.0, 5.0, 0.0, 2.0, 6.0])),
                        FieldPatch::Bounds(Rect::new(1.0, 2.0, 3.0, 4.0)),
                        FieldPatch::Pos(key("C")),
                    ],
                },
            },
            Op::Move {
                id: b.id,
                parent: ObjId::ROOT,
                pos: key("D"),
            },
            Op::Add {
                object: object(4, ObjId::ROOT, "E"),
            },
            Op::Ext {
                id: a.id,
                ns: PluginId::new("com.example.ext").expect("valid namespace"),
                before: None,
                after: Some(vec![1, 2, 3]),
            },
            Op::Remove { id: b.id },
        ],
    );

    let inverse = doc.apply(&change).expect("change applies");
    doc.apply_inverse(&inverse).expect("inverse applies");

    assert_eq!(canonical(&doc), before);
}

#[test]
fn applying_the_same_set_twice_is_already_applied() {
    let mut doc = empty_doc();
    let set = change_set(
        &doc,
        1,
        2,
        vec![Op::Add {
            object: object(2, ObjId::ROOT, "A"),
        }],
    );
    doc.apply(&set).expect("first apply succeeds");

    let objects = canonical(&doc);
    let generation = doc.generation();
    let lamport = doc.header().lamport;
    let frontier = doc.header().frontier.clone();

    assert_eq!(doc.apply(&set), Err(ApplyError::AlreadyApplied));
    assert_eq!(canonical(&doc), objects);
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.header().lamport, lamport);
    assert_eq!(doc.header().frontier, frontier);
}

#[test]
fn a_tombstone_keeps_the_id_and_undo_restores_the_original_record() {
    let mut doc = empty_doc();
    let record = object(2, ObjId::ROOT, "A");
    let id = record.id;
    let add = change_set(
        &doc,
        1,
        2,
        vec![Op::Add {
            object: record.clone(),
        }],
    );
    doc.apply(&add).expect("add applies");
    let original = doc.to_decoded().0.objects[0].clone();

    let remove = change_set(&doc, 2, 3, vec![Op::Remove { id }]);
    doc.apply(&remove).expect("remove applies");

    let removed = doc.to_decoded().0;
    assert_eq!(removed.objects, Vec::new());
    assert_eq!(removed.tombstones.len(), 1);
    assert_eq!(removed.tombstones[0].id, id);
    assert_eq!(
        removed.tombstones[0].at,
        ObjStamp {
            lamport: 2,
            actor: local(),
        }
    );

    let undone = doc.undo().expect("undo runs").expect("remove is undoable");
    assert_eq!(
        undone,
        TxId {
            actor: local(),
            seq: 3
        }
    );
    let restored = doc.to_decoded().0;
    assert_eq!(restored.objects, vec![original]);
    assert_eq!(restored.tombstones, Vec::new());

    let redone = doc.redo().expect("redo runs").expect("remove is redoable");
    assert_eq!(
        redone,
        TxId {
            actor: local(),
            seq: 4
        }
    );
    let after_redo = doc.to_decoded().0;
    assert_eq!(after_redo.objects, Vec::new());
    assert_eq!(after_redo.tombstones.len(), 1);
    assert_eq!(after_redo.tombstones[0].id, id);
}

#[test]
fn an_empty_change_set_is_a_no_op() {
    let mut doc = empty_doc();
    let set = change_set(&doc, 1, 2, Vec::new());
    let inverse = doc.apply(&set).expect("an empty set is valid");

    assert_eq!(inverse.ops, Vec::new());
    assert_eq!(doc.generation(), 0);
    assert_eq!(doc.header().lamport, 0);
    assert_eq!(doc.header().frontier, Vec::new());
    assert_eq!(doc.object_count(), 0);
}

#[test]
fn an_empty_change_set_still_consumes_its_identity() {
    let mut doc = empty_doc();
    let empty = change_set(&doc, 1, 2, Vec::new());
    doc.apply(&empty).expect("an empty set is valid");
    assert_eq!(doc.generation(), 0);
    assert_eq!(doc.header().lamport, 0);
    assert_eq!(doc.header().frontier, Vec::new());

    assert_eq!(doc.apply(&empty), Err(ApplyError::AlreadyApplied));

    // The empty set spent `seq = 1` but no operations, so the next local set
    // is `seq = 2` with the same `start_op = 2`.
    let add = change_set(
        &doc,
        2,
        2,
        vec![Op::Add {
            object: object(2, ObjId::ROOT, "A"),
        }],
    );
    doc.apply(&add).expect("the next sequence applies");
    assert_eq!(doc.object_count(), 1);
    assert_eq!(doc.generation(), 1);
}

#[test]
fn children_are_sorted_by_pos_actor_then_counter() {
    let mut doc = empty_doc();
    let five = object(5, ObjId::ROOT, "A");
    let three = object(3, ObjId::ROOT, "A");
    let four = object(4, ObjId::ROOT, "A");
    let later = object(6, ObjId::ROOT, "B");
    let set = change_set(
        &doc,
        1,
        2,
        vec![
            Op::Add { object: five },
            Op::Add { object: later },
            Op::Add { object: three },
            Op::Add { object: four },
        ],
    );
    doc.apply(&set).expect("adds apply");

    let children = doc.children(ObjId::ROOT);
    let counters: Vec<u64> = children.iter().map(|id| id.counter()).collect();
    assert_eq!(counters, vec![3, 4, 5, 6]);
}

#[test]
fn removing_an_object_with_live_children_conflicts_atomically() {
    let mut doc = empty_doc();
    let parent = object(2, ObjId::ROOT, "A");
    let parent_id = parent.id;
    let child = group_object(ObjId::new(local(), 3).expect("valid child"), parent_id, "B");
    let seed = change_set(
        &doc,
        1,
        2,
        vec![Op::Add { object: parent }, Op::Add { object: child }],
    );
    doc.apply(&seed).expect("tree applies");
    let before = canonical(&doc);
    let generation = doc.generation();

    let remove = change_set(&doc, 2, 4, vec![Op::Remove { id: parent_id }]);
    assert_eq!(doc.apply(&remove), Err(ApplyError::Conflict));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), 2);
}

#[test]
fn a_plain_add_over_a_tombstone_conflicts() {
    let mut doc = empty_doc();
    let record = object(2, ObjId::ROOT, "A");
    let id = record.id;
    let add = change_set(
        &doc,
        1,
        2,
        vec![Op::Add {
            object: record.clone(),
        }],
    );
    doc.apply(&add).expect("add applies");
    let remove = change_set(&doc, 2, 3, vec![Op::Remove { id }]);
    doc.apply(&remove).expect("remove applies");
    let before = canonical(&doc);

    let again = change_set(&doc, 3, 4, vec![Op::Add { object: record }]);
    assert_eq!(doc.apply(&again), Err(ApplyError::Conflict));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.object_count(), 0);
}

#[test]
fn modify_revalidates_the_resulting_record() {
    let mut doc = empty_doc();
    let group = object(2, ObjId::ROOT, "A");
    let id = group.id;
    let seed = change_set(&doc, 1, 2, vec![Op::Add { object: group }]);
    doc.apply(&seed).expect("seed set applies");
    let before = canonical(&doc);
    let generation = doc.generation();

    let negative_bounds = change_set(
        &doc,
        2,
        3,
        vec![Op::Modify {
            id,
            patch: Patch {
                fields: vec![FieldPatch::Bounds(Rect::new(0.0, 0.0, -1.0, 1.0))],
            },
        }],
    );
    assert_eq!(doc.apply(&negative_bounds), Err(ApplyError::Malformed));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);

    let nan_transform = Mat2x3::new([f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let nan_transform = change_set(
        &doc,
        2,
        3,
        vec![Op::Modify {
            id,
            patch: Patch {
                fields: vec![FieldPatch::Transform(nan_transform)],
            },
        }],
    );
    assert_eq!(doc.apply(&nan_transform), Err(ApplyError::Malformed));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);

    let stroke = stroke_record(3, "B", Vec::new());
    let stroke_id = stroke.id;
    let add_stroke = change_set(&doc, 2, 3, vec![Op::Add { object: stroke }]);
    doc.apply(&add_stroke).expect("the stroke adds");
    let before = canonical(&doc);
    let generation = doc.generation();

    let infinite_style = change_set(
        &doc,
        3,
        4,
        vec![Op::Modify {
            id: stroke_id,
            patch: Patch {
                fields: vec![FieldPatch::StrokeStyle(StrokeStyle {
                    size: f32::INFINITY,
                    color: Color(0x1122_3344),
                    opacity: 1.0,
                    extra: Vec::new(),
                })],
            },
        }],
    );
    assert_eq!(doc.apply(&infinite_style), Err(ApplyError::Malformed));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
}

fn samples_patch(samples: Vec<Sample>, mode: SampleMode) -> Patch {
    Patch {
        fields: vec![FieldPatch::Payload(PayloadPatch::StrokeSamples {
            samples,
            mode,
        })],
    }
}

#[test]
fn a_stroke_samples_patch_cannot_grow_past_the_payload_limit() {
    let mut doc = empty_doc();
    // The payload caps the encoded stroke: samples plus the framing fields
    // (`MAX_PAYLOAD_OVERHEAD`). This is the largest block the encoder accepts.
    let limit = (fastform_api::MAX_PAYLOAD_BYTES - fastform_api::MAX_PAYLOAD_OVERHEAD)
        / core::mem::size_of::<Sample>();
    assert_eq!(limit, 32_736, "the exact sample boundary");
    let full = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); limit];
    let record = stroke_record(2, "A", full.clone());
    let id = record.id;
    let add = change_set(&doc, 1, 2, vec![Op::Add { object: record }]);
    doc.apply(&add).expect("a stroke at the sample budget adds");

    // The accepted maximum must round-trip through the document codec: the
    // core must not accept a record the encoder would refuse (`I2`).
    let decoded = doc.to_decoded().0;
    let bytes = encode_document(&decoded).expect("the largest accepted stroke encodes");
    assert_eq!(
        decode_document(&bytes).expect("the largest accepted stroke decodes"),
        decoded
    );

    let before = canonical(&doc);
    let generation = doc.generation();

    let append_one = change_set(
        &doc,
        2,
        3,
        vec![Op::Modify {
            id,
            patch: samples_patch(
                vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 1)],
                SampleMode::Append,
            ),
        }],
    );
    assert!(
        matches!(
            doc.apply(&append_one),
            Err(ApplyError::LimitExceeded { limit: "payload" })
        ),
        "appending one sample must exceed the payload budget"
    );
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);

    let replace = change_set(
        &doc,
        2,
        3,
        vec![Op::Modify {
            id,
            patch: samples_patch(full, SampleMode::Replace),
        }],
    );
    doc.apply(&replace)
        .expect("the sample budget still applies");

    let over = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); limit + 1];
    let replace_over = change_set(
        &doc,
        3,
        4,
        vec![Op::Modify {
            id,
            patch: samples_patch(over, SampleMode::Replace),
        }],
    );
    assert!(
        matches!(
            doc.apply(&replace_over),
            Err(ApplyError::LimitExceeded { .. })
        ),
        "one sample above the limit must be rejected"
    );
}

#[test]
fn a_change_set_over_the_envelope_limit_is_rejected_atomically() {
    let mut doc = empty_doc();
    // Two individually valid payloads whose canonical envelope together
    // exceeds `MAX_CHANGESET_BYTES` (`design/46 §1.5` step 1).
    let samples = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); 18_750];
    let first = stroke_record(2, "A", samples.clone());
    let second = stroke_record(3, "B", samples);
    let over = change_set(
        &doc,
        1,
        2,
        vec![Op::Add { object: first }, Op::Add { object: second }],
    );
    let before = canonical(&doc);
    let generation = doc.generation();

    assert_eq!(
        doc.apply(&over),
        Err(ApplyError::LimitExceeded { limit: "bytes" })
    );
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), 0);
}

#[test]
fn an_add_at_or_above_the_actor_counter_is_rejected() {
    let mut doc = Document::new(
        header(vec![ActorRecord {
            id: local(),
            name: None,
            color: None,
            next_counter: 3,
        }]),
        local(),
        1,
        2,
    )
    .expect("valid fixture header");

    let beyond = change_set(
        &doc,
        1,
        2,
        vec![Op::Add {
            object: object(3, ObjId::ROOT, "A"),
        }],
    );
    assert_eq!(doc.apply(&beyond), Err(ApplyError::Malformed));
    assert_eq!(doc.object_count(), 0);

    let within = change_set(
        &doc,
        1,
        2,
        vec![Op::Add {
            object: object(2, ObjId::ROOT, "A"),
        }],
    );
    doc.apply(&within).expect("an issued counter applies");
    assert_eq!(doc.object_count(), 1);
}

#[test]
fn a_small_stroke_samples_patch_round_trips() {
    let mut doc = empty_doc();
    let record = stroke_record(2, "A", vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)]);
    let id = record.id;
    let add = change_set(&doc, 1, 2, vec![Op::Add { object: record }]);
    doc.apply(&add).expect("the small stroke adds");

    let append = change_set(
        &doc,
        2,
        3,
        vec![Op::Modify {
            id,
            patch: samples_patch(
                vec![Sample::new(1.0, 1.0, 0.5, 0.0, 0.0, 1)],
                SampleMode::Append,
            ),
        }],
    );
    doc.apply(&append).expect("a small append applies");
    let decoded = doc.to_decoded().0;
    let bytes = encode_document(&decoded).expect("the patched document encodes");
    assert_eq!(
        decode_document(&bytes).expect("the patched document decodes"),
        decoded
    );
}

#[test]
fn a_plugin_cannot_write_a_foreign_ext_namespace() {
    let mut doc = empty_doc();
    let record = object(2, ObjId::ROOT, "A");
    let id = record.id;
    let seed = change_set(&doc, 1, 2, vec![Op::Add { object: record }]);
    doc.apply(&seed).expect("seed set applies");
    let before = canonical(&doc);
    let generation = doc.generation();

    let own = PluginId::new("com.example.own").expect("a plugin id");
    let other = PluginId::new("com.example.other").expect("a plugin id");

    let foreign = change_set_with_origin(
        &doc,
        2,
        3,
        Origin::Plugin(own.clone()),
        vec![Op::Ext {
            id,
            ns: other.clone(),
            before: None,
            after: Some(vec![1, 2, 3]),
        }],
    );
    assert_eq!(doc.apply(&foreign), Err(ApplyError::Denied));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);

    let own_write = change_set_with_origin(
        &doc,
        2,
        3,
        Origin::Plugin(own.clone()),
        vec![Op::Ext {
            id,
            ns: own,
            before: None,
            after: Some(vec![4, 5, 6]),
        }],
    );
    doc.apply(&own_write)
        .expect("a plugin may write its own namespace");

    let user_write = change_set(
        &doc,
        3,
        4,
        vec![Op::Ext {
            id,
            ns: other,
            before: None,
            after: Some(vec![7]),
        }],
    );
    doc.apply(&user_write)
        .expect("a user set may write any namespace");
}

#[test]
fn a_plugin_cannot_add_an_object_with_a_foreign_ext_namespace() {
    // `design/45 §5`: an `Add` carries its `ext` entries inline, so the
    // namespace rule covers them too. The denied set must leave every bit of
    // state (content, generation, counters, history) untouched.
    let mut doc = empty_doc();
    let seed = change_set(
        &doc,
        1,
        2,
        vec![Op::Add {
            object: object(2, ObjId::ROOT, "A"),
        }],
    );
    doc.apply(&seed).expect("seed set applies");
    let before = canonical(&doc);
    let generation = doc.generation();
    let frontier = doc.header().frontier.clone();

    let own = PluginId::new("com.example.own").expect("a plugin id");
    let other = PluginId::new("com.example.other").expect("a plugin id");

    let mut foreign = object(3, ObjId::ROOT, "B");
    foreign.ext.insert(other, vec![1, 2, 3]);
    let denied = change_set_with_origin(
        &doc,
        2,
        3,
        Origin::Plugin(own.clone()),
        vec![Op::Add { object: foreign }],
    );
    assert_eq!(doc.apply(&denied), Err(ApplyError::Denied));
    assert_eq!(canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.header().frontier, frontier);

    // The failed set consumed neither `(seq, start_op)` nor history: the same
    // envelope now carries an allowed write and applies cleanly.
    let mut allowed = object(4, ObjId::ROOT, "C");
    allowed.ext.insert(own.clone(), vec![4, 5, 6]);
    let accepted = change_set_with_origin(
        &doc,
        2,
        3,
        Origin::Plugin(own),
        vec![Op::Add { object: allowed }],
    );
    doc.apply(&accepted)
        .expect("a plugin may add an object with its own ext namespace");
}

/// Builds a valid base-62 key from a number, so random operations always carry
/// a parseable position.
fn key_text(value: u64) -> String {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut remaining = value;
    let mut text = String::new();
    for _ in 0..4 {
        let index = usize::try_from(remaining % 62).expect("modulo fits usize");
        text.push(char::from(ALPHABET[index]));
        remaining /= 62;
    }
    text
}

fn bounded(value: u64) -> u16 {
    u16::try_from(value % 1000).expect("value is below 1000")
}

fn check_invariants(doc: &Document) {
    let decoded = doc.to_decoded().0;
    let live: BTreeMap<ObjId, &fastform_api::ObjectRecord> = decoded
        .objects
        .iter()
        .map(|record| (record.id, record))
        .collect();
    for record in &decoded.objects {
        assert!(
            record.parent == ObjId::ROOT || live.contains_key(&record.parent),
            "parent of {:?} is not live",
            record.id
        );
    }
    let mut parents = vec![ObjId::ROOT];
    parents.extend(decoded.objects.iter().map(|record| record.id));
    for parent in parents {
        let children = doc.children(parent);
        let keys: Vec<(OrderKey, u64, u64)> = children
            .iter()
            .map(|id| {
                let record = live.get(id).expect("a child is a live object");
                (record.pos.clone(), id.actor().get(), id.counter())
            })
            .collect();
        assert!(
            keys.windows(2).all(|pair| pair[0] <= pair[1]),
            "children of {parent:?} are not sorted"
        );
        for child in children {
            assert_eq!(
                live.get(child).expect("a child is live").parent,
                parent,
                "child {child:?} points at another parent"
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 8, ..ProptestConfig::default() })]

    #[test]
    fn a_thousand_random_operations_undo_and_redo_without_divergence(
        decisions in proptest::collection::vec((any::<u8>(), any::<u64>(), any::<u64>()), 1000..=1000)
    ) {
        let mut doc = empty_doc();
        let initial = canonical(&doc);
        let namespace = PluginId::new("com.example.ext").expect("valid namespace");
        let mut live: Vec<ObjId> = Vec::new();
        let mut next_counter = 2_u64;
        let mut next_seq = 1_u64;
        let mut next_op = 2_u64;
        let mut sets = 0_usize;

        for chunk in decisions.chunks(16) {
            let mut ops = Vec::new();
            for (kind, value, extra) in chunk {
                let kind = *kind;
                let value = *value;
                let extra = *extra;
                let target = if live.is_empty() {
                    None
                } else {
                    let index = usize::try_from(value % u64::try_from(live.len()).expect("fits"))
                        .expect("modulo fits usize");
                    Some(live[index])
                };
                match kind % 6 {
                    0 | 1 => {
                        let id = ObjId::new(local(), next_counter).expect("valid counter");
                        next_counter += 1;
                        ops.push(Op::Add {
                            object: group_object(id, ObjId::ROOT, &key_text(extra)),
                        });
                        live.push(id);
                    }
                    2 => {
                        if let Some(id) = target {
                            ops.push(Op::Remove { id });
                            live.retain(|candidate| *candidate != id);
                        }
                    }
                    3 => {
                        if let Some(id) = target {
                            ops.push(Op::Modify {
                                id,
                                patch: Patch {
                                    fields: vec![FieldPatch::Bounds(Rect::new(
                                        0.0,
                                        0.0,
                                        f32::from(bounded(value)),
                                        f32::from(bounded(extra)),
                                    ))],
                                },
                            });
                        }
                    }
                    4 => {
                        if let Some(id) = target {
                            ops.push(Op::Move {
                                id,
                                parent: ObjId::ROOT,
                                pos: key(&key_text(extra)),
                            });
                        }
                    }
                    5 => {
                        if let Some(id) = target {
                            ops.push(Op::Ext {
                                id,
                                ns: namespace.clone(),
                                before: None,
                                after: Some(vec![u8::try_from(extra % 256).expect("bounded")]),
                            });
                        }
                    }
                    _ => unreachable!("kind is below six"),
                }
            }
            if ops.is_empty() {
                continue;
            }
            let set = change_set(&doc, next_seq, next_op, ops.clone());
            doc.apply(&set).expect("a generated set is valid");
            next_seq += 1;
            next_op += u64::try_from(ops.len()).expect("fits");
            sets += 1;
            check_invariants(&doc);
        }

        let after = canonical(&doc);
        for _ in 0..sets {
            prop_assert!(doc.undo().expect("undo runs").is_some());
        }
        prop_assert_eq!(canonical(&doc), initial);
        for _ in 0..sets {
            prop_assert!(doc.redo().expect("redo runs").is_some());
        }
        prop_assert_eq!(canonical(&doc), after);
    }
}
