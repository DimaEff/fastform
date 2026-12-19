#![no_std]
#![forbid(unsafe_code)]

//! The T0 object-level eraser (`design/41 §6.2`, `design/48 §4.3`).
//!
//! The eraser is pure: [`Eraser::hit_test`] reads a [`DocView`] and returns
//! existing object ids, and [`Eraser::plan`] proposes an object-level
//! [`EraseOp::Delete`] for those hits. It never mutates the document, never
//! allocates an [`ObjId`], and supports only [`EraseMode::Object`] in M4;
//! `Split` and `Mask` return an empty plan until M5.

extern crate alloc;

use alloc::vec::Vec;

use fastform_api::{
    DocView, EditPlan, EraseMode, EraseOp, Eraser as EraserTrait, EraserId, Hit, ObjId,
    ObjectRecord, Probe, Sample,
};
use fastform_math::{Mat2x3, Rect, Vec2};

/// The plugin id, fixed forever by `design/48 §4.3`.
const ID: &str = "com.fastform.eraser";

/// The plugin id as a public constant for registry lookups.
pub const ERASER_ID: &str = ID;

/// The T0 eraser tool.
#[derive(Clone, Copy, Debug, Default)]
pub struct Eraser;

impl EraserTrait for Eraser {
    fn id(&self) -> EraserId {
        EraserId(ID)
    }

    fn hit_test(&self, doc: &dyn DocView, probe: Probe) -> Vec<Hit> {
        let count = usize::try_from(probe.count)
            .unwrap_or(0)
            .min(probe.points.len());
        if count == 0 {
            return Vec::new();
        }
        let radius = if probe.radius.is_finite() && probe.radius > 0.0 {
            probe.radius
        } else {
            0.0
        };
        let points = &probe.points[..count];
        let mut hits = Vec::new();
        visit(
            doc,
            ObjId::ROOT,
            Mat2x3::IDENTITY,
            points,
            radius,
            &mut hits,
        );
        // Depth-first preorder is the render order; reverse for topmost-first.
        hits.reverse();
        hits
    }

    fn plan(&self, hits: &[Hit], mode: EraseMode) -> EditPlan {
        match mode {
            EraseMode::Object | EraseMode::Delete => {
                let mut ids: Vec<ObjId> = Vec::new();
                for hit in hits {
                    if !ids.contains(&hit.id) {
                        ids.push(hit.id);
                    }
                }
                let ops = if ids.is_empty() {
                    Vec::new()
                } else {
                    alloc::vec![EraseOp::Delete { ids }]
                };
                EditPlan {
                    ops,
                    confidence: 1.0,
                }
            }
            EraseMode::Split | EraseMode::Mask { .. } => EditPlan {
                ops: Vec::new(),
                confidence: 0.0,
            },
        }
    }
}

/// Walks the live tree in draw order, collecting objects touched by `points`.
fn visit(
    doc: &dyn DocView,
    parent: ObjId,
    parent_world: Mat2x3,
    points: &[Sample],
    radius: f32,
    hits: &mut Vec<Hit>,
) {
    for &child in doc.children(parent) {
        let Some(record) = doc.object(child) else {
            continue;
        };
        let aabb = world_aabb(parent_world, record);
        if points.iter().any(|point| within(point, aabb, radius)) {
            hits.push(Hit { id: record.id });
        }
        let child_world = parent_world.compose(record.transform);
        visit(doc, child, child_world, points, radius, hits);
    }
}

/// The axis-aligned world bounds of one record's parent-space bounds.
fn world_aabb(parent_world: Mat2x3, record: &ObjectRecord) -> [f32; 4] {
    let Rect { x, y, w, h } = record.bounds;
    let corners = [
        Vec2::new(x, y),
        Vec2::new(x + w, y),
        Vec2::new(x, y + h),
        Vec2::new(x + w, y + h),
    ];
    let mut aabb = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for corner in corners {
        let point = parent_world.transform_point(corner);
        aabb[0] = aabb[0].min(point.x);
        aabb[1] = aabb[1].min(point.y);
        aabb[2] = aabb[2].max(point.x);
        aabb[3] = aabb[3].max(point.y);
    }
    aabb
}

/// True when `point` lies inside `aabb` expanded by `radius` on every side.
fn within(point: &Sample, aabb: [f32; 4], radius: f32) -> bool {
    point.x >= aabb[0] - radius
        && point.x <= aabb[2] + radius
        && point.y >= aabb[1] - radius
        && point.y <= aabb[3] + radius
}
