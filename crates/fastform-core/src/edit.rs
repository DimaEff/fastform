//! Semantic edit builders (`design/48 §1.4`): selection normalization,
//! transforms, cascade delete, group/ungroup and z-order reordering.
//!
//! The builders validate the whole intent first and return a single
//! [`ChangeSet`] bound to the current document generation. Nothing is applied
//! here; the caller applies the set atomically, so a failed build leaves the
//! document untouched.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use fastform_api::{
    BrushResolver, CborError, ChangeSet, Color, EmbeddedPayload, FieldPatch, GroupPayload,
    ImagePayload, MAX_CHANGESET_BYTES, MAX_OPAQUE_BYTES, MAX_OPS, MAX_STYLE_SIZE, Mat2x3,
    MediaType, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Patch, Payload, Precondition,
    Rect, ResourceId, Sample, Sampling, StrokePayload, StrokeStyle, encode_change_set,
    is_canonical_cbor,
};
use fastform_math::{Vec2, cos, rect_under, sin};

use crate::document::Document;
use crate::error::ApplyError;

/// What a restyle does with the existing `extra` bytes of a stroke.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StrokeExtra {
    /// Keep the existing `extra` bytes unchanged.
    Preserve,
    /// Replace `extra` with the supplied bytes.
    Replace(Vec<u8>),
}

/// The stroke appearance update of one restyle edit.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeStyleUpdate {
    /// The new stroke width.
    pub size: f32,
    /// The new opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// The new `RGBA8` color.
    pub color: Color,
    /// How the opaque brush parameters change.
    pub extra: StrokeExtra,
}

/// The largest number of stroke targets in one restyle edit (`design/50 §6.1`).
const MAX_RESTYLE_IDS: usize = 256;

/// The four semantic transform kinds (`design/48 §1.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformKind {
    /// Translation by `dx`, `dy`.
    Translate,
    /// Non-uniform scale by `sx`, `sy` around the world pivot.
    Scale,
    /// Rotation by `angle_rad` around the world pivot.
    Rotate,
    /// Uniform scale, rotation and translation in one semantic gesture.
    Similarity,
}

/// A semantic transform in world coordinates.
///
/// Unused fields are still required to be finite; finite values of fields the
/// selected kind does not read are ignored. The pivot is a world point, not a
/// rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    /// Which fields of this transform are active.
    pub kind: TransformKind,
    /// Horizontal translation for `Translate` and `Similarity`.
    pub dx: f32,
    /// Vertical translation for `Translate` and `Similarity`.
    pub dy: f32,
    /// Horizontal scale factor for `Scale`.
    pub sx: f32,
    /// Vertical scale factor for `Scale`.
    pub sy: f32,
    /// Uniform scale factor for `Similarity`.
    pub scale: f32,
    /// Rotation angle in radians for `Rotate` and `Similarity`.
    pub angle_rad: f32,
    /// World-space pivot x for `Scale`, `Rotate` and `Similarity`.
    pub pivot_x: f32,
    /// World-space pivot y for `Scale`, `Rotate` and `Similarity`.
    pub pivot_y: f32,
}

impl Transform {
    /// Validates the active fields and returns the world-space 2×3 matrix.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for a non-finite field, a
    /// non-positive scale, or a rotation/scale whose matrix overflows.
    pub fn matrix(&self) -> Result<Mat2x3, ApplyError> {
        let fields = [
            self.dx,
            self.dy,
            self.sx,
            self.sy,
            self.scale,
            self.angle_rad,
            self.pivot_x,
            self.pivot_y,
        ];
        if fields.iter().any(|value| !value.is_finite()) {
            return Err(ApplyError::InvalidArgument);
        }
        let pivot = Vec2::new(self.pivot_x, self.pivot_y);
        let matrix = match self.kind {
            TransformKind::Translate => translate(self.dx, self.dy),
            TransformKind::Scale => {
                if self.sx <= 0.0 || self.sy <= 0.0 {
                    return Err(ApplyError::InvalidArgument);
                }
                scale_around(self.sx, self.sy, pivot)
            }
            TransformKind::Rotate => rotate_around(self.angle_rad, pivot),
            TransformKind::Similarity => {
                if self.scale <= 0.0 {
                    return Err(ApplyError::InvalidArgument);
                }
                let scaled = scale_around(self.scale, self.scale, pivot);
                let rotated = rotate_around(self.angle_rad, pivot);
                translate(self.dx, self.dy).compose(rotated).compose(scaled)
            }
        };
        if matrix.m.iter().all(|value| value.is_finite()) {
            Ok(matrix)
        } else {
            Err(ApplyError::InvalidArgument)
        }
    }
}

/// Sibling arrange operation (`design/48 §1.4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    /// Move each selected sibling one step towards the top of the order.
    Forward,
    /// Move each selected sibling one step towards the bottom of the order.
    Backward,
    /// Move the selected set to the top of the order.
    Front,
    /// Move the selected set to the bottom of the order.
    Back,
}

/// Expands `bounds` only as far as needed to contain every sample centre.
///
/// The brush's geometry bounds can lag behind the raw samples (smoothing,
/// tapered caps), while the core strict invariant requires every transformed
/// sample centre inside the parent-space `record.bounds`. When the geometry
/// bounds already cover the samples, `bounds` is returned bit-for-bit.
fn cover_samples(transform: Mat2x3, bounds: Rect, samples: &[Sample]) -> Rect {
    let mut rect = bounds;
    for sample in samples {
        let mapped = transform.transform_point(Vec2::new(sample.x, sample.y));
        if !mapped.x.is_finite() || !mapped.y.is_finite() {
            continue;
        }
        let right = rect.x + rect.w;
        let bottom = rect.y + rect.h;
        if mapped.x < rect.x || mapped.x > right || mapped.y < rect.y || mapped.y > bottom {
            let left = rect.x.min(mapped.x);
            let top = rect.y.min(mapped.y);
            let max_x = right.max(mapped.x);
            let max_y = bottom.max(mapped.y);
            rect = Rect::new(left, top, max_x - left, max_y - top);
        }
    }
    rect
}

/// The largest allowed insert frame side, in points (`design/50 §14`).
const MAX_INSERT_SIDE_PT: f32 = 8192.0;

/// The largest allowed insert frame area, in square points (`design/50 §14`).
const MAX_INSERT_AREA_PT2: f32 = 16_777_216.0;

/// The largest allowed embedded poster resource, 1 MiB (`design/50 §14`).
const MAX_POSTER_BYTES: u64 = 1_048_576;

/// True for the two image media types accepted by `Image` and poster inserts.
fn is_image_media(media: &MediaType) -> bool {
    matches!(media.as_str(), "image/png" | "image/webp")
}

/// Validates the natural pixel dimensions of an insert payload.
fn validate_insert_natural(natural: [u32; 2]) -> Result<(), ApplyError> {
    if (1..=65_535).contains(&natural[0]) && (1..=65_535).contains(&natural[1]) {
        Ok(())
    } else {
        Err(ApplyError::InvalidArgument)
    }
}

/// Validates the insertion frame: finite, positive, and within side/area caps.
fn validate_insert_frame(frame: Rect) -> Result<(), ApplyError> {
    let finite = [frame.x, frame.y, frame.w, frame.h]
        .iter()
        .all(|value| value.is_finite());
    if !finite
        || frame.w <= 0.0
        || frame.h <= 0.0
        || frame.w > MAX_INSERT_SIDE_PT
        || frame.h > MAX_INSERT_SIDE_PT
        || frame.w * frame.h > MAX_INSERT_AREA_PT2
    {
        return Err(ApplyError::InvalidArgument);
    }
    Ok(())
}

/// Validates the style update against the strict stroke invariants and the
/// core canonical-`extra` rule (`design/50 §4.2`, §6.2).
fn validate_restyle_update(update: &StrokeStyleUpdate) -> Result<(), ApplyError> {
    if !update.size.is_finite() || update.size <= 0.0 || update.size > MAX_STYLE_SIZE {
        return Err(ApplyError::InvalidArgument);
    }
    if !update.opacity.is_finite() || !(0.0..=1.0).contains(&update.opacity) {
        return Err(ApplyError::InvalidArgument);
    }
    if let StrokeExtra::Replace(bytes) = &update.extra {
        if bytes.len() > MAX_OPAQUE_BYTES {
            return Err(ApplyError::LimitExceeded { limit: "style" });
        }
        if !bytes.is_empty() && !is_canonical_cbor(bytes) {
            return Err(ApplyError::InvalidArgument);
        }
    }
    Ok(())
}

impl Document {
    /// Normalizes a selection: rejects missing ids, removes duplicates and
    /// drops descendants whose ancestor is also selected.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::NotFound`] when any id is not live.
    pub fn normalize_selection(&self, ids: &[ObjId]) -> Result<Vec<ObjId>, ApplyError> {
        let mut unique: Vec<ObjId> = Vec::with_capacity(ids.len());
        for &id in ids {
            if id == ObjId::ROOT || id == ObjId::NONE || !self.objects.contains_key(&id) {
                return Err(ApplyError::NotFound);
            }
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        let mut normalized = Vec::with_capacity(unique.len());
        for &id in &unique {
            let has_selected_ancestor = unique
                .iter()
                .any(|&other| other != id && self.is_ancestor_of(other, id));
            if !has_selected_ancestor {
                normalized.push(id);
            }
        }
        Ok(normalized)
    }

    /// Builds one cascading delete change set.
    ///
    /// Descendants are removed before their parent. Any missing id returns
    /// [`ApplyError::NotFound`] and no operation is built.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for an empty selection,
    /// [`ApplyError::NotFound`] for a missing id, and
    /// [`ApplyError::LimitExceeded`] when the operation or encoded-set limit
    /// would be exceeded.
    pub fn edit_delete(&mut self, ids: &[ObjId]) -> Result<ChangeSet, ApplyError> {
        self.ensure_editable()?;
        if ids.is_empty() {
            return Err(ApplyError::InvalidArgument);
        }
        let normalized = self.normalize_selection(ids)?;
        let mut ops = Vec::new();
        for id in normalized {
            self.collect_removals(id, &mut ops)?;
        }
        self.finish_edit(ops)
    }

    /// Builds one semantic transform change set for the normalized selection.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for an empty selection or an
    /// invalid transform, [`ApplyError::NotFound`] for a missing id, and
    /// [`ApplyError::LimitExceeded`] when a limit is exceeded.
    pub fn edit_transform(
        &mut self,
        ids: &[ObjId],
        transform: &Transform,
    ) -> Result<ChangeSet, ApplyError> {
        self.ensure_editable()?;
        if ids.is_empty() {
            return Err(ApplyError::InvalidArgument);
        }
        let world = transform.matrix()?;
        let normalized = self.normalize_selection(ids)?;
        let mut ops = Vec::with_capacity(normalized.len());
        for id in normalized {
            if ops.len() >= MAX_OPS {
                return Err(ApplyError::LimitExceeded { limit: "ops" });
            }
            let record = self.objects.get(&id).ok_or(ApplyError::NotFound)?;
            let parent_world = self.world_matrix_for_parent(record.parent);
            let parent_inverse = invert(parent_world).ok_or(ApplyError::InvalidArgument)?;
            let local = parent_inverse.compose(world).compose(parent_world);
            let new_transform = local.compose(record.transform);
            let new_bounds = rect_under(local, record.bounds);
            if !finite_transform(new_transform) || !finite_rect(new_bounds) {
                return Err(ApplyError::InvalidArgument);
            }
            ops.push(Op::Modify {
                id,
                patch: Patch {
                    fields: alloc::vec![
                        FieldPatch::Transform(new_transform),
                        FieldPatch::Bounds(new_bounds),
                    ],
                },
            });
        }
        self.finish_edit(ops)
    }

    /// Builds one reorder change set within a single parent.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] when the ids span more than
    /// one parent or the selection is empty, [`ApplyError::NotFound`] for a
    /// missing id, and [`ApplyError::LimitExceeded`] when a limit is exceeded.
    pub fn edit_reorder(
        &mut self,
        ids: &[ObjId],
        arrange: Arrange,
    ) -> Result<ChangeSet, ApplyError> {
        self.ensure_editable()?;
        if ids.is_empty() {
            return Err(ApplyError::InvalidArgument);
        }
        let mut selected: Vec<ObjId> = Vec::with_capacity(ids.len());
        let mut parent: Option<ObjId> = None;
        for &id in ids {
            let record = self.objects.get(&id).ok_or(ApplyError::NotFound)?;
            if selected.contains(&id) {
                continue;
            }
            match parent {
                None => parent = Some(record.parent),
                Some(expected) if expected != record.parent => {
                    return Err(ApplyError::InvalidArgument);
                }
                Some(_) => {}
            }
            selected.push(id);
        }
        let parent = parent.ok_or(ApplyError::InvalidArgument)?;
        let children = self.children(parent).to_vec();
        let target = reorder_target(&children, &selected, arrange);
        if target == children {
            return self.finish_edit(Vec::new());
        }
        let mut right_bounds: Vec<Option<OrderKey>> = alloc::vec![None; target.len()];
        let mut next_unselected: Option<OrderKey> = None;
        for (index, id) in target.iter().enumerate().rev() {
            if selected.contains(id) {
                right_bounds[index].clone_from(&next_unselected);
            } else {
                next_unselected = self.objects.get(id).map(|record| record.pos.clone());
            }
        }
        let mut ops = Vec::with_capacity(selected.len());
        let mut left: Option<OrderKey> = None;
        for (index, id) in target.iter().enumerate() {
            if !selected.contains(id) {
                left = self.objects.get(id).map(|record| record.pos.clone());
                continue;
            }
            if ops.len() >= MAX_OPS {
                return Err(ApplyError::LimitExceeded { limit: "ops" });
            }
            let key = next_key(left.as_ref(), right_bounds[index].as_ref())?;
            ops.push(Op::Modify {
                id: *id,
                patch: Patch {
                    fields: alloc::vec![FieldPatch::Pos(key.clone())],
                },
            });
            left = Some(key);
        }
        self.finish_edit(ops)
    }

    /// Builds a group change set and returns the new group id.
    ///
    /// The group is created in the nearest common parent of the normalized
    /// selection and the children keep their world geometry.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for an empty selection,
    /// [`ApplyError::NotFound`] for a missing id, and
    /// [`ApplyError::LimitExceeded`] when a limit is exceeded.
    pub fn edit_group(&mut self, ids: &[ObjId]) -> Result<(ChangeSet, ObjId), ApplyError> {
        self.ensure_editable()?;
        if ids.is_empty() {
            return Err(ApplyError::InvalidArgument);
        }
        let normalized = self.normalize_selection(ids)?;
        let common_parent = self.common_parent(&normalized)?;
        let mut plans = Vec::with_capacity(normalized.len());
        let mut group_bounds: Option<Rect> = None;
        let mut adjusted_count = 0_usize;
        for &id in &normalized {
            let record = self.objects.get(&id).ok_or(ApplyError::NotFound)?;
            let relative = if record.parent == common_parent {
                Mat2x3::IDENTITY
            } else {
                self.relative_matrix_to_ancestor(record.parent, common_parent)
                    .ok_or(ApplyError::Conflict)?
            };
            let new_transform = relative.compose(record.transform);
            let new_bounds = rect_under(relative, record.bounds);
            if !finite_transform(new_transform) || !finite_rect(new_bounds) {
                return Err(ApplyError::InvalidArgument);
            }
            let adjusted = relative.m != Mat2x3::IDENTITY.m;
            if adjusted {
                adjusted_count += 1;
            }
            group_bounds = Some(match group_bounds {
                None => new_bounds,
                Some(accumulated) => union_rect(accumulated, new_bounds),
            });
            plans.push((id, new_transform, new_bounds, adjusted));
        }
        let group_bounds = group_bounds.ok_or(ApplyError::InvalidArgument)?;
        let op_count = 1 + plans.len() + adjusted_count;
        if op_count > MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        let mut child_positions = Vec::with_capacity(plans.len());
        let mut previous: Option<OrderKey> = None;
        for _ in &plans {
            let key = OrderKey::append_after(previous.as_ref())
                .map_err(|_| ApplyError::LimitExceeded { limit: "order_key" })?;
            previous = Some(key.clone());
            child_positions.push(key);
        }
        let group_pos = self.next_pos_after(common_parent)?;
        let saved_counter = self.local_actor_counter()?;
        let group_id = self.alloc_id()?;
        let lamport = self.next_lamport();
        let mut ops = Vec::with_capacity(op_count);
        ops.push(Op::Add {
            object: ObjectRecord {
                id: group_id,
                parent: common_parent,
                pos: group_pos,
                at: ObjStamp {
                    lamport,
                    actor: self.local_actor,
                },
                transform: Mat2x3::IDENTITY,
                bounds: group_bounds,
                payload: Payload::Group(GroupPayload {
                    unknown: Vec::new(),
                }),
                ext: BTreeMap::new(),
                unknown: Vec::new(),
            },
        });
        for ((id, new_transform, new_bounds, adjusted), pos) in
            plans.into_iter().zip(child_positions)
        {
            ops.push(Op::Move {
                id,
                parent: group_id,
                pos,
            });
            if adjusted {
                ops.push(Op::Modify {
                    id,
                    patch: Patch {
                        fields: alloc::vec![
                            FieldPatch::Transform(new_transform),
                            FieldPatch::Bounds(new_bounds),
                        ],
                    },
                });
            }
        }
        match self.finish_edit(ops) {
            Ok(change) => Ok((change, group_id)),
            Err(error) => {
                self.restore_local_actor_counter(saved_counter);
                Err(error)
            }
        }
    }

    /// Builds an ungroup change set for one group object.
    ///
    /// Children move to the group's parent with the group transform composed
    /// into their transform and bounds; an empty group is simply removed.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::NotFound`] for a missing id,
    /// [`ApplyError::InvalidArgument`] when the object is not a group, and
    /// [`ApplyError::LimitExceeded`] when a limit is exceeded.
    pub fn edit_ungroup(&mut self, group: ObjId) -> Result<ChangeSet, ApplyError> {
        self.ensure_editable()?;
        let record = self.objects.get(&group).ok_or(ApplyError::NotFound)?;
        if !matches!(record.payload, Payload::Group(_)) {
            return Err(ApplyError::InvalidArgument);
        }
        let parent = record.parent;
        let group_transform = record.transform;
        let child_ids = self.children(group).to_vec();
        if child_ids.is_empty() {
            return self.finish_edit(alloc::vec![Op::Remove { id: group }]);
        }
        let siblings = self.children(parent).to_vec();
        let group_index = siblings
            .iter()
            .position(|candidate| *candidate == group)
            .ok_or(ApplyError::Conflict)?;
        let previous_key = siblings[..group_index]
            .last()
            .and_then(|id| self.objects.get(id))
            .map(|record| record.pos.clone());
        let next_bound = siblings
            .get(group_index + 1)
            .and_then(|id| self.objects.get(id))
            .map(|record| record.pos.clone());
        let mut keys = Vec::with_capacity(child_ids.len());
        let mut left = previous_key;
        for _ in &child_ids {
            let key = next_key(left.as_ref(), next_bound.as_ref())?;
            left = Some(key.clone());
            keys.push(key);
        }
        let compose = group_transform.m != Mat2x3::IDENTITY.m;
        let op_count = child_ids.len().saturating_mul(usize::from(compose) + 1) + 1;
        if op_count > MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        let mut ops = Vec::with_capacity(op_count);
        for (child, key) in child_ids.iter().zip(keys) {
            let child_record = self.objects.get(child).ok_or(ApplyError::NotFound)?;
            ops.push(Op::Move {
                id: *child,
                parent,
                pos: key,
            });
            if compose {
                let new_transform = group_transform.compose(child_record.transform);
                let new_bounds = rect_under(group_transform, child_record.bounds);
                if !finite_transform(new_transform) || !finite_rect(new_bounds) {
                    return Err(ApplyError::InvalidArgument);
                }
                ops.push(Op::Modify {
                    id: *child,
                    patch: Patch {
                        fields: alloc::vec![
                            FieldPatch::Transform(new_transform),
                            FieldPatch::Bounds(new_bounds),
                        ],
                    },
                });
            }
        }
        ops.push(Op::Remove { id: group });
        self.finish_edit(ops)
    }

    /// Builds one restyle change set for the given stroke targets.
    ///
    /// The targets are deduplicated in order and must be stroke objects that
    /// share one resolvable brush. Each target gets one `Modify` carrying the
    /// new [`StrokeStyle`] and the parent-space bounds computed as
    /// `rect_under(record.transform, local_bounds)`, where the callback
    /// replays the brush geometry in object space. Nothing is mutated here;
    /// the caller applies the returned set atomically.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for an empty selection, an
    /// invalid style or mixed brushes, [`ApplyError::LimitExceeded`] for a
    /// selection or style/change-set limit, [`ApplyError::NotFound`] for a
    /// missing id, [`ApplyError::Unsupported`] for a non-stroke target or an
    /// unresolved brush, and any error returned by `replay_bounds`.
    pub fn edit_restyle(
        &mut self,
        ids: &[ObjId],
        update: &StrokeStyleUpdate,
        brushes: &dyn BrushResolver,
        replay_bounds: &mut dyn FnMut(
            &ObjectRecord,
            &StrokePayload,
            &StrokeStyle,
        ) -> Result<Rect, ApplyError>,
    ) -> Result<ChangeSet, ApplyError> {
        self.ensure_editable()?;
        if ids.is_empty() {
            return Err(ApplyError::InvalidArgument);
        }
        if ids.len() > MAX_RESTYLE_IDS {
            return Err(ApplyError::LimitExceeded { limit: "ids" });
        }
        validate_restyle_update(update)?;

        let mut unique: Vec<ObjId> = Vec::with_capacity(ids.len());
        for &id in ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        let mut target_brush: Option<fastform_api::PluginRef> = None;
        for &id in &unique {
            let record = self.objects.get(&id).ok_or(ApplyError::NotFound)?;
            let Payload::Stroke(stroke) = &record.payload else {
                return Err(ApplyError::Unsupported);
            };
            match &target_brush {
                None => target_brush = Some(stroke.brush.clone()),
                Some(expected) if *expected != stroke.brush => {
                    return Err(ApplyError::InvalidArgument);
                }
                Some(_) => {}
            }
        }
        let brush = target_brush.ok_or(ApplyError::InvalidArgument)?;
        if !brushes.resolves(&brush) {
            return Err(ApplyError::Unsupported);
        }

        let mut ops = Vec::with_capacity(unique.len());
        for &id in &unique {
            let record = self.objects.get(&id).ok_or(ApplyError::NotFound)?;
            let Payload::Stroke(stroke) = &record.payload else {
                return Err(ApplyError::Unsupported);
            };
            let new_style = StrokeStyle {
                size: update.size,
                color: update.color,
                opacity: update.opacity,
                extra: match &update.extra {
                    StrokeExtra::Preserve => stroke.style.extra.clone(),
                    StrokeExtra::Replace(bytes) => bytes.clone(),
                },
            };
            let local_bounds = replay_bounds(record, stroke, &new_style)?;
            if !finite_rect(local_bounds) {
                return Err(ApplyError::InvalidArgument);
            }
            let new_bounds = cover_samples(
                record.transform,
                rect_under(record.transform, local_bounds),
                &stroke.samples,
            );
            if !finite_rect(new_bounds) {
                return Err(ApplyError::InvalidArgument);
            }
            ops.push(Op::Modify {
                id,
                patch: Patch {
                    fields: alloc::vec![
                        FieldPatch::StrokeStyle(new_style),
                        FieldPatch::Bounds(new_bounds),
                    ],
                },
            });
        }
        self.finish_edit(ops)
    }

    /// Builds one `Image` insert change set and returns the new object id.
    ///
    /// The object is a top-level `Add` with identity transform and the
    /// supplied frame as parent-space bounds. The resource must already exist
    /// in the document and carry an image media type.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::NotFound`] for a missing resource,
    /// [`ApplyError::Unsupported`] for a non-image resource,
    /// [`ApplyError::InvalidArgument`] for invalid natural or frame values,
    /// and [`ApplyError::LimitExceeded`] when the insert or change-set limit
    /// is exceeded.
    pub fn edit_insert_image(
        &mut self,
        resource: ResourceId,
        natural: [u32; 2],
        frame: Rect,
        sampling: Sampling,
    ) -> Result<(ChangeSet, ObjId), ApplyError> {
        self.ensure_editable()?;
        validate_insert_natural(natural)?;
        validate_insert_frame(frame)?;
        {
            let meta = self.resource_meta(resource).ok_or(ApplyError::NotFound)?;
            if !is_image_media(&meta.media_type) {
                return Err(ApplyError::Unsupported);
            }
        }
        self.insert_top_level(
            Payload::Image(ImagePayload {
                resource,
                natural,
                sampling,
                unknown: Vec::new(),
            }),
            frame,
        )
    }

    /// Builds one `Embedded` insert change set and returns the new object id.
    ///
    /// The object is a top-level `Add` with identity transform and the
    /// supplied frame as parent-space bounds. The main resource must exist;
    /// an optional poster must exist, be an image and stay within the poster
    /// size cap.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::NotFound`] for a missing resource or poster,
    /// [`ApplyError::Unsupported`] for a non-image poster,
    /// [`ApplyError::LimitExceeded`] for an oversized poster or change-set
    /// limit, and [`ApplyError::InvalidArgument`] for invalid natural or frame
    /// values.
    pub fn edit_insert_embedded(
        &mut self,
        media_type: MediaType,
        resource: ResourceId,
        natural: [u32; 2],
        poster: Option<ResourceId>,
        frame: Rect,
    ) -> Result<(ChangeSet, ObjId), ApplyError> {
        self.ensure_editable()?;
        validate_insert_natural(natural)?;
        validate_insert_frame(frame)?;
        {
            self.resource_meta(resource).ok_or(ApplyError::NotFound)?;
            if let Some(poster_id) = poster {
                let poster_meta = self.resource_meta(poster_id).ok_or(ApplyError::NotFound)?;
                if !is_image_media(&poster_meta.media_type) {
                    return Err(ApplyError::Unsupported);
                }
                if poster_meta.size > MAX_POSTER_BYTES {
                    return Err(ApplyError::LimitExceeded { limit: "poster" });
                }
            }
        }
        self.insert_top_level(
            Payload::Embedded(EmbeddedPayload {
                media_type,
                provider: None,
                resource,
                natural,
                poster,
                settings: Vec::new(),
                unknown: Vec::new(),
            }),
            frame,
        )
    }

    /// Builds one top-level `Add` for an `Image` or `Embedded` insert.
    fn insert_top_level(
        &mut self,
        payload: Payload,
        frame: Rect,
    ) -> Result<(ChangeSet, ObjId), ApplyError> {
        let pos = self.next_pos_after(ObjId::ROOT)?;
        let saved_counter = self.local_actor_counter()?;
        let id = self.alloc_id()?;
        let lamport = self.next_lamport();
        let record = ObjectRecord {
            id,
            parent: ObjId::ROOT,
            pos,
            at: ObjStamp {
                lamport,
                actor: self.local_actor,
            },
            transform: Mat2x3::IDENTITY,
            bounds: frame,
            payload,
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        };
        match self.finish_edit(alloc::vec![Op::Add { object: record }]) {
            Ok(change) => Ok((change, id)),
            Err(error) => {
                self.restore_local_actor_counter(saved_counter);
                Err(error)
            }
        }
    }

    /// Rejects edits on a poisoned document.
    fn ensure_editable(&self) -> Result<(), ApplyError> {
        if self.poisoned {
            Err(ApplyError::Poisoned)
        } else {
            Ok(())
        }
    }

    /// Collects one subtree's removals children-first, then the root.
    fn collect_removals(&self, id: ObjId, ops: &mut Vec<Op>) -> Result<(), ApplyError> {
        for child in self.children(id).to_vec() {
            self.collect_removals(child, ops)?;
        }
        if ops.len() >= MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        ops.push(Op::Remove { id });
        Ok(())
    }

    /// Builds the canonical empty change set bound to the current generation.
    ///
    /// An eraser gesture that hit nothing still ends with a stable size query:
    /// this set has no operations, so applying it is a no-op that stays inside
    /// the local counter protocol.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::LimitExceeded`] when the envelope cannot be
    /// encoded.
    pub fn noop_change_set(&self) -> Result<ChangeSet, ApplyError> {
        self.finish_edit(Vec::new())
    }

    /// Wraps `ops` into the single local change set of this edit.
    fn finish_edit(&self, ops: Vec<Op>) -> Result<ChangeSet, ApplyError> {
        let change = self.local_change_set(
            Origin::User,
            ops,
            None,
            alloc::vec![Precondition::DocRev {
                rev: self.header.generation,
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
    }

    /// The world matrix of the coordinate space of `parent`'s children.
    fn world_matrix_for_parent(&self, parent: ObjId) -> Mat2x3 {
        let mut chain = Vec::new();
        let mut current = parent;
        while current != ObjId::ROOT {
            let Some(record) = self.objects.get(&current) else {
                break;
            };
            chain.push(record.transform);
            current = record.parent;
        }
        let mut world = Mat2x3::IDENTITY;
        for transform in chain.iter().rev() {
            world = world.compose(*transform);
        }
        world
    }

    /// The matrix mapping `descendant`'s coordinate space up to `ancestor`'s.
    fn relative_matrix_to_ancestor(&self, descendant: ObjId, ancestor: ObjId) -> Option<Mat2x3> {
        let mut chain = Vec::new();
        let mut current = descendant;
        while current != ancestor {
            let record = self.objects.get(&current)?;
            chain.push(record.transform);
            current = record.parent;
            if current == ObjId::NONE {
                return None;
            }
        }
        let mut relative = Mat2x3::IDENTITY;
        for transform in chain.iter().rev() {
            relative = relative.compose(*transform);
        }
        Some(relative)
    }

    /// The nearest common parent (LCA) of the live normalized selection.
    fn common_parent(&self, normalized: &[ObjId]) -> Result<ObjId, ApplyError> {
        let mut shared: Option<Vec<ObjId>> = None;
        for &id in normalized {
            let parent = self.objects.get(&id).ok_or(ApplyError::NotFound)?.parent;
            let chain = self
                .ancestor_chain_inclusive(parent)
                .ok_or(ApplyError::Conflict)?;
            shared = Some(match shared {
                None => chain,
                Some(existing) => {
                    let prefix = existing
                        .iter()
                        .zip(chain.iter())
                        .take_while(|(left, right)| left == right)
                        .count();
                    existing.into_iter().take(prefix).collect()
                }
            });
        }
        shared
            .and_then(|chain| chain.last().copied())
            .ok_or(ApplyError::InvalidArgument)
    }

    /// Reads the local actor's next object counter.
    pub(crate) fn local_actor_counter(&self) -> Result<u64, ApplyError> {
        self.header
            .actors
            .iter()
            .find(|record| record.id == self.local_actor)
            .map(|record| record.next_counter)
            .ok_or(ApplyError::Conflict)
    }

    /// Restores the local actor's object counter after a failed builder.
    pub(crate) fn restore_local_actor_counter(&mut self, value: u64) {
        if let Some(record) = self
            .header
            .actors
            .iter_mut()
            .find(|record| record.id == self.local_actor)
        {
            record.next_counter = value;
        }
    }
}

/// Builds the next order key between `left` and `right`.
fn next_key(left: Option<&OrderKey>, right: Option<&OrderKey>) -> Result<OrderKey, ApplyError> {
    let result = match (left, right) {
        (Some(left), Some(right)) => OrderKey::between(Some(left), Some(right)),
        (Some(left), None) => OrderKey::append_after(Some(left)),
        (None, Some(right)) => OrderKey::between(None, Some(right)),
        (None, None) => OrderKey::append_after(None),
    };
    result.map_err(|_| ApplyError::LimitExceeded { limit: "order_key" })
}

/// The target sibling order for one arrange operation.
///
/// The selected ids are sorted by their current z-order and move as one
/// contiguous block; the unselected siblings keep their mutual order. The
/// block's base slot is the number of unselected siblings below the lowest
/// selected id.
fn reorder_target(children: &[ObjId], selected: &[ObjId], arrange: Arrange) -> Vec<ObjId> {
    let is_selected = |id: &ObjId| selected.contains(id);
    let block: Vec<ObjId> = children
        .iter()
        .copied()
        .filter(|id| is_selected(id))
        .collect();
    let remaining: Vec<ObjId> = children
        .iter()
        .copied()
        .filter(|id| !is_selected(id))
        .collect();
    let Some(first_index) = children.iter().position(is_selected) else {
        return children.to_vec();
    };
    let base = children[..first_index]
        .iter()
        .filter(|id| !is_selected(id))
        .count();
    let insert_at = match arrange {
        Arrange::Forward => base.saturating_add(1).min(remaining.len()),
        Arrange::Backward => base.saturating_sub(1).min(remaining.len()),
        Arrange::Front => remaining.len(),
        Arrange::Back => 0,
    };
    let mut target = Vec::with_capacity(children.len());
    target.extend_from_slice(&remaining[..insert_at]);
    target.extend_from_slice(&block);
    target.extend_from_slice(&remaining[insert_at..]);
    target
}

/// Translation matrix.
fn translate(dx: f32, dy: f32) -> Mat2x3 {
    Mat2x3::new([1.0, 0.0, dx, 0.0, 1.0, dy])
}

/// Scale about a world pivot.
fn scale_around(sx: f32, sy: f32, pivot: Vec2) -> Mat2x3 {
    Mat2x3::new([
        sx,
        0.0,
        pivot.x - sx * pivot.x,
        0.0,
        sy,
        pivot.y - sy * pivot.y,
    ])
}

/// Rotation about a world pivot.
fn rotate_around(angle: f32, pivot: Vec2) -> Mat2x3 {
    let cosine = cos(angle);
    let sine = sin(angle);
    Mat2x3::new([
        cosine,
        -sine,
        pivot.x - cosine * pivot.x + sine * pivot.y,
        sine,
        cosine,
        pivot.y - sine * pivot.x - cosine * pivot.y,
    ])
}

/// Inverts an affine matrix when its linear part is non-degenerate.
fn invert(matrix: Mat2x3) -> Option<Mat2x3> {
    let [a, b, tx, c, d, ty] = matrix.m;
    let determinant = a * d - b * c;
    if !determinant.is_finite() || determinant == 0.0 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let ia = d * inverse;
    let ib = -b * inverse;
    let ic = -c * inverse;
    let id = a * inverse;
    let result = Mat2x3::new([ia, ib, -(ia * tx + ib * ty), ic, id, -(ic * tx + id * ty)]);
    result
        .m
        .iter()
        .all(|value| value.is_finite())
        .then_some(result)
}

/// The union bounding box of two rectangles.
fn union_rect(left: Rect, right: Rect) -> Rect {
    let x = left.x.min(right.x);
    let y = left.y.min(right.y);
    let max_x = (left.x + left.w).max(right.x + right.w);
    let max_y = (left.y + left.h).max(right.y + right.h);
    Rect::new(x, y, max_x - x, max_y - y)
}

/// True when every coefficient of `matrix` is finite.
fn finite_transform(matrix: Mat2x3) -> bool {
    matrix.m.iter().all(|value| value.is_finite())
}

/// True when every component of `rect` is finite and its size is
/// non-negative.
fn finite_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.w.is_finite()
        && rect.h.is_finite()
        && rect.w >= 0.0
        && rect.h >= 0.0
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::cell::Cell;

    use fastform_api::{
        ActorId, ActorRecord, Color, DecodedDocument, DocView, DocumentHeader, DocumentId,
        FieldPatch, GroupPayload, Mat2x3, MediaType, ObjId, ObjStamp, ObjectRecord, Op, OrderKey,
        Payload, PluginId, PluginRef, PrefixVersion, Rect, ResourceId, ResourceMeta, Sample,
        Sampling, StrokePayload, StrokeStyle, encode_document, is_canonical_cbor, parent_world_for,
        rect_under,
    };
    use fastform_math::{Vec2, cos, sin};
    use proptest::prelude::*;

    use super::{StrokeExtra, StrokeStyleUpdate};
    use crate::document::Document;
    use crate::error::ApplyError;

    const PENCIL_ID: &str = "com.fastform.brush.pencil";
    const OTHER_ID: &str = "com.example.other";

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn id(counter: u64) -> ObjId {
        ObjId::new(actor(), counter).expect("valid object id")
    }

    fn key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
    }

    fn pencil() -> PluginRef {
        PluginRef {
            id: PluginId::new(PENCIL_ID).expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        }
    }

    fn other_brush(version: PrefixVersion) -> PluginRef {
        PluginRef {
            id: PluginId::new(OTHER_ID).expect("valid brush id"),
            version,
        }
    }

    fn pencil_v2() -> PluginRef {
        PluginRef {
            id: PluginId::new(PENCIL_ID).expect("valid brush id"),
            version: PrefixVersion::new(0, 2, 0),
        }
    }

    fn resolve_pencil(brush: &PluginRef) -> bool {
        *brush == pencil()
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

    fn sample(x: f32, y: f32, t: u64) -> Sample {
        Sample::new(x, y, 0.5, 0.0, 0.0, t)
    }

    fn style(size: f32, opacity: f32, extra: Vec<u8>) -> StrokeStyle {
        StrokeStyle {
            size,
            color: Color(0xff00_0000),
            opacity,
            extra,
        }
    }

    fn aabb(samples: &[Sample]) -> Rect {
        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for sample in samples {
            left = left.min(sample.x);
            top = top.min(sample.y);
            right = right.max(sample.x);
            bottom = bottom.max(sample.y);
        }
        Rect::new(left, top, right - left, bottom - top)
    }

    fn padded_local(samples: &[Sample]) -> Rect {
        let bounds = aabb(samples);
        Rect::new(
            bounds.x - 2.0,
            bounds.y - 2.0,
            bounds.w + 4.0,
            bounds.h + 4.0,
        )
    }

    fn stroke_with_brush(
        counter: u64,
        parent: ObjId,
        pos: &str,
        transform: Mat2x3,
        samples: Vec<Sample>,
        brush: PluginRef,
        style: StrokeStyle,
    ) -> ObjectRecord {
        let local = padded_local(&samples);
        ObjectRecord {
            id: id(counter),
            parent,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform,
            bounds: rect_under(transform, local),
            payload: Payload::Stroke(StrokePayload {
                brush,
                seed: 7,
                samples,
                style,
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn stroke(
        counter: u64,
        transform: Mat2x3,
        samples: Vec<Sample>,
        style: StrokeStyle,
    ) -> ObjectRecord {
        stroke_with_brush(
            counter,
            ObjId::ROOT,
            "A",
            transform,
            samples,
            pencil(),
            style,
        )
    }

    fn group(counter: u64, transform: Mat2x3) -> ObjectRecord {
        ObjectRecord {
            id: id(counter),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform,
            bounds: Rect::new(-1000.0, -1000.0, 2000.0, 2000.0),
            payload: Payload::Group(GroupPayload {
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn seeded(records: Vec<ObjectRecord>) -> Document {
        seeded_with_resources(records, Vec::new())
    }

    fn seeded_with_resources(records: Vec<ObjectRecord>, resources: Vec<ResourceMeta>) -> Document {
        let decoded = DecodedDocument {
            header: header(),
            objects: records,
            tombstones: Vec::new(),
            resources,
            unknown: Vec::new(),
        };
        Document::from_decoded(decoded, Vec::new()).expect("seeded document opens")
    }

    fn stroke_at(
        counter: u64,
        transform: Mat2x3,
        bounds: Rect,
        samples: Vec<Sample>,
    ) -> ObjectRecord {
        let mut record = stroke(counter, transform, samples, style(2.0, 1.0, Vec::new()));
        record.bounds = bounds;
        record
    }

    fn restyle_bounds(transform: Mat2x3, bounds: Rect, samples: Vec<Sample>, local: Rect) -> Rect {
        let mut doc = seeded(vec![stroke_at(2, transform, bounds, samples)]);
        let change = doc
            .edit_restyle(
                &[id(2)],
                &update(5.0),
                &resolve_pencil,
                &mut |_record, _payload, _style| Ok(local),
            )
            .expect("restyle builds");
        match &change.ops[0] {
            Op::Modify { patch, .. } => match &patch.fields[1] {
                FieldPatch::Bounds(bounds) => *bounds,
                other => panic!("expected bounds patch, got {other:?}"),
            },
            other => panic!("expected one Modify, got {other:?}"),
        }
    }

    fn resource_meta(id: ResourceId, media: &str, size: u64) -> ResourceMeta {
        ResourceMeta {
            id,
            media_type: MediaType::new(media).expect("valid media type"),
            size,
            unknown: Vec::new(),
        }
    }

    fn object_state(doc: &Document) -> Vec<u8> {
        let mut decoded = doc.to_decoded().0;
        let mut fixed = header();
        fixed.actors[0].next_counter = 1_000_000_000;
        decoded.header = fixed;
        decoded.tombstones.clear();
        for record in &mut decoded.objects {
            record.at = ObjStamp {
                lamport: 0,
                actor: actor(),
            };
        }
        encode_document(&decoded).expect("document state encodes")
    }

    fn snapshot(doc: &Document) -> (Vec<u8>, u64, crate::HistoryState) {
        (object_state(doc), doc.generation(), doc.history_state())
    }

    fn assert_unchanged(doc: &Document, before: &(Vec<u8>, u64, crate::HistoryState)) {
        assert_eq!(&snapshot(doc), before);
    }

    fn update(size: f32) -> StrokeStyleUpdate {
        StrokeStyleUpdate {
            size,
            opacity: 0.8,
            color: Color(0x1122_3344),
            extra: StrokeExtra::Preserve,
        }
    }

    #[test]
    fn insert_image_creates_one_add_change_set() {
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let media = MediaType::new("image/png").expect("valid media type");
        let resource = doc
            .add_resource(media, b"png-image-bytes".to_vec())
            .expect("resource adds");
        let frame = Rect::new(10.0, 20.0, 100.0, 50.0);
        let before_generation = doc.generation();
        let (change, object_id) = doc
            .edit_insert_image(resource, [64, 32], frame, Sampling::Linear)
            .expect("image insert builds");
        assert_eq!(
            doc.generation(),
            before_generation,
            "builder does not mutate"
        );
        assert_eq!(change.ops.len(), 1);
        let object = match &change.ops[0] {
            Op::Add { object } => object,
            other => panic!("expected one Add, got {other:?}"),
        };
        assert_eq!(object.id, object_id);
        assert_eq!(object.parent, ObjId::ROOT);
        assert_eq!(
            object.pos,
            doc.next_pos_after(ObjId::ROOT).expect("next pos")
        );
        assert_eq!(object.transform, Mat2x3::IDENTITY);
        assert_eq!(object.bounds, frame);
        assert!(object.ext.is_empty());
        let Payload::Image(image) = &object.payload else {
            panic!("image payload expected");
        };
        assert_eq!(image.resource, resource);
        assert_eq!(image.natural, [64, 32]);
        assert_eq!(image.sampling, Sampling::Linear);
        doc.apply(&change).expect("image insert applies");
        assert_eq!(doc.generation(), before_generation + 1);
        let info = doc.object_info(object_id).expect("object info");
        assert_eq!(info.kind, crate::ObjectKind::Image);
        assert_eq!(info.bounds_parent, frame);
        assert_eq!(info.resource_id, Some(resource));
        assert_eq!(info.natural_wh, [64, 32]);
        assert_eq!(doc.resource_meta(resource).map(|meta| meta.size), Some(15));
    }

    #[test]
    fn restyle_changes_style_and_bounds_in_one_modify() {
        let samples = vec![sample(0.0, 0.0, 0), sample(10.0, 0.0, 1)];
        let original = stroke(
            2,
            Mat2x3::IDENTITY,
            samples.clone(),
            style(2.0, 1.0, Vec::new()),
        );
        let mut doc = seeded(vec![original.clone()]);
        let before_generation = doc.generation();
        let local = Rect::new(-2.0, -3.0, 16.0, 10.0);
        let update = StrokeStyleUpdate {
            size: 6.0,
            opacity: 0.5,
            color: Color(0x1122_3344),
            extra: StrokeExtra::Preserve,
        };
        let calls = Cell::new(0_u32);
        let change = doc
            .edit_restyle(
                &[id(2), id(2)],
                &update,
                &resolve_pencil,
                &mut |record, payload, new_style| {
                    calls.set(calls.get() + 1);
                    assert_eq!(record.id, id(2));
                    assert_eq!(payload.brush, pencil());
                    assert_eq!(payload.seed, 7);
                    assert_eq!(new_style.size, 6.0);
                    assert_eq!(new_style.opacity, 0.5);
                    assert_eq!(new_style.color, Color(0x1122_3344));
                    Ok(local)
                },
            )
            .expect("restyle builds");
        assert_eq!(calls.get(), 1, "duplicate ids are deduplicated by order");
        assert_eq!(change.ops.len(), 1);
        let expected_style = StrokeStyle {
            size: 6.0,
            color: Color(0x1122_3344),
            opacity: 0.5,
            extra: Vec::new(),
        };
        match &change.ops[0] {
            Op::Modify { id: target, patch } => {
                assert_eq!(*target, id(2));
                assert_eq!(
                    patch.fields,
                    vec![
                        fastform_api::FieldPatch::StrokeStyle(expected_style.clone()),
                        fastform_api::FieldPatch::Bounds(rect_under(Mat2x3::IDENTITY, local)),
                    ]
                );
            }
            other => panic!("expected one Modify, got {other:?}"),
        }
        assert_eq!(
            doc.generation(),
            before_generation,
            "builder does not mutate"
        );
        doc.apply(&change).expect("restyle applies");
        assert_eq!(
            doc.generation(),
            before_generation + 1,
            "generation grows once"
        );

        let decoded = doc.to_decoded().0;
        assert_eq!(decoded.objects.len(), 1);
        let record = &decoded.objects[0];
        assert_eq!(record.id, id(2));
        assert_eq!(record.parent, ObjId::ROOT);
        assert_eq!(record.pos, key("A"));
        assert_eq!(record.transform, Mat2x3::IDENTITY);
        assert_eq!(record.bounds, rect_under(Mat2x3::IDENTITY, local));
        let Payload::Stroke(stroke) = &record.payload else {
            panic!("stroke payload expected");
        };
        assert_eq!(stroke.brush, pencil());
        assert_eq!(stroke.seed, 7);
        assert_eq!(stroke.samples, samples);
        assert_eq!(stroke.style, expected_style);
        assert_eq!(decoded.header.actors[0].next_counter, 1_000);
    }

    #[test]
    fn restyle_bounds_parent_space_under_transform() {
        let samples = vec![sample(0.0, 0.0, 0), sample(10.0, 0.0, 1)];
        let local = Rect::new(-2.0, -3.0, 14.0, 6.0);
        let cases: Vec<(Mat2x3, Option<Mat2x3>)> = vec![
            (Mat2x3::new([1.0, 0.0, 10.0, 0.0, 1.0, 20.0]), None),
            (Mat2x3::new([0.0, -1.0, 0.0, 1.0, 0.0, 0.0]), None),
            (Mat2x3::new([2.0, 0.0, 0.0, 0.0, 3.0, 0.0]), None),
            (
                Mat2x3::new([2.0, 0.0, 5.0, 0.0, 2.0, -3.0]),
                Some(Mat2x3::new([0.0, -1.0, 100.0, 1.0, 0.0, 50.0])),
            ),
        ];
        for (index, (transform, parent_transform)) in cases.into_iter().enumerate() {
            let stroke_id = id(200 + index as u64);
            let mut records = Vec::new();
            let parent = if let Some(group_transform) = parent_transform {
                let group_id = id(100 + index as u64);
                records.push(group(100 + index as u64, group_transform));
                group_id
            } else {
                ObjId::ROOT
            };
            records.push(stroke_with_brush(
                200 + index as u64,
                parent,
                "A",
                transform,
                samples.clone(),
                pencil(),
                style(2.0, 1.0, Vec::new()),
            ));
            let mut doc = seeded(records);
            let update = StrokeStyleUpdate {
                size: 5.0,
                opacity: 0.8,
                color: Color(0x0102_0304),
                extra: StrokeExtra::Preserve,
            };
            let change = doc
                .edit_restyle(
                    &[stroke_id],
                    &update,
                    &resolve_pencil,
                    &mut |_record, _payload, _new_style| Ok(local),
                )
                .expect("restyle builds");
            let expected_parent = rect_under(transform, local);
            match &change.ops[0] {
                Op::Modify { id: target, patch } => {
                    assert_eq!(*target, stroke_id);
                    assert_eq!(
                        patch.fields[1],
                        fastform_api::FieldPatch::Bounds(expected_parent),
                        "bounds stay in parent space",
                    );
                    assert_ne!(
                        expected_parent,
                        Rect::new(local.x, local.y, local.w, local.h)
                    );
                }
                other => panic!("expected one Modify, got {other:?}"),
            }
            doc.apply(&change).expect("parent-space bounds validate");
            let info = doc.object_info(stroke_id).expect("object info");
            assert_eq!(info.bounds_parent, expected_parent);
            let world = rect_under(parent_world_for(&doc, stroke_id), expected_parent);
            assert_eq!(info.bounds_world, world);
            let record = doc
                .to_decoded()
                .0
                .objects
                .into_iter()
                .find(|record| record.id == stroke_id)
                .expect("stroke exists");
            assert_eq!(record.transform, transform);
            assert_eq!(record.parent, parent);
        }
    }

    #[test]
    fn restyle_missing_brush_rejected_via_resolver() {
        let samples = vec![sample(0.0, 0.0, 0), sample(5.0, 0.0, 1)];
        let mut doc = seeded(vec![stroke(
            2,
            Mat2x3::IDENTITY,
            samples,
            style(2.0, 1.0, Vec::new()),
        )]);
        let before = snapshot(&doc);
        let resolver_calls = Cell::new(0_u32);
        let resolver = |_brush: &PluginRef| {
            resolver_calls.set(resolver_calls.get() + 1);
            false
        };
        let replay_calls = Cell::new(0_u32);
        let result = doc.edit_restyle(
            &[id(2)],
            &update(6.0),
            &resolver,
            &mut |_record, _payload, _style| {
                replay_calls.set(replay_calls.get() + 1);
                Ok(Rect::new(0.0, 0.0, 1.0, 1.0))
            },
        );
        assert_eq!(result, Err(ApplyError::Unsupported));
        assert_eq!(resolver_calls.get(), 1, "resolver is consulted");
        assert_eq!(replay_calls.get(), 0);
        assert_unchanged(&doc, &before);
    }

    #[test]
    fn restyle_size_only_preserves_extra_bytes() {
        let extra = vec![0xa1, 0x61, b'a', 0x01];
        assert!(is_canonical_cbor(&extra));
        let samples = vec![sample(0.0, 0.0, 0), sample(8.0, 0.0, 1)];
        let original = stroke(2, Mat2x3::IDENTITY, samples, style(2.0, 1.0, extra.clone()));
        let mut doc = seeded(vec![original]);
        let local = Rect::new(-1.0, -1.0, 10.0, 2.0);
        let update = StrokeStyleUpdate {
            size: 9.0,
            opacity: 1.0,
            color: Color(0xff00_0000),
            extra: StrokeExtra::Preserve,
        };
        let seen = Cell::new(None);
        let change = doc
            .edit_restyle(
                &[id(2)],
                &update,
                &resolve_pencil,
                &mut |_record, _payload, new_style| {
                    seen.set(Some(new_style.clone()));
                    Ok(local)
                },
            )
            .expect("restyle builds");
        let seen = seen.into_inner().expect("replay callback ran");
        assert_eq!(seen.extra, extra, "extra bytes are preserved verbatim");
        assert_eq!(seen.size, 9.0);
        match &change.ops[0] {
            Op::Modify { patch, .. } => {
                let fastform_api::FieldPatch::StrokeStyle(new_style) = &patch.fields[0] else {
                    panic!("stroke style patch expected");
                };
                assert_eq!(new_style.extra, extra);
                assert_eq!(new_style.size, 9.0);
                assert_eq!(
                    patch.fields[1],
                    fastform_api::FieldPatch::Bounds(rect_under(Mat2x3::IDENTITY, local))
                );
            }
            other => panic!("expected Modify, got {other:?}"),
        }
        doc.apply(&change).expect("restyle applies");
        let decoded = doc.to_decoded().0;
        let Payload::Stroke(stroke) = &decoded.objects[0].payload else {
            panic!("stroke expected");
        };
        assert_eq!(stroke.style.size, 9.0);
        assert_eq!(stroke.style.extra, extra);
        assert_eq!(
            decoded.objects[0].bounds,
            rect_under(Mat2x3::IDENTITY, local)
        );
    }

    #[test]
    fn restyle_mixed_brushes_rejected_all_or_nothing() {
        let samples = vec![sample(0.0, 0.0, 0), sample(4.0, 0.0, 1)];
        let mut records = vec![
            stroke_with_brush(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                samples.clone(),
                pencil(),
                style(2.0, 1.0, Vec::new()),
            ),
            stroke_with_brush(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                samples.clone(),
                other_brush(PrefixVersion::new(0, 1, 0)),
                style(2.0, 1.0, Vec::new()),
            ),
            stroke_with_brush(
                4,
                ObjId::ROOT,
                "C",
                Mat2x3::IDENTITY,
                samples,
                pencil_v2(),
                style(2.0, 1.0, Vec::new()),
            ),
        ];
        records.sort_by(|left, right| left.pos.cmp(&right.pos));
        let mut doc = seeded(records);
        let before = snapshot(&doc);
        let resolver = |_brush: &PluginRef| true;
        let replay_calls = Cell::new(0_u32);
        for ids in [vec![id(2), id(3)], vec![id(2), id(4)]] {
            let result = doc.edit_restyle(
                &ids,
                &update(6.0),
                &resolver,
                &mut |_record, _payload, _style| {
                    replay_calls.set(replay_calls.get() + 1);
                    Ok(Rect::new(0.0, 0.0, 10.0, 10.0))
                },
            );
            assert_eq!(result, Err(ApplyError::InvalidArgument));
            assert_eq!(replay_calls.get(), 0);
            assert_unchanged(&doc, &before);
        }
    }

    #[test]
    fn restyle_missing_id_or_non_stroke_is_atomic() {
        let samples = vec![sample(0.0, 0.0, 0), sample(5.0, 0.0, 1)];
        let mut records = vec![
            stroke(2, Mat2x3::IDENTITY, samples, style(2.0, 1.0, Vec::new())),
            group(3, Mat2x3::IDENTITY),
        ];
        records[1].pos = key("B");
        let mut doc = seeded(records);
        let before = snapshot(&doc);
        let replay_calls = Cell::new(0_u32);
        let mut callback =
            |_record: &ObjectRecord, _payload: &StrokePayload, _style: &StrokeStyle| {
                replay_calls.set(replay_calls.get() + 1);
                Ok(Rect::new(0.0, 0.0, 10.0, 10.0))
            };
        assert_eq!(
            doc.edit_restyle(&[], &update(6.0), &resolve_pencil, &mut callback),
            Err(ApplyError::InvalidArgument)
        );
        assert_unchanged(&doc, &before);
        assert_eq!(
            doc.edit_restyle(
                &[id(2), id(99)],
                &update(6.0),
                &resolve_pencil,
                &mut callback
            ),
            Err(ApplyError::NotFound)
        );
        assert_unchanged(&doc, &before);
        assert_eq!(
            doc.edit_restyle(
                &[id(2), id(3)],
                &update(6.0),
                &resolve_pencil,
                &mut callback
            ),
            Err(ApplyError::Unsupported)
        );
        assert_unchanged(&doc, &before);
        assert_eq!(
            doc.edit_restyle(&[id(3)], &update(6.0), &resolve_pencil, &mut callback),
            Err(ApplyError::Unsupported)
        );
        assert_eq!(replay_calls.get(), 0);
        assert_unchanged(&doc, &before);
    }

    fn free_transform(variant: u8, tx: f32, ty: f32, angle: f32, sx: f32, sy: f32) -> Mat2x3 {
        match variant % 4 {
            0 => Mat2x3::new([1.0, 0.0, tx, 0.0, 1.0, ty]),
            1 => {
                let cosine = cos(angle);
                let sine = sin(angle);
                Mat2x3::new([cosine, -sine, tx, sine, cosine, ty])
            }
            2 => Mat2x3::new([sx, 0.0, tx, 0.0, sy, ty]),
            _ => {
                let scaled_cosine = cos(angle) * sx;
                let scaled_sine = sin(angle) * sx;
                Mat2x3::new([
                    scaled_cosine,
                    -scaled_sine,
                    tx,
                    scaled_sine,
                    scaled_cosine,
                    ty,
                ])
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

        #[test]
        #[allow(
            clippy::float_cmp,
            reason = "restyle copies the update fields bit-for-bit; exact comparison is the contract"
        )]
        fn restyle_property_bounds_and_geometry_roundtrip(
            stroke_specs in proptest::collection::vec(
                (
                    any::<u8>(),
                    -50.0_f32..=50.0,
                    -50.0_f32..=50.0,
                    -3.0_f32..=3.0,
                    0.25_f32..=3.0,
                    0.25_f32..=3.0,
                ),
                1..=3,
            ),
            sample_points in proptest::collection::vec(
                (-50.0_f32..=50.0, -50.0_f32..=50.0),
                1..=8,
            ),
            size in 0.05_f32..=1024.0,
            opacity in 0.0_f32..=1.0,
            color in any::<u32>(),
            grouped in any::<bool>(),
            choices in proptest::collection::vec(0_usize..=2, 1..=3),
        ) {
            let samples: Vec<Sample> = sample_points
                .iter()
                .enumerate()
                .map(|(index, &(x, y))| sample(x, y, index as u64))
                .collect();
            let extra = vec![0xa1, 0x61, b'a', 0x01];
            let local = padded_local(&samples);
            let mut records = Vec::new();
            let mut stroke_ids = Vec::new();
            let group_id = id(2);
            let parent = if grouped {
                let (variant, tx, ty, angle, sx, sy) = stroke_specs[0];
                let group_transform = free_transform(variant, tx, ty, angle, sx, sy);
                records.push(ObjectRecord {
                    id: group_id,
                    parent: ObjId::ROOT,
                    pos: key("A"),
                    at: ObjStamp {
                        lamport: 0,
                        actor: actor(),
                    },
                    transform: group_transform,
                    bounds: Rect::new(-100_000.0, -100_000.0, 200_000.0, 200_000.0),
                    payload: Payload::Group(GroupPayload {
                        unknown: Vec::new(),
                    }),
                    ext: BTreeMap::new(),
                    unknown: Vec::new(),
                });
                group_id
            } else {
                ObjId::ROOT
            };
            let positions = ["A", "B", "C", "D"];
            for (index, &(variant, tx, ty, angle, sx, sy)) in stroke_specs.iter().enumerate() {
                let transform = free_transform(variant, tx, ty, angle, sx, sy);
                let counter = 10 + index as u64;
                stroke_ids.push(id(counter));
                records.push(stroke_with_brush(
                    counter,
                    parent,
                    positions[index],
                    transform,
                    samples.clone(),
                    pencil(),
                    style(2.0, 1.0, extra.clone()),
                ));
            }
            let mut doc = seeded(records);
            let before_state = object_state(&doc);
            let before_generation = doc.generation();
            let mut query_ids = Vec::new();
            let mut unique_ids: Vec<ObjId> = Vec::new();
            for choice in choices {
                let target = stroke_ids[choice % stroke_ids.len()];
                query_ids.push(target);
                if !unique_ids.contains(&target) {
                    unique_ids.push(target);
                }
            }
            let update = StrokeStyleUpdate {
                size,
                opacity,
                color: Color(color),
                extra: StrokeExtra::Preserve,
            };
            let calls = Cell::new(0_u32);
            let mut seen_styles = Vec::new();
            let change = doc
                .edit_restyle(&query_ids, &update, &resolve_pencil, &mut |record,
                                                                          payload,
                                                                          new_style| {
                    calls.set(calls.get() + 1);
                    let _ = record;
                    assert_eq!(payload.samples, samples);
                    seen_styles.push(new_style.clone());
                    Ok(local)
                })
                .expect("valid restyle builds");
            prop_assert_eq!(calls.get(), u32::try_from(unique_ids.len()).unwrap_or(u32::MAX));
            let all_updated = seen_styles.iter().all(|seen| {
                seen.size == size
                    && seen.opacity == opacity
                    && seen.color == Color(color)
                    && seen.extra == extra
            });
            prop_assert!(all_updated);
            prop_assert_eq!(change.ops.len(), unique_ids.len());
            doc.apply(&change).expect("restyle applies");
            prop_assert_eq!(doc.generation(), before_generation + 1);
            doc.debug_check().expect("document invariants hold");
            let decoded = doc.to_decoded().0;
            for record in &decoded.objects {
                if !unique_ids.contains(&record.id) {
                    continue;
                }
                let Payload::Stroke(stroke) = &record.payload else {
                    continue;
                };
                prop_assert_eq!(stroke.style.size, size);
                prop_assert_eq!(stroke.style.opacity, opacity);
                prop_assert_eq!(stroke.style.color, Color(color));
                prop_assert_eq!(stroke.style.extra.clone(), extra.clone());
                let bounds = record.bounds;
                for point in &stroke.samples {
                    let mapped = record
                        .transform
                        .transform_point(Vec2::new(point.x, point.y));
                    prop_assert!(mapped.x >= bounds.x && mapped.x <= bounds.x + bounds.w);
                    prop_assert!(mapped.y >= bounds.y && mapped.y <= bounds.y + bounds.h);
                }
            }
            let after_state = object_state(&doc);
            doc.undo().expect("undo runs").expect("undo available");
            prop_assert_eq!(object_state(&doc), before_state.clone());
            doc.redo().expect("redo runs").expect("redo available");
            prop_assert_eq!(object_state(&doc), after_state.clone());
            doc.undo().expect("undo runs").expect("undo available");
            prop_assert_eq!(object_state(&doc), before_state);
            doc.redo().expect("redo runs").expect("redo available");
            prop_assert_eq!(object_state(&doc), after_state);
        }

        #[test]
        fn restyle_limit_exceeded_atomicity_property(
            case in 0_u8..7,
            bad_size in prop_oneof![
                Just(0.0_f32),
                Just(-1.0_f32),
                Just(f32::NAN),
                Just(1024.5_f32),
            ],
            bad_opacity in prop_oneof![
                Just(-0.1_f32),
                Just(1.1_f32),
                Just(f32::NAN),
                Just(f32::INFINITY),
            ],
            non_canonical in prop_oneof![
                Just(vec![0xff_u8]),
                Just(vec![0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02]),
            ],
            oversize_len in 4097_usize..=4200,
        ) {
            let samples = vec![sample(0.0, 0.0, 0), sample(5.0, 0.0, 1)];
            let mut records = vec![
                stroke(
                    2,
                    Mat2x3::IDENTITY,
                    samples.clone(),
                    style(2.0, 1.0, Vec::new()),
                ),
                stroke_with_brush(
                    3,
                    ObjId::ROOT,
                    "B",
                    Mat2x3::IDENTITY,
                    samples,
                    other_brush(PrefixVersion::new(0, 1, 0)),
                    style(2.0, 1.0, Vec::new()),
                ),
            ];
            records.sort_by(|left, right| left.pos.cmp(&right.pos));
            let mut doc = seeded(records);
            let before = snapshot(&doc);
            let mut ids = vec![id(2)];
            let mut update = StrokeStyleUpdate {
                size: 4.0,
                opacity: 1.0,
                color: Color(0xff00_0000),
                extra: StrokeExtra::Preserve,
            };
            match case {
                0 => ids.clear(),
                1 => ids = vec![id(2); 257],
                2 => update.size = bad_size,
                3 => update.opacity = bad_opacity,
                4 => update.extra = StrokeExtra::Replace(non_canonical),
                5 => ids = vec![id(2), id(3)],
                _ => update.extra = StrokeExtra::Replace(vec![0_u8; oversize_len]),
            }
            let resolver = |_brush: &PluginRef| true;
            let replay_calls = Cell::new(0_u32);
            let result = doc.edit_restyle(
                &ids,
                &update,
                &resolver,
                &mut |_record, _payload, _style| {
                    replay_calls.set(replay_calls.get() + 1);
                    Ok(Rect::new(-2.0, -2.0, 10.0, 6.0))
                },
            );
            let error = result.expect_err("invalid restyle is rejected");
            let rejected = matches!(
                error,
                ApplyError::InvalidArgument | ApplyError::LimitExceeded { .. }
            );
            prop_assert!(rejected);
            prop_assert_eq!(replay_calls.get(), 0);
            assert_unchanged(&doc, &before);
        }
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one observable-mutation regression scenario"
    )]
    fn restyle_bounds_cover_samples_expands_each_edge_and_ignores_nonfinite() {
        let bounds = Rect::new(10.0, 20.0, 4.0, 6.0);
        let inside = restyle_bounds(
            Mat2x3::IDENTITY,
            bounds,
            vec![sample(12.0, 23.0, 0)],
            bounds,
        );
        assert_eq!(inside, bounds, "covered samples preserve bounds exactly");
        assert_eq!(inside.x.to_bits(), bounds.x.to_bits());
        assert_eq!(inside.y.to_bits(), bounds.y.to_bits());
        assert_eq!(inside.w.to_bits(), bounds.w.to_bits());
        assert_eq!(inside.h.to_bits(), bounds.h.to_bits());

        let left = restyle_bounds(Mat2x3::IDENTITY, bounds, vec![sample(8.0, 23.0, 0)], bounds);
        assert_eq!(left, Rect::new(8.0, 20.0, 6.0, 6.0));
        let right = restyle_bounds(
            Mat2x3::IDENTITY,
            bounds,
            vec![sample(15.0, 23.0, 0)],
            bounds,
        );
        assert_eq!(right, Rect::new(10.0, 20.0, 5.0, 6.0));
        let top = restyle_bounds(
            Mat2x3::IDENTITY,
            bounds,
            vec![sample(12.0, 18.0, 0)],
            bounds,
        );
        assert_eq!(top, Rect::new(10.0, 18.0, 4.0, 8.0));
        let bottom = restyle_bounds(
            Mat2x3::IDENTITY,
            bounds,
            vec![sample(12.0, 27.0, 0)],
            bounds,
        );
        assert_eq!(bottom, Rect::new(10.0, 20.0, 4.0, 7.0));

        for samples in [
            vec![sample(f32::NAN, 100.0, 0)],
            vec![sample(100.0, f32::NAN, 0)],
            vec![sample(f32::INFINITY, 100.0, 0)],
            vec![sample(100.0, f32::NEG_INFINITY, 0)],
        ] {
            let unchanged = restyle_bounds(Mat2x3::IDENTITY, bounds, samples, bounds);
            assert_eq!(unchanged, bounds);
            assert_eq!(unchanged.x.to_bits(), bounds.x.to_bits());
            assert_eq!(unchanged.y.to_bits(), bounds.y.to_bits());
        }

        let local = Rect::new(0.0, 0.0, 1.0, 1.0);
        let x_overflow = Mat2x3::new([1e30, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let x_overflow_bounds = rect_under(x_overflow, local);
        assert!(x_overflow_bounds.w.is_finite() && x_overflow_bounds.h.is_finite());
        let x_overflow_unchanged = restyle_bounds(
            x_overflow,
            x_overflow_bounds,
            vec![sample(1e20, 0.0, 0)],
            local,
        );
        assert_eq!(x_overflow_unchanged, x_overflow_bounds);
        let y_overflow = Mat2x3::new([1.0, 0.0, 0.0, 0.0, 1e30, 0.0]);
        let y_overflow_bounds = rect_under(y_overflow, local);
        assert!(y_overflow_bounds.w.is_finite() && y_overflow_bounds.h.is_finite());
        let y_overflow_unchanged = restyle_bounds(
            y_overflow,
            y_overflow_bounds,
            vec![sample(0.0, 1e20, 0)],
            local,
        );
        assert_eq!(y_overflow_unchanged, y_overflow_bounds);

        let x_zero_transform = Mat2x3::new([1.0, 0.0, -0.0, 0.0, 1.0, 0.0]);
        let x_local = Rect::new(0.0, -10.0, 10.0, 20.0);
        let x_expected = rect_under(x_zero_transform, x_local);
        let x_bounds = restyle_bounds(
            x_zero_transform,
            x_expected,
            vec![sample(-0.0, -1.0, 0)],
            x_local,
        );
        assert_eq!(x_expected.x.to_bits(), 0);
        assert_eq!(x_bounds, x_expected);
        assert_eq!(x_bounds.x.to_bits(), 0, "the bounds keep positive zero");

        let y_zero_transform = Mat2x3::new([1.0, 0.0, 0.0, 0.0, 1.0, -0.0]);
        let y_local = Rect::new(-10.0, 0.0, 20.0, 20.0);
        let y_expected = rect_under(y_zero_transform, y_local);
        let y_bounds = restyle_bounds(
            y_zero_transform,
            y_expected,
            vec![sample(-1.0, -0.0, 0)],
            y_local,
        );
        assert_eq!(y_expected.y.to_bits(), 0);
        assert_eq!(y_bounds, y_expected);
        assert_eq!(y_bounds.y.to_bits(), 0, "the bounds keep positive zero");

        let edge_local = Rect::new(0.0, 0.0, 10.0, 10.0);
        let right_zero_transform = Mat2x3::new([1.0, 0.0, 0.0, -0.0, 1.0, -0.0]);
        let right_zero_expected = rect_under(right_zero_transform, edge_local);
        assert_eq!(right_zero_expected.y.to_bits(), 0);
        let right_zero_bounds = restyle_bounds(
            right_zero_transform,
            right_zero_expected,
            vec![sample(10.0, -0.0, 0)],
            edge_local,
        );
        assert_eq!(right_zero_bounds, right_zero_expected);
        assert_eq!(
            right_zero_bounds.y.to_bits(),
            0,
            "a sample on the right edge keeps positive zero y"
        );

        let bottom_zero_transform = Mat2x3::new([1.0, -0.0, -0.0, 0.0, 1.0, 0.0]);
        let bottom_zero_expected = rect_under(bottom_zero_transform, edge_local);
        assert_eq!(bottom_zero_expected.x.to_bits(), 0);
        let bottom_zero_bounds = restyle_bounds(
            bottom_zero_transform,
            bottom_zero_expected,
            vec![sample(-0.0, 10.0, 0)],
            edge_local,
        );
        assert_eq!(bottom_zero_bounds, bottom_zero_expected);
        assert_eq!(
            bottom_zero_bounds.x.to_bits(),
            0,
            "a sample on the bottom edge keeps positive zero x"
        );
    }

    fn restyle_accepts_the_exact_id_and_style_boundaries() {
        let samples = vec![sample(0.0, 0.0, 0), sample(5.0, 0.0, 1)];
        let local = Rect::new(-2.0, -2.0, 10.0, 6.0);
        let mut doc = seeded(vec![stroke(
            2,
            Mat2x3::IDENTITY,
            samples,
            style(2.0, 1.0, Vec::new()),
        )]);
        let ids = vec![id(2); 256];
        let change = doc
            .edit_restyle(&ids, &update(1024.0), &resolve_pencil, &mut |_, _, _| {
                Ok(local)
            })
            .expect("the 256-id restyle builds");
        assert_eq!(change.ops.len(), 1);
        assert_eq!(
            doc.edit_restyle(
                &vec![id(2); 257],
                &update(1024.0),
                &resolve_pencil,
                &mut |_, _, _| Ok(local),
            ),
            Err(ApplyError::LimitExceeded { limit: "ids" })
        );
        assert_eq!(
            doc.edit_restyle(
                &[id(2)],
                &update(1025.0),
                &resolve_pencil,
                &mut |_, _, _| Ok(local),
            ),
            Err(ApplyError::InvalidArgument)
        );
        assert_eq!(
            doc.edit_restyle(&[id(2)], &update(0.0), &resolve_pencil, &mut |_, _, _| Ok(
                local
            ),),
            Err(ApplyError::InvalidArgument)
        );
        for opacity in [-0.1_f32, 1.1, f32::NAN, f32::INFINITY] {
            let mut bad_opacity = update(5.0);
            bad_opacity.opacity = opacity;
            assert_eq!(
                doc.edit_restyle(&[id(2)], &bad_opacity, &resolve_pencil, &mut |_, _, _| Ok(
                    local
                )),
                Err(ApplyError::InvalidArgument),
                "opacity {opacity} is rejected"
            );
        }

        let mut canonical = vec![0x59, 0x0f, 0xfd];
        canonical.resize(4096, 0);
        assert!(is_canonical_cbor(&canonical));
        let replace = |extra: Vec<u8>, doc: &mut Document| {
            let update = StrokeStyleUpdate {
                size: 6.0,
                opacity: 0.8,
                color: Color(0x1122_3344),
                extra: StrokeExtra::Replace(extra),
            };
            doc.edit_restyle(&[id(2)], &update, &resolve_pencil, &mut |_, _, _| Ok(local))
        };
        assert!(replace(Vec::new(), &mut doc).is_ok());
        assert!(replace(vec![0xa1, 0x61, b'a', 0x01], &mut doc).is_ok());
        assert!(replace(canonical, &mut doc).is_ok());
        assert_eq!(
            replace(vec![0xff], &mut doc),
            Err(ApplyError::InvalidArgument)
        );
        assert_eq!(
            replace(vec![0; 4097], &mut doc),
            Err(ApplyError::LimitExceeded { limit: "style" })
        );
    }

    fn insert_checks_natural_dims_frames_and_media() {
        let png = MediaType::new("image/png").expect("valid media");
        let pdf = MediaType::new("application/pdf").expect("valid media");
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let image = doc
            .add_resource(png, b"image".to_vec())
            .expect("image resource");
        let pdf_resource = doc
            .add_resource(pdf, b"pdf".to_vec())
            .expect("pdf resource");
        let frame = Rect::new(0.0, 0.0, 10.0, 10.0);

        assert_eq!(
            doc.edit_insert_image(pdf_resource, [64, 32], frame, Sampling::Linear),
            Err(ApplyError::Unsupported)
        );
        for natural in [[0, 64], [64, 0], [65_536, 64], [64, 65_536], [0, 0]] {
            assert_eq!(
                doc.edit_insert_image(image, natural, frame, Sampling::Linear),
                Err(ApplyError::InvalidArgument),
                "natural {natural:?}"
            );
        }
        for natural in [[1, 1], [65_535, 65_535]] {
            assert!(
                doc.edit_insert_image(image, natural, frame, Sampling::Linear)
                    .is_ok(),
                "natural {natural:?}"
            );
        }

        for bad_frame in [
            Rect::new(f32::NAN, 0.0, 10.0, 10.0),
            Rect::new(0.0, f32::INFINITY, 10.0, 10.0),
            Rect::new(0.0, 0.0, f32::NAN, 10.0),
            Rect::new(0.0, 0.0, 10.0, f32::NEG_INFINITY),
            Rect::new(0.0, 0.0, 0.0, 10.0),
            Rect::new(0.0, 0.0, 10.0, 0.0),
            Rect::new(0.0, 0.0, 8193.0, 1.0),
            Rect::new(0.0, 0.0, 1.0, 8193.0),
            Rect::new(0.0, 0.0, 8192.0, 2049.0),
        ] {
            assert_eq!(
                doc.edit_insert_image(image, [64, 32], bad_frame, Sampling::Linear),
                Err(ApplyError::InvalidArgument),
                "frame {bad_frame:?}"
            );
        }
        for good_frame in [
            Rect::new(0.0, 0.0, 1.0, 1.0),
            Rect::new(0.0, 0.0, 8192.0, 2048.0),
            Rect::new(0.0, 0.0, 8192.0, 1024.0),
            Rect::new(0.0, 0.0, 1024.0, 8192.0),
            Rect::new(0.0, 0.0, 4096.0, 4096.0),
        ] {
            assert!(
                doc.edit_insert_image(image, [1, 1], good_frame, Sampling::Linear)
                    .is_ok(),
                "frame {good_frame:?}"
            );
        }
    }

    fn embedded_insert_checks_poster_media_and_size_limit() {
        let main = ResourceId::new([1; 32]);
        let pdf = ResourceId::new([2; 32]);
        let exact = ResourceId::new([3; 32]);
        let over = ResourceId::new([4; 32]);
        let mut doc = seeded_with_resources(
            Vec::new(),
            vec![
                resource_meta(main, "application/octet-stream", 1),
                resource_meta(pdf, "application/pdf", 10),
                resource_meta(exact, "image/png", 1_048_576),
                resource_meta(over, "image/webp", 1_048_577),
            ],
        );
        let media = MediaType::new("application/pdf").expect("valid media");
        let frame = Rect::new(0.0, 0.0, 100.0, 50.0);
        assert_eq!(
            doc.edit_insert_embedded(media.clone(), main, [64, 32], Some(pdf), frame),
            Err(ApplyError::Unsupported)
        );
        assert_eq!(
            doc.edit_insert_embedded(media.clone(), main, [64, 32], Some(over), frame),
            Err(ApplyError::LimitExceeded { limit: "poster" })
        );
        let (change, object_id) = doc
            .edit_insert_embedded(media.clone(), main, [64, 32], Some(exact), frame)
            .expect("a poster at the exact cap is accepted");
        assert_eq!(change.ops.len(), 1);
        doc.apply(&change).expect("embedded insert applies");
        let info = doc.object_info(object_id).expect("inserted object");
        assert_eq!(info.kind, crate::ObjectKind::Embedded);
        let (change, _) = doc
            .edit_insert_embedded(media, main, [64, 32], None, frame)
            .expect("an embedded insert without a poster builds");
        assert_eq!(change.ops.len(), 1);

        let non_image = ResourceId::new([5; 32]);
        let mut doc = seeded_with_resources(
            Vec::new(),
            vec![
                resource_meta(main, "application/octet-stream", 1),
                resource_meta(non_image, "application/pdf", 10),
            ],
        );
        assert_eq!(
            doc.edit_insert_image(non_image, [64, 32], frame, Sampling::Linear),
            Err(ApplyError::Unsupported)
        );
    }

    fn restyle_rejects_each_invalid_bounds_component() {
        let samples = vec![sample(0.0, 0.0, 0), sample(5.0, 0.0, 1)];
        let mut doc = seeded(vec![stroke(
            2,
            Mat2x3::IDENTITY,
            samples,
            style(2.0, 1.0, Vec::new()),
        )]);
        let before = snapshot(&doc);
        for bad in [
            Rect::new(f32::NAN, 0.0, 10.0, 10.0),
            Rect::new(0.0, f32::NAN, 10.0, 10.0),
            Rect::new(0.0, 0.0, f32::INFINITY, 10.0),
            Rect::new(0.0, 0.0, 10.0, f32::INFINITY),
            Rect::new(0.0, 0.0, -1.0, 10.0),
            Rect::new(0.0, 0.0, 10.0, -1.0),
        ] {
            let result =
                doc.edit_restyle(&[id(2)], &update(5.0), &resolve_pencil, &mut |_, _, _| {
                    Ok(bad)
                });
            assert_eq!(
                result,
                Err(ApplyError::InvalidArgument),
                "local bounds {bad:?}"
            );
            assert_unchanged(&doc, &before);
        }
    }

    fn edits_reject_a_poisoned_document() {
        let mut doc = seeded(vec![group(2, Mat2x3::IDENTITY)]);
        doc.poisoned = true;
        assert_eq!(doc.edit_delete(&[id(2)]), Err(ApplyError::Poisoned));
    }
    #[test]
    fn added_mutation_guard_cases() {
        edits_reject_a_poisoned_document();
        embedded_insert_checks_poster_media_and_size_limit();
        insert_checks_natural_dims_frames_and_media();
        restyle_accepts_the_exact_id_and_style_boundaries();
        restyle_bounds_cover_samples_expands_each_edge_and_ignores_nonfinite();
        restyle_rejects_each_invalid_bounds_component();
    }
}
