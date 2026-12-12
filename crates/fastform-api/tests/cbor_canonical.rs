//! Contract tests for the canonical CBOR codec (`design/45 §8.1`–§8.2, §8.4).

use std::collections::BTreeMap;

use proptest::prelude::*;

use fastform_api::{
    ActorId, Base, CHANGESET_SCHEMA_V1, CborError, ChangeRef, ChangeSet, Color, DecodedDocument,
    DocumentHeader, DocumentId, GroupPayload, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op, OrderKey,
    Origin, Patch, Payload, PluginId, PluginRef, Precondition, PrefixVersion, Rect, Sample,
    SampleMode, Sampling, StrokePayload, StrokeStyle, Tombstone, TxId, decode_change_set,
    decode_document, document_digest, encode_change_set, encode_document,
};

fn actor(value: u64) -> ActorId {
    ActorId::new(value).expect("valid actor")
}

fn obj_id(actor_value: u64, counter: u64) -> ObjId {
    ObjId::new(actor(actor_value), counter).expect("valid object id")
}

fn plugin() -> PluginRef {
    PluginRef {
        id: PluginId::new("com.example.brush").expect("valid plugin id"),
        version: PrefixVersion::new(1, 2, 3),
    }
}

fn header() -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([7; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: Vec::new(),
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

fn empty_document() -> DecodedDocument {
    DecodedDocument {
        header: header(),
        objects: Vec::new(),
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    }
}

fn group_object(id: ObjId, parent: ObjId, pos: &[u8]) -> ObjectRecord {
    ObjectRecord {
        id,
        parent,
        pos: OrderKey::parse(pos).expect("valid order key"),
        at: ObjStamp {
            lamport: 1,
            actor: id.actor(),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 20.0,
        },
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[test]
fn empty_document_is_deterministic_and_round_trips() {
    let document = empty_document();
    let first = encode_document(&document).expect("encode");
    let second = encode_document(&document).expect("encode");
    assert_eq!(first, second, "the encoder must be deterministic");
    assert_eq!(decode_document(&first).expect("decode"), document);
}

#[test]
fn top_level_keys_are_sorted_by_encoded_bytes() {
    let bytes = encode_document(&empty_document()).expect("encode");
    let header = find(&bytes, b"header").expect("header key");
    let objects = find(&bytes, b"objects").expect("objects key");
    let resources = find(&bytes, b"resources").expect("resources key");
    let tombstones = find(&bytes, b"tombstones").expect("tombstones key");
    assert!(header < objects, "header before objects");
    assert!(objects < resources, "objects before resources");
    assert!(resources < tombstones, "resources before tombstones");
}

#[test]
fn objects_sort_by_id_independent_of_insertion_order() {
    let first = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    let second = group_object(obj_id(2, 2), ObjId::ROOT, b"W");

    let mut forward = empty_document();
    forward.objects = vec![first.clone(), second.clone()];
    let mut backward = empty_document();
    backward.objects = vec![second.clone(), first.clone()];

    let forward_bytes = encode_document(&forward).expect("encode");
    let backward_bytes = encode_document(&backward).expect("encode");
    assert_eq!(forward_bytes, backward_bytes);
    assert_eq!(
        decode_document(&forward_bytes).expect("decode").objects,
        vec![first, second]
    );
}

#[test]
fn tombstones_and_resources_sort_by_id() {
    let mut document = empty_document();
    document.tombstones = vec![
        Tombstone {
            id: obj_id(9, 2),
            at: ObjStamp {
                lamport: 2,
                actor: actor(9),
            },
        },
        Tombstone {
            id: obj_id(3, 2),
            at: ObjStamp {
                lamport: 1,
                actor: actor(3),
            },
        },
    ];
    let bytes = encode_document(&document).expect("encode");
    let decoded = decode_document(&bytes).expect("decode");
    assert!(decoded.tombstones[0].id < decoded.tombstones[1].id);
}

#[test]
fn unknown_fields_are_preserved_byte_for_byte() {
    let raw = vec![0xa1, 0x61, 0x78, 0x01]; // {"x": 1}
    let mut document = empty_document();
    document.unknown = vec![("custom".to_owned(), raw.clone())];
    let bytes = encode_document(&document).expect("encode");
    assert!(
        find(&bytes, &raw).is_some(),
        "the value must be spliced raw, not wrapped as a bstr"
    );
    assert!(
        find(&bytes, &[0x45, 0xa1, 0x61, 0x78, 0x01]).is_none(),
        "the value must not be encoded as a byte string"
    );
    assert_eq!(
        decode_document(&bytes).expect("decode").unknown,
        vec![("custom".to_owned(), raw)]
    );
}

#[test]
fn object_and_payload_unknown_fields_round_trip() {
    let raw = vec![0x82, 0x01, 0x02];
    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.unknown = vec![("future".to_owned(), raw.clone())];
    if let Payload::Group(group) = &mut object.payload {
        group.unknown = vec![("nested".to_owned(), raw.clone())];
    }
    let mut document = empty_document();
    document.objects = vec![object.clone()];
    let bytes = encode_document(&document).expect("encode");
    let decoded = decode_document(&bytes).expect("decode");
    assert_eq!(decoded.objects, vec![object]);
}

#[test]
fn duplicate_unknown_keys_are_rejected() {
    let mut document = empty_document();
    document.unknown = vec![("x".to_owned(), vec![0x01]), ("x".to_owned(), vec![0x02])];
    assert!(matches!(
        encode_document(&document),
        Err(CborError::Malformed)
    ));
}

#[test]
fn nan_transform_is_rejected_and_negative_zero_is_normalised() {
    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.transform = Mat2x3::new([f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let mut document = empty_document();
    document.objects = vec![object];
    assert!(matches!(
        encode_document(&document),
        Err(CborError::NonFiniteFloat)
    ));

    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.transform = Mat2x3::new([-0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let mut document = empty_document();
    document.objects = vec![object];
    let decoded = decode_document(&encode_document(&document).expect("encode")).expect("decode");
    assert_eq!(
        decoded.objects[0].transform.m[0].to_bits(),
        0.0_f32.to_bits()
    );
}

#[test]
fn non_finite_stroke_style_is_rejected() {
    let style = StrokeStyle {
        size: f32::INFINITY,
        color: Color(0x1122_3344),
        opacity: 0.5,
        extra: Vec::new(),
    };
    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.payload = Payload::Stroke(StrokePayload {
        brush: plugin(),
        seed: 7,
        samples: vec![Sample::new(1.0, 2.0, 0.5, 0.0, 0.0, 123)],
        style,
        unknown: Vec::new(),
    });
    let mut document = empty_document();
    document.objects = vec![object];
    assert!(matches!(
        encode_document(&document),
        Err(CborError::NonFiniteFloat)
    ));
}

#[test]
fn samples_are_little_endian_32_byte_records() {
    let sample = Sample::new(1.0, -2.5, 0.5, 0.25, -0.25, 0x0102_0304_0506_0708);
    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.payload = Payload::Stroke(StrokePayload {
        brush: plugin(),
        seed: 42,
        samples: vec![sample],
        style: StrokeStyle {
            size: 4.0,
            color: Color(0x1122_3344),
            opacity: 0.75,
            extra: Vec::new(),
        },
        unknown: Vec::new(),
    });
    let mut document = empty_document();
    document.objects = vec![object.clone()];
    let bytes = encode_document(&document).expect("encode");
    // `x = 1.0f32` in little-endian, inside the sample byte string.
    assert!(find(&bytes, &[0x00, 0x00, 0x80, 0x3f]).is_some());
    // `t_micros` little-endian.
    assert!(find(&bytes, &0x0102_0304_0506_0708_u64.to_le_bytes()).is_some());
    assert_eq!(
        decode_document(&bytes).expect("decode").objects,
        vec![object]
    );
}

#[test]
fn unknown_payload_kind_becomes_unavailable() {
    let mut document = empty_document();
    document.objects = vec![group_object(obj_id(1, 2), ObjId::ROOT, b"V")];
    let mut bytes = encode_document(&document).expect("encode");
    let group_kind = [
        0x64, b'k', b'i', b'n', b'd', 0x65, b'g', b'r', b'o', b'u', b'p',
    ];
    let position = find(&bytes, &group_kind).expect("group payload");
    bytes[position + 6..position + 11].copy_from_slice(b"gruup");
    let decoded = decode_document(&bytes).expect("decode");
    let Payload::Unavailable(unavailable) = &decoded.objects[0].payload else {
        panic!("unknown kind must become unavailable");
    };
    assert_eq!(unavailable.original_type, "gruup");
    assert_eq!(
        unavailable.original_bytes,
        [
            0xa1, 0x64, b'k', b'i', b'n', b'd', 0x65, b'g', b'r', b'u', b'u', b'p'
        ]
    );
}

#[test]
fn format_version_newer_than_this_build_is_rejected() {
    let mut bytes = encode_document(&empty_document()).expect("encode");
    let key_and_value = [
        0x6e, b'f', b'o', b'r', b'm', b'a', b't', b'_', b'v', b'e', b'r', b's', b'i', b'o', b'n',
        0x01,
    ];
    let position = find(&bytes, &key_and_value).expect("format_version");
    bytes[position + key_and_value.len() - 1] = 2;
    assert!(matches!(
        decode_document(&bytes),
        Err(CborError::FormatTooNew)
    ));
}

#[test]
fn document_digest_is_domain_separated() {
    let bytes = encode_document(&empty_document()).expect("encode");
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"fastform/document/v1");
    hasher.update(&bytes);
    assert_eq!(document_digest(&bytes), *hasher.finalize().as_bytes());
    assert_ne!(document_digest(&bytes), *blake3::hash(&bytes).as_bytes());
}

fn change_set() -> ChangeSet {
    let object = group_object(obj_id(5, 2), ObjId::ROOT, b"V");
    ChangeSet {
        schema: CHANGESET_SCHEMA_V1,
        doc: DocumentId::new([9; 16]),
        tx: TxId {
            actor: actor(5),
            seq: 3,
        },
        lamport: 4,
        base: Base {
            rev: 2,
            deps: vec![ChangeRef {
                tx: TxId {
                    actor: actor(5),
                    seq: 2,
                },
                lamport: 3,
            }],
        },
        start_op: 10,
        origin: Origin::User,
        gesture: None,
        pre: vec![Precondition::Exists { id: object.id }],
        ops: vec![
            Op::Add {
                object: object.clone(),
            },
            Op::Modify {
                id: object.id,
                patch: Patch {
                    fields: vec![fastform_api::FieldPatch::Pos(
                        OrderKey::parse(b"a").expect("valid key"),
                    )],
                },
            },
            Op::Move {
                id: object.id,
                parent: ObjId::ROOT,
                pos: OrderKey::parse(b"b").expect("valid key"),
            },
            Op::Ext {
                id: object.id,
                ns: PluginId::new("com.example.brush").expect("valid plugin"),
                before: None,
                after: Some(vec![1, 2, 3]),
            },
            Op::Remove { id: object.id },
        ],
        unknown: Vec::new(),
    }
}

#[test]
fn change_set_round_trips_deterministically() {
    let change_set = change_set();
    let bytes = encode_change_set(&change_set).expect("encode");
    assert_eq!(bytes, encode_change_set(&change_set).expect("encode"));
    let decoded = decode_change_set(&bytes).expect("decode");
    assert_eq!(decoded.doc, change_set.doc);
    assert_eq!(decoded.tx, change_set.tx);
    assert_eq!(decoded.lamport, change_set.lamport);
    assert_eq!(decoded.base, change_set.base);
    assert_eq!(decoded.origin, change_set.origin);
    assert_eq!(decoded.pre, change_set.pre);
    assert_eq!(decoded.ops.len(), change_set.ops.len());
    assert_eq!(encode_change_set(&decoded).expect("encode"), bytes);
}

#[test]
fn every_origin_and_precondition_round_trips() {
    let id = obj_id(5, 2);
    let origins = [
        Origin::User,
        Origin::Plugin(PluginId::new("com.example.brush").expect("valid")),
        Origin::Remote(actor(4)),
        Origin::Replay,
        Origin::Derived,
        Origin::Undo {
            of: TxId {
                actor: actor(5),
                seq: 1,
            },
        },
        Origin::Redo {
            of: TxId {
                actor: actor(5),
                seq: 1,
            },
        },
    ];
    for origin in origins {
        let mut change_set = change_set();
        change_set.origin = origin;
        let decoded =
            decode_change_set(&encode_change_set(&change_set).expect("encode")).expect("decode");
        assert_eq!(decoded.origin, change_set.origin);
    }

    let preconditions = [
        Precondition::DocRev { rev: 3 },
        Precondition::Exists { id },
        Precondition::Absent { id },
        Precondition::RecordAt {
            id,
            lamport: 4,
            actor: actor(5),
        },
        Precondition::Parent {
            id,
            parent: ObjId::ROOT,
        },
    ];
    for precondition in preconditions {
        let mut change_set = change_set();
        change_set.pre = vec![precondition];
        let decoded =
            decode_change_set(&encode_change_set(&change_set).expect("encode")).expect("decode");
        assert_eq!(decoded.pre, change_set.pre);
    }
}

#[test]
fn every_payload_patch_round_trips() {
    let id = obj_id(5, 2);
    let patches = [
        fastform_api::PayloadPatch::StrokeSamples {
            samples: vec![Sample::new(1.0, 2.0, 0.5, 0.0, 0.0, 7)],
            mode: SampleMode::Append,
        },
        fastform_api::PayloadPatch::ImageSampling(Sampling::Mipmap),
        fastform_api::PayloadPatch::EmbeddedSettings(vec![4, 5, 6]),
    ];
    for patch in patches {
        let mut change_set = change_set();
        change_set.ops = vec![Op::Modify {
            id,
            patch: Patch {
                fields: vec![fastform_api::FieldPatch::Payload(patch.clone())],
            },
        }];
        let decoded =
            decode_change_set(&encode_change_set(&change_set).expect("encode")).expect("decode");
        assert_eq!(decoded.ops, change_set.ops);
    }
}

#[test]
fn unknown_op_and_patch_kinds_are_rejected() {
    let bytes = encode_change_set(&change_set()).expect("encode");
    let remove = [0x66, b'r', b'e', b'm', b'o', b'v', b'e'];
    let mut mutated = bytes.clone();
    let position = find(&mutated, &remove).expect("remove op");
    mutated[position + 6] = b'f';
    assert!(matches!(
        decode_change_set(&mutated),
        Err(CborError::Malformed)
    ));

    let pos_key = [0x63, b'p', b'o', b's'];
    let mut mutated = bytes;
    let position = find(&mutated, &pos_key).expect("pos patch key");
    mutated[position + 3] = b'z';
    assert!(matches!(
        decode_change_set(&mutated),
        Err(CborError::Malformed)
    ));
}

#[test]
fn canonical_document_bytes_are_a_fixed_point() {
    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.unknown = vec![("z".to_owned(), vec![0x01])];
    let mut document = empty_document();
    document.objects = vec![object];
    document.unknown = vec![("a".to_owned(), vec![0x82, 0x01, 0x02])];
    let bytes = encode_document(&document).expect("encode");
    let decoded = decode_document(&bytes).expect("decode");
    assert_eq!(encode_document(&decoded).expect("encode"), bytes);
}

#[test]
fn canonical_change_set_bytes_are_a_fixed_point() {
    let bytes = encode_change_set(&change_set()).expect("encode");
    let decoded = decode_change_set(&bytes).expect("decode");
    assert_eq!(encode_change_set(&decoded).expect("encode"), bytes);
}

proptest! {
    /// Canonical bytes are a fixed point: decoding and re-encoding any
    /// document this encoder produces must reproduce the exact bytes.
    #[test]
    fn encoded_bytes_are_a_fixed_point(
        actor_value in 1_u64..=u64::from(u32::MAX),
        counter in 2_u64..=u64::from(u32::MAX),
        lamport in any::<u64>(),
        seed in any::<u64>(),
        x in prop::num::f32::NORMAL,
        y in prop::num::f32::NORMAL,
        pressure in 0.01_f32..=1.0,
        size in 0.01_f32..1000.0,
        opacity in 0.01_f32..=1.0,
    ) {
        let id = obj_id(actor_value, counter);
        let object = ObjectRecord {
            id,
            parent: ObjId::ROOT,
            pos: OrderKey::parse(b"V").expect("valid key"),
            at: ObjStamp { lamport, actor: id.actor() },
            transform: Mat2x3::IDENTITY,
            bounds: Rect { x: 0.0, y: 0.0, w: size, h: opacity },
            payload: Payload::Stroke(StrokePayload {
                brush: plugin(),
                seed,
                samples: vec![Sample::new(x, y, pressure, 0.0, 0.0, lamport)],
                style: StrokeStyle {
                    size,
                    color: Color(0x1122_3344),
                    opacity,
                    extra: Vec::new(),
                },
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        };
        let mut document = empty_document();
        document.objects = vec![object];
        let bytes = encode_document(&document).expect("encode");
        let decoded = decode_document(&bytes).expect("decode");
        prop_assert_eq!(&decoded, &document);
        prop_assert_eq!(encode_document(&decoded).expect("encode"), bytes);
    }
}

#[test]
fn undefined_unknown_kind_is_not_silently_dropped() {
    // The unknown payload test above covers the document path; this checks
    // that an unknown *closed* enum is an error rather than an `Unavailable`.
    let mut change_set = change_set();
    change_set.origin = Origin::User;
    let bytes = encode_change_set(&change_set).expect("encode");
    let user = [0x64, b'u', b's', b'e', b'r'];
    let mut mutated = bytes;
    let position = find(&mutated, &user).expect("user origin");
    mutated[position + 4] = b'x';
    assert!(matches!(
        decode_change_set(&mutated),
        Err(CborError::Malformed)
    ));
}
