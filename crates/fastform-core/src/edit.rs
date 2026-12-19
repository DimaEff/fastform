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
    CborError, ChangeSet, FieldPatch, GroupPayload, MAX_CHANGESET_BYTES, MAX_OPS, Mat2x3, ObjId,
    ObjStamp, ObjectRecord, Op, OrderKey, Origin, Patch, Payload, Precondition, Rect,
    encode_change_set,
};
use fastform_math::{Vec2, cos, sin};

use crate::document::Document;
use crate::error::ApplyError;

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
    fn local_actor_counter(&self) -> Result<u64, ApplyError> {
        self.header
            .actors
            .iter()
            .find(|record| record.id == self.local_actor)
            .map(|record| record.next_counter)
            .ok_or(ApplyError::Conflict)
    }

    /// Restores the local actor's object counter after a failed builder.
    fn restore_local_actor_counter(&mut self, value: u64) {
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

/// The axis-aligned bounds of `rect` mapped through `matrix`.
fn rect_under(matrix: Mat2x3, rect: Rect) -> Rect {
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.w, rect.y),
        (rect.x, rect.y + rect.h),
        (rect.x + rect.w, rect.y + rect.h),
    ];
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for (x, y) in corners {
        let point = matrix.transform_point(Vec2::new(x, y));
        left = left.min(point.x);
        top = top.min(point.y);
        right = right.max(point.x);
        bottom = bottom.max(point.y);
    }
    Rect::new(left, top, right - left, bottom - top)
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
