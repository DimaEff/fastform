//! Eraser session logic (`design/41 §6.2`, `design/48 §4.3`, `design/50 §5`).
//!
//! The plugin-owned [`Eraser`] is pure; this session batches samples into
//! [`Probe`]s, accumulates unique hits and asks the eraser for one plan. The
//! host builds the [`ChangeSet`] from that plan without mutating the document
//! first, so a rejected plan leaves no trace. M5 adds the pixel path: a
//! swept world-space hit-test and the `Split`/`Mask` change-set builder.

use alloc::vec::Vec;

use fastform_api::{
    BrushResolver, CborError, ChangeSet, DocView, EditPlan, EraseMode, EraseOp, Eraser, Hit,
    MAX_CHANGESET_BYTES, MAX_OPS, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Payload,
    Precondition, Probe, Sample, StrokePayload, ToolError, encode_change_set, parent_world_for,
    rect_under, world_transform_for,
};
use fastform_math::{Vec2, max, min, point_segment_distance, segment_segment_distance};

use crate::{ApplyError, Document};

/// The largest accumulated pixel-eraser path, in samples (`design/50 §5.6`).
pub const MAX_PIXEL_PATH: usize = 4096;

/// The largest number of pixel hits shown and kept for one gesture.
pub const MAX_PIXEL_HITS: usize = 256;

/// The largest number of strokes one pixel gesture may touch.
const MAX_PIXEL_OBJECTS: usize = 256;

/// The largest number of cuts or masked ranges per stroke.
const MAX_PIXEL_CUTS: usize = 256;

/// The largest number of fragments produced from one stroke.
const MAX_PIXEL_FRAGMENTS: usize = 64;

/// The pixel-mode state carried by one eraser session.
#[derive(Clone, Debug)]
struct PixelState {
    /// `Split` or `Mask { .. }`.
    mode: EraseMode,
    /// The eraser radius in document points.
    radius: f32,
    /// The accumulated world-space trail.
    path: Vec<Sample>,
    /// True when the swept hit-test found more than [`MAX_PIXEL_HITS`].
    overflowed: bool,
}

/// One live eraser gesture.
#[derive(Clone, Debug, Default)]
pub struct EraserSession {
    /// The unique hits, in first-hit order (or topmost-first for pixels).
    hits: Vec<Hit>,
    /// Present for a pixel-mode session (`M5`).
    pixel: Option<PixelState>,
}

impl EraserSession {
    /// Starts an empty object-mode eraser session.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts an empty pixel-mode session (`M5`, `design/50 §5`).
    #[must_use]
    pub fn new_pixel(mode: EraseMode, radius: f32) -> Self {
        Self {
            hits: Vec::new(),
            pixel: Some(PixelState {
                mode,
                radius,
                path: Vec::new(),
                overflowed: false,
            }),
        }
    }

    /// True for a pixel-mode session.
    #[must_use]
    pub fn is_pixel(&self) -> bool {
        self.pixel.is_some()
    }

    /// Returns the accumulated pixel trail (empty for object mode).
    #[must_use]
    pub fn path(&self) -> &[Sample] {
        self.pixel
            .as_ref()
            .map_or(&[], |state| state.path.as_slice())
    }

    /// True when the swept hit-test found more than [`MAX_PIXEL_HITS`] hits.
    #[must_use]
    pub fn overflowed(&self) -> bool {
        self.pixel.as_ref().is_some_and(|state| state.overflowed)
    }

    /// The pixel mode of this session, or `None` for object mode.
    #[must_use]
    pub fn pixel_mode(&self) -> Option<EraseMode> {
        self.pixel.as_ref().map(|state| state.mode)
    }

    /// Feeds one sample batch to the object-mode eraser and returns the
    /// accumulated hits.
    ///
    /// The batch is split into probes of at most eight points; every sample is
    /// part of the gesture, so a long sweep hits every object it crosses.
    pub fn update(
        &mut self,
        eraser: &dyn Eraser,
        doc: &dyn DocView,
        samples: &[Sample],
        tolerance: f32,
    ) -> &[Hit] {
        let radius = if tolerance.is_finite() && tolerance > 0.0 {
            tolerance
        } else {
            0.0
        };
        for chunk in samples.chunks(8) {
            let probe = Probe::new(chunk, radius);
            for hit in eraser.hit_test(doc, probe) {
                if !self.hits.iter().any(|existing| existing.id == hit.id) {
                    self.hits.push(hit);
                }
            }
        }
        &self.hits
    }

    /// Appends one pixel path batch and recomputes the swept hits.
    ///
    /// The path limit is checked before mutating the session, so a rejected
    /// batch leaves the previous path and hits untouched.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for a non-finite sample,
    /// [`ApplyError::LimitExceeded`] when the path would exceed
    /// [`MAX_PIXEL_PATH`], and [`ApplyError::Unsupported`] for a non-pixel
    /// session.
    pub fn update_pixel(
        &mut self,
        doc: &dyn DocView,
        samples: &[Sample],
        brushes: &dyn BrushResolver,
    ) -> Result<&[Hit], ApplyError> {
        if samples
            .iter()
            .any(|sample| !sample.x.is_finite() || !sample.y.is_finite())
        {
            return Err(ApplyError::InvalidArgument);
        }
        let hits = {
            let state = self.pixel.as_mut().ok_or(ApplyError::Unsupported)?;
            let new_len = state
                .path
                .len()
                .checked_add(samples.len())
                .ok_or(ApplyError::LimitExceeded { limit: "path" })?;
            if new_len > MAX_PIXEL_PATH {
                return Err(ApplyError::LimitExceeded { limit: "path" });
            }
            state.path.extend_from_slice(samples);
            let (hits, overflowed) =
                pixel_hits_internal(doc, &state.path, state.mode, state.radius, brushes);
            state.overflowed = overflowed;
            hits
        };
        self.hits = hits;
        Ok(&self.hits)
    }

    /// Asks the eraser for one pixel plan over the accumulated hits and path.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::LimitExceeded`] when the hit cap overflowed and
    /// the plugin's own [`ToolError`] otherwise.
    pub fn plan_pixel(
        &self,
        eraser: &dyn Eraser,
        doc: &dyn DocView,
    ) -> Result<EditPlan, ToolError> {
        let state = self.pixel.as_ref().ok_or(ToolError::Internal)?;
        if state.overflowed {
            return Err(ToolError::LimitExceeded);
        }
        eraser.plan_pixel(doc, &self.hits, &state.path, state.mode, state.radius)
    }

    /// Returns the accumulated hits.
    #[must_use]
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// Asks the eraser for one object-level plan over the accumulated hits.
    #[must_use]
    pub fn plan(&self, eraser: &dyn Eraser) -> EditPlan {
        eraser.plan(&self.hits, EraseMode::Object)
    }
}

/// Runs the swept world-space hit-test for one pixel path.
///
/// Only live `Stroke` objects with a resolvable brush and a finite,
/// non-degenerate world transform can be hit. Hits are ordered topmost-first
/// and capped at [`MAX_PIXEL_HITS`].
#[must_use]
pub fn pixel_hits(
    doc: &dyn DocView,
    path: &[Sample],
    mode: EraseMode,
    radius: f32,
    brushes: &dyn BrushResolver,
) -> Vec<Hit> {
    pixel_hits_internal(doc, path, mode, radius, brushes).0
}

/// Runs the swept hit-test and reports whether the hit cap overflowed.
fn pixel_hits_internal(
    doc: &dyn DocView,
    path: &[Sample],
    mode: EraseMode,
    radius: f32,
    brushes: &dyn BrushResolver,
) -> (Vec<Hit>, bool) {
    if !matches!(mode, EraseMode::Split | EraseMode::Mask { .. })
        || !radius.is_finite()
        || radius < 0.0
        || path.is_empty()
        || path
            .iter()
            .any(|sample| !sample.x.is_finite() || !sample.y.is_finite())
    {
        return (Vec::new(), false);
    }
    if matches!(mode, EraseMode::Split) && path.len() < 2 {
        return (Vec::new(), false);
    }
    let path_points: Vec<Vec2> = path
        .iter()
        .map(|sample| Vec2::new(sample.x, sample.y))
        .collect();
    let path_aabb = points_aabb(&path_points);
    let mut hits = Vec::new();
    let mut overflow = false;
    visit_pixel(
        doc,
        ObjId::ROOT,
        &path_points,
        path_aabb,
        mode,
        radius,
        brushes,
        &mut hits,
        &mut overflow,
    );
    (hits, overflow)
}

/// The axis-aligned bounds of a non-empty point list.
fn points_aabb(points: &[Vec2]) -> [f32; 4] {
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for point in points {
        left = min(left, point.x);
        top = min(top, point.y);
        right = max(right, point.x);
        bottom = max(bottom, point.y);
    }
    [left, top, right, bottom]
}

/// The world-space scale of a transform: the larger column length.
fn world_scale(matrix: fastform_api::Mat2x3) -> Option<f32> {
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

/// True when a rectangle expanded by `radius` overlaps an AABB.
fn aabb_overlaps(bounds: fastform_api::Rect, radius: f32, aabb: [f32; 4]) -> bool {
    let left = bounds.x - radius;
    let top = bounds.y - radius;
    let right = bounds.x + bounds.w + radius;
    let bottom = bounds.y + bounds.h + radius;
    !(right < aabb[0] || left > aabb[2] || bottom < aabb[1] || top > aabb[3])
}

/// Walks the tree in reverse draw order (topmost-first) collecting pixel hits.
#[allow(
    clippy::too_many_arguments,
    reason = "the traversal carries the swept path and output buffers without allocating a context struct"
)]
fn visit_pixel(
    doc: &dyn DocView,
    parent: ObjId,
    path: &[Vec2],
    path_aabb: [f32; 4],
    mode: EraseMode,
    radius: f32,
    brushes: &dyn BrushResolver,
    hits: &mut Vec<Hit>,
    overflow: &mut bool,
) {
    for &child in doc.children(parent).iter().rev() {
        visit_pixel(
            doc, child, path, path_aabb, mode, radius, brushes, hits, overflow,
        );
        let Some(record) = doc.object(child) else {
            continue;
        };
        let Payload::Stroke(stroke) = &record.payload else {
            continue;
        };
        if !brushes.resolves(&stroke.brush) {
            continue;
        }
        let transform = world_transform_for(doc, child);
        let Some(scale) = world_scale(transform) else {
            continue;
        };
        let r = radius + 0.5 * stroke.style.size * scale;
        if !r.is_finite() || r < 0.0 {
            continue;
        }
        let bounds = rect_under(parent_world_for(doc, child), record.bounds);
        if !aabb_overlaps(bounds, r, path_aabb) {
            continue;
        }
        let world_samples: Vec<Vec2> = stroke
            .samples
            .iter()
            .map(|sample| transform.transform_point(Vec2::new(sample.x, sample.y)))
            .collect();
        let matched = match mode {
            EraseMode::Split => {
                world_samples.len() >= 2
                    && world_samples.windows(2).any(|segment| {
                        path.windows(2).any(|path_segment| {
                            segment_segment_distance(
                                segment[0],
                                segment[1],
                                path_segment[0],
                                path_segment[1],
                            ) <= r
                        })
                    })
            }
            EraseMode::Mask { .. } => world_samples
                .iter()
                .any(|&point| point_path_distance(point, path) <= r),
            EraseMode::Object | EraseMode::Delete => false,
        };
        if matched {
            if hits.len() < MAX_PIXEL_HITS {
                hits.push(Hit { id: child });
            } else {
                *overflow = true;
            }
        }
    }
}

/// Maps a canonical `Cut.t` back to its sample boundary `k` (`M5`).
///
/// `t` must have the exact bits of `(k as f32) / ((n - 1) as f32)` for some
/// `1 <= k <= n - 1`; otherwise `None`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "canonical boundaries are limited by the stroke sample budget and the f32 formula is the wire contract"
)]
fn canonical_cut_index(t: f32, n: usize) -> Option<u32> {
    if n < 2 || !t.is_finite() || t <= 0.0 || t > 1.0 {
        return None;
    }
    let span = n - 1;
    let scale = span as f32;
    let scaled = t * scale;
    if !scaled.is_finite() {
        return None;
    }
    let center = (scaled + 0.5) as usize;
    let start = center.saturating_sub(2).max(1);
    let end = center.saturating_add(2).min(span);
    if start > end {
        return None;
    }
    for k in start..=end {
        let canonical = (k as f32) / (span as f32);
        if canonical.to_bits() == t.to_bits() {
            return u32::try_from(k).ok();
        }
    }
    None
}

/// Builds the single `ChangeSet` for a plan without applying it.
///
/// Only object-level `EraseOp::Delete` is valid in M4; an empty plan yields a
/// canonical no-op set so the size query stays stable. The hit ids are passed
/// to [`Document::edit_delete`] so the host keeps ownership of the semantic
/// delete and its cascade.
///
/// # Errors
///
/// Returns [`ApplyError::Unsupported`] for M5 split/mask operations, and the
/// errors of [`Document::edit_delete`] for a missing id or a limit overflow.
pub fn plan_to_change_set(doc: &mut Document, plan: &EditPlan) -> Result<ChangeSet, ApplyError> {
    let mut ids: Vec<ObjId> = Vec::new();
    for op in &plan.ops {
        match op {
            EraseOp::Delete { ids: batch } => {
                for &id in batch {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            EraseOp::Split { .. } | EraseOp::Mask { .. } => {
                return Err(ApplyError::Unsupported);
            }
        }
    }
    if ids.is_empty() {
        doc.noop_change_set()
    } else {
        doc.edit_delete(&ids)
    }
}

/// One validated stroke split/mask plan: the original id plus fragment ranges.
struct FragmentPlan {
    /// The original stroke id.
    id: ObjId,
    /// Non-empty sample index ranges `[start, end)`; empty means Remove only.
    fragments: Vec<(usize, usize)>,
}

/// Builds the single pixel `ChangeSet` from a plugin plan without applying it.
///
/// `Split` and `Mask` produce `Op::Remove` for the original stroke followed by
/// `Op::Add` for each fragment in sample order. An empty/no-op plan yields the
/// canonical no-op change set. The document counter is restored if any error
/// happens after an id was allocated.
///
/// # Errors
///
/// Returns [`ApplyError::Unsupported`] for wrong modes or payloads,
/// [`ApplyError::InvalidArgument`] for malformed plans, and
/// [`ApplyError::LimitExceeded`] for any documented pixel limit.
#[allow(
    clippy::too_many_lines,
    reason = "validation and building share the per-stroke z-order and counter-restore invariants; splitting would hide the atomicity boundary"
)]
pub fn plan_pixel_to_change_set(
    doc: &mut Document,
    plan: &EditPlan,
    mode: EraseMode,
    brushes: &dyn BrushResolver,
) -> Result<ChangeSet, ApplyError> {
    let split = match mode {
        EraseMode::Split => true,
        EraseMode::Mask { .. } => false,
        EraseMode::Object | EraseMode::Delete => return Err(ApplyError::Unsupported),
    };
    if doc.poisoned {
        return Err(ApplyError::Poisoned);
    }
    if plan.ops.is_empty() {
        return doc.noop_change_set();
    }

    let mut affected: Vec<FragmentPlan> = Vec::new();
    let mut seen: Vec<ObjId> = Vec::new();
    for op in &plan.ops {
        let id = match op {
            EraseOp::Split { id, .. } if split => *id,
            EraseOp::Mask { id, .. } if !split => *id,
            EraseOp::Delete { .. } | EraseOp::Split { .. } | EraseOp::Mask { .. } => {
                return Err(ApplyError::InvalidArgument);
            }
        };
        if seen.contains(&id) {
            return Err(ApplyError::InvalidArgument);
        }
        seen.push(id);
        if seen.len() > MAX_PIXEL_OBJECTS {
            return Err(ApplyError::LimitExceeded { limit: "objects" });
        }
        let Some(record) = doc.objects.get(&id) else {
            return Err(ApplyError::InvalidArgument);
        };
        let Payload::Stroke(stroke) = &record.payload else {
            return Err(ApplyError::Unsupported);
        };
        if !brushes.resolves(&stroke.brush) {
            return Err(ApplyError::Unsupported);
        }
        let n = stroke.samples.len();
        let fragments = if split {
            let EraseOp::Split { cuts, .. } = op else {
                return Err(ApplyError::InvalidArgument);
            };
            if cuts.len() > MAX_PIXEL_CUTS {
                return Err(ApplyError::LimitExceeded { limit: "cuts" });
            }
            if cuts.is_empty() {
                continue;
            }
            let mut boundaries = Vec::with_capacity(cuts.len());
            for cut in cuts {
                let k = canonical_cut_index(cut.t, n).ok_or(ApplyError::InvalidArgument)?;
                boundaries.push(k as usize);
            }
            boundaries.sort_unstable();
            boundaries.dedup();
            let mut ranges = Vec::with_capacity(boundaries.len() + 1);
            let mut previous = 0_usize;
            for k in boundaries {
                if previous < k {
                    ranges.push((previous, k));
                }
                previous = k;
            }
            if previous < n {
                ranges.push((previous, n));
            }
            if ranges.len() > MAX_PIXEL_FRAGMENTS {
                return Err(ApplyError::LimitExceeded { limit: "fragments" });
            }
            ranges
        } else {
            let EraseOp::Mask { ranges, .. } = op else {
                return Err(ApplyError::InvalidArgument);
            };
            if ranges.len() > MAX_PIXEL_CUTS {
                return Err(ApplyError::LimitExceeded { limit: "ranges" });
            }
            if ranges.is_empty() {
                continue;
            }
            let mut fragments = Vec::new();
            let mut cursor = 0_usize;
            let mut previous_end: Option<u32> = None;
            for range in ranges {
                if range.start >= range.end || range.end as usize > n {
                    return Err(ApplyError::InvalidArgument);
                }
                if let Some(previous_end) = previous_end
                    && range.start < previous_end
                {
                    return Err(ApplyError::InvalidArgument);
                }
                previous_end = Some(range.end);
                let start = range.start as usize;
                let end = range.end as usize;
                if cursor < start {
                    fragments.push((cursor, start));
                }
                cursor = end;
            }
            if cursor < n {
                fragments.push((cursor, n));
            }
            if fragments.len() > MAX_PIXEL_FRAGMENTS {
                return Err(ApplyError::LimitExceeded { limit: "fragments" });
            }
            fragments
        };
        affected.push(FragmentPlan { id, fragments });
    }
    if affected.is_empty() {
        return doc.noop_change_set();
    }
    let total_ops = affected.iter().try_fold(0_usize, |total, item| {
        total
            .checked_add(1)
            .and_then(|count| count.checked_add(item.fragments.len()))
    });
    match total_ops {
        Some(count) if count <= MAX_OPS => {}
        _ => return Err(ApplyError::LimitExceeded { limit: "ops" }),
    }

    let saved_counter = doc.local_actor_counter()?;
    let result = (|| -> Result<ChangeSet, ApplyError> {
        let lamport = doc.next_lamport();
        let actor = doc.local_actor;
        let mut ops = Vec::with_capacity(total_ops.unwrap_or(0));
        for item in &affected {
            let original = doc
                .objects
                .get(&item.id)
                .cloned()
                .ok_or(ApplyError::InvalidArgument)?;
            let Payload::Stroke(stroke) = &original.payload else {
                return Err(ApplyError::Unsupported);
            };
            let samples = stroke.samples.clone();
            let next_pos = {
                let siblings = doc.children(original.parent);
                siblings
                    .iter()
                    .position(|candidate| *candidate == item.id)
                    .and_then(|index| siblings.get(index + 1))
                    .and_then(|next_id| doc.objects.get(next_id))
                    .map(|record| record.pos.clone())
            };
            ops.push(Op::Remove { id: item.id });
            let mut previous_pos: Option<OrderKey> = None;
            for (index, &(start, end)) in item.fragments.iter().enumerate() {
                let new_id = doc.alloc_id()?;
                let pos = if index == 0 {
                    original.pos.clone()
                } else {
                    let previous = previous_pos.as_ref().ok_or(ApplyError::Internal)?;
                    OrderKey::between(Some(previous), next_pos.as_ref())
                        .map_err(|_| ApplyError::LimitExceeded { limit: "order_key" })?
                };
                ops.push(Op::Add {
                    object: ObjectRecord {
                        id: new_id,
                        parent: original.parent,
                        pos: pos.clone(),
                        at: ObjStamp { lamport, actor },
                        transform: original.transform,
                        bounds: original.bounds,
                        payload: Payload::Stroke(StrokePayload {
                            brush: stroke.brush.clone(),
                            seed: stroke.seed,
                            samples: samples[start..end].to_vec(),
                            style: stroke.style.clone(),
                            unknown: stroke.unknown.clone(),
                        }),
                        ext: original.ext.clone(),
                        unknown: original.unknown.clone(),
                    },
                });
                previous_pos = Some(pos);
            }
        }
        let change = doc.local_change_set(
            Origin::User,
            ops,
            None,
            alloc::vec![Precondition::DocRev {
                rev: doc.header.generation,
            }],
        );
        if change.ops.len() > MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        match encode_change_set(&change) {
            Ok(bytes) if bytes.len() <= MAX_CHANGESET_BYTES => Ok(change),
            Ok(_) | Err(CborError::LimitExceeded) => {
                Err(ApplyError::LimitExceeded { limit: "bytes" })
            }
            Err(_) => Err(ApplyError::Malformed),
        }
    })();
    if result.is_err() {
        doc.restore_local_actor_counter(saved_counter);
    }
    result
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::assert_is_empty,
        reason = "tests assert the exact observable result is empty"
    )]

    extern crate std;

    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec;
    use alloc::vec::Vec;

    use super::{
        EraserSession, MAX_PIXEL_CUTS, MAX_PIXEL_FRAGMENTS, MAX_PIXEL_HITS, MAX_PIXEL_OBJECTS,
        MAX_PIXEL_PATH, aabb_overlaps, canonical_cut_index, pixel_hits, plan_pixel_to_change_set,
        plan_to_change_set, point_path_distance,
    };
    use crate::{ApplyError, Document};
    use fastform_api::{
        ActorId, ActorRecord, Cut, DecodedDocument, DocView, DocumentHeader, DocumentId, EditPlan,
        EmbeddedPayload, EraseMode, EraseOp, Eraser, EraserId, Hit, ImagePayload, Mat2x3,
        MediaType, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Payload, PluginId, PluginRef,
        PrefixVersion, Probe, Range, Rect, ResourceId, Sample, Sampling, StrokePayload,
        StrokeStyle, ToolError, parent_world_for, rect_under, world_transform_for,
    };
    use fastform_math::{Vec2, max, min, point_segment_distance, segment_segment_distance};
    use proptest::prelude::*;

    const BRUSH_ID: &str = "com.fastform.brush.pencil";

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn id(counter: u64) -> ObjId {
        ObjId::new(actor(), counter).expect("valid object id")
    }

    fn key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
    }

    fn brush() -> PluginRef {
        PluginRef {
            id: PluginId::new(BRUSH_ID).expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        }
    }

    fn unknown_brush() -> PluginRef {
        PluginRef {
            id: PluginId::new("com.example.unknown").expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        }
    }

    fn header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([7; 16]),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: actor(),
                name: None,
                color: None,
                next_counter: 1_000,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        }
    }

    fn sample(x: f32, y: f32) -> Sample {
        Sample::new(x, y, 0.5, 0.0, 0.0, 0)
    }

    fn style(size: f32) -> StrokeStyle {
        StrokeStyle {
            size,
            color: fastform_api::Color(0xff00_0000),
            opacity: 1.0,
            extra: Vec::new(),
        }
    }

    fn bounds_for(samples: &[Sample], transform: Mat2x3) -> Rect {
        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for sample in samples {
            let point = transform.transform_point(Vec2::new(sample.x, sample.y));
            left = left.min(point.x);
            top = top.min(point.y);
            right = right.max(point.x);
            bottom = bottom.max(point.y);
        }
        Rect::new(left, top, right - left, bottom - top)
    }

    fn stroke_with_brush(
        counter: u64,
        parent: ObjId,
        pos: &str,
        transform: Mat2x3,
        samples: Vec<Sample>,
        size: f32,
        brush_ref: PluginRef,
    ) -> ObjectRecord {
        let bounds = bounds_for(&samples, transform);
        ObjectRecord {
            id: id(counter),
            parent,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform,
            bounds,
            payload: Payload::Stroke(StrokePayload {
                brush: brush_ref,
                seed: 7,
                samples,
                style: style(size),
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn stroke_record(
        counter: u64,
        parent: ObjId,
        pos: &str,
        transform: Mat2x3,
        samples: Vec<Sample>,
        size: f32,
    ) -> ObjectRecord {
        stroke_with_brush(counter, parent, pos, transform, samples, size, brush())
    }

    fn group_record(
        counter: u64,
        parent: ObjId,
        pos: &str,
        transform: Mat2x3,
        bounds: Rect,
    ) -> ObjectRecord {
        ObjectRecord {
            id: id(counter),
            parent,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform,
            bounds,
            payload: Payload::Group(fastform_api::GroupPayload {
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn image_record(counter: u64, pos: &str, bounds: Rect) -> ObjectRecord {
        ObjectRecord {
            id: id(counter),
            parent: ObjId::ROOT,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds,
            payload: Payload::Image(ImagePayload {
                resource: ResourceId::new([1; 32]),
                natural: [10, 10],
                sampling: Sampling::Linear,
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn embedded_record(counter: u64, pos: &str, bounds: Rect) -> ObjectRecord {
        ObjectRecord {
            id: id(counter),
            parent: ObjId::ROOT,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds,
            payload: Payload::Embedded(EmbeddedPayload {
                media_type: MediaType::new("application/pdf").expect("valid media type"),
                provider: None,
                resource: ResourceId::new([2; 32]),
                natural: [10, 10],
                poster: None,
                settings: Vec::new(),
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn open(objects: Vec<ObjectRecord>) -> Document {
        let decoded = DecodedDocument {
            header: header(),
            objects,
            tombstones: Vec::new(),
            resources: Vec::new(),
            unknown: Vec::new(),
        };
        Document::from_decoded(decoded, Vec::new()).expect("fixture document opens")
    }

    fn known_resolver() -> impl Fn(&PluginRef) -> bool {
        |candidate: &PluginRef| {
            candidate.id == brush().id && candidate.version == PrefixVersion::new(0, 1, 0)
        }
    }

    type Snapshot = (Vec<u8>, u64, u64, crate::HistoryState);

    fn snapshot(doc: &Document) -> Snapshot {
        let (decoded, _) = doc.to_decoded();
        (
            fastform_api::encode_document(&decoded).expect("document encodes"),
            doc.generation(),
            doc.local_actor_counter().expect("local actor counter"),
            doc.history_state(),
        )
    }

    fn assert_unchanged(doc: &Document, before: &Snapshot) {
        assert_eq!(&snapshot(doc), before);
    }

    fn apply_change(doc: &mut Document, change: &fastform_api::ChangeSet) {
        doc.apply(change).expect("pixel change applies");
        doc.debug_check().expect("document invariants hold");
    }

    fn fragments_of(change: &fastform_api::ChangeSet) -> Vec<ObjectRecord> {
        change
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Add { object } => Some(object.clone()),
                _ => None,
            })
            .collect()
    }

    fn fragment_range(original: &[Sample], fragment: &[Sample]) -> (usize, usize) {
        assert!(!fragment.is_empty(), "fragments are never empty");
        let start = original
            .windows(fragment.len())
            .position(|window| window == fragment)
            .expect("fragment samples are a contiguous slice of the original");
        (start, start + fragment.len())
    }

    fn assert_fragment_inherits(original: &ObjectRecord, fragment: &ObjectRecord) {
        assert_eq!(fragment.parent, original.parent);
        assert_eq!(fragment.transform, original.transform);
        assert_eq!(fragment.bounds, original.bounds);
        assert_eq!(fragment.ext, original.ext);
        assert_eq!(fragment.unknown, original.unknown);
        let (Payload::Stroke(source), Payload::Stroke(copy)) =
            (&original.payload, &fragment.payload)
        else {
            panic!("both records are strokes");
        };
        assert_eq!(copy.brush, source.brush);
        assert_eq!(copy.seed, source.seed);
        assert_eq!(copy.style, source.style);
        assert_eq!(copy.unknown, source.unknown);
    }

    fn canonical_t(k: usize, n: usize) -> f32 {
        let numerator = f32::from(u16::try_from(k).expect("small boundary"));
        let denominator = f32::from(u16::try_from(n - 1).expect("small sample count"));
        numerator / denominator
    }

    fn world_scale(matrix: Mat2x3) -> Option<f32> {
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

    #[allow(
        clippy::too_many_lines,
        reason = "the test reference oracle mirrors the split/mask model in one readable function"
    )]
    fn reference_plan(
        doc: &dyn DocView,
        hits: &[Hit],
        path: &[Sample],
        mode: EraseMode,
        radius: f32,
    ) -> EditPlan {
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
            let Some(scale) = world_scale(world_transform_for(doc, hit.id)) else {
                continue;
            };
            let r = radius + 0.5 * stroke.style.size * scale;
            if !r.is_finite() {
                continue;
            }
            let world_transform = world_transform_for(doc, hit.id);
            let world_samples: Vec<Vec2> = stroke
                .samples
                .iter()
                .map(|sample| world_transform.transform_point(Vec2::new(sample.x, sample.y)))
                .collect();
            let path_points: Vec<Vec2> = path.iter().map(|s| Vec2::new(s.x, s.y)).collect();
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
                                t: canonical_t(k, n),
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
                    let covered: Vec<bool> = world_samples
                        .iter()
                        .map(|&point| {
                            let distance = if path_points.len() == 1 {
                                point_segment_distance(point, path_points[0], path_points[0])
                            } else {
                                path_points
                                    .windows(2)
                                    .map(|segment| {
                                        point_segment_distance(point, segment[0], segment[1])
                                    })
                                    .fold(f32::INFINITY, min)
                            };
                            distance <= r
                        })
                        .collect();
                    let mut ranges = Vec::new();
                    let mut index = 0;
                    while index < covered.len() {
                        if covered[index] {
                            let start = index;
                            while index < covered.len() && covered[index] {
                                index += 1;
                            }
                            ranges.push(Range {
                                start: u32::try_from(start).expect("fits"),
                                end: u32::try_from(index).expect("fits"),
                            });
                        } else {
                            index += 1;
                        }
                    }
                    if !ranges.is_empty() {
                        ops.push(EraseOp::Mask { id: hit.id, ranges });
                    }
                }
                _ => {
                    return EditPlan {
                        ops: Vec::new(),
                        confidence: 1.0,
                    };
                }
            }
        }
        EditPlan {
            ops,
            confidence: 1.0,
        }
    }

    struct ReferenceEraser;

    impl Eraser for ReferenceEraser {
        fn id(&self) -> EraserId {
            EraserId("test.reference")
        }

        fn hit_test(&self, _doc: &dyn DocView, _probe: Probe) -> Vec<Hit> {
            Vec::new()
        }

        fn plan(&self, _hits: &[Hit], _mode: EraseMode) -> EditPlan {
            EditPlan {
                ops: Vec::new(),
                confidence: 0.0,
            }
        }

        fn supports_pixel(&self, mode: EraseMode) -> bool {
            matches!(mode, EraseMode::Split | EraseMode::Mask { .. })
        }

        fn plan_pixel(
            &self,
            doc: &dyn DocView,
            hits: &[Hit],
            path: &[Sample],
            mode: EraseMode,
            radius: f32,
        ) -> Result<EditPlan, ToolError> {
            Ok(reference_plan(doc, hits, path, mode, radius))
        }
    }

    fn plan_for_one(
        doc: &Document,
        path: &[Sample],
        mode: EraseMode,
        radius: f32,
    ) -> (Vec<Hit>, EditPlan) {
        let resolver = known_resolver();
        let hits = pixel_hits(doc, path, mode, radius, &resolver);
        let plan = ReferenceEraser
            .plan_pixel(doc, &hits, path, mode, radius)
            .expect("reference plan");
        (hits, plan)
    }

    #[test]
    fn pixel_split_cuts_centerline_segments_and_partitions_samples() {
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![
                sample(0.0, 0.0),
                sample(10.0, 0.0),
                sample(20.0, 0.0),
                sample(30.0, 0.0),
            ],
            0.2,
        )]);
        let original = match &doc.objects[&id(2)].payload {
            Payload::Stroke(stroke) => stroke.samples.clone(),
            _ => panic!("fixture is a stroke"),
        };
        let path = [sample(15.0, -5.0), sample(15.0, 5.0)];
        let mode = EraseMode::Split;
        let (hits, plan) = plan_for_one(&doc, &path, mode, 0.5);
        assert_eq!(hits, vec![Hit { id: id(2) }]);
        assert_eq!(plan.ops.len(), 1);
        let resolver = known_resolver();
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver).expect("plan builds");
        assert_eq!(change.ops.len(), 3, "one Remove and two Adds");
        assert!(matches!(change.ops[0], Op::Remove { id: hit } if hit == id(2)));
        let fragments = fragments_of(&change);
        assert_eq!(fragments.len(), 2);
        let mut ranges = Vec::new();
        for fragment in &fragments {
            let Payload::Stroke(stroke) = &fragment.payload else {
                panic!("fragment is a stroke");
            };
            ranges.push(fragment_range(&original, &stroke.samples));
            assert_fragment_inherits(&doc.objects[&id(2)], fragment);
        }
        assert_eq!(ranges, vec![(0, 2), (2, 4)]);
        assert!(
            !fragments.iter().any(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    return false;
                };
                let range = fragment_range(&original, &stroke.samples);
                range.0 <= 1 && range.1 >= 3
            }),
            "the crossed centerline segment disappears"
        );
        apply_change(&mut doc, &change);
        assert_eq!(doc.object_count(), 2);
    }

    #[test]
    fn pixel_mask_removes_covered_ranges_and_partitions_uncovered() {
        let samples = vec![
            sample(0.0, 0.0),
            sample(10.0, 0.0),
            sample(20.0, 0.0),
            sample(30.0, 0.0),
            sample(40.0, 0.0),
            sample(50.0, 0.0),
        ];
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples.clone(),
            0.2,
        )]);
        let mode = EraseMode::Mask { strength: 1.0 };
        // A trail along the stroke covers samples 1, 2, 3 only.
        let path = [sample(5.0, 0.0), sample(35.0, 0.0)];
        let (hits, plan) = plan_for_one(&doc, &path, mode, 0.5);
        assert_eq!(hits, vec![Hit { id: id(2) }]);
        let resolver = known_resolver();
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver).expect("plan builds");
        let fragments = fragments_of(&change);
        let ranges: Vec<(usize, usize)> = fragments
            .iter()
            .map(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    panic!("fragment is a stroke");
                };
                fragment_range(&samples, &stroke.samples)
            })
            .collect();
        assert_eq!(ranges, vec![(0, 1), (4, 6)]);
        for fragment in &fragments {
            assert_fragment_inherits(&doc.objects[&id(2)], fragment);
        }
        apply_change(&mut doc, &change);
        assert_eq!(doc.object_count(), 2);

        // Full coverage yields only Remove.
        let mut full = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples,
            0.2,
        )]);
        let cover_path = [sample(-10.0, 0.0), sample(60.0, 0.0)];
        let (_, full_plan) = plan_for_one(&full, &cover_path, mode, 0.5);
        let change =
            plan_pixel_to_change_set(&mut full, &full_plan, mode, &resolver).expect("plan builds");
        assert_eq!(change.ops, vec![Op::Remove { id: id(2) }]);
        apply_change(&mut full, &change);
        assert_eq!(full.object_count(), 0);
    }

    #[test]
    fn pixel_mask_single_tap_covers_samples_within_radius() {
        let samples = vec![
            sample(0.0, 0.0),
            sample(4.0, 0.0),
            sample(5.0, 0.0),
            sample(6.0, 0.0),
            sample(10.0, 0.0),
        ];
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples.clone(),
            2.0,
        )]);
        let mode = EraseMode::Mask { strength: 1.0 };
        // radius 1.0 + 0.5 * size 2.0 = 2.0 around the single tap point.
        let path = [sample(5.0, 0.0)];
        let (hits, plan) = plan_for_one(&doc, &path, mode, 1.0);
        assert_eq!(hits, vec![Hit { id: id(2) }]);
        let resolver = known_resolver();
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver).expect("plan builds");
        let fragments = fragments_of(&change);
        let ranges: Vec<(usize, usize)> = fragments
            .iter()
            .map(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    panic!("fragment is a stroke");
                };
                fragment_range(&samples, &stroke.samples)
            })
            .collect();
        assert_eq!(ranges, vec![(0, 1), (4, 5)]);
        apply_change(&mut doc, &change);
        assert_eq!(doc.object_count(), 2);
    }

    #[test]
    fn pixel_split_single_tap_is_noop() {
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(0.0, 0.0), sample(10.0, 0.0)],
            2.0,
        )]);
        let before = snapshot(&doc);
        let mode = EraseMode::Split;
        let path = [sample(5.0, 0.0)];
        let (hits, plan) = plan_for_one(&doc, &path, mode, 1.0);
        assert_eq!(hits, Vec::new());
        assert_eq!(plan.ops, Vec::new());
        let resolver = known_resolver();
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver).expect("noop builds");
        assert_eq!(change.ops, Vec::new());
        apply_change(&mut doc, &change);
        assert_unchanged(&doc, &before);

        // A one-sample stroke cannot be split even with a two-point trail.
        let mut single = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(5.0, 0.0)],
            2.0,
        )]);
        let single_before = snapshot(&single);
        let (hits, plan) = plan_for_one(&single, &[sample(0.0, 0.0), sample(10.0, 0.0)], mode, 1.0);
        assert_eq!(hits, Vec::new());
        assert_eq!(plan.ops, Vec::new());
        let change =
            plan_pixel_to_change_set(&mut single, &plan, mode, &resolver).expect("noop builds");
        apply_change(&mut single, &change);
        assert_unchanged(&single, &single_before);
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

        #[test]
        fn pixel_split_mask_partition_property(
            n in 2usize..=12,
            points in proptest::collection::vec((-20.0_f32..=120.0, -20.0_f32..=20.0), 1..=5),
            split in any::<bool>(),
        ) {
            let samples: Vec<Sample> = (0..n)
                .map(|index| sample(f32::from(u16::try_from(index).expect("small")) * 10.0, 0.0))
                .collect();
            let path: Vec<Sample> = points.iter().map(|&(x, y)| sample(x, y)).collect();
            let mode = if split {
                EraseMode::Split
            } else {
                EraseMode::Mask { strength: 1.0 }
            };
            let mut doc = open(vec![stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                samples.clone(),
                2.0,
            )]);
            let original = doc.objects[&id(2)].clone();
            let before = snapshot(&doc);
            let resolver = known_resolver();
            let hits = pixel_hits(&doc, &path, mode, 1.0, &resolver);
            let plan = ReferenceEraser
                .plan_pixel(&doc, &hits, &path, mode, 1.0)
                .expect("reference plan");
            let change = plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver);
            if let Ok(change) = change {
                if plan.ops.is_empty() {
                    prop_assert!(change.ops.is_empty());
                } else {
                    let first_removed = change
                        .ops
                        .first()
                        .is_some_and(|op| matches!(op, Op::Remove { id: removed } if *removed == id(2)));
                    prop_assert!(first_removed);
                    let fragments = fragments_of(&change);
                    let mut ranges = Vec::new();
                    for fragment in &fragments {
                        let Payload::Stroke(stroke) = &fragment.payload else {
                            panic!("fragment must be a stroke");
                        };
                        assert_fragment_inherits(&original, fragment);
                        ranges.push(fragment_range(&samples, stroke.samples.as_slice()));
                    }
                    let mut cursor = 0_usize;
                    for &(start, end) in &ranges {
                        prop_assert!(start < end);
                        prop_assert!(start >= cursor);
                        prop_assert!(end <= n);
                        cursor = end;
                    }
                    let covered: usize = ranges.iter().map(|&(start, end)| end - start).sum();
                    if split {
                        prop_assert_eq!(covered, n, "Split keeps every sample");
                        if !ranges.is_empty() {
                            prop_assert_eq!(ranges[0].0, 0);
                            prop_assert_eq!(ranges[ranges.len() - 1].1, n);
                        }
                    } else {
                        prop_assert!(covered < n, "Mask removes at least one covered sample");
                    }
                    apply_change(&mut doc, &change);
                }
            } else {
                assert_unchanged(&doc, &before);
            }
        }
    }

    #[test]
    fn pixel_split_and_mask_are_distinct_for_crossing_trail() {
        let samples = vec![sample(0.0, 0.0), sample(10.0, 0.0)];
        let path = [sample(5.0, -5.0), sample(5.0, 5.0)];
        let resolver = known_resolver();

        let mut split_doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples.clone(),
            0.2,
        )]);
        let split_mode = EraseMode::Split;
        let (_, split_plan) = plan_for_one(&split_doc, &path, split_mode, 0.5);
        assert_eq!(split_plan.ops.len(), 1);
        let split_change =
            plan_pixel_to_change_set(&mut split_doc, &split_plan, split_mode, &resolver)
                .expect("split builds");
        assert_eq!(split_change.ops.len(), 3);
        apply_change(&mut split_doc, &split_change);
        assert_eq!(split_doc.object_count(), 2);

        let mut mask_doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples,
            0.2,
        )]);
        let mask_mode = EraseMode::Mask { strength: 1.0 };
        let before = snapshot(&mask_doc);
        let (_, mask_plan) = plan_for_one(&mask_doc, &path, mask_mode, 0.5);
        assert!(
            mask_plan.ops.is_empty(),
            "no sample is inside the crossing radius"
        );
        let mask_change = plan_pixel_to_change_set(&mut mask_doc, &mask_plan, mask_mode, &resolver)
            .expect("noop builds");
        assert_eq!(mask_change.ops, Vec::new());
        apply_change(&mut mask_doc, &mask_change);
        assert_unchanged(&mask_doc, &before);
    }

    #[test]
    fn pixel_split_cut_t_boundary_mapping_is_exact_bits() {
        let n = 5_usize;
        for k in 1..n {
            let t = canonical_t(k, n);
            assert_eq!(
                canonical_cut_index(t, n),
                Some(u32::try_from(k).expect("fits"))
            );
        }
        // A one-ulp neighbour is not canonical.
        let t2 = canonical_t(2, n);
        assert_eq!(
            canonical_cut_index(f32::from_bits(t2.to_bits() + 1), n),
            None
        );
        assert_eq!(canonical_cut_index(f32::NAN, n), None);
        assert_eq!(canonical_cut_index(canonical_t(1, 1), 1), None);

        let samples = vec![
            sample(0.0, 0.0),
            sample(10.0, 0.0),
            sample(20.0, 0.0),
            sample(30.0, 0.0),
            sample(40.0, 0.0),
        ];
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples.clone(),
            0.2,
        )]);
        // Unsorted with a duplicate; core normalises to boundaries 1, 2, 3.
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: vec![
                    Cut {
                        t: canonical_t(3, n),
                    },
                    Cut {
                        t: canonical_t(1, n),
                    },
                    Cut {
                        t: canonical_t(3, n),
                    },
                    Cut {
                        t: canonical_t(2, n),
                    },
                ],
            }],
            confidence: 1.0,
        };
        let resolver = known_resolver();
        let change = plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver)
            .expect("canonical cuts build");
        let fragments = fragments_of(&change);
        let ranges: Vec<(usize, usize)> = fragments
            .iter()
            .map(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    panic!("stroke fragment");
                };
                fragment_range(&samples, &stroke.samples)
            })
            .collect();
        assert_eq!(ranges, vec![(0, 1), (1, 2), (2, 3), (3, 5)]);

        // n < 2 cannot carry a cut.
        let mut single = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(0.0, 0.0)],
            0.2,
        )]);
        let before = snapshot(&single);
        let bad = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: vec![Cut { t: 1.0 }],
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut single, &bad, EraseMode::Split, &resolver),
            Err(ApplyError::InvalidArgument)
        );
        assert_unchanged(&single, &before);
    }

    #[test]
    fn pixel_split_cut_t_rejects_noncanonical_t() {
        let samples = vec![
            sample(0.0, 0.0),
            sample(10.0, 0.0),
            sample(20.0, 0.0),
            sample(30.0, 0.0),
        ];
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples,
            0.2,
        )]);
        let resolver = known_resolver();
        for t in [0.3_f32, f32::NAN, -0.5, 1.5, 0.0] {
            let before = snapshot(&doc);
            let plan = EditPlan {
                ops: vec![EraseOp::Split {
                    id: id(2),
                    cuts: vec![Cut { t }],
                }],
                confidence: 1.0,
            };
            assert_eq!(
                plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver),
                Err(ApplyError::InvalidArgument),
                "t={t} is not canonical"
            );
            assert_unchanged(&doc, &before);
        }
    }

    #[test]
    fn pixel_sparse_and_fast_path_does_not_skip_objects() {
        let mut doc = open(vec![
            stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                vec![sample(10.0, 0.0), sample(10.0, 2.0)],
                0.2,
            ),
            stroke_record(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                vec![sample(150.0, 0.0), sample(150.0, 2.0)],
                0.2,
            ),
        ]);
        let mode = EraseMode::Split;
        let path = [sample(0.0, 0.0), sample(200.0, 0.0)];
        let (hits, plan) = plan_for_one(&doc, &path, mode, 0.5);
        let hit_ids: Vec<ObjId> = hits.iter().map(|hit| hit.id).collect();
        assert_eq!(
            hit_ids,
            vec![id(3), id(2)],
            "both distant objects are swept"
        );
        assert_eq!(plan.ops.len(), 2);
        let resolver = known_resolver();
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver).expect("plan builds");
        assert_eq!(change.ops.len(), 6, "two Removes and four Adds");
        apply_change(&mut doc, &change);
        assert_eq!(doc.object_count(), 4);
    }

    #[test]
    fn pixel_crossing_trail_splits_multiple_times() {
        let samples = vec![
            sample(0.0, 0.0),
            sample(10.0, 0.0),
            sample(20.0, 0.0),
            sample(30.0, 0.0),
            sample(40.0, 0.0),
        ];
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples.clone(),
            0.2,
        )]);
        let zigzag = [
            sample(5.0, -5.0),
            sample(5.0, 5.0),
            sample(15.0, 5.0),
            sample(15.0, -5.0),
            sample(25.0, -5.0),
            sample(25.0, 5.0),
            sample(35.0, 5.0),
            sample(35.0, -5.0),
        ];
        let mode = EraseMode::Split;
        let (hits, plan) = plan_for_one(&doc, &zigzag, mode, 0.5);
        assert_eq!(hits, vec![Hit { id: id(2) }]);
        assert_eq!(plan.ops.len(), 1);
        let resolver = known_resolver();
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver).expect("plan builds");
        let fragments = fragments_of(&change);
        assert_eq!(fragments.len(), 5);
        let ranges: Vec<(usize, usize)> = fragments
            .iter()
            .map(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    panic!("fragment stroke");
                };
                fragment_range(&samples, &stroke.samples)
            })
            .collect();
        assert_eq!(ranges, vec![(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]);
    }

    fn grouped_doc() -> (Document, ObjId, ObjId, Mat2x3) {
        // translate(100,50) * rotate90 * scale(2,3)
        let scale = Mat2x3::new([2.0, 0.0, 0.0, 0.0, 3.0, 0.0]);
        let rotate = Mat2x3::new([0.0, -1.0, 0.0, 1.0, 0.0, 0.0]);
        let translate = Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]);
        let group_transform = translate.compose(rotate).compose(scale);
        let group_id = id(2);
        let stroke_id = id(3);
        let group = group_record(
            group_id.counter(),
            ObjId::ROOT,
            "A",
            group_transform,
            Rect::new(0.0, 0.0, 20.0, 20.0),
        );
        let stroke = stroke_record(
            3,
            group_id,
            "A",
            Mat2x3::IDENTITY,
            vec![
                sample(0.0, 0.0),
                sample(10.0, 0.0),
                sample(20.0, 0.0),
                sample(30.0, 0.0),
            ],
            2.0,
        );
        (
            open(vec![group, stroke]),
            group_id,
            stroke_id,
            group_transform,
        )
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "the grouped-world comparison keeps both fixture documents and assertions together"
    )]
    fn pixel_eraser_world_space_rotation_nonuniform_scale_groups() {
        let (mut grouped, group_id, stroke_id, transform) = grouped_doc();
        // World samples of local x=0,10,20,30 at y=0: (100,50), (100,70), (100,90), (100,110).
        let world_first = transform.transform_point(Vec2::new(0.0, 0.0));
        let world_second = transform.transform_point(Vec2::new(10.0, 0.0));
        let world_third = transform.transform_point(Vec2::new(20.0, 0.0));
        assert_eq!(world_first, Vec2::new(100.0, 50.0));
        assert_eq!(world_second, Vec2::new(100.0, 70.0));
        assert_eq!(world_third, Vec2::new(100.0, 90.0));
        let resolver = known_resolver();
        let radius = 1.0;
        let mode = EraseMode::Mask { strength: 1.0 };
        // r = 1.0 + 0.5 * 2.0 * 3.0 = 4.0; tap 3 pt away covers sample 0 only.
        let tap = [sample(103.0, 50.0)];
        let hits = pixel_hits(&grouped, &tap, mode, radius, &resolver);
        assert_eq!(hits, vec![Hit { id: stroke_id }]);
        let plan = ReferenceEraser
            .plan_pixel(&grouped, &hits, &tap, mode, radius)
            .expect("plan");
        let change =
            plan_pixel_to_change_set(&mut grouped, &plan, mode, &resolver).expect("builds");
        let fragments = fragments_of(&change);
        assert_eq!(fragments.len(), 1);
        assert_eq!(fragments[0].parent, group_id);
        let Payload::Stroke(stroke) = &fragments[0].payload else {
            panic!("fragment stroke");
        };
        assert_eq!(stroke.samples.len(), 3, "sample 0 is masked, rest kept");

        // Equivalent root-level world stroke with effective world size 6.
        let world_samples = vec![
            sample(100.0, 50.0),
            sample(100.0, 70.0),
            sample(100.0, 90.0),
            sample(100.0, 110.0),
        ];
        let mut world_doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            world_samples.clone(),
            6.0,
        )]);
        let world_hits = pixel_hits(&world_doc, &tap, mode, radius, &resolver);
        assert_eq!(world_hits, vec![Hit { id: id(2) }]);
        let world_plan = ReferenceEraser
            .plan_pixel(&world_doc, &world_hits, &tap, mode, radius)
            .expect("plan");
        let world_change =
            plan_pixel_to_change_set(&mut world_doc, &world_plan, mode, &resolver).expect("builds");
        let world_fragments = fragments_of(&world_change);
        let world_ranges: Vec<(usize, usize)> = world_fragments
            .iter()
            .map(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    panic!("stroke fragment");
                };
                fragment_range(&world_samples, &stroke.samples)
            })
            .collect();
        assert_eq!(world_ranges, vec![(1, 4)]);

        // Split across a world segment: the same cut boundary appears in both.
        let split_path = [sample(90.0, 80.0), sample(110.0, 80.0)];
        let split_mode = EraseMode::Split;
        let (_, compiled) = plan_for_one(&grouped, &split_path, split_mode, radius);
        let grouped_ranges: Vec<(usize, usize)> = {
            let change = plan_pixel_to_change_set(&mut grouped, &compiled, split_mode, &resolver)
                .expect("grouped split builds");
            fragments_of(&change)
                .iter()
                .map(|fragment| {
                    let Payload::Stroke(stroke) = &fragment.payload else {
                        panic!("stroke fragment");
                    };
                    let original = match &grouped.objects[&stroke_id].payload {
                        Payload::Stroke(stroke) => stroke.samples.clone(),
                        _ => panic!("stroke"),
                    };
                    fragment_range(&original, &stroke.samples)
                })
                .collect()
        };
        assert_eq!(grouped_ranges, vec![(0, 2), (2, 4)]);
        let mut world_split_doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            world_samples.clone(),
            6.0,
        )]);
        let (_, world_split_plan) = plan_for_one(&world_split_doc, &split_path, split_mode, radius);
        let world_split = plan_pixel_to_change_set(
            &mut world_split_doc,
            &world_split_plan,
            split_mode,
            &resolver,
        )
        .expect("world split builds");
        let world_split_ranges: Vec<(usize, usize)> = fragments_of(&world_split)
            .iter()
            .map(|fragment| {
                let Payload::Stroke(stroke) = &fragment.payload else {
                    panic!("stroke fragment");
                };
                fragment_range(&world_samples, &stroke.samples)
            })
            .collect();
        assert_eq!(world_split_ranges, grouped_ranges);
    }

    #[test]
    fn pixel_eraser_fragment_bounds_are_parent_space() {
        let (mut doc, group_id, stroke_id, _) = grouped_doc();
        let original = doc.objects[&stroke_id].clone();
        let original_world = rect_under(parent_world_for(&doc, stroke_id), original.bounds);
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: stroke_id,
                cuts: vec![Cut {
                    t: canonical_t(2, 4),
                }],
            }],
            confidence: 1.0,
        };
        let resolver = known_resolver();
        let change = plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver)
            .expect("plan builds");
        apply_change(&mut doc, &change);
        let fragments: Vec<ObjectRecord> = doc
            .objects
            .values()
            .filter(|record| record.parent == group_id && record.id != stroke_id)
            .cloned()
            .collect();
        assert_eq!(fragments.len(), 2);
        for fragment in fragments {
            assert_eq!(
                fragment.bounds, original.bounds,
                "parent-space bounds copied"
            );
            let world = rect_under(parent_world_for(&doc, fragment.id), fragment.bounds);
            assert_eq!(world, original_world);
        }
    }

    #[test]
    fn pixel_split_preserves_z_order() {
        let mut doc = open(vec![
            stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                vec![sample(0.0, 0.0), sample(10.0, 0.0)],
                0.2,
            ),
            stroke_record(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                vec![sample(0.0, 0.0), sample(10.0, 0.0), sample(20.0, 0.0)],
                0.2,
            ),
            stroke_record(
                4,
                ObjId::ROOT,
                "C",
                Mat2x3::IDENTITY,
                vec![sample(0.0, 0.0), sample(10.0, 0.0)],
                0.2,
            ),
        ]);
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(3),
                cuts: vec![
                    Cut {
                        t: canonical_t(1, 3),
                    },
                    Cut {
                        t: canonical_t(2, 3),
                    },
                ],
            }],
            confidence: 1.0,
        };
        let resolver = known_resolver();
        let change = plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver)
            .expect("plan builds");
        let original_pos = doc.objects[&id(3)].pos.clone();
        apply_change(&mut doc, &change);
        let children = doc.children(ObjId::ROOT).to_vec();
        assert_eq!(children.len(), 5);
        assert_eq!(children[0], id(2));
        assert_eq!(children[4], id(4));
        assert_eq!(doc.objects[&children[1]].pos, original_pos);
        for index in 1..=3 {
            assert!(
                matches!(&doc.objects[&children[index]].payload, Payload::Stroke(stroke) if stroke.samples.len() == 1),
                "the fragments form one contiguous block"
            );
        }
        // Neighbour keys are unchanged.
        assert_eq!(doc.objects[&id(2)].pos, key("A"));
        assert_eq!(doc.objects[&id(4)].pos, key("C"));
    }

    #[test]
    fn pixel_eraser_limit_exceeded_leaves_document_unchanged() {
        let resolver = known_resolver();
        let mask = EraseMode::Mask { strength: 1.0 };
        let split = EraseMode::Split;

        // > 64 fragments on one object.
        let samples: Vec<Sample> = (0..132)
            .map(|index| sample(f32::from(u16::try_from(index).expect("fits")) * 10.0, 0.0))
            .collect();
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            samples,
            0.2,
        )]);
        let ranges: Vec<Range> = (0..132)
            .step_by(2)
            .map(|index| Range {
                start: u32::try_from(index + 1).expect("fits"),
                end: u32::try_from(index + 2).expect("fits"),
            })
            .collect();
        let plan = EditPlan {
            ops: vec![EraseOp::Mask { id: id(2), ranges }],
            confidence: 1.0,
        };
        let before = snapshot(&doc);
        assert!(matches!(
            plan_pixel_to_change_set(&mut doc, &plan, mask, &resolver),
            Err(ApplyError::LimitExceeded { .. })
        ));
        assert_unchanged(&doc, &before);

        // > 256 objects in one gesture.
        let mut objects = Vec::new();
        let mut ops = Vec::new();
        for index in 0..257_u64 {
            let counter = index + 2;
            objects.push(stroke_record(
                counter,
                ObjId::ROOT,
                &format!("{index:04}"),
                Mat2x3::IDENTITY,
                vec![sample(0.0, 0.0), sample(10.0, 0.0)],
                0.2,
            ));
            ops.push(EraseOp::Mask {
                id: id(counter),
                ranges: vec![Range { start: 0, end: 1 }],
            });
        }
        let mut many = open(objects);
        let before = snapshot(&many);
        let plan = EditPlan {
            ops,
            confidence: 1.0,
        };
        assert!(matches!(
            plan_pixel_to_change_set(&mut many, &plan, mask, &resolver),
            Err(ApplyError::LimitExceeded { .. })
        ));
        assert_unchanged(&many, &before);

        // > 4096 ops while every per-object limit holds.
        let mut objects = Vec::new();
        let mut ops = Vec::new();
        for index in 0..65_u64 {
            let counter = index + 2;
            let samples = (0..64_u64)
                .map(|sample_index| {
                    sample(
                        f32::from(u16::try_from(sample_index).expect("fits")) * 10.0,
                        0.0,
                    )
                })
                .collect();
            objects.push(stroke_record(
                counter,
                ObjId::ROOT,
                &format!("{index:04}"),
                Mat2x3::IDENTITY,
                samples,
                0.2,
            ));
            let cuts = (1..64_usize)
                .map(|k| Cut {
                    t: canonical_t(k, 64),
                })
                .collect();
            ops.push(EraseOp::Split {
                id: id(counter),
                cuts,
            });
        }
        let mut wide = open(objects);
        let before = snapshot(&wide);
        let plan = EditPlan {
            ops,
            confidence: 1.0,
        };
        assert!(matches!(
            plan_pixel_to_change_set(&mut wide, &plan, split, &resolver),
            Err(ApplyError::LimitExceeded { .. })
        ));
        assert_unchanged(&wide, &before);
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

        #[test]
        fn pixel_eraser_limit_atomicity_property(
            n in 2usize..=600,
            kind in 0_u8..4,
            count in 0usize..=280,
        ) {
            let samples: Vec<Sample> = (0..n)
                .map(|index| sample(f32::from(u16::try_from(index).expect("fits")) * 10.0, 0.0))
                .collect();
            let mut doc = open(vec![stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                samples,
                0.2,
            )]);
            let resolver = known_resolver();
            let (mode, ops) = match kind {
                0 => (
                    EraseMode::Split,
                    vec![EraseOp::Split {
                        id: id(2),
                        cuts: vec![Cut { t: 0.123_456_7 }],
                    }],
                ),
                1 => {
                    let ranges = if count == 0 {
                        vec![Range { start: 0, end: 2 }]
                    } else {
                        vec![
                            Range { start: 0, end: 2 },
                            Range { start: 1, end: 3 },
                        ]
                    };
                    (
                        EraseMode::Mask { strength: 1.0 },
                        vec![EraseOp::Mask { id: id(2), ranges }],
                    )
                }
                2 => (
                    EraseMode::Split,
                    vec![EraseOp::Split {
                        id: id(2),
                        cuts: (0..count)
                            .map(|index| {
                                let k = index % (n - 1) + 1;
                                Cut { t: canonical_t(k, n) }
                            })
                            .collect(),
                    }],
                ),
                _ => {
                    let ranges = (0..count)
                        .map(|index| {
                            let start = index.min(n.saturating_sub(1));
                            let end = (start + 1).min(n);
                            Range {
                                start: u32::try_from(start).expect("fits"),
                                end: u32::try_from(end).expect("fits"),
                            }
                        })
                        .collect();
                    (
                        EraseMode::Mask { strength: 1.0 },
                        vec![EraseOp::Mask { id: id(2), ranges }],
                    )
                }
            };
            let plan = EditPlan {
                ops,
                confidence: 1.0,
            };
            let before = snapshot(&doc);
            match plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver) {
                Ok(change) => {
                    apply_change(&mut doc, &change);
                }
                Err(_) => {
                    assert_unchanged(&doc, &before);
                }
            }
        }
    }

    #[test]
    fn pixel_plan_failed_build_restores_id_counter() {
        let mut doc = open(vec![
            stroke_record(
                2,
                ObjId::ROOT,
                "0",
                Mat2x3::IDENTITY,
                vec![sample(0.0, 0.0), sample(10.0, 0.0)],
                0.2,
            ),
            group_record(
                3,
                ObjId::ROOT,
                "00",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ]);
        let before = snapshot(&doc);
        let resolver = known_resolver();
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: vec![Cut { t: 1.0 }],
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver),
            Err(ApplyError::LimitExceeded { limit: "order_key" })
        );
        assert_unchanged(&doc, &before);
        assert_eq!(
            doc.local_actor_counter().expect("counter"),
            before.2,
            "the allocator counter is restored after a failed build"
        );
    }

    #[test]
    fn pixel_eraser_skips_non_stroke_and_missing_brush() {
        let mut doc = open(vec![
            image_record(2, "A", Rect::new(0.0, 0.0, 10.0, 10.0)),
            group_record(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 10.0, 10.0),
            ),
            embedded_record(4, "C", Rect::new(0.0, 0.0, 10.0, 10.0)),
            stroke_with_brush(
                5,
                ObjId::ROOT,
                "D",
                Mat2x3::IDENTITY,
                vec![sample(0.0, 0.0), sample(10.0, 0.0)],
                2.0,
                unknown_brush(),
            ),
            stroke_record(
                6,
                ObjId::ROOT,
                "E",
                Mat2x3::IDENTITY,
                vec![sample(0.0, 10.0), sample(10.0, 10.0)],
                2.0,
            ),
        ]);
        let resolver = known_resolver();
        let before = snapshot(&doc);

        let path = [sample(-5.0, 0.0), sample(20.0, 0.0)];
        let hits = pixel_hits(&doc, &path, EraseMode::Split, 1.0, &resolver);
        assert!(
            hits.is_empty(),
            "only the missing-brush stroke lies on the trail"
        );
        let hits = pixel_hits(
            &doc,
            &[sample(0.0, 10.0)],
            EraseMode::Mask { strength: 1.0 },
            1.0,
            &resolver,
        );
        assert_eq!(hits, vec![Hit { id: id(6) }]);

        let empty = EditPlan {
            ops: Vec::new(),
            confidence: 1.0,
        };
        let change = plan_pixel_to_change_set(&mut doc, &empty, EraseMode::Split, &resolver)
            .expect("empty plan is a no-op");
        assert_eq!(change.ops, Vec::new());
        assert_unchanged(&doc, &before);

        for (mode, op) in [
            (
                EraseMode::Split,
                EraseOp::Split {
                    id: id(5),
                    cuts: vec![Cut { t: 1.0 }],
                },
            ),
            (
                EraseMode::Mask { strength: 1.0 },
                EraseOp::Mask {
                    id: id(2),
                    ranges: vec![Range { start: 0, end: 1 }],
                },
            ),
            (
                EraseMode::Mask { strength: 1.0 },
                EraseOp::Mask {
                    id: id(3),
                    ranges: vec![Range { start: 0, end: 1 }],
                },
            ),
            (
                EraseMode::Mask { strength: 1.0 },
                EraseOp::Mask {
                    id: id(4),
                    ranges: vec![Range { start: 0, end: 1 }],
                },
            ),
        ] {
            let plan = EditPlan {
                ops: vec![op],
                confidence: 1.0,
            };
            assert_eq!(
                plan_pixel_to_change_set(&mut doc, &plan, mode, &resolver),
                Err(ApplyError::Unsupported)
            );
            assert_unchanged(&doc, &before);
        }
    }

    #[test]
    fn pixel_plan_requires_resolved_brush() {
        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(0.0, 0.0), sample(10.0, 0.0)],
            2.0,
        )]);
        let before = snapshot(&doc);
        let rejecting = |_: &PluginRef| false;
        for (mode, op) in [
            (
                EraseMode::Split,
                EraseOp::Split {
                    id: id(2),
                    cuts: vec![Cut { t: 1.0 }],
                },
            ),
            (
                EraseMode::Mask { strength: 1.0 },
                EraseOp::Mask {
                    id: id(2),
                    ranges: vec![Range { start: 0, end: 1 }],
                },
            ),
        ] {
            let plan = EditPlan {
                ops: vec![op],
                confidence: 1.0,
            };
            assert_eq!(
                plan_pixel_to_change_set(&mut doc, &plan, mode, &rejecting),
                Err(ApplyError::Unsupported)
            );
            assert_unchanged(&doc, &before);
        }
    }

    #[test]
    fn pixel_eraser_is_deterministic_across_targets() {
        fn build() -> Vec<u8> {
            let (mut doc, _, stroke_id, _) = grouped_doc();
            let plan = EditPlan {
                ops: vec![EraseOp::Split {
                    id: stroke_id,
                    cuts: vec![Cut {
                        t: canonical_t(2, 4),
                    }],
                }],
                confidence: 1.0,
            };
            let resolver = known_resolver();
            let change = plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver)
                .expect("plan builds");
            let t = match &plan.ops[0] {
                EraseOp::Split { cuts, .. } => cuts[0].t,
                _ => panic!("split"),
            };
            assert_eq!(t.to_bits(), canonical_t(2, 4).to_bits());
            fastform_api::encode_change_set(&change).expect("change encodes")
        }
        let first = build();
        let second = build();
        assert_eq!(first, second);
        assert_ne!(first, Vec::new());
        assert_eq!(
            canonical_cut_index(canonical_t(2, 4), 4),
            Some(2),
            "canonical boundaries are exact bits"
        );
    }

    #[test]
    fn pixel_eraser_hit_candidates_use_swept_path_radius() {
        let resolver = known_resolver();
        let doc = open(vec![
            stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                vec![sample(10.0, 0.0), sample(10.0, 2.0)],
                2.0,
            ),
            stroke_record(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                vec![sample(50.0, 0.0), sample(50.0, 2.0)],
                2.0,
            ),
            stroke_record(
                4,
                ObjId::ROOT,
                "C",
                Mat2x3::IDENTITY,
                vec![sample(90.0, 0.0), sample(90.0, 2.0)],
                2.0,
            ),
        ]);
        let path = [sample(0.0, 0.0), sample(100.0, 0.0)];
        let hits = pixel_hits(&doc, &path, EraseMode::Split, 0.5, &resolver);
        assert_eq!(
            hits,
            vec![Hit { id: id(4) }, Hit { id: id(3) }, Hit { id: id(2) }],
            "topmost-first order"
        );

        // Big radius: style size 20 gives r = 1 + 0.5 * 20 = 11 around y = 0.
        let wide = open(vec![
            stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                vec![sample(10.0, 5.0), sample(20.0, 5.0)],
                20.0,
            ),
            stroke_record(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                vec![sample(10.0, 20.0), sample(20.0, 20.0)],
                2.0,
            ),
        ]);
        let wide_path = [sample(0.0, 0.0), sample(30.0, 0.0)];
        let wide_hits = pixel_hits(&wide, &wide_path, EraseMode::Split, 1.0, &resolver);
        assert_eq!(
            wide_hits,
            vec![Hit { id: id(2) }],
            "the large radius reaches y=5 but not the false candidate at y=20"
        );

        // Cap 256 and overflow detection through the session.
        let mut objects = Vec::new();
        for index in 0..300_u64 {
            obj_counter(index, &mut objects);
        }
        let many = open(objects);
        let hits = pixel_hits(
            &many,
            &path,
            EraseMode::Mask { strength: 1.0 },
            1.0,
            &resolver,
        );
        assert_eq!(hits.len(), MAX_PIXEL_HITS);
        let mut session = EraserSession::new_pixel(EraseMode::Mask { strength: 1.0 }, 1.0);
        let session_hits = session
            .update_pixel(&many, &path, &resolver)
            .expect("pixel update");
        assert_eq!(session_hits.len(), MAX_PIXEL_HITS);
        assert!(session.overflowed());
        assert_eq!(
            session
                .plan_pixel(&ReferenceEraser, &many)
                .expect_err("overflowing hit set is rejected"),
            ToolError::LimitExceeded
        );
    }

    fn stroke_n(counter: u64, parent: ObjId, pos: &str, sample_count: usize) -> ObjectRecord {
        let samples = (0..sample_count)
            .map(|index| {
                sample(
                    f32::from(u16::try_from(index).expect("test sample index fits in u16")) * 10.0,
                    0.0,
                )
            })
            .collect();
        stroke_record(counter, parent, pos, Mat2x3::IDENTITY, samples, 0.2)
    }

    fn split_cuts(fragments: usize, sample_count: usize) -> Vec<Cut> {
        (1..fragments)
            .map(|k| Cut {
                t: canonical_t(k, sample_count),
            })
            .collect()
    }

    struct RecordingEraser {
        hits: Vec<Hit>,
        radii: std::sync::Mutex<Vec<f32>>,
    }

    impl RecordingEraser {
        fn new(hits: Vec<Hit>) -> Self {
            Self {
                hits,
                radii: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn recorded_radii(&self) -> Vec<f32> {
            self.radii.lock().expect("radii lock").clone()
        }

        fn clear_radii(&self) {
            self.radii.lock().expect("radii lock").clear();
        }
    }

    impl Eraser for RecordingEraser {
        fn id(&self) -> EraserId {
            EraserId("test.recording")
        }

        fn hit_test(&self, _doc: &dyn DocView, probe: Probe) -> Vec<Hit> {
            self.radii.lock().expect("radii lock").push(probe.radius);
            self.hits.clone()
        }

        fn plan(&self, _hits: &[Hit], _mode: EraseMode) -> EditPlan {
            EditPlan {
                ops: Vec::new(),
                confidence: 0.0,
            }
        }
    }

    fn object_session_update_deduplicates_hits_and_clamps_tolerance() {
        let eraser = RecordingEraser::new(vec![
            Hit { id: id(2) },
            Hit { id: id(3) },
            Hit { id: id(2) },
        ]);
        let doc = open(Vec::new());
        let mut session = EraserSession::new();
        let samples = [sample(0.0, 0.0); 9];
        let returned = session.update(&eraser, &doc, &samples, 2.0);
        let expected = [Hit { id: id(2) }, Hit { id: id(3) }];
        assert_eq!(returned, &expected[..]);
        assert_eq!(session.hits(), &expected[..]);
        let radii = eraser.recorded_radii();
        assert_eq!(
            radii.len(),
            2,
            "nine samples split into probes of eight and one"
        );
        assert!(
            radii
                .iter()
                .all(|radius| radius.to_bits() == 2.0_f32.to_bits())
        );

        for (tolerance, expected_radius) in [
            (2.0_f32, 2.0_f32),
            (0.0, 0.0),
            (-0.0, 0.0),
            (-1.0, 0.0),
            (f32::INFINITY, 0.0),
            (f32::NAN, 0.0),
        ] {
            eraser.clear_radii();
            let _ = session.update(&eraser, &doc, &[sample(0.0, 0.0)], tolerance);
            let radii = eraser.recorded_radii();
            assert_eq!(radii.len(), 1);
            assert_eq!(
                radii[0].to_bits(),
                expected_radius.to_bits(),
                "tolerance {tolerance} clamps to {expected_radius}"
            );
        }
    }

    fn sessions_report_mode_path_and_overflow_state() {
        let object = EraserSession::new();
        assert!(!object.is_pixel());
        assert!(object.path().is_empty());
        assert_eq!(object.pixel_mode(), None);
        assert!(!object.overflowed());
        assert!(object.hits().is_empty());

        let mode = EraseMode::Mask { strength: 0.5 };
        let mut pixel = EraserSession::new_pixel(mode, 2.0);
        assert!(pixel.is_pixel());
        assert_eq!(pixel.pixel_mode(), Some(mode));
        assert!(pixel.path().is_empty());
        assert!(!pixel.overflowed());
        let doc = open(Vec::new());
        let path = [sample(1.0, 2.0), sample(3.0, 4.0)];
        pixel
            .update_pixel(&doc, &path, &known_resolver())
            .expect("pixel path update");
        assert_eq!(pixel.path(), &path[..]);
    }

    fn pixel_session_rejects_nonfinite_samples_without_mutating_the_path() {
        let doc = open(Vec::new());
        let resolver = known_resolver();
        let mode = EraseMode::Mask { strength: 1.0 };
        let mut session = EraserSession::new_pixel(mode, 1.0);
        let good = [sample(1.0, 2.0)];
        session
            .update_pixel(&doc, &good, &resolver)
            .expect("valid path update");
        let before = session.path().to_vec();
        for bad in [
            sample(f32::NAN, 0.0),
            sample(0.0, f32::INFINITY),
            sample(f32::NEG_INFINITY, 0.0),
            sample(f32::NAN, f32::INFINITY),
        ] {
            assert!(matches!(
                session.update_pixel(&doc, &[bad], &resolver),
                Err(ApplyError::InvalidArgument)
            ));
            assert_eq!(session.path(), &before[..]);
        }
    }

    fn pixel_session_accepts_the_exact_path_limit_and_rejects_one_more() {
        let doc = open(Vec::new());
        let resolver = known_resolver();
        let mode = EraseMode::Mask { strength: 1.0 };
        let mut session = EraserSession::new_pixel(mode, 1.0);
        let max_path = vec![sample(0.0, 0.0); MAX_PIXEL_PATH];
        session
            .update_pixel(&doc, &max_path, &resolver)
            .expect("4096 samples fit");
        assert_eq!(session.path().len(), MAX_PIXEL_PATH);
        assert!(matches!(
            session.update_pixel(&doc, &[sample(0.0, 0.0)], &resolver),
            Err(ApplyError::LimitExceeded { limit: "path" })
        ));
        assert_eq!(session.path().len(), MAX_PIXEL_PATH);
    }

    fn pixel_hits_guard_rejects_bad_radius_and_nonfinite_paths() {
        let resolver = known_resolver();
        let mode = EraseMode::Mask { strength: 1.0 };
        let split = EraseMode::Split;
        let stroke_doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(0.0, 0.0)],
            4.0,
        )]);
        let tap = [sample(0.0, 0.0)];
        assert_eq!(
            pixel_hits(&stroke_doc, &tap, mode, 0.0, &resolver),
            vec![Hit { id: id(2) }]
        );
        assert!(pixel_hits(&stroke_doc, &tap, mode, -1.0, &resolver).is_empty());
        assert!(pixel_hits(&stroke_doc, &tap, mode, f32::NAN, &resolver).is_empty());
        assert!(pixel_hits(&stroke_doc, &tap, mode, f32::INFINITY, &resolver).is_empty());
        assert!(pixel_hits(&stroke_doc, &tap, mode, f32::NEG_INFINITY, &resolver).is_empty());
        assert!(pixel_hits(&stroke_doc, &[], mode, 1.0, &resolver).is_empty());

        let crossing = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(5.0, -5.0), sample(5.0, 5.0)],
            0.2,
        )]);
        let baseline = [sample(0.0, 0.0), sample(10.0, 0.0)];
        assert_eq!(
            pixel_hits(&crossing, &baseline, split, 0.5, &resolver),
            vec![Hit { id: id(2) }]
        );
        let nan_x = [sample(0.0, 0.0), sample(10.0, 0.0), sample(f32::NAN, 0.0)];
        let nan_y = [
            sample(0.0, 0.0),
            sample(10.0, 0.0),
            sample(0.0, f32::INFINITY),
        ];
        assert!(pixel_hits(&crossing, &nan_x, split, 0.5, &resolver).is_empty());
        assert!(pixel_hits(&crossing, &nan_y, split, 0.5, &resolver).is_empty());
        assert!(pixel_hits(&crossing, &nan_x, mode, 0.5, &resolver).is_empty());
        assert!(pixel_hits(&crossing, &nan_y, mode, 0.5, &resolver).is_empty());
        assert!(pixel_hits(&crossing, &baseline, EraseMode::Object, 0.5, &resolver).is_empty());
        assert!(pixel_hits(&crossing, &baseline, EraseMode::Delete, 0.5, &resolver).is_empty());
    }

    fn geometry_helpers_reject_degenerate_scales_and_report_distances() {
        assert_eq!(
            super::world_scale(Mat2x3::new([3.0, 0.0, 0.0, 0.0, 4.0, 0.0])),
            Some(4.0)
        );
        assert_eq!(
            super::world_scale(Mat2x3::new([0.0, 0.0, 0.0, 0.0, 0.0, 0.0])),
            None
        );
        assert_eq!(
            super::world_scale(Mat2x3::new([1e30, 0.0, 0.0, 0.0, 1e30, 0.0])),
            None
        );
        assert_eq!(
            super::world_scale(Mat2x3::new([f32::INFINITY, 0.0, 0.0, 0.0, 1.0, 0.0])),
            None
        );
        assert_eq!(point_path_distance(Vec2::new(3.0, 4.0), &[]), f32::INFINITY);
        assert!(
            (point_path_distance(Vec2::new(3.0, 4.0), &[Vec2::new(0.0, 0.0)]) - 5.0).abs() < 1e-5
        );
        let path = [
            Vec2::new(-5.0, 0.0),
            Vec2::new(5.0, 0.0),
            Vec2::new(5.0, 10.0),
        ];
        assert!((point_path_distance(Vec2::new(0.0, 8.0), &path) - 5.0).abs() < 1e-5);
    }

    fn aabb_overlaps_treats_touching_edges_as_overlapping() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(!aabb_overlaps(bounds, 0.0, [20.0, 0.0, 30.0, 10.0]));
        assert!(!aabb_overlaps(bounds, 0.0, [-30.0, 0.0, -20.0, 10.0]));
        assert!(!aabb_overlaps(bounds, 0.0, [0.0, 20.0, 10.0, 30.0]));
        assert!(!aabb_overlaps(bounds, 0.0, [0.0, -30.0, 10.0, -20.0]));
        assert!(aabb_overlaps(bounds, 0.0, [10.0, 0.0, 20.0, 10.0]));
        assert!(aabb_overlaps(bounds, 0.0, [-20.0, 0.0, 0.0, 10.0]));
        assert!(aabb_overlaps(bounds, 0.0, [0.0, 10.0, 10.0, 20.0]));
        assert!(aabb_overlaps(bounds, 0.0, [0.0, -10.0, 10.0, 0.0]));
        assert!(aabb_overlaps(bounds, 1.0, [10.5, 0.0, 20.0, 10.0]));
    }

    fn pixel_radius_combines_radius_width_and_scale() {
        let resolver = known_resolver();
        let mode = EraseMode::Mask { strength: 1.0 };
        let tap = [sample(0.0, 0.0)];
        let near = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(1.5, 0.0)],
            2.0,
        )]);
        assert_eq!(
            pixel_hits(&near, &tap, mode, 1.0, &resolver),
            vec![Hit { id: id(2) }]
        );
        let far = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(2.5, 0.0)],
            2.0,
        )]);
        assert!(pixel_hits(&far, &tap, mode, 1.0, &resolver).is_empty());
        let zero = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(0.0, 0.0)],
            0.0,
        )]);
        assert_eq!(
            pixel_hits(&zero, &tap, mode, 0.0, &resolver),
            vec![Hit { id: id(2) }]
        );
        let overflow = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(0.0, 0.0)],
            f32::MAX,
        )]);
        assert!(pixel_hits(&overflow, &tap, mode, f32::MAX, &resolver).is_empty());
    }

    fn split_hit_requires_a_close_segment_between_two_samples() {
        let resolver = known_resolver();
        let far = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            vec![sample(5.0, 9.0), sample(5.0, 10.0)],
            0.2,
        )]);
        let path = [sample(0.0, 0.0), sample(10.0, 0.0), sample(10.0, 10.0)];
        assert!(pixel_hits(&far, &path, EraseMode::Split, 1.0, &resolver).is_empty());
    }

    fn canonical_cut_index_rejects_degenerate_inputs() {
        assert_eq!(canonical_cut_index(0.5_f32, 0), None);
        for t in [
            0.0_f32,
            -0.0,
            -1.0,
            1.5,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ] {
            assert_eq!(canonical_cut_index(t, 2), None, "t={t}");
            assert_eq!(canonical_cut_index(t, 1), None, "n=1 t={t}");
        }
        for n in 2..=64_usize {
            for k in 1..n {
                let t = canonical_t(k, n);
                assert_eq!(
                    canonical_cut_index(t, n),
                    Some(u32::try_from(k).expect("fits"))
                );
            }
        }
    }

    fn plan_to_change_set_merges_duplicate_delete_ids() {
        let mut doc = open(vec![
            group_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
            group_record(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ]);
        let plan = EditPlan {
            ops: vec![
                EraseOp::Delete {
                    ids: vec![id(2), id(2), id(3)],
                },
                EraseOp::Delete { ids: vec![id(2)] },
            ],
            confidence: 1.0,
        };
        let change = plan_to_change_set(&mut doc, &plan).expect("delete plan builds");
        assert_eq!(change.ops.len(), 2);
        assert!(
            change
                .ops
                .iter()
                .any(|op| matches!(op, Op::Remove { id: removed } if *removed == id(2)))
        );
        assert!(
            change
                .ops
                .iter()
                .any(|op| matches!(op, Op::Remove { id: removed } if *removed == id(3)))
        );
        let unsupported = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: Vec::new(),
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_to_change_set(&mut doc, &unsupported),
            Err(ApplyError::Unsupported)
        );
        let empty = EditPlan {
            ops: Vec::new(),
            confidence: 1.0,
        };
        assert_eq!(
            plan_to_change_set(&mut doc, &empty)
                .expect("empty plan is a noop")
                .ops,
            Vec::new()
        );
    }

    fn pixel_plan_rejects_wrong_mode_ops_before_payload_checks() {
        let mut doc = open(vec![group_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        )]);
        let resolver = known_resolver();
        let before = snapshot(&doc);
        let split_plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: vec![Cut { t: 1.0 }],
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(
                &mut doc,
                &split_plan,
                EraseMode::Mask { strength: 1.0 },
                &resolver,
            ),
            Err(ApplyError::InvalidArgument)
        );
        let mask_plan = EditPlan {
            ops: vec![EraseOp::Mask {
                id: id(2),
                ranges: vec![Range { start: 0, end: 1 }],
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut doc, &mask_plan, EraseMode::Split, &resolver),
            Err(ApplyError::InvalidArgument)
        );
        assert_unchanged(&doc, &before);
    }

    fn pixel_plan_accepts_exact_objects_and_ranges_limits() {
        let resolver = known_resolver();
        let mask = EraseMode::Mask { strength: 1.0 };
        let mut objects = Vec::new();
        let mut ops = Vec::new();
        for index in 0..MAX_PIXEL_OBJECTS {
            let counter = u64::try_from(index).expect("small") + 2;
            objects.push(stroke_n(counter, ObjId::ROOT, &format!("{index:04}"), 2));
            ops.push(EraseOp::Mask {
                id: id(counter),
                ranges: vec![Range { start: 0, end: 2 }],
            });
        }
        let mut doc = open(objects);
        let plan = EditPlan {
            ops: ops.clone(),
            confidence: 1.0,
        };
        let change =
            plan_pixel_to_change_set(&mut doc, &plan, mask, &resolver).expect("256 objects fit");
        assert_eq!(change.ops.len(), MAX_PIXEL_OBJECTS);

        let extra_counter = u64::try_from(MAX_PIXEL_OBJECTS).expect("small") + 2;
        let extra_stroke = stroke_n(
            extra_counter,
            ObjId::ROOT,
            &format!("{MAX_PIXEL_OBJECTS:04}"),
            2,
        );
        let mut extra_objects = doc.to_decoded().0.objects;
        extra_objects.push(extra_stroke);
        ops.push(EraseOp::Mask {
            id: id(extra_counter),
            ranges: vec![Range { start: 0, end: 2 }],
        });
        let mut too_many = open(extra_objects);
        let plan = EditPlan {
            ops,
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut too_many, &plan, mask, &resolver),
            Err(ApplyError::LimitExceeded { limit: "objects" })
        );

        let ranges: Vec<Range> = (0..MAX_PIXEL_CUTS)
            .map(|index| Range {
                start: u32::try_from(index).expect("fits"),
                end: u32::try_from(index + 1).expect("fits"),
            })
            .collect();
        let mut ranges_doc = open(vec![stroke_n(2, ObjId::ROOT, "A", MAX_PIXEL_CUTS + 1)]);
        let plan = EditPlan {
            ops: vec![EraseOp::Mask {
                id: id(2),
                ranges: ranges.clone(),
            }],
            confidence: 1.0,
        };
        let change = plan_pixel_to_change_set(&mut ranges_doc, &plan, mask, &resolver)
            .expect("256 ranges fit");
        assert_eq!(change.ops.len(), 2);

        let mut too_many_ranges_doc = open(vec![stroke_n(2, ObjId::ROOT, "A", MAX_PIXEL_CUTS + 1)]);
        let mut too_many_ranges = ranges;
        too_many_ranges.push(Range {
            start: u32::try_from(MAX_PIXEL_CUTS).expect("fits"),
            end: u32::try_from(MAX_PIXEL_CUTS + 1).expect("fits"),
        });
        let plan = EditPlan {
            ops: vec![EraseOp::Mask {
                id: id(2),
                ranges: too_many_ranges,
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut too_many_ranges_doc, &plan, mask, &resolver),
            Err(ApplyError::LimitExceeded { limit: "ranges" })
        );
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one observable-mutation regression scenario"
    )]
    fn pixel_plan_accepts_exact_cut_and_fragment_limits() {
        let resolver = known_resolver();
        let mask = EraseMode::Mask { strength: 1.0 };

        let duplicate_cuts = vec![
            Cut {
                t: canonical_t(1, 2),
            };
            MAX_PIXEL_CUTS
        ];
        let mut cuts_doc = open(vec![stroke_n(2, ObjId::ROOT, "A", 2)]);
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: duplicate_cuts.clone(),
            }],
            confidence: 1.0,
        };
        let change = plan_pixel_to_change_set(&mut cuts_doc, &plan, EraseMode::Split, &resolver)
            .expect("256 cuts fit");
        assert_eq!(change.ops.len(), 3);

        let mut cuts_over = duplicate_cuts;
        cuts_over.push(Cut {
            t: canonical_t(1, 2),
        });
        let mut cuts_over_doc = open(vec![stroke_n(2, ObjId::ROOT, "A", 2)]);
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: cuts_over,
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut cuts_over_doc, &plan, EraseMode::Split, &resolver),
            Err(ApplyError::LimitExceeded { limit: "cuts" })
        );

        let mut split_doc = open(vec![stroke_n(2, ObjId::ROOT, "A", MAX_PIXEL_FRAGMENTS)]);
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: split_cuts(MAX_PIXEL_FRAGMENTS, MAX_PIXEL_FRAGMENTS),
            }],
            confidence: 1.0,
        };
        let change = plan_pixel_to_change_set(&mut split_doc, &plan, EraseMode::Split, &resolver)
            .expect("64 split fragments fit");
        assert_eq!(change.ops.len(), MAX_PIXEL_FRAGMENTS + 1);

        let mut split_over_doc = open(vec![stroke_n(2, ObjId::ROOT, "A", MAX_PIXEL_FRAGMENTS + 2)]);
        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: id(2),
                cuts: split_cuts(MAX_PIXEL_FRAGMENTS + 1, MAX_PIXEL_FRAGMENTS + 2),
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut split_over_doc, &plan, EraseMode::Split, &resolver),
            Err(ApplyError::LimitExceeded { limit: "fragments" })
        );

        let ranges_64: Vec<Range> = (0..MAX_PIXEL_FRAGMENTS - 1)
            .map(|index| Range {
                start: u32::try_from(2 * index + 1).expect("fits"),
                end: u32::try_from(2 * index + 2).expect("fits"),
            })
            .collect();
        let mut mask_doc = open(vec![stroke_n(
            2,
            ObjId::ROOT,
            "A",
            2 * MAX_PIXEL_FRAGMENTS + 1,
        )]);
        let plan = EditPlan {
            ops: vec![EraseOp::Mask {
                id: id(2),
                ranges: ranges_64,
            }],
            confidence: 1.0,
        };
        let change = plan_pixel_to_change_set(&mut mask_doc, &plan, mask, &resolver)
            .expect("64 mask fragments fit");
        assert_eq!(change.ops.len(), MAX_PIXEL_FRAGMENTS + 1);

        let ranges_65: Vec<Range> = (0..MAX_PIXEL_FRAGMENTS)
            .map(|index| Range {
                start: u32::try_from(2 * index + 1).expect("fits"),
                end: u32::try_from(2 * index + 2).expect("fits"),
            })
            .collect();
        let mut mask_over_doc = open(vec![stroke_n(
            2,
            ObjId::ROOT,
            "A",
            2 * MAX_PIXEL_FRAGMENTS + 3,
        )]);
        let plan = EditPlan {
            ops: vec![EraseOp::Mask {
                id: id(2),
                ranges: ranges_65,
            }],
            confidence: 1.0,
        };
        assert_eq!(
            plan_pixel_to_change_set(&mut mask_over_doc, &plan, mask, &resolver),
            Err(ApplyError::LimitExceeded { limit: "fragments" })
        );
    }

    fn pixel_plan_rejects_malformed_and_overlapping_mask_ranges() {
        let resolver = known_resolver();
        let mask = EraseMode::Mask { strength: 1.0 };
        let mut doc = open(vec![stroke_n(2, ObjId::ROOT, "A", 4)]);
        let before = snapshot(&doc);
        for invalid in [
            vec![Range { start: 2, end: 1 }],
            vec![Range { start: 2, end: 2 }],
            vec![Range { start: 1, end: 5 }],
            vec![Range { start: 0, end: 3 }, Range { start: 2, end: 4 }],
        ] {
            let plan = EditPlan {
                ops: vec![EraseOp::Mask {
                    id: id(2),
                    ranges: invalid,
                }],
                confidence: 1.0,
            };
            assert_eq!(
                plan_pixel_to_change_set(&mut doc, &plan, mask, &resolver),
                Err(ApplyError::InvalidArgument)
            );
            assert_unchanged(&doc, &before);
        }

        let plan = EditPlan {
            ops: vec![EraseOp::Mask {
                id: id(2),
                ranges: vec![Range { start: 0, end: 2 }, Range { start: 2, end: 4 }],
            }],
            confidence: 1.0,
        };
        let change = plan_pixel_to_change_set(&mut doc, &plan, mask, &resolver)
            .expect("adjacent ranges are valid");
        assert_eq!(change.ops, vec![Op::Remove { id: id(2) }]);
    }

    fn pixel_plan_reaches_the_operation_limit_before_the_byte_limit() {
        let mut objects = Vec::new();
        let mut ops = Vec::new();
        let mut counter = 10_u64;
        let mut specs = vec![(MAX_PIXEL_FRAGMENTS, MAX_PIXEL_FRAGMENTS); 62];
        specs.push((62, 62));
        specs.push((2, 2));
        for (index, (fragments, sample_count)) in specs.into_iter().enumerate() {
            let group_counter = counter;
            counter += 1;
            let stroke_counter = counter;
            counter += 1;
            objects.push(group_record(
                group_counter,
                ObjId::ROOT,
                &format!("{index:02}"),
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ));
            objects.push(stroke_n(
                stroke_counter,
                id(group_counter),
                "A",
                sample_count,
            ));
            ops.push(EraseOp::Split {
                id: id(stroke_counter),
                cuts: split_cuts(fragments, sample_count),
            });
        }
        let mut doc = open(objects);
        let before = snapshot(&doc);
        let plan = EditPlan {
            ops,
            confidence: 1.0,
        };
        let resolver = known_resolver();
        assert_eq!(
            plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver),
            Err(ApplyError::LimitExceeded { limit: "bytes" })
        );
        assert_unchanged(&doc, &before);
    }

    fn pixel_plan_rejects_operations_over_the_limit_before_building_keys() {
        let mut objects = vec![
            stroke_n(2, ObjId::ROOT, "0", MAX_PIXEL_FRAGMENTS),
            group_record(
                3,
                ObjId::ROOT,
                "00",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ];
        let mut ops = vec![EraseOp::Split {
            id: id(2),
            cuts: split_cuts(MAX_PIXEL_FRAGMENTS, MAX_PIXEL_FRAGMENTS),
        }];
        let mut counter = 10_u64;
        for index in 0..63_usize {
            let group_counter = counter;
            counter += 1;
            let stroke_counter = counter;
            counter += 1;
            objects.push(group_record(
                group_counter,
                ObjId::ROOT,
                &format!("G{index:02}"),
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ));
            objects.push(stroke_n(
                stroke_counter,
                id(group_counter),
                "A",
                MAX_PIXEL_FRAGMENTS,
            ));
            ops.push(EraseOp::Split {
                id: id(stroke_counter),
                cuts: split_cuts(MAX_PIXEL_FRAGMENTS, MAX_PIXEL_FRAGMENTS),
            });
        }
        let mut doc = open(objects);
        let plan = EditPlan {
            ops,
            confidence: 1.0,
        };
        let resolver = known_resolver();
        assert_eq!(
            plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &resolver),
            Err(ApplyError::LimitExceeded { limit: "ops" })
        );
    }

    fn obj_counter(index: u64, objects: &mut Vec<ObjectRecord>) {
        objects.push(stroke_record(
            index + 2,
            ObjId::ROOT,
            &format!("{index:04}"),
            Mat2x3::IDENTITY,
            vec![
                sample(f32::from(u16::try_from(index % 10).expect("small")), 0.0),
                sample(f32::from(u16::try_from(index % 10).expect("small")), 2.0),
            ],
            2.0,
        ));
    }
    #[test]
    fn added_mutation_guard_cases() {
        aabb_overlaps_treats_touching_edges_as_overlapping();
        canonical_cut_index_rejects_degenerate_inputs();
        geometry_helpers_reject_degenerate_scales_and_report_distances();
        object_session_update_deduplicates_hits_and_clamps_tolerance();
        pixel_hits_guard_rejects_bad_radius_and_nonfinite_paths();
        pixel_plan_accepts_exact_cut_and_fragment_limits();
        pixel_plan_accepts_exact_objects_and_ranges_limits();
        pixel_plan_reaches_the_operation_limit_before_the_byte_limit();
        pixel_plan_rejects_malformed_and_overlapping_mask_ranges();
        pixel_plan_rejects_operations_over_the_limit_before_building_keys();
        pixel_plan_rejects_wrong_mode_ops_before_payload_checks();
        pixel_radius_combines_radius_width_and_scale();
        pixel_session_accepts_the_exact_path_limit_and_rejects_one_more();
        pixel_session_rejects_nonfinite_samples_without_mutating_the_path();
        plan_to_change_set_merges_duplicate_delete_ids();
        sessions_report_mode_path_and_overflow_state();
        split_hit_requires_a_close_segment_between_two_samples();
    }
}
