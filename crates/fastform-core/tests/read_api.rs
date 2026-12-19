//! Read API of Task 1 (`design/48 §1.3`): history state, object info, sorted
//! children, topmost hit-test and all-or-nothing selection bounds.

#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

mod support;

use std::collections::BTreeMap;
use std::time::Instant;

use fastform_api::{
    ActorId, Color, DecodedDocument, GroupPayload, ImagePayload, Mat2x3, ObjId, ObjStamp,
    ObjectRecord, OrderKey, Payload, PluginId, PluginRef, PrefixVersion, Rect, ResourceId,
    Sampling, StrokePayload, StrokeStyle, UnavailablePayload, UnavailableReason, Vec2,
};
use fastform_core::{ApplyError, Document, ObjectKind, object_flags};

use support::{Driver, group_object, key_for};

/// One fixture key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group payload.
fn group_payload() -> Payload {
    Payload::Group(GroupPayload {
        unknown: Vec::new(),
    })
}

/// A stroke payload with a known brush version.
fn stroke_payload(id: &str, version: (u16, u16, u16)) -> Payload {
    Payload::Stroke(StrokePayload {
        brush: PluginRef {
            id: PluginId::new(id).expect("valid plugin id"),
            version: PrefixVersion::new(version.0, version.1, version.2),
        },
        seed: 11,
        samples: Vec::new(),
        style: StrokeStyle {
            size: 2.0,
            color: Color(0x1122_3344),
            opacity: 1.0,
            extra: Vec::new(),
        },
        unknown: Vec::new(),
    })
}

/// An image payload with a known natural size.
fn image_payload(resource: [u8; 32], natural: [u32; 2]) -> Payload {
    Payload::Image(ImagePayload {
        resource: ResourceId::new(resource),
        natural,
        sampling: Sampling::Linear,
        unknown: Vec::new(),
    })
}

/// A record at `pos` with the given placement and payload.
fn record(
    id: ObjId,
    parent: ObjId,
    pos: &str,
    transform: Mat2x3,
    bounds: Rect,
    payload: Payload,
) -> ObjectRecord {
    ObjectRecord {
        id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 1,
            actor: id.actor(),
        },
        transform,
        bounds,
        payload,
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// Adds two root-level siblings through one remote change set.
fn two_siblings(pos_first: &str, pos_second: &str) -> (Document, ObjId, ObjId) {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let first = driver.id();
    let second = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                fastform_api::Op::Add {
                    object: record(
                        first,
                        ObjId::ROOT,
                        pos_first,
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 0.0, 100.0, 100.0),
                        image_payload([3; 32], [100, 100]),
                    ),
                },
                fastform_api::Op::Add {
                    object: record(
                        second,
                        ObjId::ROOT,
                        pos_second,
                        Mat2x3::IDENTITY,
                        Rect::new(10.0, 10.0, 50.0, 50.0),
                        stroke_payload("com.fastform.brush.pencil", (1, 0, 0)),
                    ),
                },
            ],
        )
        .expect("the adds apply");
    (doc, first, second)
}

#[test]
fn history_is_empty_after_reopen() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    driver
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    "B",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("the add applies");
    assert!(doc.history_state().can_undo);

    let (decoded, resources) = doc.to_decoded();
    let mut reopened = Document::from_decoded(decoded, resources).expect("reopen succeeds");
    let state = reopened.history_state();
    assert!(!state.can_undo);
    assert!(!state.can_redo);
    assert_eq!(state.undo_depth, 0);
    assert_eq!(state.redo_depth, 0);
    assert!(reopened.undo().expect("undo runs").is_none());
}

#[test]
fn history_depth_after_group_and_arrange() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let first = driver.id();
    let second = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                fastform_api::Op::Add {
                    object: group_object(
                        first,
                        ObjId::ROOT,
                        "B",
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                fastform_api::Op::Add {
                    object: group_object(
                        second,
                        ObjId::ROOT,
                        "C",
                        Mat2x3::IDENTITY,
                        Rect::new(20.0, 0.0, 10.0, 10.0),
                    ),
                },
            ],
        )
        .expect("the children apply");
    assert_eq!(doc.history_state().undo_depth, 1);

    // Group: add the group and move both children into it as one change set.
    let group = driver.id();
    let group_set = driver.change(
        &doc,
        vec![
            fastform_api::Op::Add {
                object: group_object(
                    group,
                    ObjId::ROOT,
                    "A",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 40.0, 10.0),
                ),
            },
            fastform_api::Op::Move {
                id: first,
                parent: group,
                pos: key("A"),
            },
            fastform_api::Op::Move {
                id: second,
                parent: group,
                pos: key("B"),
            },
        ],
    );
    doc.apply(&group_set).expect("the group applies");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 2);
    assert!(!state.can_redo);
    assert_eq!(doc.children(group), &[first, second]);

    // Arrange: one change set reorders the children inside the group.
    let arrange_set = driver.change(
        &doc,
        vec![
            fastform_api::Op::Move {
                id: first,
                parent: group,
                pos: key("C"),
            },
            fastform_api::Op::Move {
                id: second,
                parent: group,
                pos: key("B"),
            },
        ],
    );
    doc.apply(&arrange_set).expect("the arrange applies");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 3);
    assert_eq!(state.redo_depth, 0);

    doc.undo().expect("undo runs").expect("one entry");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 2);
    assert_eq!(state.redo_depth, 1);
    assert!(state.can_redo);

    doc.undo().expect("undo runs").expect("one entry");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 1);
    assert_eq!(state.redo_depth, 2);
    assert!(doc.object_info(group).is_none(), "the group was undone");
    assert_eq!(doc.children(ObjId::ROOT), &[first, second]);

    // Redo pops one entry without clearing the rest of the redo stack.
    doc.redo().expect("redo runs").expect("one entry");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 2);
    assert_eq!(state.redo_depth, 1);
    assert!(state.can_redo);

    // A new edit invalidates the remaining redo entries.
    let extra = driver.id();
    driver
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    extra,
                    ObjId::ROOT,
                    "D",
                    Mat2x3::IDENTITY,
                    Rect::new(50.0, 0.0, 10.0, 10.0),
                ),
            }],
        )
        .expect("the new edit applies");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 3);
    assert_eq!(state.redo_depth, 0);
    assert!(!state.can_redo);
}

#[test]
fn object_info_reports_kind_flags_and_versions() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let stroke = driver.id();
    let image = driver.id();
    let group = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                fastform_api::Op::Add {
                    object: record(
                        stroke,
                        ObjId::ROOT,
                        "A",
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 0.0, 10.0, 20.0),
                        stroke_payload("com.fastform.brush.pencil", (1, 2, 3)),
                    ),
                },
                fastform_api::Op::Add {
                    object: record(
                        image,
                        ObjId::ROOT,
                        "B",
                        Mat2x3::IDENTITY,
                        Rect::new(30.0, 0.0, 100.0, 50.0),
                        image_payload([9; 32], [640, 480]),
                    ),
                },
                fastform_api::Op::Add {
                    object: group_object(
                        group,
                        ObjId::ROOT,
                        "C",
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 100.0, 200.0, 200.0),
                    ),
                },
            ],
        )
        .expect("the adds apply");

    let stroke_info = doc.object_info(stroke).expect("stroke exists");
    assert_eq!(stroke_info.kind, ObjectKind::Stroke);
    assert_eq!(
        stroke_info.flags & (object_flags::CAN_EDIT | object_flags::CAN_RESIZE),
        object_flags::CAN_EDIT | object_flags::CAN_RESIZE
    );
    assert_eq!(stroke_info.flags & object_flags::CAN_BIND, 0);
    assert_ne!(stroke_info.flags & object_flags::AVAILABLE, 0);
    assert_eq!(stroke_info.brush_id, "com.fastform.brush.pencil");
    assert_eq!(stroke_info.brush_version, PrefixVersion::new(1, 2, 3));
    assert_eq!(stroke_info.bounds_parent, Rect::new(0.0, 0.0, 10.0, 20.0));
    assert_eq!(stroke_info.bounds_world, Rect::new(0.0, 0.0, 10.0, 20.0));

    let image_info = doc.object_info(image).expect("image exists");
    assert_eq!(image_info.kind, ObjectKind::Image);
    assert_eq!(
        image_info.flags & (object_flags::CAN_EDIT | object_flags::CAN_RESIZE),
        object_flags::CAN_EDIT | object_flags::CAN_RESIZE
    );
    assert_eq!(image_info.flags & object_flags::CAN_BIND, 0);
    assert_eq!(image_info.natural_wh, [640, 480]);
    assert_eq!(image_info.resource_id, Some(ResourceId::new([9; 32])));
    assert_eq!(image_info.poster_id, None);

    let group_info = doc.object_info(group).expect("group exists");
    assert_eq!(group_info.kind, ObjectKind::Group);
    assert_eq!(
        group_info.flags & (object_flags::CAN_EDIT | object_flags::CAN_RESIZE),
        object_flags::CAN_EDIT | object_flags::CAN_RESIZE
    );
    assert_eq!(group_info.flags & object_flags::CAN_BIND, 0);

    assert!(doc.object_info(driver.id()).is_none());
}

#[test]
fn object_info_composes_world_bounds_from_the_parent_chain() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let parent = driver.id();
    let child = driver.id();
    let parent_transform = Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]);
    let child_transform = Mat2x3::new([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]);
    driver
        .apply(
            &mut doc,
            vec![
                fastform_api::Op::Add {
                    object: record(
                        parent,
                        ObjId::ROOT,
                        "A",
                        parent_transform,
                        Rect::new(0.0, 0.0, 200.0, 200.0),
                        group_payload(),
                    ),
                },
                fastform_api::Op::Add {
                    object: record(
                        child,
                        parent,
                        "B",
                        child_transform,
                        Rect::new(0.0, 0.0, 10.0, 20.0),
                        image_payload([4; 32], [10, 20]),
                    ),
                },
            ],
        )
        .expect("the tree applies");

    let info = doc.object_info(child).expect("child exists");
    assert_eq!(info.parent, parent);
    assert_eq!(info.bounds_parent, Rect::new(0.0, 0.0, 10.0, 20.0));
    // The stored bounds are in parent space; the parent's transform moves
    // them to world space, while the child's own transform is reported
    // separately for the host to use on its geometry.
    assert_eq!(info.bounds_world, Rect::new(100.0, 50.0, 10.0, 20.0));
    assert_eq!(info.transform_parent, child_transform);
}

#[test]
fn children_are_sorted_by_pos_actor_counter() {
    let actor2 = support::remote();
    let actor3 = ActorId::new(3).expect("3 is a valid actor");
    let mut header = support::header();
    header.actors.push(support::actor_record_with(actor3, 100));
    let mut doc = Document::new(header, support::local(), 1, 2).expect("fixture header is valid");
    let mut second_actor = Driver::new(actor2, 2);
    let mut third_actor = Driver::new(actor3, 2);

    let b_third = ObjId::new(actor3, 2).expect("valid");
    let b_second = ObjId::new(actor2, 2).expect("valid");
    let a_third = ObjId::new(actor3, 3).expect("valid");
    let a_second = ObjId::new(actor2, 3).expect("valid");

    // Insert in an order unrelated to the sorted result.
    third_actor
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    b_third,
                    ObjId::ROOT,
                    "B",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("b_third applies");
    second_actor
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    b_second,
                    ObjId::ROOT,
                    "B",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("b_second applies");
    second_actor
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    a_second,
                    ObjId::ROOT,
                    "A",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("a_second applies");
    third_actor
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    a_third,
                    ObjId::ROOT,
                    "A",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                ),
            }],
        )
        .expect("a_third applies");

    assert_eq!(
        doc.children(ObjId::ROOT),
        &[a_second, a_third, b_second, b_third]
    );
    assert_eq!(doc.children(a_second), Vec::<ObjId>::new());
}

#[test]
fn hit_test_returns_topmost_first() {
    let (mut doc, image, stroke) = two_siblings("A", "B");
    let hits = doc.hit_test(Vec2::new(20.0, 20.0), 8.0);
    assert_eq!(hits.first().copied(), Some(stroke));
    assert!(hits.contains(&image));

    // Reversing the sibling order makes the image topmost instead.
    let (mut doc, image, stroke) = two_siblings("B", "A");
    let hits = doc.hit_test(Vec2::new(20.0, 20.0), 8.0);
    assert_eq!(hits.first().copied(), Some(image));
    assert!(hits.contains(&stroke));

    // A child is drawn after its parent, so it is above the parent.
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let parent = driver.id();
    let child = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                fastform_api::Op::Add {
                    object: group_object(
                        parent,
                        ObjId::ROOT,
                        "A",
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 0.0, 100.0, 100.0),
                    ),
                },
                fastform_api::Op::Add {
                    object: record(
                        child,
                        parent,
                        "A",
                        Mat2x3::IDENTITY,
                        Rect::new(10.0, 10.0, 20.0, 20.0),
                        image_payload([1; 32], [20, 20]),
                    ),
                },
            ],
        )
        .expect("the tree applies");
    let hits = doc.hit_test(Vec2::new(15.0, 15.0), 8.0);
    assert_eq!(hits.first().copied(), Some(child));
    assert!(hits.contains(&parent));
}

#[test]
fn hit_test_tolerance_is_eight_points() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    driver
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: group_object(
                    id,
                    ObjId::ROOT,
                    "A",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 10.0, 10.0),
                ),
            }],
        )
        .expect("the add applies");

    assert_eq!(doc.hit_test(Vec2::new(5.0, 17.9), 8.0), vec![id]);
    assert_eq!(doc.hit_test(Vec2::new(5.0, 18.1), 8.0), Vec::<ObjId>::new());
    assert_eq!(doc.hit_test(Vec2::new(-8.0, 5.0), 8.0), vec![id]);
    assert_eq!(doc.hit_test(Vec2::new(-8.1, 5.0), 8.0), Vec::<ObjId>::new());
}

#[test]
fn selection_bounds_is_all_or_nothing() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let parent = driver.id();
    let child = driver.id();
    let sibling = driver.id();
    driver
        .apply(
            &mut doc,
            vec![
                fastform_api::Op::Add {
                    object: group_object(
                        parent,
                        ObjId::ROOT,
                        "A",
                        Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 100.0]),
                        Rect::new(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                fastform_api::Op::Add {
                    object: group_object(
                        child,
                        parent,
                        "A",
                        Mat2x3::IDENTITY,
                        Rect::new(0.0, 0.0, 10.0, 10.0),
                    ),
                },
                fastform_api::Op::Add {
                    object: group_object(
                        sibling,
                        ObjId::ROOT,
                        "B",
                        Mat2x3::IDENTITY,
                        Rect::new(-5.0, -5.0, 5.0, 5.0),
                    ),
                },
            ],
        )
        .expect("the tree applies");

    let bounds = doc
        .selection_bounds(&[child, sibling])
        .expect("both ids are live");
    assert_eq!(bounds, Rect::new(-5.0, -5.0, 115.0, 115.0));
    assert_eq!(
        doc.selection_bounds(&[]).expect("empty selection"),
        Rect::new(0.0, 0.0, 0.0, 0.0)
    );

    let missing = ObjId::new(support::remote(), 999).expect("valid id");
    assert_eq!(
        doc.selection_bounds(&[child, missing]),
        Err(ApplyError::NotFound)
    );
    assert_eq!(
        doc.selection_bounds(&[missing, child]),
        Err(ApplyError::NotFound)
    );
}

#[test]
fn hit_test_p95_under_one_ms_at_10k() {
    let actor = support::remote();
    let header = support::header();
    let mut objects = Vec::with_capacity(10_000);
    for index in 0..10_000_u64 {
        let id = ObjId::new(actor, index + 2).expect("valid id");
        let column = f32::from(u16::try_from(index % 100).expect("fits u16"));
        let row = f32::from(u16::try_from(index / 100).expect("fits u16"));
        objects.push(record(
            id,
            ObjId::ROOT,
            &key_for(index),
            Mat2x3::IDENTITY,
            Rect::new(column * 20.0, row * 20.0, 10.0, 10.0),
            group_payload(),
        ));
    }
    let decoded = DecodedDocument {
        header,
        objects,
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    let mut doc = Document::from_decoded(decoded, Vec::new()).expect("10k fixture decodes");
    let target = ObjId::new(actor, 5002).expect("valid target");
    let point = Vec2::new(
        f32::from(u16::try_from(5000_u64 % 100).expect("fits u16")) * 20.0 + 5.0,
        f32::from(u16::try_from(5000_u64 / 100).expect("fits u16")) * 20.0 + 5.0,
    );
    assert_eq!(doc.hit_test(point, 8.0), vec![target]);

    let mut samples = Vec::with_capacity(100);
    for _ in 0..100 {
        let start = Instant::now();
        let hits = doc.hit_test(point, 8.0);
        samples.push(start.elapsed());
        assert_eq!(hits, vec![target]);
    }
    samples.sort_unstable();
    let p95 = samples[95];
    assert!(
        p95 <= std::time::Duration::from_millis(1),
        "hit-test p95 was {p95:?}"
    );
}

/// Keeps unused fixture helpers referenced when the test set evolves.
#[test]
fn unavailable_info_reports_the_reason() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let id = driver.id();
    driver
        .apply(
            &mut doc,
            vec![fastform_api::Op::Add {
                object: record(
                    id,
                    ObjId::ROOT,
                    "A",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                    Payload::Unavailable(UnavailablePayload {
                        original_type: String::from("com.example.unknown"),
                        original_bytes: Vec::new(),
                        reason: UnavailableReason::ProviderMissing,
                        unknown: Vec::new(),
                    }),
                ),
            }],
        )
        .expect("the add applies");
    let info = doc.object_info(id).expect("exists");
    assert_eq!(info.kind, ObjectKind::Unavailable);
    assert_eq!(info.flags, 0);
    assert_eq!(info.original_type, "com.example.unknown");
    assert_eq!(info.unavailable_reason, 1);
}
