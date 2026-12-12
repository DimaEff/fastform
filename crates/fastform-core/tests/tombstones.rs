//! Tombstones, explicit post-order removal and undo identity
//! (`design/46 §1.3`).

mod support;

use fastform_api::{DocView, ObjId, Op, Rect};
use fastform_core::{ApplyError, Document};

use support::{Driver, group_object, key, key_for};

/// `ROOT -> P -> (C1, C2)`, added in one set.
fn tree(doc: &mut Document, driver: &mut Driver) -> (ObjId, ObjId, ObjId) {
    let parent = driver.id();
    let first = driver.id();
    let second = driver.id();
    driver
        .apply(
            doc,
            vec![
                Op::Add {
                    object: group_object(
                        parent,
                        ObjId::ROOT,
                        "B",
                        support::identity(),
                        Rect::new(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                Op::Add {
                    object: group_object(
                        first,
                        parent,
                        "C",
                        support::identity(),
                        Rect::new(0.0, 0.0, 5.0, 5.0),
                    ),
                },
                Op::Add {
                    object: group_object(
                        second,
                        parent,
                        "D",
                        support::identity(),
                        Rect::new(0.0, 0.0, 5.0, 5.0),
                    ),
                },
            ],
        )
        .expect("the tree applies");
    (parent, first, second)
}

/// Expands a host-side subtree removal into explicit post-order operations:
/// children in child order, then the object itself (`design/46 §1.3`).
fn post_order(doc: &Document, id: ObjId, ops: &mut Vec<Op>) {
    for child in doc.children(id) {
        post_order(doc, *child, ops);
    }
    ops.push(Op::Remove { id });
}

#[test]
fn remove_parent_cascades_and_undo_restores_the_same_ids() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let (parent, first, second) = tree(&mut doc, &mut driver);
    let before = support::canonical(&doc);
    let before_objects = doc.to_decoded().0.objects;

    let mut ops = Vec::new();
    post_order(&doc, parent, &mut ops);
    driver
        .apply(&mut doc, ops)
        .expect("the post-order set applies");

    assert!(doc.object(parent).is_none());
    assert!(doc.object(first).is_none());
    assert!(doc.object(second).is_none());
    assert_eq!(doc.to_decoded().0.tombstones.len(), 3);
    let mut tombstone_ids: Vec<ObjId> = doc
        .to_decoded()
        .0
        .tombstones
        .iter()
        .map(|stone| stone.id)
        .collect();
    tombstone_ids.sort_unstable();
    let mut expected = vec![parent, first, second];
    expected.sort_unstable();
    assert_eq!(tombstone_ids, expected);

    doc.undo().expect("undo runs").expect("there is a group");
    assert_eq!(support::canonical(&doc), before);
    assert_eq!(doc.to_decoded().0.objects, before_objects);
    assert_eq!(doc.to_decoded().0.tombstones, Vec::new());
    assert_eq!(doc.children(ObjId::ROOT), &[parent]);
}

#[test]
fn removing_a_parent_with_live_children_is_a_conflict() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let (parent, _, _) = tree(&mut doc, &mut driver);
    let before = support::canonical(&doc);
    let generation = doc.generation();

    assert_eq!(
        driver.apply(&mut doc, vec![Op::Remove { id: parent }]),
        Err(ApplyError::Conflict)
    );
    assert_eq!(support::canonical(&doc), before);
    assert_eq!(doc.generation(), generation);
}

#[test]
fn a_second_remove_is_not_found() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    driver
        .apply(
            &mut doc,
            vec![Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    "B",
                    support::identity(),
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("add applies");
    driver
        .apply(&mut doc, vec![Op::Remove { id }])
        .expect("remove applies");

    assert_eq!(
        driver.apply(&mut doc, vec![Op::Remove { id }]),
        Err(ApplyError::NotFound)
    );
}

#[test]
fn a_plain_add_over_a_tombstone_conflicts() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    let record = group_object(
        id,
        ObjId::ROOT,
        "B",
        support::identity(),
        Rect::new(0.0, 0.0, 1.0, 1.0),
    );
    driver
        .apply(
            &mut doc,
            vec![Op::Add {
                object: record.clone(),
            }],
        )
        .expect("add applies");
    driver
        .apply(&mut doc, vec![Op::Remove { id }])
        .expect("remove applies");

    assert_eq!(
        driver.apply(&mut doc, vec![Op::Add { object: record }]),
        Err(ApplyError::Conflict)
    );
}

#[test]
fn children_order_does_not_depend_on_insertion_order() {
    let mut forward = support::document();
    let mut backward = support::document();
    let mut driver = Driver::remote();
    let ids = [driver.id(), driver.id(), driver.id()];
    let records: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            group_object(
                *id,
                ObjId::ROOT,
                &key_for(u64::try_from(index).expect("fits")),
                support::identity(),
                Rect::new(0.0, 0.0, 1.0, 1.0),
            )
        })
        .collect();

    let mut first_driver = Driver::remote();
    first_driver
        .apply(
            &mut forward,
            records
                .iter()
                .cloned()
                .map(|object| Op::Add { object })
                .collect(),
        )
        .expect("forward adds apply");
    let mut second_driver = Driver::remote();
    second_driver
        .apply(
            &mut backward,
            records
                .iter()
                .rev()
                .cloned()
                .map(|object| Op::Add { object })
                .collect(),
        )
        .expect("backward adds apply");

    assert_eq!(
        forward.children(ObjId::ROOT),
        backward.children(ObjId::ROOT)
    );
    assert_eq!(forward.children(ObjId::ROOT).len(), 3);
}

#[test]
fn move_keeps_the_subtree_and_child_order() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let (parent, first, second) = tree(&mut doc, &mut driver);
    let other = driver.id();
    driver
        .apply(
            &mut doc,
            vec![Op::Add {
                object: group_object(
                    other,
                    ObjId::ROOT,
                    "E",
                    support::identity(),
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("the second parent applies");

    driver
        .apply(
            &mut doc,
            vec![Op::Move {
                id: parent,
                parent: other,
                pos: key("C"),
            }],
        )
        .expect("the move applies");

    assert_eq!(doc.parent(parent), Some(other));
    assert_eq!(doc.children(other), &[parent]);
    assert_eq!(doc.children(parent), &[first, second]);
    assert!(
        doc.query(Rect::new(0.0, 0.0, 100.0, 100.0))
            .contains(&first)
    );
}
