//! Host-facing document helpers: `alloc_id`, `next_pos_after` and
//! `build_stroke_change` (`design/46 §1.1–1.2`, `design/45 §5`).

mod support;

use fastform_api::{
    Color, Mat2x3, ObjId, Op, OrderKey, Origin, Payload, PluginId, PluginRef, Precondition,
    PrefixVersion, Rect, Sample, StrokeStyle, TxId,
};
use fastform_core::{ApplyError, StrokeCommit};

fn brush() -> PluginRef {
    PluginRef {
        id: PluginId::new("com.fastform.brush.pencil").expect("valid plugin id"),
        version: PrefixVersion::new(1, 0, 0),
    }
}

fn samples() -> Vec<Sample> {
    vec![
        Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0),
        Sample::new(1.0, 1.0, 1.0, 0.0, 0.0, 1000),
    ]
}

fn style() -> StrokeStyle {
    StrokeStyle {
        size: 4.0,
        color: Color(0x1122_3344),
        opacity: 0.75,
        extra: Vec::new(),
    }
}

#[test]
fn alloc_id_advances_the_actor_counter() {
    let mut doc = support::document();
    let first = doc.alloc_id().expect("allocates");
    let second = doc.alloc_id().expect("allocates");
    assert_eq!(first, ObjId::new(support::local(), 2).expect("valid"));
    assert_eq!(second, ObjId::new(support::local(), 3).expect("valid"));

    let header = doc.to_decoded().0.header;
    let record = header
        .actors
        .iter()
        .find(|record| record.id == support::local())
        .expect("the local actor is recorded");
    assert_eq!(record.next_counter, 4);
}

#[test]
fn next_pos_after_appends_beyond_the_last_child() {
    let mut doc = support::document();
    let mut driver = support::Driver::remote();
    assert_eq!(
        doc.next_pos_after(ObjId::ROOT).expect("ROOT exists"),
        OrderKey::parse(b"V").expect("valid")
    );

    for pos in ["B", "C"] {
        let id = driver.id();
        driver
            .apply(
                &mut doc,
                vec![Op::Add {
                    object: support::group_object(
                        id,
                        ObjId::ROOT,
                        pos,
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 0.0, 1.0, 1.0),
                    ),
                }],
            )
            .expect("add applies");
    }
    assert_eq!(
        doc.next_pos_after(ObjId::ROOT).expect("ROOT exists"),
        OrderKey::parse(b"D").expect("valid")
    );

    let missing = ObjId::new(support::remote(), 999).expect("valid id");
    assert_eq!(doc.next_pos_after(missing), Err(ApplyError::NotFound));
}

#[test]
fn stroke_change_uses_host_ids_pos_tx_and_lamport() {
    let mut doc = support::document();
    let brush = brush();
    let samples = samples();
    let style = style();
    let bounds = Rect::new(1.0, 2.0, 3.0, 4.0);
    let commit = StrokeCommit {
        brush: brush.clone(),
        seed: 7,
        samples: &samples,
        style: &style,
        bounds,
    };

    let set = doc.build_stroke_change(&commit).expect("builds");
    assert_eq!(set.schema, fastform_api::CHANGESET_SCHEMA_V1);
    assert_eq!(set.origin, Origin::Plugin(brush.id.clone()));
    assert_eq!(
        set.tx,
        TxId {
            actor: support::local(),
            seq: 1
        }
    );
    assert_eq!(set.start_op, 2);
    assert_eq!(set.lamport, 1);
    assert_eq!(set.base.rev, 0);
    assert_eq!(set.pre, vec![Precondition::DocRev { rev: 0 }]);
    assert_eq!(set.ops.len(), 1);

    let Op::Add { object } = &set.ops[0] else {
        panic!("a stroke change is one Add");
    };
    assert_eq!(object.id, ObjId::new(support::local(), 2).expect("valid"));
    assert_eq!(object.parent, ObjId::ROOT);
    assert_eq!(object.pos.as_bytes(), b"V");
    assert_eq!(object.bounds, bounds);
    assert_eq!(object.transform, Mat2x3::IDENTITY);
    let Payload::Stroke(stroke) = &object.payload else {
        panic!("a stroke change carries a stroke payload");
    };
    assert_eq!(stroke.brush, brush);
    assert_eq!(stroke.seed, 7);
    assert_eq!(stroke.samples, samples);
    assert_eq!(stroke.style, style);

    doc.apply(&set).expect("the built set applies");
    assert_eq!(doc.object_count(), 1);

    // Building reads but never advances the counters; the successful apply is
    // what moves `(seq, start_op)` forward.
    let second = doc.build_stroke_change(&commit).expect("builds again");
    assert_eq!(
        second.tx,
        TxId {
            actor: support::local(),
            seq: 2
        }
    );
    assert_eq!(second.start_op, 3);
    let Op::Add { object } = &second.ops[0] else {
        panic!("a stroke change is one Add");
    };
    assert_eq!(object.id, ObjId::new(support::local(), 3).expect("valid"));
    assert_eq!(object.pos.as_bytes(), b"W");
}

#[test]
fn a_failed_stroke_apply_does_not_advance_the_sequence() {
    let mut doc = support::document();
    let samples = samples();
    let style = style();
    let commit = StrokeCommit {
        brush: brush(),
        seed: 1,
        samples: &samples,
        style: &style,
        bounds: Rect::new(0.0, 0.0, 1.0, 1.0),
    };
    let set = doc.build_stroke_change(&commit).expect("builds");
    let mut broken = set.clone();
    broken.base.rev = 99;
    assert_eq!(doc.apply(&broken), Err(ApplyError::Conflict));
    assert_eq!(doc.object_count(), 0);

    let retried = doc.build_stroke_change(&commit).expect("builds again");
    assert_eq!(
        retried.tx,
        TxId {
            actor: support::local(),
            seq: 1
        }
    );
    assert_eq!(retried.start_op, 2);
    doc.apply(&retried).expect("the retried set applies");
    assert_eq!(doc.object_count(), 1);
}
