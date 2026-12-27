//! Contract tests for the canonical CBOR codec (`design/45 §8.1`–§8.2, §8.4).

use std::collections::BTreeMap;

use proptest::prelude::*;

use fastform_api::{
    ActorId, ActorRecord, Base, CHANGESET_SCHEMA_V1, CborError, ChangeRef, ChangeSet, Color,
    DecodedDocument, DocumentHeader, DocumentId, EmbeddedPayload, FieldPatch, GroupPayload,
    ImagePayload, InterfaceName, InterfaceRef, MAX_CHANGESET_BYTES, MAX_OPAQUE_BYTES, MAX_OPS,
    MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, Mat2x3, MediaType, ObjId, ObjStamp, ObjectRecord, Op,
    OrderKey, Origin, Patch, Payload, PayloadPatch, PluginId, PluginPayload, PluginRef,
    PluginTypeId, Precondition, PrefixVersion, Rect, ResourceBytes, ResourceId, ResourceMeta,
    Sample, SampleMode, Sampling, StrokePayload, StrokeStyle, Tombstone, TxId, UnavailablePayload,
    UnavailableReason, decode_change_set, decode_container, decode_document, document_digest,
    encode_change_set, encode_container, encode_document,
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

fn plugin_version(version: PrefixVersion) -> PluginRef {
    PluginRef {
        id: PluginId::new("com.example.brush").expect("valid plugin id"),
        version,
    }
}

fn interface(version: u16) -> InterfaceRef {
    InterfaceRef {
        name: InterfaceName::new("fastform:brush").expect("valid interface name"),
        version,
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for byte in bytes {
        write!(out, "{byte:02x}").expect("writing to a String cannot fail");
    }
    out
}

/// The frozen document fixture: `DocumentId[0x01; 16]`, one actor, one stroke
/// object `ObjId(actor 1, counter 2)` with a fixed sample, empty resources.
fn fixture_document() -> DecodedDocument {
    let actor_one = actor(1);
    let mut header = header();
    header.document_id = DocumentId::new([1; 16]);
    header.actors = vec![ActorRecord {
        id: actor_one,
        name: None,
        color: None,
        next_counter: 3,
    }];
    let object = ObjectRecord {
        id: obj_id(1, 2),
        parent: ObjId::ROOT,
        pos: OrderKey::parse(b"V").expect("valid order key"),
        at: ObjStamp {
            lamport: 0,
            actor: actor_one,
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 20.0,
        },
        payload: Payload::Stroke(StrokePayload {
            brush: plugin(),
            seed: 7,
            samples: vec![Sample::new(1.0, 2.0, 0.5, 0.0, 0.0, 1)],
            style: StrokeStyle {
                size: 4.0,
                color: Color(0x1122_3344),
                opacity: 0.5,
                extra: Vec::new(),
            },
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    };
    DecodedDocument {
        header,
        objects: vec![object],
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    }
}

const FIXTURE_RESOURCE_BYTES: &[u8] = b"fastform-resource";

fn fixture_resource() -> ResourceBytes {
    ResourceBytes {
        id: ResourceId::new(*blake3::hash(FIXTURE_RESOURCE_BYTES).as_bytes()),
        bytes: FIXTURE_RESOURCE_BYTES.to_vec(),
    }
}

/// The frozen change-set fixture: one of every op, precondition and
/// payload-patch variant.
fn fixture_change_set() -> ChangeSet {
    let actor_one = actor(1);
    ChangeSet {
        schema: CHANGESET_SCHEMA_V1,
        doc: DocumentId::new([1; 16]),
        tx: TxId {
            actor: actor_one,
            seq: 2,
        },
        lamport: 3,
        base: Base {
            rev: 0,
            deps: Vec::new(),
        },
        start_op: 0,
        origin: Origin::User,
        gesture: None,
        pre: vec![
            Precondition::DocRev { rev: 0 },
            Precondition::Exists { id: obj_id(1, 3) },
            Precondition::Absent { id: obj_id(1, 4) },
            Precondition::RecordAt {
                id: obj_id(1, 5),
                lamport: 2,
                actor: actor_one,
            },
            Precondition::Parent {
                id: obj_id(1, 6),
                parent: ObjId::ROOT,
            },
        ],
        ops: vec![
            Op::Add {
                object: group_object(obj_id(1, 2), ObjId::ROOT, b"V"),
            },
            Op::Remove { id: obj_id(1, 7) },
            Op::Modify {
                id: obj_id(1, 8),
                patch: Patch {
                    fields: vec![FieldPatch::Payload(PayloadPatch::StrokeSamples {
                        samples: vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)],
                        mode: SampleMode::Append,
                    })],
                },
            },
            Op::Modify {
                id: obj_id(1, 9),
                patch: Patch {
                    fields: vec![FieldPatch::Payload(PayloadPatch::ImageSampling(
                        Sampling::Linear,
                    ))],
                },
            },
            Op::Modify {
                id: obj_id(1, 10),
                patch: Patch {
                    fields: vec![FieldPatch::Payload(PayloadPatch::EmbeddedSettings(vec![
                        1, 2, 3,
                    ]))],
                },
            },
            Op::Move {
                id: obj_id(1, 11),
                parent: ObjId::ROOT,
                pos: OrderKey::parse(b"W").expect("valid order key"),
            },
            Op::Ext {
                id: obj_id(1, 12),
                ns: PluginId::new("com.example.brush").expect("valid plugin id"),
                before: Some(vec![1]),
                after: Some(vec![2]),
            },
        ],
        unknown: Vec::new(),
    }
}

/// A document covering every shape not exercised by the simpler fixtures.
fn rich_document() -> DecodedDocument {
    let actor_one = actor(1);
    let mut header = header();
    header.generation = 5;
    header.lamport = 9;
    header.frontier = vec![ChangeRef {
        tx: TxId {
            actor: actor_one,
            seq: 4,
        },
        lamport: 9,
    }];
    header.actors = vec![ActorRecord {
        id: actor_one,
        name: Some("Alice".to_owned()),
        color: Some(Color(0x1122_3344)),
        next_counter: 5,
    }];
    // The encoder sorts by the emitted string, so `1.10.0` precedes `1.2.3`.
    header.produced_by = vec![
        plugin_version(PrefixVersion::new(1, 10, 0)),
        plugin_version(PrefixVersion::new(1, 2, 3)),
    ];
    header.requires = vec![interface(10), interface(3)];

    let mut ext = BTreeMap::new();
    ext.insert(
        PluginId::new("com.example.a").expect("valid plugin id"),
        vec![1, 2, 3],
    );
    ext.insert(
        PluginId::new("com.example.b").expect("valid plugin id"),
        vec![4, 5, 6],
    );

    let mut image_object = group_object(obj_id(1, 2), ObjId::ROOT, b"1");
    image_object.payload = Payload::Image(ImagePayload {
        resource: ResourceId::new([9; 32]),
        natural: [640, 480],
        sampling: Sampling::Linear,
        unknown: Vec::new(),
    });

    let mut embedded_object = group_object(obj_id(1, 3), ObjId::ROOT, b"2");
    embedded_object.ext = ext;
    embedded_object.payload = Payload::Embedded(EmbeddedPayload {
        media_type: MediaType::new("application/pdf").expect("valid media type"),
        provider: Some(plugin()),
        resource: ResourceId::new([8; 32]),
        natural: [595, 842],
        poster: Some(ResourceId::new([7; 32])),
        settings: vec![1, 2, 3],
        unknown: Vec::new(),
    });

    let mut unavailable_object = group_object(obj_id(1, 4), ObjId::ROOT, b"3");
    unavailable_object.payload = Payload::Unavailable(UnavailablePayload {
        original_type: "future".to_owned(),
        original_bytes: vec![0xa1, 0x61, 0x78, 0x01],
        reason: UnavailableReason::UnknownType,
        unknown: Vec::new(),
    });

    DecodedDocument {
        header,
        objects: vec![image_object, embedded_object, unavailable_object],
        tombstones: vec![Tombstone {
            id: obj_id(2, 2),
            at: ObjStamp {
                lamport: 2,
                actor: actor(2),
            },
        }],
        resources: Vec::new(),
        unknown: vec![("future".to_owned(), vec![0x82, 0x01, 0x02])],
    }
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

fn plugin_type(plugin: &str, name: &str) -> PluginTypeId {
    PluginTypeId::new(
        PluginId::new(plugin).expect("a reverse-DNS plugin id"),
        name,
    )
    .expect("a valid plugin type name")
}

fn plugin_payload() -> PluginPayload {
    PluginPayload {
        type_id: plugin_type("com.example.widgets", "chart.bar-1"),
        schema: 3,
        provider: Some(plugin()),
        data: vec![0xa1, 0x61, b'x', 0x01],
        unknown: Vec::new(),
    }
}

fn document_with_payload(payload: Payload) -> DecodedDocument {
    let mut object = group_object(obj_id(1, 2), ObjId::ROOT, b"V");
    object.payload = payload;
    let mut document = empty_document();
    document.objects = vec![object];
    document
}

#[test]
fn plugin_payload_roundtrips_with_provider() {
    let payload = Payload::Plugin(plugin_payload());
    let document = document_with_payload(payload.clone());
    let decoded = decode_document(&encode_document(&document).expect("encode")).expect("decode");
    assert_eq!(decoded.objects[0].payload, payload);
}

#[test]
fn plugin_payload_roundtrips_without_provider() {
    let mut plugin = plugin_payload();
    plugin.provider = None;
    let document = document_with_payload(Payload::Plugin(plugin.clone()));
    let decoded = decode_document(&encode_document(&document).expect("encode")).expect("decode");
    let Payload::Plugin(decoded) = &decoded.objects[0].payload else {
        panic!("plugin payload must stay plugin");
    };
    assert_eq!(decoded.provider, None);
    assert_eq!(decoded, &plugin);
}

#[test]
fn plugin_payload_preserves_unknown_fields() {
    let mut plugin = plugin_payload();
    plugin.unknown = vec![(String::from("extra"), vec![0x18, 0x2a])];
    let document = document_with_payload(Payload::Plugin(plugin.clone()));
    let decoded = decode_document(&encode_document(&document).expect("encode")).expect("decode");
    assert_eq!(decoded.objects[0].payload, Payload::Plugin(plugin));
}

#[test]
fn plugin_payload_at_the_framing_budget_roundtrips() {
    // The validators reserve `MAX_PAYLOAD_OVERHEAD` for the surrounding map,
    // so this is the largest `data` they accept and the encoder can write.
    let max_data = MAX_PAYLOAD_BYTES - MAX_PAYLOAD_OVERHEAD;
    let mut plugin = plugin_payload();
    plugin.data = vec![0x5a; max_data];
    let document = document_with_payload(Payload::Plugin(plugin.clone()));
    let bytes = encode_document(&document).expect("encode at the budget");
    let decoded = decode_document(&bytes).expect("decode at the budget");
    assert_eq!(decoded.objects[0].payload, Payload::Plugin(plugin));
}

#[test]
fn plugin_payload_rejects_schema_zero() {
    let mut plugin = plugin_payload();
    plugin.schema = 0;
    let document = document_with_payload(Payload::Plugin(plugin));
    assert!(matches!(
        encode_document(&document),
        Err(CborError::Malformed)
    ));
}

#[test]
fn plugin_payload_rejects_a_bad_type_name() {
    for name in ["", "Chart", "a b", &"a".repeat(65)] {
        let plugin = PluginPayload {
            type_id: PluginTypeId {
                plugin: PluginId::new("com.example.widgets").expect("a reverse-DNS plugin id"),
                name: String::from(name),
            },
            schema: 1,
            provider: None,
            data: Vec::new(),
            unknown: Vec::new(),
        };
        assert!(
            PluginTypeId::new(PluginId::new("com.example.widgets").expect("id"), name).is_none()
        );
        let document = document_with_payload(Payload::Plugin(plugin));
        assert!(
            matches!(encode_document(&document), Err(CborError::Malformed)),
            "name {name:?} must be rejected"
        );
    }
}

#[test]
fn synthetic_unknown_kind_becomes_unavailable_with_original_bytes() {
    let document = document_with_payload(Payload::Plugin(plugin_payload()));
    let mut bytes = encode_document(&document).expect("encode");
    let plugin_kind = [
        0x64, b'k', b'i', b'n', b'd', 0x66, b'p', b'l', b'u', b'g', b'i', b'n',
    ];
    let position = find(&bytes, &plugin_kind).expect("plugin kind");
    bytes[position + plugin_kind.len() - 1] = b'x';

    // The payload map starts after the `"payload"` key and ends before the
    // next object key, `"transform"`.
    let payload_key = [0x67, b'p', b'a', b'y', b'l', b'o', b'a', b'd'];
    let payload_start = find(&bytes, &payload_key).expect("payload key") + payload_key.len();
    let transform_key = [0x69, b't', b'r', b'a', b'n', b's', b'f', b'o', b'r', b'm'];
    let payload_end =
        find(&bytes[payload_start..], &transform_key).expect("transform key") + payload_start;
    let expected = bytes[payload_start..payload_end].to_vec();

    let decoded = decode_document(&bytes).expect("decode");
    let Payload::Unavailable(unavailable) = &decoded.objects[0].payload else {
        panic!("unknown kind must become unavailable");
    };
    assert_eq!(unavailable.original_type, "plugix");
    assert_eq!(unavailable.reason, UnavailableReason::UnknownType);
    assert_eq!(unavailable.original_bytes, expected);
    // The whole original map — type id, schema, provider and data — survived.
    for marker in [
        b"com.example.widgets".as_slice(),
        b"chart.bar-1".as_slice(),
        b"com.example.brush@1.2.3".as_slice(),
        [0xa1, 0x61, b'x', 0x01].as_slice(),
    ] {
        assert!(find(&unavailable.original_bytes, marker).is_some());
    }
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
fn unknown_op_kind_is_rejected() {
    let bytes = encode_change_set(&change_set()).expect("encode");
    let remove = [0x66, b'r', b'e', b'm', b'o', b'v', b'e'];
    let mut mutated = bytes;
    let position = find(&mutated, &remove).expect("remove op");
    mutated[position + 6] = b'f';
    assert!(matches!(
        decode_change_set(&mutated),
        Err(CborError::Malformed)
    ));
}

#[test]
fn unknown_patch_field_is_rejected() {
    // A Modify-only set: the `pos` key now belongs to the patch, not to an
    // object inside an `add` op.
    let mut change_set = change_set();
    change_set.ops = vec![Op::Modify {
        id: obj_id(5, 2),
        patch: Patch {
            fields: vec![FieldPatch::Pos(
                OrderKey::parse(b"a").expect("valid order key"),
            )],
        },
    }];
    let mut bytes = encode_change_set(&change_set).expect("encode");
    let pos_key = [0x63, b'p', b'o', b's'];
    let position = find(&bytes, &pos_key).expect("pos patch key");
    bytes[position + 3] = b'z';
    assert!(matches!(
        decode_change_set(&bytes),
        Err(CborError::Malformed)
    ));
}

#[test]
fn unknown_payload_patch_kind_is_rejected() {
    let mut change_set = change_set();
    change_set.ops = vec![Op::Modify {
        id: obj_id(5, 2),
        patch: Patch {
            fields: vec![FieldPatch::Payload(PayloadPatch::StrokeSamples {
                samples: vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)],
                mode: SampleMode::Append,
            })],
        },
    }];
    let mut bytes = encode_change_set(&change_set).expect("encode");
    let kind = b"stroke-samples";
    let position = find(&bytes, kind).expect("payload-patch kind");
    bytes[position + kind.len() - 1] = b'z';
    assert!(matches!(
        decode_change_set(&bytes),
        Err(CborError::Malformed)
    ));
}

#[test]
fn produced_by_and_requires_sort_by_emitted_string_bytes() {
    let mut document = empty_document();
    document.header.produced_by = vec![
        plugin_version(PrefixVersion::new(1, 2, 3)),
        plugin_version(PrefixVersion::new(1, 10, 0)),
    ];
    document.header.requires = vec![interface(3), interface(10)];
    let bytes = encode_document(&document).expect("encode");

    let early = find(&bytes, b"com.example.brush@1.10.0").expect("1.10.0");
    let late = find(&bytes, b"com.example.brush@1.2.3").expect("1.2.3");
    assert!(early < late, "1.10.0 sorts before 1.2.3 by string bytes");
    let ten = find(&bytes, b"fastform:brush@10").expect("interface 10");
    let three = find(&bytes, b"fastform:brush@3").expect("interface 3");
    assert!(ten < three, "version 10 sorts before 3 by string bytes");

    let decoded = decode_document(&bytes).expect("decode");
    assert_eq!(
        decoded.header.produced_by,
        vec![
            plugin_version(PrefixVersion::new(1, 10, 0)),
            plugin_version(PrefixVersion::new(1, 2, 3)),
        ]
    );
    assert_eq!(decoded.header.requires, vec![interface(10), interface(3)]);
}

#[test]
fn unsorted_produced_by_text_is_rejected() {
    // Both version strings are six bytes, so they can be swapped in place.
    let mut document = empty_document();
    document.header.produced_by = vec![
        plugin_version(PrefixVersion::new(1, 2, 30)),
        plugin_version(PrefixVersion::new(1, 10, 0)),
    ];
    let mut bytes = encode_document(&document).expect("encode");
    let first = find(&bytes, b"@1.10.0").expect("1.10.0") + 1;
    let second = find(&bytes, b"@1.2.30").expect("1.2.30") + 1;
    let first_version = bytes[first..first + 6].to_vec();
    let second_version = bytes[second..second + 6].to_vec();
    bytes[first..first + 6].copy_from_slice(&second_version);
    bytes[second..second + 6].copy_from_slice(&first_version);
    assert!(matches!(decode_document(&bytes), Err(CborError::Malformed)));
    assert!(decode_document(&encode_document(&document).expect("encode")).is_ok());
}

#[test]
fn empty_ops_round_trip() {
    let mut change_set = change_set();
    change_set.ops.clear();
    let bytes = encode_change_set(&change_set).expect("encode");
    let ops_key = [0x63, b'o', b'p', b's'];
    assert!(
        find(&bytes, &ops_key).is_some(),
        "the `ops` key must be emitted even when empty"
    );
    let decoded = decode_change_set(&bytes).expect("decode");
    assert_eq!(decoded.ops, Vec::new());
    assert_eq!(encode_change_set(&decoded).expect("encode"), bytes);
}

#[test]
fn rich_document_round_trips() {
    let document = rich_document();
    let bytes = encode_document(&document).expect("encode");
    let decoded = decode_document(&bytes).expect("decode");
    assert_eq!(decoded, document);
    assert_eq!(encode_document(&decoded).expect("encode"), bytes);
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

// Frozen, independently checked fixtures. Regenerate only with an explicit
// format change; `assert_canonical_with_cbor2` re-encodes them through cbor2 to
// prove the bytes are canonical for an implementation other than this one.
const DOCUMENT_CBOR: &[u8] = include_bytes!("fixtures/document.cbor");
const DOCUMENT_CONTAINER: &[u8] = include_bytes!("fixtures/document.fastform");
const CHANGE_SET_CBOR: &[u8] = include_bytes!("fixtures/change_set.cbor");

fn assert_canonical_with_cbor2(bytes: &[u8]) {
    let value: cbor2::Value = cbor2::from_slice(bytes).expect("cbor2 parses the fixture");
    assert_eq!(
        cbor2::to_canonical_vec(&value).expect("cbor2 encodes the fixture"),
        bytes,
        "the fixture must be canonical for an independent implementation"
    );
}

#[test]
fn frozen_document_fixture_matches_the_encoder() {
    let document = fixture_document();
    assert_eq!(
        encode_document(&document).expect("encode"),
        DOCUMENT_CBOR,
        "the frozen document fixture drifted from the encoder"
    );
    let decoded = decode_document(DOCUMENT_CBOR).expect("decode");
    assert_eq!(decoded, document);
    assert_eq!(encode_document(&decoded).expect("encode"), DOCUMENT_CBOR);
    assert_eq!(
        hex(&document_digest(DOCUMENT_CBOR)),
        "37b6c594247d77f9a433f087d84bcd13d389b3023f9072acb041625cc54c58ba"
    );
    assert_canonical_with_cbor2(DOCUMENT_CBOR);
}

#[test]
fn frozen_container_fixture_matches_the_encoder() {
    let document = fixture_document();
    let resource = fixture_resource();
    assert_eq!(
        encode_container(&document, std::slice::from_ref(&resource)).expect("encode"),
        DOCUMENT_CONTAINER,
        "the frozen container fixture drifted from the encoder"
    );
    let decoded = decode_container(DOCUMENT_CONTAINER).expect("decode");
    assert_eq!(decoded.document, document);
    assert_eq!(decoded.resources, vec![resource]);
}

#[test]
fn frozen_change_set_fixture_matches_the_encoder() {
    let change_set = fixture_change_set();
    assert_eq!(
        encode_change_set(&change_set).expect("encode"),
        CHANGE_SET_CBOR,
        "the frozen change-set fixture drifted from the encoder"
    );
    let decoded = decode_change_set(CHANGE_SET_CBOR).expect("decode");
    assert_eq!(
        encode_change_set(&decoded).expect("encode"),
        CHANGE_SET_CBOR
    );
    assert_canonical_with_cbor2(CHANGE_SET_CBOR);
}

/// Encodes `len` zero bytes as one canonical CBOR byte string.
fn raw_bstr(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 5);
    if len <= 65_535 {
        out.push(0x59);
        out.extend_from_slice(&u16::try_from(len).expect("u16 length").to_be_bytes());
    } else {
        out.push(0x5a);
        out.extend_from_slice(&u32::try_from(len).expect("u32 length").to_be_bytes());
    }
    out.resize(out.len() + len, 0);
    out
}

#[test]
fn header_and_resource_unknown_fields_round_trip() {
    let mut document = empty_document();
    document.header.unknown = vec![("future".to_owned(), vec![0x01])];
    document.resources = vec![ResourceMeta {
        id: ResourceId::new([1; 32]),
        media_type: MediaType::new("image/png").expect("valid media type"),
        size: 4,
        unknown: vec![("future".to_owned(), vec![0x01])],
    }];
    let bytes = encode_document(&document).expect("encode");
    let decoded = decode_document(&bytes).expect("decode");
    assert_eq!(decoded.header, document.header);
    assert_eq!(decoded.resources, document.resources);
}

#[test]
fn change_set_gesture_and_unknown_fields_round_trip() {
    let mut change_set = fixture_change_set();
    change_set.gesture = Some(TxId {
        actor: actor(5),
        seq: 7,
    });
    change_set.unknown = vec![("future".to_owned(), vec![0x01])];
    let bytes = encode_change_set(&change_set).expect("encode");
    let decoded = decode_change_set(&bytes).expect("decode");
    assert_eq!(decoded.gesture, change_set.gesture);
    assert_eq!(decoded.unknown, change_set.unknown);
    assert_eq!(decoded, change_set);
}

#[test]
fn object_ext_accepts_exactly_the_opaque_limit() {
    let mut document = fixture_document();
    let namespace = PluginId::new("com.example.plugin").expect("valid plugin id");
    let opaque = vec![0_u8; MAX_OPAQUE_BYTES];
    document.objects[0]
        .ext
        .insert(namespace.clone(), opaque.clone());
    let bytes = encode_document(&document).expect("encode");
    let decoded = decode_document(&bytes).expect("decode");
    assert_eq!(decoded.objects[0].ext.get(&namespace), Some(&opaque));
}

#[test]
fn change_set_accepts_exactly_max_ops() {
    let mut change_set = fixture_change_set();
    change_set.ops = (0..MAX_OPS)
        .map(|_| Op::Remove { id: obj_id(1, 7) })
        .collect();
    let bytes = encode_change_set(&change_set).expect("encode");
    let decoded = decode_change_set(&bytes).expect("decode");
    assert_eq!(decoded.ops.len(), MAX_OPS);
    assert_eq!(decoded.ops, change_set.ops);

    change_set.ops.push(Op::Remove { id: obj_id(1, 7) });
    assert!(matches!(
        encode_change_set(&change_set),
        Err(CborError::LimitExceeded)
    ));
}

#[test]
fn change_set_accepts_exactly_max_changeset_bytes() {
    let mut change_set = fixture_change_set();
    let key = "padding".to_owned();
    change_set.unknown = vec![(key.clone(), raw_bstr(70_000))];
    let probe = encode_change_set(&change_set).expect("probe encode");
    let overhead = probe.len() - 70_000;
    let pad_len = MAX_CHANGESET_BYTES - overhead;
    assert!(pad_len > 65_535, "the padding must dominate the set");
    change_set.unknown = vec![(key, raw_bstr(pad_len))];
    let encoded = encode_change_set(&change_set).expect("encode at the limit");
    assert_eq!(encoded.len(), MAX_CHANGESET_BYTES);
    let decoded = decode_change_set(&encoded).expect("decode at the limit");
    assert_eq!(decoded.unknown, change_set.unknown);

    change_set.unknown = vec![(
        "padding".to_owned(),
        raw_bstr(MAX_CHANGESET_BYTES - overhead + 1),
    )];
    assert!(matches!(
        encode_change_set(&change_set),
        Err(CborError::LimitExceeded)
    ));
}
