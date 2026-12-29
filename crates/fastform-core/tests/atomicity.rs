//! Atomicity: a failing set leaves state, generation, history and the index
//! untouched (`design/46 §1.5`, §1.8).

mod support;

use fastform_api::{DocView, ObjId, Op, Precondition, Rect};
use fastform_core::{ApplyError, Document};

use support::{Driver, group_object};

fn seed(doc: &mut Document, driver: &mut Driver) -> ObjId {
    let id = driver.id();
    driver
        .apply(
            doc,
            vec![Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    "B",
                    support::identity(),
                    Rect::new(0.0, 0.0, 10.0, 10.0),
                ),
            }],
        )
        .expect("seed applies");
    id
}

#[test]
fn a_failing_op_leaves_state_generation_history_and_index_untouched() {
    support::watchdog();
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let present = seed(&mut doc, &mut driver);
    let window = Rect::new(1.0, 1.0, 1.0, 1.0);
    assert_eq!(doc.query(window), vec![present]);

    let before = support::canonical(&doc);
    let generation = doc.generation();
    let lamport = doc.header().lamport;
    let frontier = doc.header().frontier.clone();
    let missing = ObjId::new(support::remote(), 999).expect("valid id");

    // The first operation is valid in the overlay, the second fails; the whole
    // set must be dropped.
    let new_id = driver.id();
    let failed = driver.change(
        &doc,
        vec![
            Op::Add {
                object: group_object(
                    new_id,
                    ObjId::ROOT,
                    "C",
                    support::identity(),
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            },
            Op::Remove { id: missing },
        ],
    );
    assert_eq!(doc.apply(&failed), Err(ApplyError::NotFound));

    assert_eq!(support::canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.header().lamport, lamport);
    assert_eq!(doc.header().frontier, frontier);
    assert_eq!(doc.query(window), vec![present]);

    // No history entry was recorded for the failed set.
    assert!(doc.undo().expect("undo runs").is_some());
    assert!(doc.undo().expect("undo runs").is_none());
    assert_eq!(doc.object_count(), 0);
}

#[test]
fn a_failed_precondition_changes_nothing_and_builds_no_inverse() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    seed(&mut doc, &mut driver);
    let before = support::canonical(&doc);
    let generation = doc.generation();
    let missing = ObjId::new(support::remote(), 999).expect("valid id");

    let new_id = driver.id();
    let failed = driver.change_with(
        &doc,
        vec![Op::Add {
            object: group_object(
                new_id,
                ObjId::ROOT,
                "C",
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        }],
        None,
        vec![Precondition::Exists { id: missing }],
    );
    assert_eq!(doc.apply(&failed), Err(ApplyError::Conflict));
    assert_eq!(support::canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
    assert_eq!(doc.object_count(), 1);
    assert!(doc.undo().expect("undo runs").is_some());
    assert!(doc.undo().expect("undo runs").is_none());
}

#[test]
fn a_stale_base_revision_is_a_conflict() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    seed(&mut doc, &mut driver);
    let before = support::canonical(&doc);
    let generation = doc.generation();

    let id = driver.id();
    let mut stale = driver.change(
        &doc,
        vec![Op::Add {
            object: group_object(
                id,
                ObjId::ROOT,
                "C",
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        }],
    );
    stale.base.rev = generation.saturating_sub(1);
    assert_eq!(doc.apply(&stale), Err(ApplyError::Conflict));
    assert_eq!(support::canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
}

#[test]
fn a_set_for_another_document_is_a_conflict() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    seed(&mut doc, &mut driver);
    let before = support::canonical(&doc);

    let id = driver.id();
    let mut foreign = driver.change(
        &doc,
        vec![Op::Add {
            object: group_object(
                id,
                ObjId::ROOT,
                "C",
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        }],
    );
    foreign.doc = fastform_api::DocumentId::new([9; 16]);
    assert_eq!(doc.apply(&foreign), Err(ApplyError::Conflict));
    assert_eq!(support::canonical(&doc), before);
}
