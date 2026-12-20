#![no_std]
#![forbid(unsafe_code)]

//! The T0 object and pixel eraser (`design/41 §6.2`, `design/48 §4.3`,
//! `design/50 §5`).
//!
//! The eraser is pure: [`Eraser::hit_test`] reads a [`DocView`] and returns
//! existing object ids, and [`Eraser::plan`] proposes an object-level
//! [`EraseOp::Delete`] for those hits. M5 adds the pixel plan over already
//! selected hits: `Split` cuts center-line segments in world space and `Mask`
//! removes covered samples; the implementation never mutates the document and
//! never allocates an [`ObjId`].

extern crate alloc;

use alloc::vec::Vec;

use fastform_api::{
    Cut, DocView, EditPlan, EraseMode, EraseOp, Eraser as EraserTrait, EraserId, Hit, ObjId,
    ObjectRecord, Payload, Probe, Range, Sample, ToolError, world_transform_for,
};
use fastform_math::{
    Mat2x3, Rect, Vec2, abs, max, min, point_segment_distance, segment_segment_distance,
};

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

    fn supports_pixel(&self, mode: EraseMode) -> bool {
        match mode {
            EraseMode::Split => true,
            EraseMode::Mask { strength } => abs(strength - 1.0) <= 0.001,
            EraseMode::Object | EraseMode::Delete => false,
        }
    }

    #[allow(
        clippy::too_many_lines,
        clippy::cast_precision_loss,
        reason = "the split and mask coverage passes share the world-space setup and the canonical f32 cut formula"
    )]
    fn plan_pixel(
        &self,
        doc: &dyn DocView,
        hits: &[Hit],
        path: &[Sample],
        mode: EraseMode,
        radius: f32,
    ) -> Result<EditPlan, ToolError> {
        if !self.supports_pixel(mode) {
            return Err(ToolError::Unsupported);
        }
        if !radius.is_finite() || radius < 0.0 {
            return Err(ToolError::InvalidArgument);
        }
        if path
            .iter()
            .any(|sample| !sample.x.is_finite() || !sample.y.is_finite())
        {
            return Err(ToolError::InvalidArgument);
        }
        let path_points: Vec<Vec2> = path
            .iter()
            .map(|sample| Vec2::new(sample.x, sample.y))
            .collect();
        let mut ops = Vec::new();
        let mut seen: Vec<ObjId> = Vec::new();
        for hit in hits {
            if seen.contains(&hit.id) {
                continue;
            }
            seen.push(hit.id);
            let Some(record) = doc.object(hit.id) else {
                continue;
            };
            let Payload::Stroke(stroke) = &record.payload else {
                continue;
            };
            let transform = world_transform_for(doc, hit.id);
            let Some(scale) = pixel_world_scale(transform) else {
                continue;
            };
            let r = radius + 0.5 * stroke.style.size * scale;
            if !r.is_finite() {
                continue;
            }
            let world_samples: Vec<Vec2> = stroke
                .samples
                .iter()
                .map(|sample| transform.transform_point(Vec2::new(sample.x, sample.y)))
                .collect();
            match mode {
                EraseMode::Split => {
                    let n = world_samples.len();
                    if n < 2 || path_points.len() < 2 {
                        continue;
                    }
                    let mut cuts = Vec::new();
                    for i in 0..n - 1 {
                        let cut = path_points.windows(2).any(|segment| {
                            segment_segment_distance(
                                world_samples[i],
                                world_samples[i + 1],
                                segment[0],
                                segment[1],
                            ) <= r
                        });
                        if cut {
                            let k = i + 1;
                            cuts.push(Cut {
                                t: (k as f32) / ((n - 1) as f32),
                            });
                        }
                    }
                    if !cuts.is_empty() {
                        ops.push(EraseOp::Split { id: hit.id, cuts });
                    }
                }
                EraseMode::Mask { .. } => {
                    if path_points.is_empty() {
                        continue;
                    }
                    let mut ranges = Vec::new();
                    let mut index = 0;
                    while index < world_samples.len() {
                        if point_path_distance(world_samples[index], &path_points) <= r {
                            let start = index;
                            while index < world_samples.len()
                                && point_path_distance(world_samples[index], &path_points) <= r
                            {
                                index += 1;
                            }
                            ranges.push(Range {
                                start: u32::try_from(start).unwrap_or(u32::MAX),
                                end: u32::try_from(index).unwrap_or(u32::MAX),
                            });
                        } else {
                            index += 1;
                        }
                    }
                    if !ranges.is_empty() {
                        ops.push(EraseOp::Mask { id: hit.id, ranges });
                    }
                }
                EraseMode::Object | EraseMode::Delete => return Err(ToolError::Unsupported),
            }
        }
        Ok(EditPlan {
            ops,
            confidence: 1.0,
        })
    }
}

/// The world-space scale of a transform: the larger column length.
fn pixel_world_scale(matrix: Mat2x3) -> Option<f32> {
    let m = matrix.m;
    if m.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let scale = max(
        Vec2::new(m[0], m[3]).length(),
        Vec2::new(m[1], m[4]).length(),
    );
    (scale.is_finite() && scale > 0.0).then_some(scale)
}

/// The distance from `point` to a trail; a one-point trail is a point test.
fn point_path_distance(point: Vec2, path: &[Vec2]) -> f32 {
    match path.len() {
        0 => f32::INFINITY,
        1 => point_segment_distance(point, path[0], path[0]),
        _ => path
            .windows(2)
            .map(|segment| point_segment_distance(point, segment[0], segment[1]))
            .fold(f32::INFINITY, min),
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
        assert_eq!(plan.ops, Vec::new());
        assert_eq!(plan.confidence, 1.0);
        let masked = eraser
            .plan_pixel(&doc, &[], &[], EraseMode::Mask { strength: 1.0 }, 8.0)
            .expect("valid no-op is not an error");
        assert_eq!(masked.ops, Vec::new());
        assert_eq!(masked.confidence, 1.0);
    }
}
