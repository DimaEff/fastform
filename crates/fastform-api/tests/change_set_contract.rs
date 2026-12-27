//! Contract tests for the document model, `DocView` and `ChangeSet`.
//!
//! The shapes are frozen by `design/45 §4–§6` and `§8.1`; the sizes and the
//! validation rules are checked here instead of being asserted in comments.

use core::mem::size_of;
use std::collections::BTreeMap;

use fastform_api::{
    ActorId, Base, BrushEngine, BrushResult, BrushStroke, BufferFull, CborError, ChangeRef,
    ChangeSet, CostHint, DocView, DocumentHeader, DocumentId, EmbeddedPayload, ErrorCode,
    FieldPatch, FrameStats, GeometryBuf, GroupPayload, ImagePayload, MAX_CHANGESET_BYTES,
    MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, Mat2x3, MediaType, ObjId, ObjStamp, ObjectRecord, Op,
    OrderKey, Origin, Patch, Payload, PayloadPatch, PluginId, PluginPayload, PluginRef,
    PluginTypeId, Precondition, PrefixVersion, Rect, ResourceError, ResourceId, ResourceMeta,
    ResourceView, Sample, SampleMode, Sampling, StrokePayload, StrokeStyle, Tombstone, TxId,
    UnavailablePayload, UnavailableReason, decode_change_set, encode_change_set, is_canonical_cbor,
    parent_world_for, world_transform_for,
};

fn actor(value: u64) -> ActorId {
    ActorId::new(value).expect("a non-zero actor")
}

fn oid(actor_value: u64, counter: u64) -> ObjId {
    ObjId::new(actor(actor_value), counter).expect("an object id above the sentinels")
}

fn brush() -> PluginRef {
    PluginRef {
        id: PluginId::new("com.example.brush").expect("a reverse-DNS plugin id"),
        version: PrefixVersion::new(1, 0, 0),
    }
}

fn identity() -> Mat2x3 {
    Mat2x3 {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    }
}

fn empty_object(id: ObjId, parent: ObjId) -> ObjectRecord {
    ObjectRecord {
        id,
        parent,
        pos: OrderKey::parse(b"V").expect("a valid order key"),
        at: ObjStamp {
            lamport: 1,
            actor: actor(7),
        },
        transform: identity(),
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        },
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

fn change_set(origin: Origin, ops: Vec<Op>) -> ChangeSet {
    ChangeSet {
        schema: 1,
        doc: DocumentId::new([0x01; 16]),
        tx: TxId {
            actor: actor(7),
            seq: 1,
        },
        lamport: 1,
        base: Base {
            rev: 0,
            deps: Vec::new(),
        },
        start_op: 2,
        origin,
        gesture: None,
        pre: Vec::new(),
        ops,
        unknown: Vec::new(),
    }
}

#[test]
fn change_set_limits_are_enforced() {
    let at_limit = change_set(
        Origin::User,
        (0..4096).map(|_| Op::Remove { id: oid(7, 2) }).collect(),
    );
    assert_eq!(at_limit.validate(), Ok(()));
    let ops = (0..=4096).map(|_| Op::Remove { id: oid(7, 2) }).collect();
    let cs = change_set(Origin::User, ops);
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));
}

#[test]
fn move_rejects_the_none_parent_and_its_own_id_as_parent() {
    let id = oid(7, 2);
    let pos = OrderKey::parse(b"V").expect("a valid order key");
    let to_none = change_set(
        Origin::User,
        vec![Op::Move {
            id,
            parent: ObjId::NONE,
            pos: pos.clone(),
        }],
    );
    assert_eq!(to_none.validate(), Err(ErrorCode::Malformed));
    let to_self = change_set(
        Origin::User,
        vec![Op::Move {
            id,
            parent: id,
            pos,
        }],
    );
    assert_eq!(to_self.validate(), Err(ErrorCode::Malformed));
}

#[test]
fn patch_field_limits_and_duplicates_are_rejected() {
    let id = oid(7, 2);
    let bounds = FieldPatch::Bounds(Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    });
    // Sixteen duplicate fields are within the count limit, so they are
    // rejected by the duplicate-field rule rather than LimitExceeded.
    let sixteen_duplicate_fields = Patch {
        fields: (0..16).map(|_| bounds.clone()).collect(),
    };
    assert_eq!(
        sixteen_duplicate_fields.validate(),
        Err(ErrorCode::Malformed)
    );
    let too_many = Patch {
        fields: (0..=16).map(|_| bounds.clone()).collect(),
    };
    let cs = change_set(
        Origin::User,
        vec![Op::Modify {
            id,
            patch: too_many,
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));

    let duplicate = Patch {
        fields: vec![bounds.clone(), bounds],
    };
    let cs = change_set(
        Origin::User,
        vec![Op::Modify {
            id,
            patch: duplicate,
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::Malformed));
}

#[test]
fn zero_sequence_and_unknown_schema_are_rejected() {
    let mut cs = change_set(Origin::User, Vec::new());
    cs.tx.seq = 0;
    assert_eq!(cs.validate(), Err(ErrorCode::Protocol));

    let mut cs = change_set(Origin::User, Vec::new());
    cs.schema = 2;
    assert_eq!(cs.validate(), Err(ErrorCode::Unsupported));
}

#[test]
fn an_empty_change_set_is_a_valid_no_op() {
    let cs = change_set(Origin::User, Vec::new());
    assert_eq!(cs.validate(), Ok(()));
}

#[test]
fn add_actor_is_checked_against_the_origin() {
    let mut foreign = empty_object(oid(8, 2), ObjId::ROOT);
    foreign.at = ObjStamp {
        lamport: 1,
        actor: actor(8),
    };
    let user = change_set(
        Origin::User,
        vec![Op::Add {
            object: foreign.clone(),
        }],
    );
    assert_eq!(user.validate(), Err(ErrorCode::Denied));

    let local = change_set(
        Origin::User,
        vec![Op::Add {
            object: empty_object(oid(7, 3), ObjId::ROOT),
        }],
    );
    assert_eq!(local.validate(), Ok(()));

    let remote = change_set(
        Origin::Remote(actor(8)),
        vec![Op::Add {
            object: foreign.clone(),
        }],
    );
    assert_eq!(remote.validate(), Ok(()));

    let wrong_remote = change_set(Origin::Remote(actor(9)), vec![Op::Add { object: foreign }]);
    assert_eq!(wrong_remote.validate(), Err(ErrorCode::Denied));

    let plugin = PluginId::new("com.example.plugin").expect("a reverse-DNS plugin id");
    let plugin_match = change_set(
        Origin::Plugin(plugin.clone()),
        vec![Op::Add {
            object: empty_object(oid(7, 4), ObjId::ROOT),
        }],
    );
    assert_eq!(plugin_match.validate(), Ok(()));

    let plugin_mismatch = change_set(
        Origin::Plugin(plugin),
        vec![Op::Add {
            object: empty_object(oid(8, 3), ObjId::ROOT),
        }],
    );
    assert_eq!(plugin_mismatch.validate(), Err(ErrorCode::Denied));
}

#[test]
fn undo_add_shape_accepts_a_foreign_actor_and_the_original_stamp() {
    // Shape-level check only: `validate` cannot see the tombstone. `apply`
    // (Task 5) owns the rule that an `Add` over a tombstone is allowed only
    // for `Undo`/`Redo` and restores the original record and stamp.
    let original = ObjStamp {
        lamport: 3,
        actor: actor(8),
    };
    let deletion = ObjStamp {
        lamport: 9,
        actor: actor(7),
    };
    let id = oid(8, 2);
    let tombstone = Tombstone { id, at: deletion };
    assert_eq!(tombstone.at, deletion);
    assert_ne!(tombstone.at, original);

    let mut object = empty_object(id, ObjId::ROOT);
    object.at = original;
    let cs = change_set(
        Origin::Undo {
            of: TxId {
                actor: actor(7),
                seq: 1,
            },
        },
        vec![Op::Add { object }],
    );
    assert_eq!(cs.validate(), Ok(()));
    match &cs.ops[0] {
        Op::Add { object } => {
            assert_eq!(object.at, original);
            assert_ne!(object.at, tombstone.at);
        }
        other => panic!("expected an Add, got {other:?}"),
    }
}

#[test]
fn add_of_a_sentinel_id_is_malformed() {
    let cs = change_set(
        Origin::User,
        vec![Op::Add {
            object: empty_object(ObjId::ROOT, ObjId::ROOT),
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::Malformed));
    let cs = change_set(
        Origin::User,
        vec![Op::Add {
            object: empty_object(ObjId::NONE, ObjId::ROOT),
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::Malformed));
}

#[test]
fn add_with_a_none_parent_is_malformed() {
    let cs = change_set(
        Origin::User,
        vec![Op::Add {
            object: empty_object(oid(7, 2), ObjId::NONE),
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::Malformed));
}

#[test]
fn ext_values_are_limited_per_namespace() {
    let namespace = PluginId::new("com.example.data").expect("a reverse-DNS plugin id");
    let mut object = empty_object(oid(7, 2), ObjId::ROOT);
    object.ext.insert(namespace.clone(), vec![0; 4096]);
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Ok(()));

    let mut object = empty_object(oid(7, 3), ObjId::ROOT);
    object.ext.insert(namespace, vec![0; 4097]);
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));
}

#[test]
fn remove_of_a_parent_with_a_live_child_is_a_conflict() {
    let parent = oid(7, 2);
    let child = oid(7, 3);
    let add_child = Op::Add {
        object: empty_object(child, parent),
    };
    let cs = change_set(Origin::User, vec![add_child, Op::Remove { id: parent }]);
    assert_eq!(cs.validate(), Err(ErrorCode::Conflict));

    let cs = change_set(
        Origin::User,
        vec![Op::Remove { id: child }, Op::Remove { id: parent }],
    );
    assert_eq!(cs.validate(), Ok(()));

    let moved_out = Op::Move {
        id: child,
        parent: ObjId::ROOT,
        pos: OrderKey::parse(b"W").expect("a valid order key"),
    };
    let cs = change_set(
        Origin::User,
        vec![
            Op::Add {
                object: empty_object(child, parent),
            },
            moved_out,
            Op::Remove { id: parent },
        ],
    );
    assert_eq!(cs.validate(), Ok(()));
}

#[test]
fn sample_and_unavailable_limits_are_enforced() {
    // The payload caps the encoded stroke, so the sample block must leave
    // room for the framing fields (`MAX_PAYLOAD_OVERHEAD`).
    let limit = (MAX_PAYLOAD_BYTES - MAX_PAYLOAD_OVERHEAD) / size_of::<Sample>();
    assert_eq!(limit, 32_736, "the exact sample boundary");
    let samples = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); limit];
    let mut object = empty_object(oid(7, 2), ObjId::ROOT);
    object.payload = Payload::Stroke(StrokePayload {
        brush: brush(),
        seed: 1,
        samples,
        style: StrokeStyle {
            size: 1.0,
            color: fastform_api::Color(0x1122_3344),
            opacity: 1.0,
            extra: Vec::new(),
        },
        unknown: Vec::new(),
    });
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Ok(()));

    let over_limit = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); limit + 1];
    let mut object = empty_object(oid(7, 3), ObjId::ROOT);
    object.payload = Payload::Stroke(StrokePayload {
        brush: brush(),
        seed: 1,
        samples: over_limit,
        style: StrokeStyle {
            size: 1.0,
            color: fastform_api::Color(0x1122_3344),
            opacity: 1.0,
            extra: Vec::new(),
        },
        unknown: Vec::new(),
    });
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));

    let mut object = empty_object(oid(7, 4), ObjId::ROOT);
    object.payload = Payload::Unavailable(UnavailablePayload {
        original_type: "com.example.3d".into(),
        original_bytes: vec![0; 1_048_577],
        reason: UnavailableReason::UnknownType,
        unknown: Vec::new(),
    });
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));
}

#[test]
fn plugin_payload_data_budget_reserves_payload_framing() {
    let type_id = PluginTypeId::new(
        PluginId::new("com.example.widgets").expect("a plugin id"),
        "chart.bar-1",
    )
    .expect("a valid type name");
    let plugin = |data: Vec<u8>, schema: u16| {
        Payload::Plugin(PluginPayload {
            type_id: type_id.clone(),
            schema,
            provider: None,
            data,
            unknown: Vec::new(),
        })
    };

    // The largest accepted `data` leaves the framing reserve inside the 1 MiB
    // payload cap; one byte more makes the whole set invalid, so nothing of it
    // can be applied.
    let max_data = MAX_PAYLOAD_BYTES - MAX_PAYLOAD_OVERHEAD;

    let mut object = empty_object(oid(7, 5), ObjId::ROOT);
    object.payload = plugin(vec![0; max_data], 1);
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Ok(()));

    let mut object = empty_object(oid(7, 6), ObjId::ROOT);
    object.payload = plugin(vec![0; max_data + 1], 1);
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));

    // The unknown map is part of the same encoded payload, so even a small
    // entry pushes data at the boundary over the cap.
    let mut object = empty_object(oid(7, 9), ObjId::ROOT);
    object.payload = Payload::Plugin(PluginPayload {
        type_id: type_id.clone(),
        schema: 1,
        provider: None,
        data: vec![0; max_data],
        unknown: vec![(String::from("x"), vec![0; 32])],
    });
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));

    let mut object = empty_object(oid(7, 7), ObjId::ROOT);
    object.payload = plugin(Vec::new(), 0);
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::Malformed));

    let mut object = empty_object(oid(7, 8), ObjId::ROOT);
    object.payload = Payload::Plugin(PluginPayload {
        type_id: PluginTypeId {
            plugin: PluginId::new("com.example.widgets").expect("a plugin id"),
            name: String::from("Chart"),
        },
        schema: 1,
        provider: None,
        data: Vec::new(),
        unknown: Vec::new(),
    });
    let cs = change_set(Origin::User, vec![Op::Add { object }]);
    assert_eq!(cs.validate(), Err(ErrorCode::Malformed));
}

#[test]
fn plugin_origin_may_write_only_its_own_ext_namespace() {
    // `design/45 §5`: "чужая namespace — Denied". The host owns `User` sets,
    // so only a plugin-origin set is restricted.
    let id = oid(7, 2);
    let own = PluginId::new("com.example.a").expect("a plugin id");
    let other = PluginId::new("com.example.b").expect("a plugin id");
    let ext = |ns: &PluginId| Op::Ext {
        id,
        ns: ns.clone(),
        before: None,
        after: Some(vec![1, 2, 3]),
    };

    let cs = change_set(Origin::Plugin(own.clone()), vec![ext(&own)]);
    assert_eq!(cs.validate(), Ok(()));

    let cs = change_set(Origin::Plugin(own), vec![ext(&other)]);
    assert_eq!(cs.validate(), Err(ErrorCode::Denied));

    let cs = change_set(Origin::User, vec![ext(&other)]);
    assert_eq!(cs.validate(), Ok(()));
}

#[test]
fn a_plugin_add_may_write_only_its_own_ext_namespace() {
    // `design/45 §5`: the namespace rule covers the `ext` inline in an `Add`,
    // not just `Op::Ext`.
    let own = PluginId::new("com.example.a").expect("a plugin id");
    let other = PluginId::new("com.example.b").expect("a plugin id");
    let object = |counter: u64, namespaces: &[&PluginId]| {
        let mut object = empty_object(oid(7, counter), ObjId::ROOT);
        for namespace in namespaces {
            object.ext.insert((*namespace).clone(), vec![1, 2, 3]);
        }
        object
    };

    let cs = change_set(
        Origin::Plugin(own.clone()),
        vec![Op::Add {
            object: object(2, &[&own]),
        }],
    );
    assert_eq!(cs.validate(), Ok(()));

    let cs = change_set(
        Origin::Plugin(own.clone()),
        vec![Op::Add {
            object: object(3, &[&other]),
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::Denied));

    let cs = change_set(
        Origin::Plugin(own.clone()),
        vec![Op::Add {
            object: object(4, &[&own, &other]),
        }],
    );
    assert_eq!(
        cs.validate(),
        Err(ErrorCode::Denied),
        "one foreign key rejects the whole record"
    );

    // `User` may write any namespace; undo/redo and remote sets keep their
    // existing rules (no namespace restriction).
    let cs = change_set(
        Origin::User,
        vec![Op::Add {
            object: object(5, &[&other]),
        }],
    );
    assert_eq!(cs.validate(), Ok(()));

    let cs = change_set(
        Origin::Undo {
            of: TxId {
                actor: actor(7),
                seq: 1,
            },
        },
        vec![Op::Add {
            object: object(6, &[&other]),
        }],
    );
    assert_eq!(cs.validate(), Ok(()));

    let cs = change_set(
        Origin::Remote(actor(7)),
        vec![Op::Add {
            object: object(7, &[&other]),
        }],
    );
    assert_eq!(cs.validate(), Ok(()));
}

#[test]
fn change_set_cbor_size_is_limited() {
    // Two legal ~0.6 MiB payloads make a set above the 1 MiB envelope limit.
    let payload = |bytes: usize| {
        Payload::Unavailable(UnavailablePayload {
            original_type: "com.example.3d".into(),
            original_bytes: vec![0; bytes],
            reason: UnavailableReason::UnknownType,
            unknown: Vec::new(),
        })
    };
    let object = |counter: u64| {
        let mut object = empty_object(oid(7, counter), ObjId::ROOT);
        object.payload = payload(600_000);
        object
    };

    let too_big = change_set(
        Origin::User,
        vec![Op::Add { object: object(2) }, Op::Add { object: object(3) }],
    );
    assert_eq!(too_big.validate(), Ok(()), "each operation is legal");
    assert_eq!(
        encode_change_set(&too_big),
        Err(CborError::LimitExceeded),
        "the encoder must refuse a set the reader would reject"
    );

    // The reader rejects the size before parsing anything.
    assert_eq!(
        decode_change_set(&vec![0_u8; MAX_CHANGESET_BYTES + 1]),
        Err(CborError::LimitExceeded)
    );

    // A single 0.6 MiB set is below the limit and still round-trips.
    let mut object = empty_object(oid(7, 4), ObjId::ROOT);
    object.payload = payload(600_000);
    let ok = change_set(Origin::User, vec![Op::Add { object }]);
    let bytes = encode_change_set(&ok).expect("a 0.6 MiB set encodes");
    assert!(bytes.len() <= MAX_CHANGESET_BYTES);
    let decoded = decode_change_set(&bytes).expect("the set decodes");
    assert_eq!(encode_change_set(&decoded).expect("re-encode"), bytes);
}

#[test]
fn payload_patches_respect_their_limits() {
    let limits = 1_048_576 / size_of::<Sample>();
    let samples = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); limits + 1];
    let patch = Patch {
        fields: vec![FieldPatch::Payload(PayloadPatch::StrokeSamples {
            samples,
            mode: SampleMode::Append,
        })],
    };
    let cs = change_set(
        Origin::User,
        vec![Op::Modify {
            id: oid(7, 2),
            patch,
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));

    let patch = Patch {
        fields: vec![FieldPatch::Payload(PayloadPatch::EmbeddedSettings(vec![
            0;
            4097
        ]))],
    };
    let cs = change_set(
        Origin::User,
        vec![Op::Modify {
            id: oid(7, 2),
            patch,
        }],
    );
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));
}

#[test]
fn unknown_payload_is_preserved() {
    let payload = Payload::Unavailable(UnavailablePayload {
        original_type: "com.example.3d".into(),
        original_bytes: vec![1, 2, 3],
        reason: UnavailableReason::UnknownType,
        unknown: Vec::new(),
    });
    let Payload::Unavailable(preserved) = &payload else {
        panic!("the payload must stay unavailable");
    };
    assert_eq!(preserved.original_type, "com.example.3d");
    assert_eq!(preserved.original_bytes, vec![1, 2, 3]);
    assert_eq!(preserved.reason, UnavailableReason::UnknownType);
}

#[test]
fn every_payload_variant_is_constructible() {
    let image = Payload::Image(ImagePayload {
        resource: ResourceId::new([0x11; 32]),
        natural: [640, 480],
        sampling: Sampling::Linear,
        unknown: Vec::new(),
    });
    assert!(matches!(image, Payload::Image(_)));

    let embedded = Payload::Embedded(EmbeddedPayload {
        media_type: MediaType::new("application/pdf").expect("a valid media type"),
        provider: None,
        resource: ResourceId::new([0x22; 32]),
        natural: [595, 842],
        poster: Some(ResourceId::new([0x33; 32])),
        settings: vec![1, 2, 3],
        unknown: Vec::new(),
    });
    assert!(matches!(embedded, Payload::Embedded(_)));

    let group = Payload::Group(GroupPayload {
        unknown: vec![(String::from("future"), vec![0xa0])],
    });
    let Payload::Group(group) = group else {
        panic!("the group payload must stay a group");
    };
    assert_eq!(group.unknown[0].0, "future");
}

#[test]
fn document_header_and_change_set_carry_unknown_fields() {
    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([0x01; 16]),
        generation: 0,
        lamport: 0,
        frontier: vec![ChangeRef {
            tx: TxId {
                actor: actor(7),
                seq: 1,
            },
            lamport: 1,
        }],
        actors: Vec::new(),
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: vec![(String::from("future"), vec![0xa0])],
    };
    assert_eq!(header.frontier.len(), 1);
    assert_eq!(header.unknown[0].0, "future");

    let mut cs = change_set(
        Origin::User,
        vec![Op::Modify {
            id: oid(7, 2),
            patch: Patch {
                fields: vec![FieldPatch::Transform(identity())],
            },
        }],
    );
    cs.pre = vec![Precondition::Exists { id: oid(7, 2) }];
    cs.gesture = Some(TxId {
        actor: actor(7),
        seq: 1,
    });
    cs.unknown = vec![(String::from("future"), vec![0xa0])];
    assert_eq!(cs.validate(), Ok(()));
    assert_eq!(cs.unknown[0].0, "future");
}

#[test]
fn resource_types_expose_a_read_only_view() {
    let meta = ResourceMeta {
        id: ResourceId::new([0x44; 32]),
        media_type: MediaType::new("image/png").expect("a valid media type"),
        size: 12,
        unknown: Vec::new(),
    };
    assert_eq!(size_of::<ResourceId>(), 32);
    assert_eq!(meta.size, 12);
}

#[test]
fn brush_traits_are_object_safe_and_metadata_sizes_hold() {
    fn takes_engine(_: &dyn BrushEngine) {}
    fn takes_stroke(_: &mut dyn BrushStroke) {}
    let _ = takes_engine;
    let _ = takes_stroke;
    assert_eq!(size_of::<CostHint>(), 12);
    assert_eq!(size_of::<FrameStats>(), 8);
    assert_eq!(size_of::<BrushResult>(), 24);
}

#[test]
fn geometry_buffer_reports_full_instead_of_panicking() {
    let mut vertices = [fastform_api::Vertex {
        pos: [0.0, 0.0],
        width: 1.0,
        uv: [0.0, 0.0],
        color: 0,
    }; 1];
    let mut indices = [0u32; 1];
    let mut buffer = GeometryBuf::new(&mut vertices, &mut indices);
    assert_eq!(buffer.capacity(), 1);
    let vertex = fastform_api::Vertex {
        pos: [1.0, 2.0],
        width: 3.0,
        uv: [0.0, 1.0],
        color: 0x1122_3344,
    };
    assert_eq!(buffer.push_vertex(vertex), Ok(()));
    assert_eq!(buffer.push_vertex(vertex), Err(BufferFull));
    assert_eq!(buffer.used(), 1);
    assert_eq!(buffer.push_index(0), Ok(()));
    assert_eq!(buffer.push_index(1), Err(BufferFull));
}

#[test]
fn docview_is_read_only() {
    struct EmptyResources;

    impl ResourceView for EmptyResources {
        fn len(&self, _id: ResourceId) -> Option<u64> {
            None
        }

        fn read(
            &self,
            _id: ResourceId,
            _offset: u64,
            _dst: &mut [u8],
        ) -> Result<usize, ResourceError> {
            Err(ResourceError::Missing)
        }
    }

    struct ReadOnlyDoc {
        header: DocumentHeader,
        object: ObjectRecord,
        children: [ObjId; 1],
        resources: EmptyResources,
    }

    impl DocView for ReadOnlyDoc {
        fn header(&self) -> &DocumentHeader {
            &self.header
        }

        fn root(&self) -> ObjId {
            ObjId::ROOT
        }

        fn object(&self, id: ObjId) -> Option<&ObjectRecord> {
            (id == self.object.id).then_some(&self.object)
        }

        fn children(&self, _parent: ObjId) -> &[ObjId] {
            &self.children
        }

        fn parent(&self, id: ObjId) -> Option<ObjId> {
            (id == self.object.id).then_some(ObjId::ROOT)
        }

        fn generation(&self) -> u64 {
            self.header.generation
        }

        fn resources(&self) -> &dyn ResourceView {
            &self.resources
        }
    }

    fn read_through_shared_view(view: &dyn DocView) -> u64 {
        let id = oid(7, 2);
        assert_eq!(view.root(), ObjId::ROOT);
        assert_eq!(view.parent(id), Some(ObjId::ROOT));
        assert_eq!(view.children(ObjId::ROOT).len(), 1);
        assert!(view.resources().len(ResourceId::new([0; 32])).is_none());
        assert_eq!(
            view.resources()
                .read(ResourceId::new([0; 32]), 0, &mut [0; 1]),
            Err(ResourceError::Missing)
        );
        view.object(id).map_or(0, |_| view.header().generation)
    }

    let object = empty_object(oid(7, 2), ObjId::ROOT);
    let view = ReadOnlyDoc {
        header: DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([0x01; 16]),
            generation: 3,
            lamport: 3,
            frontier: Vec::new(),
            actors: Vec::new(),
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        },
        object,
        children: [oid(7, 2)],
        resources: EmptyResources,
    };
    assert_eq!(read_through_shared_view(&view), 3);
}

#[test]
fn patch_fields_have_distinct_variant_bits() {
    let patch = Patch {
        fields: vec![
            FieldPatch::Transform(identity()),
            FieldPatch::Bounds(Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            }),
            FieldPatch::Pos(OrderKey::parse(b"V").expect("a valid order key")),
            FieldPatch::StrokeStyle(StrokeStyle {
                size: 1.0,
                color: fastform_api::Color(0),
                opacity: 1.0,
                extra: Vec::new(),
            }),
            FieldPatch::Payload(PayloadPatch::ImageSampling(Sampling::Linear)),
        ],
    };
    assert_eq!(patch.validate(), Ok(()));
}

#[test]
fn canonical_cbor_accepts_canonical_and_rejects_other_bytes() {
    assert!(is_canonical_cbor(&[]));
    assert!(is_canonical_cbor(&[0x01]));
    assert!(is_canonical_cbor(&[0xa1, 0x61, b'a', 0x01]));
    assert!(!is_canonical_cbor(&[0xff]));
    assert!(!is_canonical_cbor(&[0x18, 0x17]));
    assert!(!is_canonical_cbor(&[
        0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02
    ]));
    assert!(!is_canonical_cbor(&[0xfa, 0x3f, 0xc0, 0x00, 0x00]));
}

struct ParentWorldResources;

impl ResourceView for ParentWorldResources {
    fn len(&self, _id: ResourceId) -> Option<u64> {
        None
    }

    fn read(&self, _id: ResourceId, _offset: u64, _dst: &mut [u8]) -> Result<usize, ResourceError> {
        Err(ResourceError::Missing)
    }
}

struct ParentWorldDoc {
    header: DocumentHeader,
    records: BTreeMap<ObjId, ObjectRecord>,
    parents: BTreeMap<ObjId, ObjId>,
    resources: ParentWorldResources,
}

impl DocView for ParentWorldDoc {
    fn header(&self) -> &DocumentHeader {
        &self.header
    }

    fn root(&self) -> ObjId {
        ObjId::ROOT
    }

    fn object(&self, id: ObjId) -> Option<&ObjectRecord> {
        self.records.get(&id)
    }

    fn children(&self, _parent: ObjId) -> &[ObjId] {
        &[]
    }

    fn parent(&self, id: ObjId) -> Option<ObjId> {
        self.parents.get(&id).copied()
    }

    fn generation(&self) -> u64 {
        self.header.generation
    }

    fn resources(&self) -> &dyn ResourceView {
        &self.resources
    }
}

fn parent_world_translate(x: f32, y: f32) -> Mat2x3 {
    Mat2x3 {
        m: [1.0, 0.0, x, 0.0, 1.0, y],
    }
}

fn parent_world_scale(value: f32) -> Mat2x3 {
    Mat2x3 {
        m: [value, 0.0, 0.0, 0.0, value, 0.0],
    }
}

fn parent_world_doc(records: Vec<ObjectRecord>, parents: Vec<(ObjId, ObjId)>) -> ParentWorldDoc {
    ParentWorldDoc {
        header: DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([0x01; 16]),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: Vec::new(),
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        },
        records: records
            .into_iter()
            .map(|record| (record.id, record))
            .collect(),
        parents: parents.into_iter().collect(),
        resources: ParentWorldResources,
    }
}

#[test]
fn parent_world_composes_ancestors_and_excludes_root_and_missing_objects() {
    let root = ObjId::ROOT;
    let mut root_record = empty_object(oid(7, 999), root);
    root_record.transform = parent_world_translate(100.0, 0.0);
    let leaf = oid(7, 2);
    let parent = oid(7, 3);
    let grandparent = oid(7, 4);
    let mut leaf_record = empty_object(leaf, parent);
    leaf_record.transform = parent_world_translate(1.0, 1.0);
    let mut parent_record = empty_object(parent, grandparent);
    parent_record.transform = parent_world_scale(2.0);
    let mut grandparent_record = empty_object(grandparent, root);
    grandparent_record.transform = parent_world_translate(10.0, 0.0);
    let view = parent_world_doc(
        vec![
            root_record.clone(),
            leaf_record,
            parent_record,
            grandparent_record,
        ],
        vec![(leaf, parent), (parent, grandparent), (grandparent, root)],
    );
    let expected_parent_world = Mat2x3 {
        m: [2.0, 0.0, 10.0, 0.0, 2.0, 0.0],
    };
    assert_eq!(parent_world_for(&view, leaf), expected_parent_world);
    assert_eq!(
        world_transform_for(&view, leaf),
        Mat2x3 {
            m: [2.0, 0.0, 12.0, 0.0, 2.0, 2.0],
        }
    );
    assert_eq!(parent_world_for(&view, oid(7, 99)), Mat2x3::IDENTITY);
    assert_eq!(world_transform_for(&view, oid(7, 99)), Mat2x3::IDENTITY);

    // A top-level object's parent is the root: the root record is not an
    // ancestor transform even when the view stores a non-identity root.
    let mut top_record = empty_object(oid(7, 5), root);
    top_record.transform = parent_world_translate(3.0, 4.0);
    let top_view = parent_world_doc(vec![root_record, top_record.clone()], Vec::new());
    assert_eq!(parent_world_for(&top_view, top_record.id), Mat2x3::IDENTITY);
    assert_eq!(
        world_transform_for(&top_view, top_record.id),
        parent_world_translate(3.0, 4.0)
    );
}

#[test]
fn parent_world_stops_after_the_ancestor_depth_limit() {
    let root = ObjId::ROOT;
    // At most 64 ancestors are composed: the 65th ancestor is ignored.
    let mut records = Vec::new();
    let mut parents = Vec::new();
    let ancestors: Vec<ObjId> = (0..65).map(|i| oid(7, 10 + i)).collect();
    let deep_leaf = oid(7, 2);
    let mut deep_leaf_record = empty_object(deep_leaf, ancestors[0]);
    deep_leaf_record.transform = identity();
    records.push(deep_leaf_record);
    parents.push((deep_leaf, ancestors[0]));
    for (index, &ancestor) in ancestors.iter().enumerate() {
        let next = ancestors.get(index + 1).copied().unwrap_or(root);
        let mut record = empty_object(ancestor, next);
        record.transform = if index == 64 {
            parent_world_translate(7.0, 0.0)
        } else {
            Mat2x3::IDENTITY
        };
        records.push(record);
        parents.push((ancestor, next));
    }
    let deep_view = parent_world_doc(records, parents);
    assert_eq!(parent_world_for(&deep_view, deep_leaf), Mat2x3::IDENTITY);
}
