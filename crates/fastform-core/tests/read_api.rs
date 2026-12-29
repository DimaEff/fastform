//! Read API of Task 1 (`design/48 §1.3`): history state, object info, sorted
//! children, topmost hit-test and all-or-nothing selection bounds.

#![allow(
    clippy::assert_is_empty,
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

mod support;

use std::collections::BTreeMap;
use std::time::Instant;

use fastform_api::{
    ActorId, Color, DecodedDocument, GroupPayload, Handle, HandleKind, ImagePayload, Mat2x3, ObjId,
    ObjStamp, ObjectRecord, Op, OrderKey, Payload, PluginId, PluginRef, PrefixVersion, Rect,
    ResourceId, Sample, Sampling, SelectMode, Selection, SelectionTool, StrokePayload, StrokeStyle,
    ToolCtx, ToolError, UnavailablePayload, UnavailableReason, Vec2,
};
use fastform_core::tools::selection::{
    T0_SELECTION, T0_SELECTION_ID, T0SelectionSession, T0SelectionTool,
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
    support::watchdog();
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
    support::watchdog();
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
    support::watchdog();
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

/// One zero-pressure sample for selection gestures.
fn sample_at(x: f32, y: f32) -> Sample {
    Sample::new(x, y, 0.0, 0.0, 0.0, 0)
}

/// Adds one group object under `parent` and returns its id.
fn add_group_with(
    doc: &mut Document,
    driver: &mut Driver,
    parent: ObjId,
    pos: u64,
    transform: Mat2x3,
    bounds: Rect,
) -> ObjId {
    let id = driver.id();
    driver
        .apply(
            doc,
            vec![Op::Add {
                object: group_object(id, parent, &key_for(pos), transform, bounds),
            }],
        )
        .expect("group add applies");
    id
}

/// A document with root-level group objects at the given bounds.
fn groups_at(bounds: &[Rect]) -> (Document, Vec<ObjId>) {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let mut ids = Vec::with_capacity(bounds.len());
    for (index, rect) in bounds.iter().enumerate() {
        let pos = u64::try_from(index).expect("fixture index fits u64");
        ids.push(add_group_with(
            &mut doc,
            &mut driver,
            ObjId::ROOT,
            pos,
            Mat2x3::IDENTITY,
            *rect,
        ));
    }
    (doc, ids)
}

/// A document with `count` root-level unit groups at the origin.
fn many_groups(count: u64) -> (Document, Vec<ObjId>) {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let mut ops = Vec::new();
    let mut ids = Vec::with_capacity(usize::try_from(count).expect("count fits usize"));
    for index in 0..count {
        let id = driver.id();
        ops.push(Op::Add {
            object: group_object(
                id,
                ObjId::ROOT,
                &key_for(index),
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        });
        ids.push(id);
    }
    driver.apply(&mut doc, ops).expect("groups add");
    (doc, ids)
}

/// Asserts the empty selection result.
fn assert_empty_selection(selection: &Selection) {
    assert!(selection.objects.is_empty());
    assert_eq!(selection.bounds, Rect::new(0.0, 0.0, 0.0, 0.0));
    assert!(selection.handles.is_empty());
    assert_eq!(selection.transform, Mat2x3::IDENTITY);
}

/// Asserts the OBB result and eight handles of one identity-placed object.
fn assert_single_obb(selection: &Selection, id: ObjId, bounds: Rect) {
    assert_eq!(selection.objects, vec![id]);
    assert_eq!(selection.bounds, bounds);
    assert_eq!(selection.transform, Mat2x3::IDENTITY);
    let Rect { x, y, w, h } = bounds;
    let expected = vec![
        Handle {
            kind: HandleKind::N,
            position: Vec2::new(x + w * 0.5, y),
        },
        Handle {
            kind: HandleKind::NE,
            position: Vec2::new(x + w, y),
        },
        Handle {
            kind: HandleKind::E,
            position: Vec2::new(x + w, y + h * 0.5),
        },
        Handle {
            kind: HandleKind::SE,
            position: Vec2::new(x + w, y + h),
        },
        Handle {
            kind: HandleKind::S,
            position: Vec2::new(x + w * 0.5, y + h),
        },
        Handle {
            kind: HandleKind::SW,
            position: Vec2::new(x, y + h),
        },
        Handle {
            kind: HandleKind::W,
            position: Vec2::new(x, y + h * 0.5),
        },
        Handle {
            kind: HandleKind::NW,
            position: Vec2::new(x, y),
        },
    ];
    assert_eq!(selection.handles, expected);
}

/// Asserts the four AABB corner handles of a multi selection.
fn assert_multi_handles(selection: &Selection, bounds: Rect) {
    assert_eq!(selection.bounds, bounds);
    assert_eq!(selection.transform, Mat2x3::IDENTITY);
    let Rect { x, y, w, h } = bounds;
    let expected = vec![
        Handle {
            kind: HandleKind::NE,
            position: Vec2::new(x + w, y),
        },
        Handle {
            kind: HandleKind::SE,
            position: Vec2::new(x + w, y + h),
        },
        Handle {
            kind: HandleKind::SW,
            position: Vec2::new(x, y + h),
        },
        Handle {
            kind: HandleKind::NW,
            position: Vec2::new(x, y),
        },
    ];
    assert_eq!(selection.handles, expected);
}

fn selection_begin_requires_finite_non_negative_inputs() {
    let doc = support::document();
    for mode in [SelectMode::Tap, SelectMode::Marquee, SelectMode::Lasso] {
        let started = T0SelectionTool::begin_session(&doc, mode, 0.0, sample_at(1.0, 2.0))
            .expect("zero tolerance and finite sample are accepted");
        assert!(started.preview_ids().is_empty());
        assert_empty_selection(&started.finish().expect("empty session finishes"));

        let invalid = [
            (f32::NAN, 0.0, 0.0),
            (f32::INFINITY, 0.0, 0.0),
            (f32::NEG_INFINITY, 0.0, 0.0),
            (-1.0, 0.0, 0.0),
            (0.0, f32::NAN, 0.0),
            (0.0, f32::INFINITY, 0.0),
            (0.0, f32::NEG_INFINITY, 0.0),
            (0.0, 0.0, f32::NAN),
            (0.0, 0.0, f32::INFINITY),
            (0.0, 0.0, f32::NEG_INFINITY),
        ];
        for (tolerance, x, y) in invalid {
            assert_eq!(
                T0SelectionTool::begin_session(&doc, mode, tolerance, sample_at(x, y)).err(),
                Some(ToolError::InvalidArgument),
                "mode {mode:?}, tolerance {tolerance}, point ({x}, {y})"
            );
        }
    }
}

fn selection_marquee_preview_caps_the_path_and_reports_counts() {
    let doc = support::document();
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(-1.0, -1.0))
            .expect("session begins");
    let initial = session.update_samples(&[]);
    assert_eq!(initial.path, Some(vec![sample_at(-1.0, -1.0)]));
    assert_eq!(initial.count, 0);
    assert!(initial.valid);

    let batch: Vec<Sample> = (0..600)
        .map(|index| sample_at(f32::from(u16::try_from(index).expect("fits u16")), 0.0))
        .collect();
    let preview = session.update_samples(&batch);
    let path = preview.path.expect("marquee previews its path");
    assert_eq!(path.len(), 512);
    assert_eq!(path[0], sample_at(-1.0, -1.0));
    assert_eq!(path[1], sample_at(0.0, 0.0));
    assert_eq!(path[511], sample_at(510.0, 0.0));
    assert_eq!(preview.count, 0);
    assert!(preview.valid);
    assert!(session.preview_ids().is_empty());
    assert_empty_selection(&session.finish().expect("finishes"));

    let (doc, ids) = groups_at(&[Rect::new(0.0, 0.0, 1.0, 1.0)]);
    let mut tap = T0SelectionTool::begin_session(&doc, SelectMode::Tap, 0.0, sample_at(0.5, 0.5))
        .expect("tap begins");
    let tap_preview = tap.update_samples(&[sample_at(10.0, 10.0)]);
    assert_eq!(tap_preview.path, None);
    assert_eq!(tap_preview.count, 1);
    assert!(tap_preview.valid);
    assert_eq!(tap.preview_ids().to_vec(), ids);
    assert_single_obb(
        &tap.finish().expect("tap finishes"),
        ids[0],
        Rect::new(0.0, 0.0, 1.0, 1.0),
    );
}

fn selection_tap_checks_the_expanded_edges_inclusively() {
    let bounds = Rect::new(10.0, 20.0, 4.0, 6.0);
    let (doc, ids) = groups_at(&[bounds]);
    let id = ids[0];
    let hits = [
        (8.0, 23.0),
        (16.0, 23.0),
        (12.0, 18.0),
        (12.0, 28.0),
        (12.0, 23.0),
        (8.0, 18.0),
        (16.0, 28.0),
    ];
    for (x, y) in hits {
        let mut session =
            T0SelectionTool::begin_session(&doc, SelectMode::Tap, 2.0, sample_at(x, y))
                .expect("tap begins");
        assert_eq!(
            session.preview_ids().to_vec(),
            vec![id],
            "hit at ({x}, {y})"
        );
        let preview = session.update_samples(&[]);
        assert_eq!(preview.count, 1);
        assert!(preview.valid);
        assert_single_obb(&session.finish().expect("tap finishes"), id, bounds);
    }

    let misses = [
        (6.0, 23.0),
        (17.0, 23.0),
        (12.0, 16.0),
        (12.0, 29.0),
        (0.0, 0.0),
    ];
    for (x, y) in misses {
        let session = T0SelectionTool::begin_session(&doc, SelectMode::Tap, 2.0, sample_at(x, y))
            .expect("tap begins");
        assert!(session.preview_ids().is_empty(), "miss at ({x}, {y})");
        assert_empty_selection(&session.finish().expect("tap finishes"));
    }
}

fn selection_tap_uses_the_last_drawn_object_across_nesting() {
    let mut doc = support::document();
    let mut driver = Driver::remote();
    let parent = add_group_with(
        &mut doc,
        &mut driver,
        ObjId::ROOT,
        0,
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 20.0, 20.0),
    );
    let nested = add_group_with(
        &mut doc,
        &mut driver,
        parent,
        0,
        Mat2x3::IDENTITY,
        Rect::new(1.0, 1.0, 3.0, 3.0),
    );
    let top = add_group_with(
        &mut doc,
        &mut driver,
        ObjId::ROOT,
        1,
        Mat2x3::IDENTITY,
        Rect::new(5.0, 5.0, 5.0, 5.0),
    );

    let cases = [
        (2.0, 2.0, Some((nested, Rect::new(1.0, 1.0, 3.0, 3.0)))),
        (6.0, 6.0, Some((top, Rect::new(5.0, 5.0, 5.0, 5.0)))),
        (15.0, 15.0, Some((parent, Rect::new(0.0, 0.0, 20.0, 20.0)))),
        (100.0, 100.0, None),
    ];
    for (x, y, expected) in cases {
        let session = T0SelectionTool::begin_session(&doc, SelectMode::Tap, 0.0, sample_at(x, y))
            .expect("tap begins");
        match expected {
            Some((id, bounds)) => {
                assert_eq!(
                    session.preview_ids().to_vec(),
                    vec![id],
                    "tap at ({x}, {y})"
                );
                assert_single_obb(&session.finish().expect("finishes"), id, bounds);
            }
            None => assert_empty_selection(&session.finish().expect("finishes")),
        }
    }
}

fn selection_single_marquee_returns_obb_handles() {
    let bounds = Rect::new(10.0, 20.0, 4.0, 6.0);
    let (doc, ids) = groups_at(&[bounds]);
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(0.0, 0.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(100.0, 100.0)]);
    assert_eq!(preview.count, 1);
    assert_eq!(preview.path.as_ref().map(Vec::len), Some(2));
    assert!(preview.valid);
    assert_eq!(session.preview_ids().to_vec(), ids);
    let result = session.selection_result().expect("selection computes");
    assert_single_obb(&result, ids[0], bounds);
    assert_single_obb(&session.finish().expect("finishes"), ids[0], bounds);
}

fn selection_marquee_intersects_the_rect_inclusively() {
    let (doc, ids) = groups_at(&[
        Rect::new(10.0, 22.0, 2.0, 2.0), // in
        Rect::new(12.0, 18.0, 2.0, 3.0), // in_top
        Rect::new(21.0, 22.0, 2.0, 2.0), // out_right
        Rect::new(5.0, 22.0, 3.0, 2.0),  // out_left
        Rect::new(12.0, 31.0, 2.0, 2.0), // out_below
        Rect::new(12.0, 15.0, 2.0, 2.0), // out_above
        Rect::new(50.0, 22.0, 2.0, 2.0), // far_right_product
        Rect::new(12.0, 50.0, 2.0, 2.0), // far_below_product
        Rect::new(18.0, 22.0, 1.0, 1.0), // inside_wide
    ]);
    let expected_ids = vec![ids[0], ids[1], ids[8]];
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(10.0, 20.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(20.0, 30.0)]);
    assert_eq!(preview.count, 3);
    assert!(preview.valid);
    assert_eq!(session.preview_ids(), expected_ids.as_slice());
    let selection = session.finish().expect("finishes");
    assert_eq!(selection.objects, expected_ids);
    assert_multi_handles(&selection, Rect::new(10.0, 18.0, 9.0, 6.0));

    // Degenerate marquee paths have no area and select nothing.
    for endpoint in [(10.0, 24.0), (14.0, 20.0)] {
        let mut session =
            T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(10.0, 20.0))
                .expect("session begins");
        let preview = session.update_samples(&[sample_at(endpoint.0, endpoint.1)]);
        assert_eq!(preview.count, 0, "degenerate endpoint {endpoint:?}");
        assert!(session.preview_ids().is_empty());
        assert_empty_selection(&session.finish().expect("finishes"));
    }
}

fn selection_marquee_union_bounds_and_handles_cover_every_object() {
    let (doc, ids) = groups_at(&[
        Rect::new(10.0, 20.0, 5.0, 6.0),
        Rect::new(30.0, 40.0, 2.0, 3.0),
    ]);
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(0.0, 0.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(100.0, 100.0)]);
    assert_eq!(preview.count, 2);
    assert_eq!(session.preview_ids().to_vec(), ids);
    let before = session.selection_result().expect("selection computes");
    assert_eq!(before.objects, ids);
    assert_multi_handles(&before, Rect::new(10.0, 20.0, 22.0, 23.0));
    let after = session.finish().expect("finishes");
    assert_eq!(before, after);
}

fn selection_lasso_uses_object_aabb_centres() {
    let (doc, ids) = groups_at(&[
        Rect::new(10.0, 20.0, 8.0, 4.0), // centre (14, 22), inside
        Rect::new(13.0, 21.0, 1.0, 1.0), // centre (13.5, 21.5), inside
        Rect::new(31.0, 21.0, 2.0, 2.0), // centre (32, 22), outside
    ]);
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Lasso, 0.0, sample_at(12.0, 20.5))
            .expect("session begins");
    let two_points = session.update_samples(&[sample_at(16.0, 20.5)]);
    assert_eq!(two_points.count, 0, "a two-point path is not a polygon");
    assert!(session.preview_ids().is_empty());

    let preview = session.update_samples(&[sample_at(16.0, 23.5), sample_at(12.0, 23.5)]);
    assert_eq!(preview.count, 2);
    assert!(preview.valid);
    assert_eq!(session.preview_ids(), &ids[..2]);
    let selection = session.finish().expect("finishes");
    assert_eq!(selection.objects, ids[..2].to_vec());
    assert_multi_handles(&selection, Rect::new(10.0, 20.0, 8.0, 4.0));
}

fn selection_lasso_ray_casting_classifies_points_inside_triangle() {
    let points = [
        (5.0, 2.0),
        (3.0, 4.0),
        (6.0, 5.0),
        (2.0, 1.0),
        (8.0, 8.0),
        (0.0, 2.0),
        (5.0, 11.0),
        (5.0, -1.0),
        (9.0, 1.0),
        (7.5, 5.0),
        (-1.0, 0.0),
        (5.0, 5.0),
        (2.0, 8.0),
        (1.0, 3.0),
        (0.5, 0.5),
        (8.5, 1.0),
        (4.0, 6.0),
    ];
    let rects: Vec<Rect> = points
        .iter()
        .map(|(x, y)| Rect::new(*x, *y, 0.0, 0.0))
        .collect();
    let (doc, ids) = groups_at(&rects);
    let inside_indices = [0_usize, 1, 2, 3, 8, 11, 14, 15, 16];
    let expected: Vec<ObjId> = inside_indices.iter().map(|index| ids[*index]).collect();

    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Lasso, 0.0, sample_at(0.0, 0.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(10.0, 0.0), sample_at(5.0, 10.0)]);
    assert_eq!(preview.count, 9);
    assert_eq!(session.preview_ids(), expected.as_slice());
    let selection = session.finish().expect("finishes");
    assert_eq!(selection.objects, expected);
    assert_multi_handles(&selection, Rect::new(0.5, 0.5, 8.5, 5.5));
}

fn selection_accepts_256_ids_and_rejects_257() {
    let (doc, ids) = many_groups(256);
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(0.0, 0.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(2.0, 2.0)]);
    assert_eq!(preview.count, 256);
    assert_eq!(session.preview_ids().to_vec(), ids);
    let selection = session.finish().expect("256 ids fit the result");
    assert_eq!(selection.objects, ids);
    assert_multi_handles(&selection, Rect::new(0.0, 0.0, 1.0, 1.0));

    let (doc, ids) = many_groups(257);
    let mut session =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(0.0, 0.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(2.0, 2.0)]);
    assert_eq!(preview.count, 257);
    assert_eq!(session.preview_ids().to_vec(), ids);
    assert_eq!(
        session.selection_result().err(),
        Some(ToolError::LimitExceeded)
    );
    assert_eq!(session.finish().err(), Some(ToolError::LimitExceeded));
}

fn selection_abort_and_cancel_invalidate_the_session() {
    let bounds = Rect::new(0.0, 0.0, 1.0, 1.0);
    let (doc, ids) = groups_at(&[bounds]);
    let id = ids[0];

    let mut session: T0SelectionSession =
        T0SelectionTool::begin_session(&doc, SelectMode::Marquee, 0.0, sample_at(0.0, 0.0))
            .expect("session begins");
    let preview = session.update_samples(&[sample_at(10.0, 10.0)]);
    assert_eq!(preview.count, 1);
    assert_eq!(preview.path.as_ref().map(Vec::len), Some(2));
    assert_eq!(session.preview_ids().to_vec(), vec![id]);
    session.abort();
    assert!(session.preview_ids().is_empty());
    assert_eq!(
        session.selection_result().err(),
        Some(ToolError::InvalidArgument)
    );
    let cancelled = session.update_samples(&[sample_at(20.0, 20.0)]);
    assert_eq!(cancelled.path, None);
    assert_eq!(cancelled.count, 0);
    assert!(!cancelled.valid);
    assert_eq!(session.finish().err(), Some(ToolError::InvalidArgument));

    let tool = T0_SELECTION;
    assert_eq!(tool.id(), T0_SELECTION_ID);
    assert_eq!(tool.id().as_str(), "com.fastform.selection");
    let ctx = ToolCtx {
        doc: &doc,
        mode: SelectMode::Marquee,
        tolerance: 0.0,
    };
    let invalid = ToolCtx {
        doc: &doc,
        mode: SelectMode::Tap,
        tolerance: f32::NAN,
    };
    assert_eq!(
        tool.begin(&invalid, sample_at(0.0, 0.0)).err(),
        Some(ToolError::InvalidArgument)
    );
    let mut good = tool.begin(&ctx, sample_at(0.0, 0.0)).expect("trait begin");
    let preview = good.update(&[sample_at(10.0, 10.0)]);
    assert_eq!(preview.count, 1);
    assert_eq!(preview.path.as_ref().map(Vec::len), Some(2));
    let committed = good.commit().expect("trait commit");
    assert_single_obb(&committed, id, bounds);

    let mut session = tool.begin(&ctx, sample_at(0.0, 0.0)).expect("trait begin");
    let preview = session.update(&[sample_at(10.0, 10.0)]);
    assert_eq!(preview.count, 1);
    assert!(preview.valid);
    session.cancel();
    let cancelled = session.update(&[sample_at(20.0, 20.0)]);
    assert_eq!(cancelled.path, None);
    assert_eq!(cancelled.count, 0);
    assert!(!cancelled.valid);
    assert_eq!(session.commit().err(), Some(ToolError::InvalidArgument));
}
#[test]
fn added_mutation_guard_cases() {
    selection_abort_and_cancel_invalidate_the_session();
    selection_accepts_256_ids_and_rejects_257();
    selection_begin_requires_finite_non_negative_inputs();
    selection_lasso_ray_casting_classifies_points_inside_triangle();
    selection_lasso_uses_object_aabb_centres();
    selection_marquee_intersects_the_rect_inclusively();
    selection_marquee_preview_caps_the_path_and_reports_counts();
    selection_marquee_union_bounds_and_handles_cover_every_object();
    selection_single_marquee_returns_obb_handles();
    selection_tap_checks_the_expanded_edges_inclusively();
    selection_tap_uses_the_last_drawn_object_across_nesting();
}
