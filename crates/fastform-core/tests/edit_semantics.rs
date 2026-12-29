//! Semantic edit builders of Task 2 (`design/48 §1.4`): selection
//! normalization, semantic transforms, delete cascade, group/ungroup and
//! reorder.

#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]

mod support;

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocView, DocumentHeader, DocumentId, GroupPayload,
    ImagePayload, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Payload, Rect, ResourceId,
    Sampling, Vec2,
};
use fastform_core::{ApplyError, Arrange, Document, Transform, TransformKind};
use fastform_math::{cos, sin};

const DOCUMENT_ID: [u8; 16] = [11; 16];

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// An object id for actor 1.
fn id(counter: u64) -> ObjId {
    ObjId::new(actor(), counter).expect("valid object id")
}

/// Parses a base-62 fixture key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group payload.
fn group_payload() -> Payload {
    Payload::Group(GroupPayload {
        unknown: Vec::new(),
    })
}

/// A group record at `pos` with the supplied placement and bounds.
fn record(
    object_id: ObjId,
    parent: ObjId,
    pos: &str,
    transform: Mat2x3,
    bounds: Rect,
) -> ObjectRecord {
    ObjectRecord {
        id: object_id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 0,
            actor: actor(),
        },
        transform,
        bounds,
        payload: group_payload(),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// Opens a document with the given live objects and an empty history.
fn open(objects: Vec<ObjectRecord>) -> Document {
    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new(DOCUMENT_ID),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor(),
            name: None,
            color: None,
            next_counter: 1_000_000,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    };
    let decoded = DecodedDocument {
        header,
        objects,
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    Document::from_decoded(decoded, Vec::new()).expect("fixture document decodes")
}

/// A zero transform of the given kind.
fn transform(kind: TransformKind) -> Transform {
    Transform {
        kind,
        dx: 0.0,
        dy: 0.0,
        sx: 1.0,
        sy: 1.0,
        scale: 1.0,
        angle_rad: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
    }
}

/// Asserts two rectangles match within floating-point noise.
fn assert_rect(actual: Rect, expected: [f32; 4]) {
    let actual = [actual.x, actual.y, actual.w, actual.h];
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() < 1e-4,
            "component {index}: {actual} != {expected} ({actual:?} vs {expected:?})"
        );
    }
}

/// Asserts two matrices match within floating-point noise.
fn assert_mat(actual: Mat2x3, expected: [f32; 6]) {
    for (index, (actual, expected)) in actual.m.iter().zip(expected).enumerate() {
        assert!(
            (actual - expected).abs() < 1e-4,
            "component {index}: {actual} != {expected}"
        );
    }
}

#[test]
fn normalize_selection_dedupes_and_drops_descendants() {
    let parent = id(2);
    let child = id(3);
    let sibling = id(4);
    let doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 5.0, 5.0),
        ),
        record(
            sibling,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(20.0, 0.0, 10.0, 10.0),
        ),
    ]);

    let normalized = doc
        .normalize_selection(&[child, parent, child, sibling])
        .expect("selection normalizes");
    assert_eq!(normalized, vec![parent, sibling]);

    assert_eq!(
        doc.normalize_selection(&[parent, id(99)]),
        Err(ApplyError::NotFound)
    );
    for bad in [ObjId::ROOT, ObjId::NONE] {
        assert_eq!(
            doc.normalize_selection(&[parent, bad]),
            Err(ApplyError::NotFound)
        );
    }
}

#[test]
fn transform_pivot_is_a_world_point() {
    let target = id(2);
    let mut doc = open(vec![record(
        target,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 2.0, 1.0),
    )]);
    let mut rotate = transform(TransformKind::Rotate);
    rotate.angle_rad = core::f32::consts::FRAC_PI_2;

    let change = doc
        .edit_transform(&[target], &rotate)
        .expect("rotate builds");
    assert_eq!(change.ops.len(), 1);
    doc.apply(&change).expect("rotate applies");

    let object = doc.object(target).expect("object is live");
    assert_rect(object.bounds, [-1.0, 0.0, 1.0, 2.0]);
    assert_mat(object.transform, [0.0, -1.0, 0.0, 1.0, 0.0, 0.0]);
}

#[test]
fn transform_kinds_read_only_their_own_fields() {
    let translate = id(2);
    let scale = id(3);
    let rotate = id(4);
    let similarity = id(5);
    let mut doc = open(vec![
        record(
            translate,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 2.0, 1.0),
        ),
        record(
            scale,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 1.0, 2.0, 2.0),
        ),
        record(
            rotate,
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 0.0, 2.0, 1.0),
        ),
        record(
            similarity,
            ObjId::ROOT,
            "D",
            Mat2x3::IDENTITY,
            Rect::new(1.0, 0.0, 1.0, 1.0),
        ),
    ]);

    let mut only_translate = transform(TransformKind::Translate);
    only_translate.dx = 5.0;
    only_translate.dy = 7.0;
    only_translate.sx = 9.0;
    only_translate.sy = 9.0;
    only_translate.scale = 9.0;
    only_translate.angle_rad = 1.2;
    only_translate.pivot_x = 3.0;
    only_translate.pivot_y = 4.0;
    let change = doc
        .edit_transform(&[translate], &only_translate)
        .expect("translate builds");
    doc.apply(&change).expect("translate applies");
    assert_rect(
        doc.object(translate).expect("object").bounds,
        [5.0, 7.0, 2.0, 1.0],
    );

    let mut only_scale = transform(TransformKind::Scale);
    only_scale.sx = 2.0;
    only_scale.sy = 3.0;
    only_scale.dx = 99.0;
    only_scale.dy = -99.0;
    only_scale.scale = 7.0;
    only_scale.angle_rad = 2.0;
    let change = doc
        .edit_transform(&[scale], &only_scale)
        .expect("scale builds");
    doc.apply(&change).expect("scale applies");
    assert_rect(
        doc.object(scale).expect("object").bounds,
        [2.0, 3.0, 4.0, 6.0],
    );

    let mut only_rotate = transform(TransformKind::Rotate);
    only_rotate.angle_rad = core::f32::consts::FRAC_PI_2;
    only_rotate.dx = 50.0;
    only_rotate.dy = 50.0;
    only_rotate.sx = 5.0;
    only_rotate.sy = 5.0;
    only_rotate.scale = 5.0;
    let change = doc
        .edit_transform(&[rotate], &only_rotate)
        .expect("rotate builds");
    doc.apply(&change).expect("rotate applies");
    assert_rect(
        doc.object(rotate).expect("object").bounds,
        [-1.0, 1.0, 1.0, 2.0],
    );

    let mut combined = transform(TransformKind::Similarity);
    combined.dx = 10.0;
    combined.dy = 0.0;
    combined.scale = 2.0;
    combined.angle_rad = core::f32::consts::FRAC_PI_2;
    let change = doc
        .edit_transform(&[similarity], &combined)
        .expect("similarity builds");
    doc.apply(&change).expect("similarity applies");
    assert_rect(
        doc.object(similarity).expect("object").bounds,
        [8.0, 2.0, 2.0, 2.0],
    );
}

#[test]
fn transform_rejects_non_finite_and_non_positive_scale() {
    let target = id(2);
    let mut doc = open(vec![record(
        target,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 2.0, 1.0),
    )]);

    let mut bad = transform(TransformKind::Translate);
    bad.dx = f32::NAN;
    assert_eq!(
        doc.edit_transform(&[target], &bad),
        Err(ApplyError::InvalidArgument)
    );

    bad = transform(TransformKind::Translate);
    bad.dy = f32::INFINITY;
    assert_eq!(
        doc.edit_transform(&[target], &bad),
        Err(ApplyError::InvalidArgument)
    );

    let mut bad = transform(TransformKind::Translate);
    bad.sx = f32::NAN;
    assert_eq!(
        doc.edit_transform(&[target], &bad),
        Err(ApplyError::InvalidArgument)
    );

    for (sx, sy) in [(0.0, 1.0), (-2.0, 1.0), (1.0, 0.0), (1.0, -1.0)] {
        let mut bad = transform(TransformKind::Scale);
        bad.sx = sx;
        bad.sy = sy;
        assert_eq!(
            doc.edit_transform(&[target], &bad),
            Err(ApplyError::InvalidArgument)
        );
    }

    let mut bad = transform(TransformKind::Similarity);
    bad.scale = 0.0;
    assert_eq!(
        doc.edit_transform(&[target], &bad),
        Err(ApplyError::InvalidArgument)
    );

    let mut bad = transform(TransformKind::Rotate);
    bad.angle_rad = f32::NAN;
    assert_eq!(
        doc.edit_transform(&[target], &bad),
        Err(ApplyError::InvalidArgument)
    );

    assert_rect(
        doc.object(target).expect("object is untouched").bounds,
        [0.0, 0.0, 2.0, 1.0],
    );
    assert_eq!(doc.generation(), 0);
}

#[test]
fn transform_under_a_parent_preserves_world_semantics() {
    let parent = id(2);
    let child = id(3);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::new([1.0, 0.0, 2.0, 0.0, 1.0, 3.0]),
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
    ]);

    let mut pan = transform(TransformKind::Translate);
    pan.dx = 5.0;
    pan.dy = 7.0;
    let change = doc
        .edit_transform(&[child], &pan)
        .expect("world translate builds");
    doc.apply(&change).expect("world translate applies");

    let object = doc.object(child).expect("child is live");
    assert_rect(object.bounds, [5.0, 7.0, 10.0, 10.0]);
    assert_mat(object.transform, [1.0, 0.0, 7.0, 0.0, 1.0, 10.0]);
    let info = doc.object_info(child).expect("child info");
    assert_rect(info.bounds_world, [105.0, 57.0, 10.0, 10.0]);
}

#[test]
fn transform_selection_dedupes_nested_ids() {
    let parent = id(2);
    let child = id(3);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(2.0, 2.0, 5.0, 5.0),
        ),
    ]);
    let mut pan = transform(TransformKind::Translate);
    pan.dx = 10.0;
    pan.dy = 0.0;
    let change = doc
        .edit_transform(&[parent, child, parent], &pan)
        .expect("transform builds");
    assert_eq!(change.ops.len(), 1, "only the topmost selected id changes");
    doc.apply(&change).expect("transform applies");
    let parent_info = doc.object_info(parent).expect("parent");
    let child_info = doc.object_info(child).expect("child");
    assert_rect(parent_info.bounds_world, [10.0, 0.0, 20.0, 20.0]);
    assert_rect(child_info.bounds_world, [12.0, 2.0, 5.0, 5.0]);
}

#[test]
fn delete_cascades_children_before_parent_postorder() {
    let parent = id(2);
    let first = id(3);
    let grandchild = id(4);
    let second = id(5);
    let sibling = id(6);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 30.0, 30.0),
        ),
        record(
            first,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            grandchild,
            first,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 5.0, 5.0),
        ),
        record(
            second,
            parent,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(10.0, 0.0, 10.0, 10.0),
        ),
        record(
            sibling,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(40.0, 0.0, 10.0, 10.0),
        ),
    ]);

    let change = doc
        .edit_delete(&[parent, first, parent])
        .expect("delete builds");
    let removed: Vec<ObjId> = change
        .ops
        .iter()
        .map(|op| match op {
            Op::Remove { id } => *id,
            other => panic!("unexpected op {other:?}"),
        })
        .collect();
    assert_eq!(removed, vec![grandchild, first, second, parent]);

    assert_eq!(
        doc.edit_delete(&[parent, id(99)]),
        Err(ApplyError::NotFound)
    );
    assert_eq!(doc.object_count(), 5, "failed builder left the tree intact");

    doc.apply(&change).expect("delete applies");
    assert!(doc.object(parent).is_none());
    assert!(doc.object(first).is_none());
    assert!(doc.object(grandchild).is_none());
    assert!(doc.object(second).is_none());
    assert!(doc.object(sibling).is_some());
}

#[test]
fn group_creates_in_nearest_common_parent_and_preserves_world_geometry() {
    let root_group = id(2);
    let left = id(3);
    let right = id(4);
    let child_a = id(5);
    let child_b = id(6);
    let mut doc = open(vec![
        record(
            root_group,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 500.0, 500.0),
        ),
        record(
            left,
            root_group,
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            right,
            root_group,
            "B",
            Mat2x3::new([1.0, 0.0, 200.0, 0.0, 1.0, 0.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            child_a,
            left,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            child_b,
            right,
            "A",
            Mat2x3::new([1.0, 0.0, 1.0, 0.0, 1.0, 1.0]),
            Rect::new(0.0, 0.0, 5.0, 5.0),
        ),
    ]);

    let before_a = doc.object_info(child_a).expect("child a").bounds_world;
    let before_b = doc.object_info(child_b).expect("child b").bounds_world;

    let (change, group_id) = doc.edit_group(&[child_a, child_b]).expect("group builds");
    assert_eq!(group_id.actor(), actor());
    doc.apply(&change).expect("group applies");

    let group = doc.object_info(group_id).expect("group exists");
    assert_eq!(
        group.parent, root_group,
        "group lands in the nearest common parent"
    );
    assert_eq!(group.kind, fastform_core::ObjectKind::Group);
    assert_rect(group.bounds_world, [100.0, 0.0, 105.0, 60.0]);

    assert_eq!(doc.object_info(child_a).expect("child a").parent, group_id);
    assert_eq!(doc.object_info(child_b).expect("child b").parent, group_id);
    assert_rect(
        doc.object_info(child_a).expect("child a").bounds_world,
        [before_a.x, before_a.y, before_a.w, before_a.h],
    );
    assert_rect(
        doc.object_info(child_b).expect("child b").bounds_world,
        [before_b.x, before_b.y, before_b.w, before_b.h],
    );
}

#[test]
fn group_normalizes_nested_selection_without_nesting_groups() {
    let parent = id(2);
    let child = id(3);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
    ]);

    let (change, group_id) = doc
        .edit_group(&[parent, child, parent])
        .expect("group builds");
    // One Add + one Move: the descendant was dropped by normalization.
    assert_eq!(change.ops.len(), 2);
    doc.apply(&change).expect("group applies");
    assert_eq!(
        doc.object_info(group_id).expect("group").parent,
        ObjId::ROOT
    );
    assert_eq!(doc.object_info(parent).expect("parent").parent, group_id);
    assert_eq!(doc.object_info(child).expect("child").parent, parent);
}

#[test]
fn ungroup_composes_group_transform_into_children() {
    let group = id(2);
    let child = id(3);
    let mut doc = open(vec![
        record(
            group,
            ObjId::ROOT,
            "A",
            Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            child,
            group,
            "A",
            Mat2x3::new([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]),
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
    ]);
    let before = doc.object_info(child).expect("child").bounds_world;

    let change = doc.edit_ungroup(group).expect("ungroup builds");
    doc.apply(&change).expect("ungroup applies");

    assert!(doc.object(group).is_none(), "the group is removed");
    let object = doc.object(child).expect("child is live");
    assert_eq!(object.parent, ObjId::ROOT);
    assert_rect(object.bounds, [100.0, 50.0, 10.0, 10.0]);
    assert_mat(object.transform, [1.0, 0.0, 105.0, 0.0, 1.0, 57.0]);
    let after = doc.object_info(child).expect("child info").bounds_world;
    assert_rect(after, [before.x, before.y, before.w, before.h]);
}

#[test]
fn ungroup_of_an_empty_group_just_removes_it() {
    let group = id(2);
    let mut doc = open(vec![record(
        group,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 10.0, 10.0),
    )]);
    let change = doc.edit_ungroup(group).expect("empty ungroup builds");
    assert_eq!(change.ops, vec![Op::Remove { id: group }]);
    doc.apply(&change).expect("empty ungroup applies");
    assert_eq!(doc.object_count(), 0);
}

#[test]
fn ungroup_rejects_a_non_group() {
    let parent = id(2);
    let child = id(3);
    let mut child_record = record(
        child,
        parent,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    child_record.payload = Payload::Image(ImagePayload {
        resource: ResourceId::new([3; 32]),
        natural: [10, 10],
        sampling: Sampling::Linear,
        unknown: Vec::new(),
    });
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
        ),
        child_record,
    ]);
    assert_eq!(doc.edit_ungroup(child), Err(ApplyError::InvalidArgument));
    assert_eq!(doc.edit_ungroup(id(99)), Err(ApplyError::NotFound));
}

#[test]
fn reorder_rejects_mixed_parents() {
    let left = id(2);
    let right = id(3);
    let a = id(4);
    let b = id(5);
    let mut doc = open(vec![
        record(
            left,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 20.0, 20.0),
        ),
        record(
            right,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(30.0, 0.0, 20.0, 20.0),
        ),
        record(
            a,
            left,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            b,
            right,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(30.0, 0.0, 10.0, 10.0),
        ),
    ]);
    assert_eq!(
        doc.edit_reorder(&[a, b], Arrange::Forward),
        Err(ApplyError::InvalidArgument)
    );
    assert_eq!(doc.children(left), &[a]);
    assert_eq!(doc.children(right), &[b]);
    assert_eq!(doc.generation(), 0);
}

#[test]
fn reorder_non_contiguous_preserves_block_order() {
    let a = id(2);
    let b = id(3);
    let c = id(4);
    let d = id(5);
    let objects = || {
        vec![
            record(
                a,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
            record(
                b,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(1.0, 0.0, 1.0, 1.0),
            ),
            record(
                c,
                ObjId::ROOT,
                "C",
                Mat2x3::IDENTITY,
                Rect::new(2.0, 0.0, 1.0, 1.0),
            ),
            record(
                d,
                ObjId::ROOT,
                "D",
                Mat2x3::IDENTITY,
                Rect::new(3.0, 0.0, 1.0, 1.0),
            ),
        ]
    };

    let mut doc = open(objects());
    let change = doc
        .edit_reorder(&[c, a], Arrange::Forward)
        .expect("forward builds");
    doc.apply(&change).expect("forward applies");
    assert_eq!(doc.children(ObjId::ROOT), &[b, a, c, d]);

    let mut doc = open(objects());
    let change = doc
        .edit_reorder(&[c, a], Arrange::Backward)
        .expect("backward builds");
    doc.apply(&change).expect("backward applies");
    assert_eq!(doc.children(ObjId::ROOT), &[a, c, b, d]);

    let mut doc = open(objects());
    let change = doc
        .edit_reorder(&[c], Arrange::Forward)
        .expect("single later forward builds");
    doc.apply(&change).expect("single later forward applies");
    assert_eq!(doc.children(ObjId::ROOT), &[a, b, d, c]);

    let mut doc = open(objects());
    let change = doc
        .edit_reorder(&[c], Arrange::Backward)
        .expect("single later backward builds");
    doc.apply(&change).expect("single later backward applies");
    assert_eq!(doc.children(ObjId::ROOT), &[a, c, b, d]);

    let mut doc = open(objects());
    let change = doc
        .edit_reorder(&[b, c], Arrange::Front)
        .expect("front builds");
    doc.apply(&change).expect("front applies");
    assert_eq!(doc.children(ObjId::ROOT), &[a, d, b, c]);

    let mut doc = open(objects());
    let change = doc
        .edit_reorder(&[b, c], Arrange::Back)
        .expect("back builds");
    doc.apply(&change).expect("back applies");
    assert_eq!(doc.children(ObjId::ROOT), &[b, c, a, d]);
}

#[test]
fn reorder_rejects_missing_ids() {
    let a = id(2);
    let mut doc = open(vec![record(
        a,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 1.0, 1.0),
    )]);
    assert_eq!(
        doc.edit_reorder(&[a, id(99)], Arrange::Front),
        Err(ApplyError::NotFound)
    );
}

#[test]
fn similarity_transform_is_a_single_change_set_and_one_undo() {
    let target = id(2);
    let mut doc = open(vec![record(
        target,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 2.0, 1.0),
    )]);
    let mut combined = transform(TransformKind::Similarity);
    combined.dx = 10.0;
    combined.scale = 2.0;
    combined.angle_rad = core::f32::consts::FRAC_PI_2;

    let change = doc
        .edit_transform(&[target], &combined)
        .expect("similarity builds");
    assert_eq!(change.ops.len(), 1);
    assert_eq!(change.origin, fastform_api::Origin::User);
    assert_eq!(change.gesture, None);

    doc.apply(&change).expect("similarity applies");
    let state = doc.history_state();
    assert_eq!(state.undo_depth, 1);
    assert!(state.can_undo);
    assert_eq!(doc.generation(), 1);

    assert!(doc.undo().expect("undo applies").is_some());
    assert_rect(
        doc.object(target).expect("object").bounds,
        [0.0, 0.0, 2.0, 1.0],
    );
}

#[test]
fn edit_ops_limit_is_enforced_without_mutation() {
    // One parent with 4096 children: deleting the parent cascades into 4097
    // removals (one over `MAX_OPS`) while selection normalization stays O(1).
    let parent = id(2);
    let mut objects = vec![record(
        parent,
        ObjId::ROOT,
        &support::key_for(0),
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 1.0, 1.0),
    )];
    for value in 0..4096_u64 {
        objects.push(record(
            id(value + 3),
            parent,
            &support::key_for(value + 1),
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ));
    }
    let mut doc = open(objects);

    assert_eq!(
        doc.edit_delete(&[parent]),
        Err(ApplyError::LimitExceeded { limit: "ops" })
    );
    assert_eq!(doc.object_count(), 4097);
    assert_eq!(doc.generation(), 0);
    assert_eq!(doc.children(ObjId::ROOT).len(), 1);
    assert_eq!(doc.children(parent).len(), 4096);
}

fn scale_and_rotate_use_a_nonzero_world_pivot() {
    let target = id(2);
    let mut scale_doc = open(vec![record(
        target,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(10.0, 20.0, 2.0, 1.0),
    )]);
    let mut scale = transform(TransformKind::Scale);
    scale.sx = 2.0;
    scale.sy = 3.0;
    scale.pivot_x = 10.0;
    scale.pivot_y = 20.0;
    let change = scale_doc
        .edit_transform(&[target], &scale)
        .expect("scale builds");
    scale_doc.apply(&change).expect("scale applies");
    let object = scale_doc.object(target).expect("scaled object");
    assert_mat(object.transform, [2.0, 0.0, -10.0, 0.0, 3.0, -40.0]);
    assert_rect(object.bounds, [10.0, 20.0, 4.0, 3.0]);

    let mut rotate_doc = open(vec![record(
        target,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(10.0, 20.0, 2.0, 1.0),
    )]);
    let mut rotate = transform(TransformKind::Rotate);
    rotate.angle_rad = 0.7;
    rotate.pivot_x = 10.0;
    rotate.pivot_y = 20.0;
    let change = rotate_doc
        .edit_transform(&[target], &rotate)
        .expect("rotate builds");
    rotate_doc.apply(&change).expect("rotate applies");
    let object = rotate_doc.object(target).expect("rotated object");
    let cosine = cos(0.7);
    let sine = sin(0.7);
    let expected = [
        cosine,
        -sine,
        10.0 - cosine * 10.0 + sine * 20.0,
        sine,
        cosine,
        20.0 - sine * 10.0 - cosine * 20.0,
    ];
    assert_mat(object.transform, expected);
    let pivot = object.transform.transform_point(Vec2::new(10.0, 20.0));
    assert!((pivot.x - 10.0).abs() < 1e-4);
    assert!((pivot.y - 20.0).abs() < 1e-4);
    let [min_x, min_y, max_x, max_y] =
        support::rect_aabb(object.transform, Rect::new(10.0, 20.0, 2.0, 1.0));
    assert_rect(object.bounds, [min_x, min_y, max_x - min_x, max_y - min_y]);
}

fn transform_rejects_nonfinite_results_on_each_guard_branch() {
    let huge = Mat2x3::new([1e30, 0.0, 0.0, 0.0, 3e29, 0.0]);
    let mut scale = transform(TransformKind::Scale);
    scale.sx = 1e30;
    scale.sy = 1e30;

    let mut doc = open(vec![record(
        id(2),
        ObjId::ROOT,
        "A",
        huge,
        Rect::new(0.0, 0.0, 0.0, 0.0),
    )]);
    assert_eq!(
        doc.edit_transform(&[id(2)], &scale),
        Err(ApplyError::InvalidArgument)
    );

    let mut doc = open(vec![record(
        id(2),
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 1e30, 1e30),
    )]);
    assert_eq!(
        doc.edit_transform(&[id(2)], &scale),
        Err(ApplyError::InvalidArgument)
    );
}

fn group_and_ungroup_reject_nonfinite_results_on_each_guard_branch() {
    let huge = Mat2x3::new([1e30, 0.0, 0.0, 0.0, 1e30, 0.0]);
    let parent = id(2);
    let child = id(3);
    let sibling = id(4);

    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            huge,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(child, parent, "A", huge, Rect::new(0.0, 0.0, 0.0, 0.0)),
        record(
            sibling,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ]);
    assert!(matches!(
        doc.edit_group(&[child, sibling]),
        Err(ApplyError::InvalidArgument)
    ));

    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            huge,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1e30, 1e30),
        ),
        record(
            sibling,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ]);
    assert!(matches!(
        doc.edit_group(&[child, sibling]),
        Err(ApplyError::InvalidArgument)
    ));

    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            huge,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(child, parent, "A", huge, Rect::new(0.0, 0.0, 0.0, 0.0)),
    ]);
    assert_eq!(doc.edit_ungroup(parent), Err(ApplyError::InvalidArgument));

    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            huge,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1e30, 1e30),
        ),
    ]);
    assert_eq!(doc.edit_ungroup(parent), Err(ApplyError::InvalidArgument));
}

fn group_bounds_union_tracks_both_extents() {
    fn group_bounds(left: Rect, right: Rect) -> Rect {
        let a = id(2);
        let b = id(3);
        let mut doc = open(vec![
            record(a, ObjId::ROOT, "A", Mat2x3::IDENTITY, left),
            record(b, ObjId::ROOT, "B", Mat2x3::IDENTITY, right),
        ]);
        let (change, group_id) = doc.edit_group(&[a, b]).expect("group builds");
        doc.apply(&change).expect("group applies");
        doc.object_info(group_id).expect("group info").bounds_parent
    }

    assert_rect(
        group_bounds(
            Rect::new(10.0, 10.0, 20.0, 20.0),
            Rect::new(1.0, 2.0, 5.0, 5.0),
        ),
        [1.0, 2.0, 29.0, 28.0],
    );
    assert_rect(
        group_bounds(
            Rect::new(1.0, 2.0, 5.0, 5.0),
            Rect::new(40.0, 40.0, 20.0, 20.0),
        ),
        [1.0, 2.0, 59.0, 58.0],
    );
}

fn transform_under_scaled_parent_uses_the_parent_world_inverse() {
    let parent = id(2);
    let child = id(3);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            Mat2x3::new([2.0, 0.0, 0.0, 0.0, 3.0, 0.0]),
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::new([1.0, 0.0, 2.0, 0.0, 1.0, 3.0]),
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ]);
    let before = doc.object_info(child).expect("child info").bounds_world;
    let mut pan = transform(TransformKind::Translate);
    pan.dx = 5.0;
    pan.dy = 7.0;
    let change = doc
        .edit_transform(&[child], &pan)
        .expect("world translate builds");
    doc.apply(&change).expect("world translate applies");
    let object = doc.object(child).expect("child");
    assert_mat(object.transform, [1.0, 0.0, 4.5, 0.0, 1.0, 16.0 / 3.0]);
    let after = doc.object_info(child).expect("child info").bounds_world;
    assert_rect(after, [before.x + 5.0, before.y + 7.0, before.w, before.h]);
}

fn transform_inverts_a_full_parent_matrix() {
    let parent = id(2);
    let child = id(3);
    let parent_matrix = Mat2x3::new([2.0, 1.0, 10.0, 2.0, 5.0, 20.0]);
    let child_matrix = Mat2x3::new([1.5, 0.2, 3.0, -0.1, 0.7, 4.0]);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            parent_matrix,
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ),
        record(
            child,
            parent,
            "A",
            child_matrix,
            Rect::new(1.0, 2.0, 3.0, 4.0),
        ),
    ]);
    let before_bounds = doc.object_info(child).expect("child info").bounds_world;
    let before_world = parent_matrix.compose(child_matrix);
    let world = Mat2x3::new([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]);
    let expected_world = world.compose(before_world);
    let mut pan = transform(TransformKind::Translate);
    pan.dx = 5.0;
    pan.dy = 7.0;
    let change = doc
        .edit_transform(&[child], &pan)
        .expect("world translate under parent builds");
    doc.apply(&change)
        .expect("world translate under parent applies");
    let object = doc.object(child).expect("child");
    let after_world = parent_matrix.compose(object.transform);
    assert_mat(after_world, expected_world.m);
    let after_bounds = doc.object_info(child).expect("child info").bounds_world;
    assert_rect(
        after_bounds,
        [
            before_bounds.x + 5.0,
            before_bounds.y + 7.0,
            before_bounds.w,
            before_bounds.h,
        ],
    );
}

fn ungroup_places_children_before_the_next_sibling_bound() {
    let previous = id(4);
    let group = id(2);
    let next = id(5);
    let child = id(3);
    let mut doc = open(vec![
        record(
            previous,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
        record(
            group,
            ObjId::ROOT,
            "M",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            next,
            ObjId::ROOT,
            "Q",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
        record(
            child,
            group,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ]);
    let expected = OrderKey::between(Some(&key("A")), Some(&key("Q"))).expect("key between");
    let wrong = OrderKey::between(Some(&key("A")), Some(&key("M"))).expect("key between");
    assert_ne!(expected, wrong);
    let change = doc.edit_ungroup(group).expect("ungroup builds");
    assert_eq!(change.ops.len(), 2);
    match &change.ops[0] {
        Op::Move {
            id: moved,
            parent,
            pos,
        } => {
            assert_eq!(*moved, child);
            assert_eq!(*parent, ObjId::ROOT);
            assert_eq!(pos, &expected);
        }
        other => panic!("expected one Move, got {other:?}"),
    }
    assert_eq!(change.ops[1], Op::Remove { id: group });
    doc.apply(&change).expect("ungroup applies");
    let object = doc.object(child).expect("child is live");
    assert_eq!(object.parent, ObjId::ROOT);
    assert_eq!(object.pos, expected);
}

fn delete_accepts_exactly_the_operation_limit() {
    let parent = id(2);
    let mut objects = vec![record(
        parent,
        ObjId::ROOT,
        "A",
        Mat2x3::IDENTITY,
        Rect::new(0.0, 0.0, 1.0, 1.0),
    )];
    for index in 0..4095_u64 {
        objects.push(record(
            id(index + 3),
            parent,
            &support::key_for(index),
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ));
    }
    let mut doc = open(objects);
    let change = doc.edit_delete(&[parent]).expect("4096 removals build");
    assert_eq!(change.ops.len(), 4096);
}

fn transform_rejects_a_parent_whose_determinant_overflows() {
    let parent = id(2);
    let child = id(3);
    let huge = Mat2x3::new([1e30, 0.0, 0.0, 0.0, 1e30, 0.0]);
    let mut doc = open(vec![
        record(
            parent,
            ObjId::ROOT,
            "A",
            huge,
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ),
        record(
            child,
            parent,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ]);
    let mut pan = transform(TransformKind::Translate);
    pan.dx = 1.0;
    assert_eq!(
        doc.edit_transform(&[child], &pan),
        Err(ApplyError::InvalidArgument)
    );
    assert_eq!(doc.generation(), 0);
}

fn ungroup_accepts_exactly_the_operation_limit_with_long_previous_key() {
    let group = id(2);
    let previous = id(4);
    let previous_key = "0".repeat(OrderKey::MAX_LEN);
    let mut objects = vec![
        record(
            group,
            ObjId::ROOT,
            "1",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
        record(
            previous,
            ObjId::ROOT,
            &previous_key,
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ];
    for index in 0..4095_u64 {
        objects.push(record(
            id(index + 5),
            group,
            &support::key_for(index),
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ));
    }
    let mut doc = open(objects);
    let change = doc
        .edit_ungroup(group)
        .expect("4096 ungroup operations build");
    assert_eq!(change.ops.len(), 4096);
}

fn ungroup_checks_the_operation_limit_before_composing_huge_transforms() {
    let huge = Mat2x3::new([1e30, 0.0, 0.0, 0.0, 1e30, 0.0]);
    let group = id(2);
    let previous = id(2051);
    let previous_key = "0".repeat(OrderKey::MAX_LEN);
    let mut objects = vec![
        record(group, ObjId::ROOT, "1", huge, Rect::new(0.0, 0.0, 1.0, 1.0)),
        record(
            previous,
            ObjId::ROOT,
            &previous_key,
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        ),
    ];
    for index in 0..2048_u64 {
        let transform = if index == 0 { huge } else { Mat2x3::IDENTITY };
        objects.push(record(
            id(index + 3),
            group,
            &support::key_for(index),
            transform,
            Rect::new(0.0, 0.0, 0.0, 0.0),
        ));
    }
    let mut doc = open(objects);
    assert_eq!(
        doc.edit_ungroup(group),
        Err(ApplyError::LimitExceeded { limit: "ops" })
    );
}
#[test]
fn added_mutation_guard_cases() {
    delete_accepts_exactly_the_operation_limit();
    group_and_ungroup_reject_nonfinite_results_on_each_guard_branch();
    group_bounds_union_tracks_both_extents();
    scale_and_rotate_use_a_nonzero_world_pivot();
    transform_inverts_a_full_parent_matrix();
    transform_rejects_a_parent_whose_determinant_overflows();
    transform_rejects_nonfinite_results_on_each_guard_branch();
    transform_under_scaled_parent_uses_the_parent_world_inverse();
    ungroup_accepts_exactly_the_operation_limit_with_long_previous_key();
    ungroup_checks_the_operation_limit_before_composing_huge_transforms();
    ungroup_places_children_before_the_next_sibling_bound();
}
