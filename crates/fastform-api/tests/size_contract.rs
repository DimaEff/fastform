//! Contract sizes and invariants of the public scalar types.
//!
//! These are the values frozen by `design/45 §3` and `design/45 §13` (C1):
//! they are checked, not asserted in a comment.

use core::mem::{align_of, size_of};
use fastform_api::{
    ActorId, Color, DocumentId, MAX_DOCUMENT_BYTES, MAX_RESOURCE_ADD_BYTES, MAX_RESOURCE_BYTES,
    Mat2x3, ObjId, Rect, Sample, Sampling, TxId, Vec2, Vertex,
};

#[test]
fn scalar_sizes_match_the_contract() {
    assert_eq!(size_of::<Sample>(), 32);
    assert_eq!(align_of::<Sample>(), 8);
    assert_eq!(size_of::<Vertex>(), 24);
    assert_eq!(align_of::<Vertex>(), 4);
    assert_eq!(size_of::<ObjId>(), 16);
    assert_eq!(size_of::<Color>(), 4);
    assert_eq!(size_of::<Vec2>(), 8);
    assert_eq!(size_of::<Rect>(), 16);
    assert_eq!(size_of::<Mat2x3>(), 24);
    assert_eq!(size_of::<Sampling>(), 1);
}

#[test]
fn sample_and_vertex_are_plain_old_data() {
    let sample = Sample {
        x: 0.0,
        y: 0.0,
        pressure: 1.0,
        tilt_x: 0.0,
        tilt_y: 0.0,
        _reserved: 0.0,
        t_micros: 7,
    };
    let Sample {
        _reserved: reserved,
        t_micros,
        ..
    } = sample;
    assert_eq!(reserved, 0.0);
    assert_eq!(t_micros, 7);

    let vertex = Vertex {
        pos: [0.0, 0.0],
        width: 1.0,
        uv: [0.0, 0.0],
        color: 0xff00_00ff,
    };
    assert_eq!(vertex.color, 0xff00_00ff);
}

#[test]
fn obj_id_round_trips_and_reserves_sentinels() {
    let actor = ActorId::new(3).expect("valid actor");
    let id = ObjId::new(actor, 9).expect("valid counter");
    assert_eq!(id.actor(), actor);
    assert_eq!(id.counter(), 9);
    assert!(ActorId::new(0).is_none());
    assert!(ObjId::new(actor, 1).is_none());
    assert_ne!(ObjId::ROOT, ObjId::NONE);
}

#[test]
fn document_and_transaction_ids_round_trip() {
    let bytes = [0x42; 16];
    assert_eq!(DocumentId::new(bytes).as_bytes(), &bytes);
    let tx = TxId {
        actor: ActorId::new(9).expect("valid actor"),
        seq: 1,
    };
    assert_eq!(tx.actor.get(), 9);
    assert_eq!(tx.seq, 1);
}

#[test]
fn resource_limits_match_the_contract() {
    assert_eq!(MAX_RESOURCE_BYTES, 2_147_483_648);
    assert_eq!(MAX_DOCUMENT_BYTES, 8_589_934_592);
    assert_eq!(MAX_RESOURCE_ADD_BYTES, 67_108_864);
}
