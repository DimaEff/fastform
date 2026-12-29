//! History groups, the 256-set limit and redo invalidation
//! (`design/46 §1.6`).

mod support;

use fastform_api::{DocView, ObjId, Op, Rect, TxId};
use fastform_core::ApplyError;

use support::{Driver, group_object, key_for};

fn add(driver: &mut Driver, doc: &mut fastform_core::Document, pos_index: u64) -> ObjId {
    let id = driver.id();
    driver
        .apply(
            doc,
            vec![Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    &key_for(pos_index),
                    support::identity(),
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("add applies");
    id
}

#[test]
fn a_new_apply_clears_redo() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    add(&mut driver, &mut doc, 0);
    doc.undo().expect("undo runs").expect("one entry");

    // A new local set invalidates the redo stack; the undone object stays off.
    add(&mut driver, &mut doc, 1);
    assert!(doc.redo().expect("redo check").is_none());
    assert_eq!(doc.object_count(), 1);
}

#[test]
fn repeated_undo_and_redo_do_not_clear_each_other() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    add(&mut driver, &mut doc, 0);
    add(&mut driver, &mut doc, 1);

    assert!(doc.undo().expect("undo runs").is_some());
    assert_eq!(doc.object_count(), 1);
    assert!(doc.undo().expect("undo runs").is_some());
    assert_eq!(doc.object_count(), 0);
    assert!(doc.redo().expect("redo runs").is_some());
    assert_eq!(doc.object_count(), 1);
    assert!(doc.redo().expect("redo runs").is_some());
    assert_eq!(doc.object_count(), 2);
    assert!(doc.redo().expect("redo runs").is_none());
    assert!(doc.undo().expect("undo runs").is_some());
}

#[test]
fn history_limit_evicts_the_oldest_set() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    for index in 0..520 {
        add(&mut driver, &mut doc, index);
    }
    assert_eq!(doc.object_count(), 520);
    assert_eq!(doc.history_state().undo_depth, 256);

    for _ in 0..256 {
        assert!(doc.undo().expect("undo runs").is_some());
    }
    assert!(doc.undo().expect("undo runs").is_none());
    assert_eq!(doc.object_count(), 520 - 256);
}

#[test]
fn gesture_groups_several_sets_into_one_undo_unit() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let first = driver.id();
    let second = driver.id();
    let first_set = driver.change(
        &doc,
        vec![Op::Add {
            object: group_object(
                first,
                ObjId::ROOT,
                "B",
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        }],
    );
    let group = first_set.tx;
    doc.apply(&first_set).expect("the first set applies");

    let second_set = driver.change_with(
        &doc,
        vec![Op::Add {
            object: group_object(
                second,
                ObjId::ROOT,
                "C",
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        }],
        Some(group),
        Vec::new(),
    );
    doc.apply(&second_set).expect("the second set applies");
    assert_eq!(doc.object_count(), 2);

    doc.undo().expect("undo runs").expect("one gesture");
    assert_eq!(doc.object_count(), 0);
    assert_eq!(doc.undo().expect("undo runs"), None);

    doc.redo().expect("redo runs").expect("one gesture");
    assert_eq!(doc.object_count(), 2);
}

#[test]
fn repeated_tx_is_a_noop_and_does_not_bump_generation() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    let set = driver.change(
        &doc,
        vec![Op::Add {
            object: group_object(
                id,
                ObjId::ROOT,
                "B",
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        }],
    );
    doc.apply(&set).expect("the first apply succeeds");
    let generation = doc.generation();
    let objects = doc.object_count();
    let lamport = doc.header().lamport;
    let frontier = doc.header().frontier.clone();

    assert_eq!(doc.apply(&set), Err(ApplyError::AlreadyApplied));
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), objects);
    assert_eq!(doc.header().lamport, lamport);
    assert_eq!(doc.header().frontier, frontier);

    // The failed repeat did not add an undo entry.
    assert!(doc.undo().expect("undo runs").is_some());
    assert!(doc.undo().expect("undo runs").is_none());
    assert_eq!(doc.object_count(), 0);
}

#[test]
fn undo_sets_carry_the_undo_origin_and_advance_generation() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = add(&mut driver, &mut doc, 0);
    let generation = doc.generation();
    let tx = doc.undo().expect("undo runs").expect("one entry");
    assert_eq!(
        tx,
        TxId {
            actor: support::local(),
            seq: 1
        }
    );
    assert_eq!(doc.generation(), generation + 1);
    assert!(doc.object(id).is_none());
    assert_eq!(
        doc.redo().expect("redo runs"),
        Some(TxId {
            actor: support::local(),
            seq: 2
        })
    );
    assert!(doc.object(id).is_some());
}

#[test]
fn an_undo_of_a_remove_replays_as_redo_of_the_same_transaction() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = add(&mut driver, &mut doc, 0);
    driver
        .apply(&mut doc, vec![Op::Remove { id }])
        .expect("remove applies");

    doc.undo().expect("undo runs").expect("one entry");
    assert!(doc.object(id).is_some());
    doc.redo().expect("redo runs").expect("one entry");
    assert!(doc.object(id).is_none());

    let last = doc.header().frontier.clone();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].tx.actor, support::local());
}

fn undo_and_redo_accept_exactly_the_operation_limit() {
    use fastform_api::FieldPatch;
    use fastform_api::Rect;

    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = add(&mut driver, &mut doc, 0);

    // 4096 Modify operations in one local-capable set: the inverse has 4096
    // operations, the exact `MAX_OPS` boundary.
    let patch = support::patch(FieldPatch::Bounds(Rect::new(10.0, 10.0, 2.0, 2.0)));
    let ops = vec![Op::Modify { id, patch }; 4096];
    let set = driver.change(&doc, ops);
    doc.apply(&set).expect("the 4096-op set applies");
    assert_eq!(
        doc.object(id).expect("object").bounds,
        Rect::new(10.0, 10.0, 2.0, 2.0)
    );

    assert!(doc.undo().expect("undo runs").is_some());
    assert_eq!(
        doc.object(id).expect("object").bounds,
        Rect::new(0.0, 0.0, 1.0, 1.0)
    );
    assert!(doc.redo().expect("redo runs").is_some());
    assert_eq!(
        doc.object(id).expect("object").bounds,
        Rect::new(10.0, 10.0, 2.0, 2.0)
    );
}

fn a_gesture_whose_inverse_exceeds_the_operation_limit_is_rejected() {
    use fastform_api::FieldPatch;
    use fastform_api::Rect;

    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = add(&mut driver, &mut doc, 0);
    let patch = support::patch(FieldPatch::Bounds(Rect::new(10.0, 10.0, 2.0, 2.0)));
    let first = driver.change(
        &doc,
        vec![
            Op::Modify {
                id,
                patch: patch.clone()
            };
            2048
        ],
    );
    let group = first.tx;
    doc.apply(&first).expect("first set applies");
    let second = driver.change_with(
        &doc,
        vec![Op::Modify { id, patch }; 2049],
        Some(group),
        Vec::new(),
    );
    doc.apply(&second).expect("second set applies");
    let generation = doc.generation();

    assert_eq!(doc.undo(), Err(ApplyError::LimitExceeded { limit: "ops" }));
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.history_state().undo_depth, 3);
}
#[test]
fn added_mutation_guard_cases() {
    a_gesture_whose_inverse_exceeds_the_operation_limit_is_rejected();
    undo_and_redo_accept_exactly_the_operation_limit();
}
