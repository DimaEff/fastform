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

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{Eraser, EraserTrait};
    use fastform_api::{
        ActorId, ActorRecord, DocView, DocumentHeader, DocumentId, EraseMode, ObjId, ObjectRecord,
        ResourceError, ResourceId, ResourceView,
    };

    /// A document with no objects or resources.
    struct EmptyDoc {
        header: DocumentHeader,
    }

    impl EmptyDoc {
        fn new() -> Self {
            Self {
                header: DocumentHeader {
                    format_version: 1,
                    data_schema: 1,
                    document_id: DocumentId::new([3; 16]),
                    generation: 0,
                    lamport: 0,
                    frontier: Vec::new(),
                    actors: alloc::vec![ActorRecord {
                        id: ActorId::new(1).expect("valid actor"),
                        name: None,
                        color: None,
                        next_counter: 2,
                    }],
                    produced_by: Vec::new(),
                    requires: Vec::new(),
                    unknown: Vec::new(),
                },
            }
        }
    }

    struct NoResources;

    impl ResourceView for NoResources {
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

    impl DocView for EmptyDoc {
        fn header(&self) -> &DocumentHeader {
            &self.header
        }

        fn root(&self) -> ObjId {
            ObjId::ROOT
        }

        fn object(&self, _id: ObjId) -> Option<&ObjectRecord> {
            None
        }

        fn children(&self, _parent: ObjId) -> &[ObjId] {
            &[]
        }

        fn parent(&self, _id: ObjId) -> Option<ObjId> {
            None
        }

        fn generation(&self) -> u64 {
            self.header.generation
        }

        fn resources(&self) -> &dyn ResourceView {
            &NoResources
        }
    }

    #[test]
    fn eraser_empty_plan_confidence_is_one() {
        let eraser = Eraser;
        let doc = EmptyDoc::new();
        assert!(eraser.supports_pixel(EraseMode::Split));
        assert!(eraser.supports_pixel(EraseMode::Mask { strength: 1.0 }));
        assert!(!eraser.supports_pixel(EraseMode::Object));
        assert!(!eraser.supports_pixel(EraseMode::Delete));
        assert!(!eraser.supports_pixel(EraseMode::Mask { strength: 0.5 }));
        let plan = eraser
            .plan_pixel(&doc, &[], &[], EraseMode::Split, 8.0)
            .expect("valid no-op is not an error");
        assert!(plan.ops.is_empty());
        assert_eq!(plan.confidence, 1.0);
        let masked = eraser
            .plan_pixel(&doc, &[], &[], EraseMode::Mask { strength: 1.0 }, 8.0)
            .expect("valid no-op is not an error");
        assert!(masked.ops.is_empty());
        assert_eq!(masked.confidence, 1.0);
    }
}
