//! Atomic application of a [`ChangeSet`] and construction of its inverse.
//!
//! Every operation runs against an overlay of deltas, never against the
//! document map directly (`design/46 §1.5`). A failure drops the overlay, so
//! the document never sees a half-applied set. The inverse is captured from
//! the before-values the overlay reads and is returned in reverse operation
//! order: a parent comes back before its children.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use fastform_api::{
    ActorId, CHANGESET_SCHEMA_V1, CborError, ChangeRef, ChangeSet, FieldPatch, MAX_CHANGESET_BYTES,
    MAX_OPAQUE_BYTES, MAX_OPS, MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, MAX_STYLE_SIZE, ObjId,
    ObjStamp, ObjectRecord, Op, OrderKey, Origin, Patch, Payload, PayloadPatch, PluginId,
    Precondition, Rect, Sample, SampleMode, encode_change_set, is_canonical_cbor,
};

use crate::document::{Document, MAX_DEPTH, validate_record_legacy};
use crate::error::ApplyError;
use crate::history::HistoryEntry;

/// The sort key of a sibling: `(pos, actor, counter)`.
type ChildKey = (OrderKey, u64, u64);

/// Rejects a set whose canonical encoding exceeds [`MAX_CHANGESET_BYTES`].
///
/// `design/46 §1.5` step 1 makes the wire envelope a core rule too, so a
/// direct caller cannot apply a set the encoder or the reader would refuse.
/// The check runs before the overlay, which keeps the rejection atomic.
fn check_envelope_size(cs: &ChangeSet) -> Result<(), ApplyError> {
    match encode_change_set(cs) {
        Ok(bytes) if bytes.len() > MAX_CHANGESET_BYTES => {
            Err(ApplyError::LimitExceeded { limit: "bytes" })
        }
        Ok(_) => Ok(()),
        Err(CborError::LimitExceeded) => Err(ApplyError::LimitExceeded { limit: "bytes" }),
        Err(_) => Err(ApplyError::Malformed),
    }
}

/// The document overlay of one change set.
struct Txn<'a> {
    base: &'a Document,
    objects: BTreeMap<ObjId, Option<ObjectRecord>>,
    children: BTreeMap<ObjId, Vec<ObjId>>,
    tombstones: BTreeMap<ObjId, Option<ObjStamp>>,
    ext: BTreeMap<(ObjId, PluginId), Option<Vec<u8>>>,
    inverse: Vec<Op>,
}

impl Document {
    /// Applies a change set atomically and returns its inverse.
    ///
    /// The rules are those of `design/45 §5` and `design/46 §1.5`: the
    /// envelope version and document id match, local sets carry the expected
    /// `(seq, start_op)` and `base.rev`, `lamport` is one above the causal
    /// parents, and an empty set is a no-op. The returned set is a template
    /// for undo: its operations restore the before-values, its origin is
    /// [`Origin::Undo`] of this transaction, and its envelope is the next
    /// valid local set.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::AlreadyApplied`] when `(actor, seq)` was already
    /// applied, [`ApplyError::Unsupported`] for a foreign origin or another
    /// schema version, [`ApplyError::Conflict`] for a stale revision or a
    /// structural clash, [`ApplyError::Protocol`] for an out-of-order local
    /// set, [`ApplyError::LimitExceeded`] for a count or depth overflow, and
    /// [`ApplyError::Malformed`] for an invalid record.
    pub fn apply(&mut self, cs: &ChangeSet) -> Result<ChangeSet, ApplyError> {
        if self.poisoned {
            return Err(ApplyError::Poisoned);
        }
        if cs.schema != CHANGESET_SCHEMA_V1 {
            return Err(ApplyError::Unsupported);
        }
        if cs.doc != self.header.document_id {
            return Err(ApplyError::Conflict);
        }
        if cs.ops.len() > MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        check_envelope_size(cs)?;
        cs.validate().map_err(ApplyError::from)?;

        // A repeated `(actor, seq)` is idempotent, not stale: report it before
        // the revision check so applying a set twice is a no-op.
        if self.applied.contains(&cs.tx) {
            return Err(ApplyError::AlreadyApplied);
        }

        match &cs.origin {
            Origin::Replay | Origin::Remote(_) => return Err(ApplyError::Unsupported),
            Origin::User
            | Origin::Plugin(_)
            | Origin::Undo { .. }
            | Origin::Redo { .. }
            | Origin::Derived => {
                if cs.base.rev != self.header.generation {
                    return Err(ApplyError::Conflict);
                }
            }
        }

        let local = cs.tx.actor == self.local_actor;
        if local && (cs.tx.seq != self.next_seq || cs.start_op != self.next_op) {
            return Err(ApplyError::Protocol);
        }

        let expected_lamport = cs
            .base
            .deps
            .iter()
            .map(|leaf| leaf.lamport)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        if cs.lamport != expected_lamport {
            return Err(ApplyError::Conflict);
        }

        for precondition in &cs.pre {
            self.check_precondition(precondition)?;
        }

        if cs.ops.is_empty() {
            // A no-op still consumes its transaction identity: the document
            // state and causal clocks stay put, but the set's `(actor, seq)`
            // is spent and the local counters advance past it.
            self.applied.insert(cs.tx);
            if local {
                self.next_seq = cs.tx.seq.saturating_add(1);
                self.next_op = cs.start_op;
            }
            return Ok(self.local_change_set(
                Origin::Undo { of: cs.tx },
                Vec::new(),
                None,
                Vec::new(),
            ));
        }

        let mut txn = Txn::new(self);
        for op in &cs.ops {
            txn.apply(op, cs.lamport, cs.tx.actor, &cs.origin)?;
        }
        let Txn {
            objects,
            children,
            tombstones,
            ext,
            mut inverse,
            ..
        } = txn;
        inverse.reverse();
        commit(self, objects, children, tombstones, ext);
        self.index.mark_dirty();

        let op_count =
            u64::try_from(cs.ops.len()).map_err(|_| ApplyError::LimitExceeded { limit: "ops" })?;
        self.header.generation = self.header.generation.saturating_add(1);
        self.record_dirty_for_ops(self.header.generation, &cs.ops);
        self.lamport = self.lamport.max(cs.lamport);
        self.header.lamport = self.lamport;
        self.header.frontier = alloc::vec![ChangeRef {
            tx: cs.tx,
            lamport: cs.lamport,
        }];
        if local {
            self.next_seq = cs.tx.seq.saturating_add(1);
            self.next_op = cs.start_op.saturating_add(op_count);
        }
        self.applied.insert(cs.tx);

        if matches!(&cs.origin, Origin::User | Origin::Plugin(_)) {
            self.record_history(HistoryEntry {
                applied: cs.clone(),
                inverse: inverse.clone(),
                group: cs.gesture.unwrap_or(cs.tx),
                of: cs.tx,
            });
        }

        Ok(self.local_change_set(Origin::Undo { of: cs.tx }, inverse, None, Vec::new()))
    }

    /// Applies a set as the inverse of an earlier change.
    ///
    /// The envelope of `cs` is treated as a template: the operations are
    /// re-issued as a fresh local `Undo`/`Redo` set, so counters and causal
    /// clocks stay monotone. Undo and redo never touch the history stacks.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::apply`].
    pub fn apply_inverse(&mut self, cs: &ChangeSet) -> Result<(), ApplyError> {
        let origin = match &cs.origin {
            Origin::Undo { .. } | Origin::Redo { .. } => cs.origin.clone(),
            _ => Origin::Undo { of: cs.tx },
        };
        let set = self.local_change_set(origin, cs.ops.clone(), cs.gesture, Vec::new());
        self.apply(&set)?;
        Ok(())
    }

    /// Checks one precondition against the current document state.
    fn check_precondition(&self, precondition: &Precondition) -> Result<(), ApplyError> {
        match *precondition {
            Precondition::DocRev { rev } => {
                if self.header.generation == rev {
                    Ok(())
                } else {
                    Err(ApplyError::Conflict)
                }
            }
            Precondition::Exists { id } => {
                if self.objects.contains_key(&id) {
                    Ok(())
                } else {
                    Err(ApplyError::Conflict)
                }
            }
            Precondition::Absent { id } => {
                if self.objects.contains_key(&id) {
                    Err(ApplyError::Conflict)
                } else {
                    Ok(())
                }
            }
            Precondition::RecordAt { id, lamport, actor } => match self.objects.get(&id) {
                Some(record) if record.at.lamport == lamport && record.at.actor == actor => Ok(()),
                _ => Err(ApplyError::Conflict),
            },
            Precondition::Parent { id, parent } => match self.objects.get(&id) {
                Some(record) if record.parent == parent => Ok(()),
                _ => Err(ApplyError::Conflict),
            },
        }
    }
}

impl<'a> Txn<'a> {
    /// Creates an empty overlay over `base`.
    fn new(base: &'a Document) -> Self {
        Self {
            base,
            objects: BTreeMap::new(),
            children: BTreeMap::new(),
            tombstones: BTreeMap::new(),
            ext: BTreeMap::new(),
            inverse: Vec::new(),
        }
    }

    /// Routes one operation to its handler.
    fn apply(
        &mut self,
        op: &Op,
        lamport: u64,
        actor: ActorId,
        origin: &Origin,
    ) -> Result<(), ApplyError> {
        match op {
            Op::Add { object } => self.add(object, lamport, actor, origin),
            Op::Remove { id } => self.remove(*id, lamport, actor),
            Op::Modify { id, patch } => self.modify(*id, patch, lamport, actor),
            Op::Move { id, parent, pos } => self.move_object(*id, *parent, pos, lamport, actor),
            Op::Ext { id, ns, after, .. } => {
                // Defense in depth: `ChangeSet::validate` already rejects this,
                // but `apply` must not trust a set it did not validate.
                if let Origin::Plugin(owner) = origin
                    && owner != ns
                {
                    return Err(ApplyError::Denied);
                }
                self.ext_update(*id, ns, after.as_ref(), lamport, actor)
            }
        }
    }

    /// Returns the current live object, including overlay changes.
    fn object(&self, id: ObjId) -> Option<&ObjectRecord> {
        match self.objects.get(&id) {
            Some(Some(record)) => Some(record),
            Some(None) => None,
            None => self.base.objects.get(&id),
        }
    }

    /// Returns the current tombstone stamp, including overlay changes.
    fn tombstone(&self, id: ObjId) -> Option<ObjStamp> {
        match self.tombstones.get(&id) {
            Some(Some(stamp)) => Some(*stamp),
            Some(None) => None,
            None => self.base.tombstones.get(&id).copied(),
        }
    }

    /// Returns the current child list, including overlay changes.
    fn child_list(&self, parent: ObjId) -> &[ObjId] {
        self.children
            .get(&parent)
            .map_or_else(|| self.base.children(parent), Vec::as_slice)
    }

    /// Returns the sort key of a live object.
    fn key_of(&self, id: ObjId) -> Result<ChildKey, ApplyError> {
        let record = self.object(id).ok_or(ApplyError::Conflict)?;
        Ok((record.pos.clone(), id.actor().get(), id.counter()))
    }

    /// Returns the depth of `id` from `ROOT`, rejecting a cycle.
    fn depth(&self, id: ObjId) -> Result<usize, ApplyError> {
        let mut current = id;
        let mut depth = 0;
        while current != ObjId::ROOT {
            if depth > MAX_DEPTH {
                return Err(ApplyError::LimitExceeded { limit: "depth" });
            }
            let record = self.object(current).ok_or(ApplyError::Conflict)?;
            if record.parent == current {
                return Err(ApplyError::Conflict);
            }
            current = record.parent;
            depth += 1;
        }
        Ok(depth)
    }

    /// Returns the height of the subtree under `id`.
    fn height(&self, id: ObjId) -> usize {
        let mut height = 0;
        for child in self.child_list(id) {
            height = height.max(1 + self.height(*child));
        }
        height
    }

    /// Inserts `child` into `parent`'s list at its sorted position.
    fn insert_child(&mut self, parent: ObjId, child: ObjId) -> Result<(), ApplyError> {
        let existing = self.child_list(parent).to_vec();
        if existing.contains(&child) {
            return Err(ApplyError::Conflict);
        }
        let mut keyed: Vec<(ChildKey, ObjId)> = existing
            .iter()
            .map(|id| Ok((self.key_of(*id)?, *id)))
            .collect::<Result<_, ApplyError>>()?;
        let child_key = self.key_of(child)?;
        let index = keyed.partition_point(|(key, _)| key < &child_key);
        keyed.insert(index, (child_key, child));
        self.children
            .insert(parent, keyed.into_iter().map(|(_, id)| id).collect());
        Ok(())
    }

    /// Removes `child` from `parent`'s list if it is there.
    fn remove_child(&mut self, parent: ObjId, child: ObjId) {
        let mut list = self.child_list(parent).to_vec();
        if let Some(index) = list.iter().position(|candidate| *candidate == child) {
            list.remove(index);
        }
        self.children.insert(parent, list);
    }

    /// Inserts a live object and its derived index entries.
    fn put_object(&mut self, record: ObjectRecord) -> Result<(), ApplyError> {
        let id = record.id;
        let parent = record.parent;
        for (namespace, bytes) in &record.ext {
            self.ext
                .insert((id, namespace.clone()), Some(bytes.clone()));
        }
        self.objects.insert(id, Some(record));
        self.tombstones.insert(id, None);
        self.insert_child(parent, id)
    }

    /// Applies [`Op::Add`].
    fn add(
        &mut self,
        object: &ObjectRecord,
        lamport: u64,
        actor: ActorId,
        origin: &Origin,
    ) -> Result<(), ApplyError> {
        // Defense in depth: `ChangeSet::validate` already rejects this, but
        // `apply` must not trust a set it did not validate. A plugin may write
        // only its own namespace, including the `ext` inline in an `Add`.
        if let Origin::Plugin(owner) = origin
            && object.ext.keys().any(|namespace| namespace != owner)
        {
            return Err(ApplyError::Denied);
        }
        validate_record(object)?;
        if object.id == ObjId::ROOT || object.id == ObjId::NONE {
            return Err(ApplyError::Conflict);
        }
        // `design/46 §1.5` Add row: the actor must be known and the id must be
        // one it has already issued (`counter < next_counter`); otherwise a
        // later `alloc_id` could hand out the same counter.
        let Some(actor_record) = self
            .base
            .header
            .actors
            .iter()
            .find(|record| record.id == object.id.actor())
        else {
            return Err(ApplyError::Malformed);
        };
        if object.id.counter() >= actor_record.next_counter {
            return Err(ApplyError::Malformed);
        }
        if self.object(object.id).is_some() {
            return Err(ApplyError::Conflict);
        }
        let restored = matches!(origin, Origin::Undo { .. } | Origin::Redo { .. });
        if self.tombstone(object.id).is_some() && !restored {
            return Err(ApplyError::Conflict);
        }
        if object.parent == ObjId::NONE || object.parent == object.id {
            return Err(ApplyError::Conflict);
        }
        if object.parent != ObjId::ROOT && self.object(object.parent).is_none() {
            return Err(ApplyError::Conflict);
        }
        if self.tombstone(object.parent).is_some() {
            return Err(ApplyError::Conflict);
        }
        if self.depth(object.parent)? >= MAX_DEPTH {
            return Err(ApplyError::LimitExceeded { limit: "depth" });
        }

        self.inverse.push(Op::Remove { id: object.id });
        let mut record = object.clone();
        if !restored {
            record.at = ObjStamp { lamport, actor };
        }
        self.put_object(record)
    }

    /// Applies [`Op::Remove`].
    fn remove(&mut self, id: ObjId, lamport: u64, actor: ActorId) -> Result<(), ApplyError> {
        if id == ObjId::ROOT || id == ObjId::NONE {
            return Err(ApplyError::Conflict);
        }
        let record = self.object(id).cloned().ok_or(ApplyError::NotFound)?;
        if !self.child_list(id).is_empty() {
            return Err(ApplyError::Conflict);
        }

        self.inverse.push(Op::Add {
            object: record.clone(),
        });
        self.objects.insert(id, None);
        self.tombstones
            .insert(id, Some(ObjStamp { lamport, actor }));
        self.remove_child(record.parent, id);
        for namespace in record.ext.keys() {
            self.ext.insert((id, namespace.clone()), None);
        }
        Ok(())
    }

    /// Applies [`Op::Modify`].
    fn modify(
        &mut self,
        id: ObjId,
        patch: &Patch,
        lamport: u64,
        actor: ActorId,
    ) -> Result<(), ApplyError> {
        let mut record = self.object(id).cloned().ok_or(ApplyError::NotFound)?;
        let mut inverse_fields = Vec::new();
        let mut reordered = false;
        for field in &patch.fields {
            match field {
                FieldPatch::Transform(value) => {
                    inverse_fields.push(FieldPatch::Transform(record.transform));
                    record.transform = *value;
                }
                FieldPatch::Bounds(value) => {
                    inverse_fields.push(FieldPatch::Bounds(record.bounds));
                    record.bounds = *value;
                }
                FieldPatch::Pos(value) => {
                    inverse_fields.push(FieldPatch::Pos(record.pos.clone()));
                    record.pos = value.clone();
                    reordered = true;
                }
                FieldPatch::StrokeStyle(value) => {
                    let Payload::Stroke(stroke) = &mut record.payload else {
                        return Err(ApplyError::Conflict);
                    };
                    inverse_fields.push(FieldPatch::StrokeStyle(stroke.style.clone()));
                    stroke.style = value.clone();
                }
                FieldPatch::Payload(patch) => {
                    let inverse = apply_payload_patch(&mut record.payload, patch)?;
                    inverse_fields.push(FieldPatch::Payload(inverse));
                }
            }
        }
        record.at = ObjStamp { lamport, actor };
        // `Modify` is the only way to change transform, bounds, style and
        // payload after `Add`, so the post-state must pass the same checks as
        // an added record.
        validate_record(&record)?;
        let parent = record.parent;
        self.objects.insert(id, Some(record));
        if reordered {
            self.remove_child(parent, id);
            self.insert_child(parent, id)?;
        }
        if !inverse_fields.is_empty() {
            self.inverse.push(Op::Modify {
                id,
                patch: Patch {
                    fields: inverse_fields,
                },
            });
        }
        Ok(())
    }

    /// Applies [`Op::Move`].
    fn move_object(
        &mut self,
        id: ObjId,
        parent: ObjId,
        pos: &OrderKey,
        lamport: u64,
        actor: ActorId,
    ) -> Result<(), ApplyError> {
        if parent == ObjId::NONE || parent == id {
            return Err(ApplyError::Conflict);
        }
        let record = self.object(id).cloned().ok_or(ApplyError::NotFound)?;
        if parent != ObjId::ROOT && self.object(parent).is_none() {
            return Err(ApplyError::Conflict);
        }
        if self.tombstone(parent).is_some() {
            return Err(ApplyError::Conflict);
        }

        let mut cursor = parent;
        let mut hops = 0;
        while cursor != ObjId::ROOT {
            if cursor == id {
                return Err(ApplyError::Conflict);
            }
            let ancestor = self.object(cursor).ok_or(ApplyError::Conflict)?;
            cursor = ancestor.parent;
            hops += 1;
            if hops > MAX_DEPTH {
                return Err(ApplyError::LimitExceeded { limit: "depth" });
            }
        }
        let new_depth = self.depth(parent)?.saturating_add(1);
        if new_depth.saturating_add(self.height(id)) > MAX_DEPTH {
            return Err(ApplyError::LimitExceeded { limit: "depth" });
        }

        self.inverse.push(Op::Move {
            id,
            parent: record.parent,
            pos: record.pos.clone(),
        });
        self.remove_child(record.parent, id);
        let mut moved = record;
        moved.parent = parent;
        moved.pos = pos.clone();
        moved.at = ObjStamp { lamport, actor };
        self.objects.insert(id, Some(moved));
        self.insert_child(parent, id)
    }

    /// Applies [`Op::Ext`]; the before-value comes from the document, not the
    /// caller, so the inverse always restores the real previous bytes.
    fn ext_update(
        &mut self,
        id: ObjId,
        namespace: &PluginId,
        after: Option<&Vec<u8>>,
        lamport: u64,
        actor: ActorId,
    ) -> Result<(), ApplyError> {
        let mut record = self.object(id).cloned().ok_or(ApplyError::NotFound)?;
        if let Some(bytes) = after
            && bytes.len() > MAX_OPAQUE_BYTES
        {
            return Err(ApplyError::LimitExceeded { limit: "ext" });
        }
        let before = record.ext.get(namespace).cloned();
        self.inverse.push(Op::Ext {
            id,
            ns: namespace.clone(),
            before: after.cloned(),
            after: before.clone(),
        });
        if let Some(bytes) = after {
            record.ext.insert(namespace.clone(), bytes.clone());
            self.ext
                .insert((id, namespace.clone()), Some(bytes.clone()));
        } else {
            record.ext.remove(namespace);
            self.ext.insert((id, namespace.clone()), None);
        }
        record.at = ObjStamp { lamport, actor };
        self.objects.insert(id, Some(record));
        Ok(())
    }
}

/// Applies one payload patch and returns the patch that undoes it.
fn apply_payload_patch(
    payload: &mut Payload,
    patch: &PayloadPatch,
) -> Result<PayloadPatch, ApplyError> {
    match patch {
        // `design/46 §1.5`: the samples patch is applied as a full
        // replacement; the wire keeps `mode` for forward compatibility. The
        // limit is checked over the declared result, so an `Append` can never
        // grow the stroke past 1 MiB.
        PayloadPatch::StrokeSamples { samples, mode } => {
            let Payload::Stroke(stroke) = payload else {
                return Err(ApplyError::Conflict);
            };
            let result_len = match mode {
                SampleMode::Append => stroke.samples.len().checked_add(samples.len()),
                SampleMode::Replace => Some(samples.len()),
            };
            let Some(result_len) = result_len else {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            };
            // `MAX_PAYLOAD_BYTES` caps the whole encoded payload; the framing
            // fields and the style extras are part of it (`I2`). Counting
            // only `samples * 32` would let `apply` produce a stroke that
            // `encode_document` then refuses.
            let encoded = result_len
                .checked_mul(core::mem::size_of::<Sample>())
                .and_then(|bytes| bytes.checked_add(MAX_PAYLOAD_OVERHEAD))
                .and_then(|bytes| bytes.checked_add(stroke.style.extra.len()));
            match encoded {
                Some(bytes) if bytes <= MAX_PAYLOAD_BYTES => {}
                _ => return Err(ApplyError::LimitExceeded { limit: "payload" }),
            }
            let before = core::mem::take(&mut stroke.samples);
            stroke.samples.clone_from(samples);
            Ok(PayloadPatch::StrokeSamples {
                samples: before,
                mode: SampleMode::Replace,
            })
        }
        PayloadPatch::ImageSampling(sampling) => {
            let Payload::Image(image) = payload else {
                return Err(ApplyError::Conflict);
            };
            let before = image.sampling;
            image.sampling = *sampling;
            Ok(PayloadPatch::ImageSampling(before))
        }
        PayloadPatch::EmbeddedSettings(settings) => {
            let Payload::Embedded(embedded) = payload else {
                return Err(ApplyError::Conflict);
            };
            let before = core::mem::take(&mut embedded.settings);
            embedded.settings.clone_from(settings);
            Ok(PayloadPatch::EmbeddedSettings(before))
        }
    }
}

/// Checks the strict style invariants of a stroke (`design/50 §4.2`).
///
/// Non-finite values stay `Malformed` for compatibility with the M4 decode
/// boundary; finite out-of-range values are `InvalidArgument`, and an
/// oversized `extra` is `LimitExceeded`.
fn validate_style(style: &fastform_api::StrokeStyle) -> Result<(), ApplyError> {
    if !style.size.is_finite() || !style.opacity.is_finite() {
        return Err(ApplyError::Malformed);
    }
    if style.size <= 0.0 || style.size > MAX_STYLE_SIZE {
        return Err(ApplyError::InvalidArgument);
    }
    if !(0.0..=1.0).contains(&style.opacity) {
        return Err(ApplyError::InvalidArgument);
    }
    if style.extra.len() > MAX_OPAQUE_BYTES {
        return Err(ApplyError::LimitExceeded { limit: "style" });
    }
    if !style.extra.is_empty() && !is_canonical_cbor(&style.extra) {
        return Err(ApplyError::InvalidArgument);
    }
    Ok(())
}

/// Checks the strict record invariants for `Add` and `Modify`.
///
/// Runs the legacy decode-level checks first, then validates style ranges and
/// canonical `extra`, bounds dimensions, image/embedded natural sizes and that
/// every stroke sample centre mapped through `record.transform` lies inside
/// the parent-space `record.bounds` (exact inclusive comparison).
fn validate_record(record: &ObjectRecord) -> Result<(), ApplyError> {
    validate_record_legacy(record)?;
    match &record.payload {
        Payload::Stroke(stroke) => {
            validate_style(&stroke.style)?;
            let [m00, m01, tx, m10, m11, ty] = record.transform.m;
            let Rect {
                x: bx,
                y: by,
                w: bw,
                h: bh,
            } = record.bounds;
            let right = bx + bw;
            let bottom = by + bh;
            for sample in &stroke.samples {
                if !sample.x.is_finite() || !sample.y.is_finite() {
                    return Err(ApplyError::InvalidArgument);
                }
                let x = m00 * sample.x + m01 * sample.y + tx;
                let y = m10 * sample.x + m11 * sample.y + ty;
                if x < bx || x > right || y < by || y > bottom {
                    return Err(ApplyError::InvalidArgument);
                }
            }
        }
        Payload::Image(image) => {
            if record.bounds.w <= 0.0 || record.bounds.h <= 0.0 {
                return Err(ApplyError::InvalidArgument);
            }
            validate_natural(image.natural)?;
        }
        Payload::Embedded(embedded) => {
            if record.bounds.w <= 0.0 || record.bounds.h <= 0.0 {
                return Err(ApplyError::InvalidArgument);
            }
            validate_natural(embedded.natural)?;
        }
        Payload::Group(_) | Payload::Plugin(_) | Payload::Unavailable(_) => {}
    }
    Ok(())
}

/// Checks that both natural dimensions are in `1..=65535`.
fn validate_natural(natural: [u32; 2]) -> Result<(), ApplyError> {
    if (1..=65_535).contains(&natural[0]) && (1..=65535).contains(&natural[1]) {
        Ok(())
    } else {
        Err(ApplyError::InvalidArgument)
    }
}

/// Commits the overlay deltas to the document.
fn commit(
    document: &mut Document,
    objects: BTreeMap<ObjId, Option<ObjectRecord>>,
    children: BTreeMap<ObjId, Vec<ObjId>>,
    tombstones: BTreeMap<ObjId, Option<ObjStamp>>,
    ext: BTreeMap<(ObjId, PluginId), Option<Vec<u8>>>,
) {
    for (id, value) in objects {
        match value {
            Some(record) => {
                document.objects.insert(id, record);
            }
            None => {
                document.objects.remove(&id);
            }
        }
    }
    for (parent, list) in children {
        document.children.insert(parent, list);
    }
    for (id, value) in tombstones {
        match value {
            Some(stamp) => {
                document.tombstones.insert(id, stamp);
            }
            None => {
                document.tombstones.remove(&id);
            }
        }
    }
    for (key, value) in ext {
        match value {
            Some(bytes) => {
                document.ext.insert(key, bytes);
            }
            None => {
                document.ext.remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::eraser::plan_pixel_to_change_set;
    use crate::{StrokeExtra, StrokeStyleUpdate};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use fastform_api::{
        ActorId, ActorRecord, Base, CHANGESET_SCHEMA_V1, ChangeSet, Color, Cut, DecodedDocument,
        DocView, DocumentHeader, DocumentId, EditPlan, EmbeddedPayload, EraseMode, EraseOp,
        FieldPatch, ImagePayload, MAX_STYLE_SIZE, Mat2x3, MediaType, ObjId, ObjStamp, ObjectRecord,
        Op, OrderKey, Origin, Patch, Payload, PayloadPatch, PluginId, PluginRef, PrefixVersion,
        Rect, ResourceId, Sample, SampleMode, StrokePayload, StrokeStyle, TxId, encode_document,
        rect_under,
    };
    use proptest::prelude::*;

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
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

    fn document() -> Document {
        Document::new(header(), actor(), 1, 2).expect("document")
    }

    fn change(doc: &Document, ops: Vec<Op>) -> ChangeSet {
        ChangeSet {
            schema: CHANGESET_SCHEMA_V1,
            doc: doc.header().document_id,
            tx: TxId {
                actor: actor(),
                seq: doc.next_seq,
            },
            lamport: doc.header().lamport.saturating_add(1),
            base: Base {
                rev: doc.generation(),
                deps: doc.header().frontier.clone(),
            },
            start_op: doc.next_op,
            origin: Origin::User,
            gesture: None,
            pre: Vec::new(),
            ops,
            unknown: Vec::new(),
        }
    }

    fn style(size: f32, opacity: f32, extra: Vec<u8>) -> StrokeStyle {
        StrokeStyle {
            size,
            color: Color(0xff00_0000),
            opacity,
            extra,
        }
    }

    fn stroke(
        counter: u64,
        transform: Mat2x3,
        bounds: Rect,
        style: StrokeStyle,
        samples: Vec<Sample>,
    ) -> ObjectRecord {
        ObjectRecord {
            id: ObjId::new(actor(), counter).expect("valid object id"),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform,
            bounds,
            payload: Payload::Stroke(StrokePayload {
                brush: PluginRef {
                    id: PluginId::new("com.fastform.brush.pencil").expect("valid brush id"),
                    version: PrefixVersion::new(0, 1, 0),
                },
                seed: 7,
                samples,
                style,
                unknown: Vec::new(),
            }),
            ext: alloc::collections::BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn snapshot(doc: &Document) -> (Vec<u8>, u64) {
        let (decoded, _) = doc.to_decoded();
        (
            encode_document(&decoded).expect("document encodes"),
            doc.generation(),
        )
    }

    fn assert_unchanged(doc: &Document, before: &(Vec<u8>, u64)) {
        assert_eq!(&snapshot(doc), before);
    }

    fn add_ops(object: ObjectRecord) -> Vec<Op> {
        vec![Op::Add { object }]
    }

    fn modify_ops(id: ObjId, fields: Vec<FieldPatch>) -> Vec<Op> {
        vec![Op::Modify {
            id,
            patch: Patch { fields },
        }]
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one test covers every raw-apply style and bounds rejection"
    )]
    fn raw_apply_rejects_invalid_style_and_bounds() {
        let valid_bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let sample = vec![Sample::new(5.0, 5.0, 0.5, 0.0, 0.0, 1)];
        let identity = Mat2x3::IDENTITY;

        // Add cases: each invalid record is rejected before any mutation.
        let mut doc = document();
        let before = snapshot(&doc);
        let rejected_adds: Vec<(ObjectRecord, ApplyError)> = vec![
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(0.0, 1.0, Vec::new()),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(MAX_STYLE_SIZE + 1.0, 1.0, Vec::new()),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(f32::NAN, 1.0, Vec::new()),
                    sample.clone(),
                ),
                ApplyError::Malformed,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(2.0, 1.5, Vec::new()),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(2.0, -0.1, Vec::new()),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(2.0, 1.0, vec![0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02]),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(2.0, 1.0, vec![0xff]),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(2.0, 1.0, vec![0_u8; MAX_OPAQUE_BYTES + 1]),
                    sample.clone(),
                ),
                ApplyError::LimitExceeded { limit: "bytes" },
            ),
            (
                stroke(
                    2,
                    identity,
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                    style(2.0, 1.0, Vec::new()),
                    sample.clone(),
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    Mat2x3::new([1.0, 0.0, 20.0, 0.0, 1.0, 0.0]),
                    valid_bounds,
                    style(2.0, 1.0, Vec::new()),
                    vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 1)],
                ),
                ApplyError::InvalidArgument,
            ),
            (
                stroke(
                    2,
                    identity,
                    valid_bounds,
                    style(2.0, 1.0, Vec::new()),
                    vec![Sample::new(5.0, 12.0, 0.5, 0.0, 0.0, 1)],
                ),
                ApplyError::InvalidArgument,
            ),
        ];
        for (object, expected) in rejected_adds {
            let set = change(&doc, add_ops(object));
            assert_eq!(doc.apply(&set), Err(expected));
            assert_unchanged(&doc, &before);
        }

        // Image and Embedded invariants are validated on Add too.
        let image_zero = ObjectRecord {
            id: ObjId::new(actor(), 2).expect("valid id"),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: identity,
            bounds: Rect::new(0.0, 0.0, 0.0, 10.0),
            payload: Payload::Image(ImagePayload {
                resource: ResourceId::new([1; 32]),
                natural: [10, 10],
                sampling: fastform_api::Sampling::Linear,
                unknown: Vec::new(),
            }),
            ext: alloc::collections::BTreeMap::new(),
            unknown: Vec::new(),
        };
        let set = change(&doc, add_ops(image_zero));
        assert_eq!(doc.apply(&set), Err(ApplyError::InvalidArgument));
        assert_unchanged(&doc, &before);

        let image_bad_natural = ObjectRecord {
            id: ObjId::new(actor(), 2).expect("valid id"),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: identity,
            bounds: Rect::new(0.0, 0.0, 10.0, 10.0),
            payload: Payload::Image(ImagePayload {
                resource: ResourceId::new([1; 32]),
                natural: [0, 10],
                sampling: fastform_api::Sampling::Linear,
                unknown: Vec::new(),
            }),
            ext: alloc::collections::BTreeMap::new(),
            unknown: Vec::new(),
        };
        let set = change(&doc, add_ops(image_bad_natural));
        assert_eq!(doc.apply(&set), Err(ApplyError::InvalidArgument));
        assert_unchanged(&doc, &before);

        let embedded_zero = ObjectRecord {
            id: ObjId::new(actor(), 2).expect("valid id"),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: identity,
            bounds: Rect::new(0.0, 0.0, 10.0, 0.0),
            payload: Payload::Embedded(EmbeddedPayload {
                media_type: MediaType::new("application/pdf").expect("valid media type"),
                provider: None,
                resource: ResourceId::new([1; 32]),
                natural: [10, 10],
                poster: None,
                settings: Vec::new(),
                unknown: Vec::new(),
            }),
            ext: alloc::collections::BTreeMap::new(),
            unknown: Vec::new(),
        };
        let set = change(&doc, add_ops(embedded_zero));
        assert_eq!(doc.apply(&set), Err(ApplyError::InvalidArgument));
        assert_unchanged(&doc, &before);

        let embedded_zero_width = ObjectRecord {
            id: ObjId::new(actor(), 2).expect("valid id"),
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: identity,
            bounds: Rect::new(0.0, 0.0, 0.0, 10.0),
            payload: Payload::Embedded(EmbeddedPayload {
                media_type: MediaType::new("application/pdf").expect("valid media type"),
                provider: None,
                resource: ResourceId::new([1; 32]),
                natural: [10, 10],
                poster: None,
                settings: Vec::new(),
                unknown: Vec::new(),
            }),
            ext: alloc::collections::BTreeMap::new(),
            unknown: Vec::new(),
        };
        let set = change(&doc, add_ops(embedded_zero_width));
        assert_eq!(doc.apply(&set), Err(ApplyError::InvalidArgument));
        assert_unchanged(&doc, &before);

        // A valid stroke adds, then the same invariants apply to Modify.
        let baseline = stroke(
            3,
            identity,
            valid_bounds,
            style(2.0, 1.0, Vec::new()),
            sample.clone(),
        );
        let seed = change(&doc, add_ops(baseline));
        doc.apply(&seed).expect("valid stroke adds");
        let stroke_id = ObjId::new(actor(), 3).expect("valid id");
        let before = snapshot(&doc);

        let rejected_modifies: Vec<(Vec<FieldPatch>, ApplyError)> = vec![
            (
                vec![FieldPatch::Bounds(Rect::new(0.0, 0.0, 1.0, 1.0))],
                ApplyError::InvalidArgument,
            ),
            (
                vec![FieldPatch::StrokeStyle(style(0.0, 1.0, Vec::new()))],
                ApplyError::InvalidArgument,
            ),
            (
                vec![FieldPatch::StrokeStyle(style(2.0, 1.5, Vec::new()))],
                ApplyError::InvalidArgument,
            ),
            (
                vec![FieldPatch::StrokeStyle(style(
                    2.0,
                    1.0,
                    vec![0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02],
                ))],
                ApplyError::InvalidArgument,
            ),
            (
                vec![FieldPatch::StrokeStyle(style(
                    2.0,
                    1.0,
                    vec![0_u8; MAX_OPAQUE_BYTES + 1],
                ))],
                ApplyError::LimitExceeded { limit: "bytes" },
            ),
            (
                vec![FieldPatch::Transform(Mat2x3::new([
                    1.0, 0.0, 20.0, 0.0, 1.0, 0.0,
                ]))],
                ApplyError::InvalidArgument,
            ),
            (
                vec![FieldPatch::Payload(PayloadPatch::StrokeSamples {
                    samples: vec![Sample::new(50.0, 50.0, 0.5, 0.0, 0.0, 2)],
                    mode: SampleMode::Replace,
                })],
                ApplyError::InvalidArgument,
            ),
        ];
        for (fields, expected) in rejected_modifies {
            let set = change(&doc, modify_ops(stroke_id, fields));
            assert_eq!(doc.apply(&set), Err(expected));
            assert_unchanged(&doc, &before);
        }

        // A canonical extra map and a transform that keeps samples in bounds
        // are still accepted.
        let valid_modify = change(
            &doc,
            modify_ops(
                stroke_id,
                vec![
                    FieldPatch::StrokeStyle(style(2.0, 1.0, vec![0xa1, 0x61, b'a', 0x01])),
                    FieldPatch::Transform(Mat2x3::new([1.0, 0.0, 2.0, 0.0, 1.0, 2.0])),
                ],
            ),
        );
        doc.apply(&valid_modify)
            .expect("valid restyle modify applies");

        // The alias `restyle_raw_apply_rejects_invalid_style` is the same set
        // of size/opacity/extra/bounds cases exercised above.
    }
    /// Canonical bytes of the object/tombstone state, ignoring dynamic header
    /// counters so undo/redo can be compared byte for byte.
    fn object_state(doc: &Document) -> Vec<u8> {
        let mut decoded = doc.to_decoded().0;
        let mut fixed = header();
        fixed.actors[0].next_counter = 1_000_000_000;
        decoded.header = fixed;
        decoded.tombstones.clear();
        encode_document(&decoded).expect("document state encodes")
    }

    fn pencil_resolver(candidate: &PluginRef) -> bool {
        candidate.id == PluginId::new("com.fastform.brush.pencil").expect("valid id")
            && candidate.version == PrefixVersion::new(0, 1, 0)
    }

    fn pixel_canonical_t(k: usize, n: usize) -> f32 {
        let numerator = f32::from(u16::try_from(k).expect("small boundary"));
        let denominator = f32::from(u16::try_from(n - 1).expect("small sample count"));
        numerator / denominator
    }

    fn seeded_document(record: ObjectRecord) -> Document {
        let decoded = DecodedDocument {
            header: header(),
            objects: vec![record],
            tombstones: Vec::new(),
            resources: Vec::new(),
            unknown: Vec::new(),
        };
        Document::from_decoded(decoded, Vec::new()).expect("seeded document opens")
    }

    #[test]
    fn pixel_eraser_undo_redo_restores_exact_bytes() {
        let samples = vec![
            Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0),
            Sample::new(10.0, 0.0, 0.5, 0.0, 0.0, 1),
            Sample::new(20.0, 0.0, 0.5, 0.0, 0.0, 2),
            Sample::new(30.0, 0.0, 0.5, 0.0, 0.0, 3),
            Sample::new(40.0, 0.0, 0.5, 0.0, 0.0, 4),
        ];
        let original = stroke(
            2,
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 40.0, 1.0),
            style(2.0, 1.0, Vec::new()),
            samples,
        );
        let mut doc = seeded_document(original.clone());
        let before = object_state(&doc);

        let plan = EditPlan {
            ops: vec![EraseOp::Split {
                id: ObjId::new(actor(), 2).expect("stroke id"),
                cuts: vec![Cut {
                    t: pixel_canonical_t(2, 5),
                }],
            }],
            confidence: 1.0,
        };
        let pixel_change =
            plan_pixel_to_change_set(&mut doc, &plan, EraseMode::Split, &pencil_resolver)
                .expect("pixel change builds");
        doc.apply(&pixel_change).expect("pixel change applies");
        doc.debug_check().expect("document invariants hold");
        let after = object_state(&doc);
        assert_ne!(before, after);
        let fragments_after = doc.to_decoded().0.objects.clone();

        doc.undo().expect("undo runs").expect("undo available");
        assert_eq!(
            object_state(&doc),
            before,
            "undo restores the exact stroke bytes"
        );
        assert_eq!(doc.to_decoded().0.objects, vec![original.clone()]);

        doc.redo().expect("redo runs").expect("redo available");
        assert_eq!(object_state(&doc), after, "redo restores the same bytes");
        assert_eq!(
            doc.to_decoded().0.objects,
            fragments_after,
            "redo keeps the same fragment ids"
        );

        doc.undo()
            .expect("second undo runs")
            .expect("undo available");
        assert_eq!(object_state(&doc), before);
        doc.redo()
            .expect("second redo runs")
            .expect("redo available");
        assert_eq!(object_state(&doc), after);
    }

    /// Builds one deterministic plan over the first live stroke, if any.
    fn property_plan(doc: &Document, decision: u8, split: bool) -> Option<(EditPlan, EraseMode)> {
        let decoded = doc.to_decoded().0;
        let record = decoded
            .objects
            .into_iter()
            .find(|record| matches!(&record.payload, Payload::Stroke(_)))?;
        let Payload::Stroke(stroke) = &record.payload else {
            return None;
        };
        let n = stroke.samples.len();
        if split {
            if n < 2 {
                return None;
            }
            let k = 1 + usize::from(decision) % (n - 1);
            Some((
                EditPlan {
                    ops: vec![EraseOp::Split {
                        id: record.id,
                        cuts: vec![Cut {
                            t: pixel_canonical_t(k, n),
                        }],
                    }],
                    confidence: 1.0,
                },
                EraseMode::Split,
            ))
        } else {
            let start = usize::from(decision) % n;
            Some((
                EditPlan {
                    ops: vec![EraseOp::Mask {
                        id: record.id,
                        ranges: vec![fastform_api::Range {
                            start: u32::try_from(start).expect("fits"),
                            end: u32::try_from(start + 1).expect("fits"),
                        }],
                    }],
                    confidence: 1.0,
                },
                EraseMode::Mask { strength: 1.0 },
            ))
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

        #[test]
        fn pixel_eraser_undo_redo_property(decisions in proptest::collection::vec(any::<u8>(), 1..=24)) {
            let samples = vec![
                Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0),
                Sample::new(10.0, 0.0, 0.5, 0.0, 0.0, 1),
                Sample::new(20.0, 0.0, 0.5, 0.0, 0.0, 2),
                Sample::new(30.0, 0.0, 0.5, 0.0, 0.0, 3),
                Sample::new(40.0, 0.0, 0.5, 0.0, 0.0, 4),
                Sample::new(50.0, 0.0, 0.5, 0.0, 0.0, 5),
            ];
            let initial = stroke(
                2,
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 50.0, 1.0),
                style(2.0, 1.0, Vec::new()),
                samples,
            );
            let mut doc = seeded_document(initial);
            let mut states = vec![object_state(&doc)];
            let mut position = 0_usize;

            for decision in decisions {
                match decision % 5 {
                    0 | 1 => {
                        let split = decision % 5 == 0;
                        let before = object_state(&doc);
                        if let Some((plan, mode)) = property_plan(&doc, decision, split) {
                            match plan_pixel_to_change_set(&mut doc, &plan, mode, &pencil_resolver) {
                                Ok(change) if !change.ops.is_empty() => {
                                    doc.apply(&change).expect("pixel change applies");
                                    doc.debug_check().expect("invariants hold");
                                    let after = object_state(&doc);
                                    states.truncate(position + 1);
                                    states.push(after);
                                    position += 1;
                                }
                                Ok(_) => {
                                    prop_assert_eq!(object_state(&doc), before);
                                }
                                Err(_) => {
                                    prop_assert_eq!(object_state(&doc), before);
                                }
                            }
                        } else {
                            prop_assert_eq!(object_state(&doc), before);
                        }
                    }
                    2 => {
                        let undone = doc.undo().expect("undo runs");
                        if position > 0 {
                            prop_assert!(undone.is_some());
                            position -= 1;
                        } else {
                            prop_assert!(undone.is_none());
                        }
                        prop_assert_eq!(object_state(&doc), states[position].clone());
                    }
                    3 => {
                        let redone = doc.redo().expect("redo runs");
                        if position + 1 < states.len() {
                            prop_assert!(redone.is_some());
                            position += 1;
                        } else {
                            prop_assert!(redone.is_none());
                        }
                        prop_assert_eq!(object_state(&doc), states[position].clone());
                    }
                    _ => {}
                }
            }

            // Undo everything, then redo everything: deterministic convergence.
            while position > 0 {
                prop_assert!(doc.undo().expect("undo runs").is_some());
                position -= 1;
                prop_assert_eq!(object_state(&doc), states[position].clone());
            }
            while position + 1 < states.len() {
                prop_assert!(doc.redo().expect("redo runs").is_some());
                position += 1;
                prop_assert_eq!(object_state(&doc), states[position].clone());
            }
        }
    }

    #[test]
    fn restyle_undo_restores_style_and_bounds() {
        let extra = vec![0xa1, 0x61, b'a', 0x01];
        let samples = vec![
            Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0),
            Sample::new(10.0, 0.0, 0.5, 0.0, 0.0, 1),
        ];
        let original = stroke(
            2,
            Mat2x3::IDENTITY,
            Rect::new(-1.0, -1.0, 12.0, 2.0),
            style(2.0, 1.0, extra.clone()),
            samples,
        );
        let mut doc = seeded_document(original.clone());
        let normalized = |doc: &Document| -> Vec<u8> {
            let mut decoded = doc.to_decoded().0;
            for record in &mut decoded.objects {
                record.at = ObjStamp {
                    lamport: 0,
                    actor: actor(),
                };
            }
            let mut fixed = header();
            fixed.actors[0].next_counter = 1_000_000_000;
            decoded.header = fixed;
            decoded.tombstones.clear();
            encode_document(&decoded).expect("state encodes")
        };
        let before = normalized(&doc);
        let before_generation = doc.generation();
        let stroke_id = ObjId::new(actor(), 2).expect("stroke id");
        let update = StrokeStyleUpdate {
            size: 8.0,
            opacity: 0.4,
            color: Color(0x5566_7788),
            extra: StrokeExtra::Preserve,
        };
        let local = Rect::new(-3.0, -3.0, 17.0, 7.0);
        let change = doc
            .edit_restyle(
                &[stroke_id],
                &update,
                &pencil_resolver,
                &mut |_record, _payload, _style| Ok(local),
            )
            .expect("restyle builds");
        doc.apply(&change).expect("restyle applies");
        assert_eq!(doc.generation(), before_generation + 1);
        let after = normalized(&doc);
        assert_ne!(before, after);
        let after_objects = doc.to_decoded().0.objects.clone();
        let Payload::Stroke(stroke) = &after_objects[0].payload else {
            panic!("stroke expected");
        };
        assert_eq!(stroke.style.size, 8.0);
        assert_eq!(stroke.style.opacity, 0.4);
        assert_eq!(stroke.style.color, Color(0x5566_7788));
        assert_eq!(stroke.style.extra, extra);
        assert_eq!(after_objects[0].bounds, rect_under(Mat2x3::IDENTITY, local));

        doc.undo().expect("undo runs").expect("undo available");
        assert_eq!(
            normalized(&doc),
            before,
            "undo restores style and bounds byte-for-byte"
        );
        let restored = doc.to_decoded().0.objects;
        assert_eq!(restored[0].bounds, original.bounds);
        assert_eq!(restored[0].payload, original.payload);

        doc.redo().expect("redo runs").expect("redo available");
        assert_eq!(normalized(&doc), after, "redo restores the restyled state");
        let redone = doc.to_decoded().0.objects;
        assert_eq!(redone[0].bounds, after_objects[0].bounds);
        assert_eq!(redone[0].payload, after_objects[0].payload);
    }

    fn group_record(counter: u64, parent: ObjId, pos: &str) -> ObjectRecord {
        ObjectRecord {
            id: ObjId::new(actor(), counter).expect("valid object id"),
            parent,
            pos: key(pos),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: Mat2x3::IDENTITY,
            bounds: Rect::new(0.0, 0.0, 10.0, 10.0),
            payload: Payload::Group(fastform_api::GroupPayload {
                unknown: Vec::new(),
            }),
            ext: alloc::collections::BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn cbor_bstr(payload_len: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        if payload_len <= 23 {
            bytes.push(0x40 | u8::try_from(payload_len).expect("small length"));
        } else if payload_len <= 0xff {
            bytes.push(0x58);
            bytes.push(u8::try_from(payload_len).expect("one-byte length"));
        } else if payload_len <= 0xffff {
            bytes.push(0x59);
            bytes.extend_from_slice(
                &u16::try_from(payload_len)
                    .expect("two-byte length")
                    .to_be_bytes(),
            );
        } else {
            bytes.push(0x5a);
            bytes.extend_from_slice(
                &u32::try_from(payload_len)
                    .expect("four-byte length")
                    .to_be_bytes(),
            );
        }
        bytes.resize(bytes.len() + payload_len, 0);
        bytes
    }

    fn envelope_of_exactly_max_bytes_is_accepted() {
        let mut doc = document();
        let mut set = change(&doc, Vec::new());
        set.unknown = vec![(String::from("p"), cbor_bstr(0))];
        let base_len = encode_change_set(&set)
            .expect("small envelope encodes")
            .len();
        let extra_header = 4_usize;
        let pad = MAX_CHANGESET_BYTES - base_len - extra_header;
        set.unknown = vec![(String::from("p"), cbor_bstr(pad))];
        let encoded = encode_change_set(&set).expect("exact-limit envelope encodes");
        assert_eq!(encoded.len(), MAX_CHANGESET_BYTES);

        let inverse = doc
            .apply(&set)
            .expect("exactly MAX_CHANGESET_BYTES is accepted");
        assert_eq!(inverse.ops, Vec::<Op>::new());
        assert_eq!(doc.generation(), 0);
        assert_eq!(doc.next_seq, 2);

        let mut over = change(&doc, Vec::new());
        over.unknown = vec![(String::from("p"), cbor_bstr(pad + 1))];
        assert_eq!(
            doc.apply(&over),
            Err(ApplyError::LimitExceeded { limit: "bytes" })
        );
        assert_eq!(doc.generation(), 0);
    }

    fn apply_accepts_exactly_the_maximum_operation_count() {
        let mut doc = document();
        let baseline = stroke(
            2,
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            style(2.0, 1.0, Vec::new()),
            vec![Sample::new(5.0, 5.0, 0.5, 0.0, 0.0, 1)],
        );
        let id = ObjId::new(actor(), 2).expect("valid id");
        let seed = change(&doc, add_ops(baseline));
        doc.apply(&seed).expect("baseline adds");
        let patch = Patch {
            fields: vec![FieldPatch::Bounds(Rect::new(1.0, 1.0, 5.0, 5.0))],
        };
        let ops = vec![Op::Modify { id, patch }; MAX_OPS];
        let set = change(&doc, ops);
        doc.apply(&set).expect("4096 operations are accepted");
        assert_eq!(doc.generation(), 2);
        assert_eq!(
            doc.object(id).expect("object").bounds,
            Rect::new(1.0, 1.0, 5.0, 5.0)
        );

        let too_many = vec![
            Op::Modify {
                id,
                patch: Patch {
                    fields: vec![FieldPatch::Bounds(Rect::new(2.0, 2.0, 3.0, 3.0))],
                },
            };
            MAX_OPS + 1
        ];
        let over = change(&doc, too_many);
        assert_eq!(
            doc.apply(&over),
            Err(ApplyError::LimitExceeded { limit: "ops" })
        );
        assert_eq!(doc.generation(), 2);
        assert_eq!(
            doc.object(id).expect("object").bounds,
            Rect::new(1.0, 1.0, 5.0, 5.0)
        );
    }

    fn local_counters_must_match_the_next_sequence_and_start_op() {
        let mut doc = document();
        let mut wrong_seq = change(&doc, Vec::new());
        wrong_seq.tx.seq = 2;
        assert_eq!(doc.apply(&wrong_seq), Err(ApplyError::Protocol));
        assert_eq!(doc.generation(), 0);

        let mut wrong_start = change(&doc, Vec::new());
        wrong_start.start_op = 3;
        assert_eq!(doc.apply(&wrong_start), Err(ApplyError::Protocol));
        assert_eq!(doc.generation(), 0);
        assert_eq!(doc.next_seq, 1);
        assert_eq!(doc.next_op, 2);
    }

    fn apply_empty_with_pre(
        doc: &mut Document,
        pre: Vec<Precondition>,
    ) -> Result<ChangeSet, ApplyError> {
        let mut set = change(doc, Vec::new());
        set.pre = pre;
        doc.apply(&set)
    }

    fn record_at_precondition_checks_both_lamport_and_actor() {
        let mut doc = document();
        let first = group_record(2, ObjId::ROOT, "A");
        let id = first.id;
        let seed = change(&doc, add_ops(first));
        doc.apply(&seed).expect("object adds");
        let stamp = doc.object(id).expect("object").at;
        assert_eq!(stamp.lamport, 1);
        assert_eq!(stamp.actor, actor());

        let other = ActorId::new(2).expect("valid actor");
        assert!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::RecordAt {
                    id,
                    lamport: stamp.lamport,
                    actor: stamp.actor,
                }]
            )
            .is_ok()
        );
        assert_eq!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::RecordAt {
                    id,
                    lamport: stamp.lamport + 1,
                    actor: stamp.actor,
                }]
            ),
            Err(ApplyError::Conflict)
        );
        assert_eq!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::RecordAt {
                    id,
                    lamport: stamp.lamport,
                    actor: other,
                }]
            ),
            Err(ApplyError::Conflict)
        );
        assert_eq!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::RecordAt {
                    id,
                    lamport: stamp.lamport + 1,
                    actor: other,
                }]
            ),
            Err(ApplyError::Conflict)
        );
        let missing = ObjId::new(actor(), 99).expect("valid id");
        assert_eq!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::RecordAt {
                    id: missing,
                    lamport: stamp.lamport,
                    actor: stamp.actor,
                }]
            ),
            Err(ApplyError::Conflict)
        );
    }

    fn parent_precondition_checks_the_stored_parent() {
        let mut doc = document();
        let first = group_record(2, ObjId::ROOT, "A");
        let second = group_record(3, ObjId::ROOT, "B");
        let id = first.id;
        let other_parent = second.id;
        let seed = change(
            &doc,
            vec![Op::Add { object: first }, Op::Add { object: second }],
        );
        doc.apply(&seed).expect("objects add");

        assert!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::Parent {
                    id,
                    parent: ObjId::ROOT,
                }]
            )
            .is_ok()
        );
        assert_eq!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::Parent {
                    id,
                    parent: other_parent,
                }]
            ),
            Err(ApplyError::Conflict)
        );
        assert_eq!(
            apply_empty_with_pre(
                &mut doc,
                vec![Precondition::Parent {
                    id: ObjId::new(actor(), 99).expect("valid id"),
                    parent: ObjId::ROOT,
                }]
            ),
            Err(ApplyError::Conflict)
        );
    }

    fn add_rejects_the_65th_level_of_nesting() {
        let mut doc = document();
        let id_at = |level: u64| ObjId::new(actor(), level + 1).expect("valid id");
        let mut ops = Vec::new();
        for level in 1..=64_u64 {
            let parent = if level == 1 {
                ObjId::ROOT
            } else {
                id_at(level - 1)
            };
            ops.push(Op::Add {
                object: group_record(level + 1, parent, "A"),
            });
        }
        let set = change(&doc, ops);
        doc.apply(&set).expect("a 64-level chain is accepted");
        assert_eq!(doc.object_count(), 64);

        let too_deep = change(
            &doc,
            vec![Op::Add {
                object: group_record(66, id_at(64), "A"),
            }],
        );
        assert_eq!(
            doc.apply(&too_deep),
            Err(ApplyError::LimitExceeded { limit: "depth" })
        );
        assert_eq!(doc.object_count(), 64);
        assert_eq!(doc.generation(), 1);
    }

    fn move_checks_the_new_depth_plus_subtree_height() {
        let mut doc = document();
        let chain_id = |level: u64| ObjId::new(actor(), level + 1).expect("valid id");
        let sub = ObjId::new(actor(), 70).expect("valid id");
        let mid = ObjId::new(actor(), 71).expect("valid id");
        let leaf = ObjId::new(actor(), 72).expect("valid id");
        let mut ops = Vec::new();
        for level in 1..=62_u64 {
            let parent = if level == 1 {
                ObjId::ROOT
            } else {
                chain_id(level - 1)
            };
            ops.push(Op::Add {
                object: group_record(level + 1, parent, "A"),
            });
        }
        ops.push(Op::Add {
            object: group_record(70, ObjId::ROOT, "B"),
        });
        ops.push(Op::Add {
            object: group_record(71, sub, "A"),
        });
        ops.push(Op::Add {
            object: group_record(72, mid, "A"),
        });
        let seed = change(&doc, ops);
        doc.apply(&seed).expect("fixture tree adds");
        assert_eq!(doc.object_count(), 65);

        // depth(p62)=62, new_depth=63, height(sub)=2 -> 65 > 64.
        let too_deep = change(
            &doc,
            vec![Op::Move {
                id: sub,
                parent: chain_id(62),
                pos: key("B"),
            }],
        );
        assert_eq!(
            doc.apply(&too_deep),
            Err(ApplyError::LimitExceeded { limit: "depth" })
        );
        assert_eq!(doc.parent(sub), Some(ObjId::ROOT));
        assert_eq!(doc.generation(), 1);

        // depth(p61)=61, new_depth=62, height(sub)=2 -> exactly 64.
        let allowed = change(
            &doc,
            vec![Op::Move {
                id: sub,
                parent: chain_id(61),
                pos: key("B"),
            }],
        );
        doc.apply(&allowed).expect("exactly MAX_DEPTH is accepted");
        assert_eq!(doc.parent(sub), Some(chain_id(61)));
        assert_eq!(doc.children(ObjId::ROOT), &[chain_id(1)]);
        assert_eq!(doc.children(chain_id(61)), &[chain_id(62), sub]);
        assert_eq!(doc.children(sub), &[mid]);
        assert_eq!(doc.children(mid), &[leaf]);
        assert_eq!(doc.generation(), 2);
    }

    fn ext_update_writes_reads_and_inverts_opaque_bytes() {
        let mut doc = document();
        let baseline = group_record(2, ObjId::ROOT, "A");
        let id = baseline.id;
        let seed = change(&doc, add_ops(baseline));
        doc.apply(&seed).expect("object adds");
        let namespace = PluginId::new("com.example.plugin").expect("valid namespace");
        let bytes = vec![1, 2, 3, 4];
        let set = change(
            &doc,
            vec![Op::Ext {
                id,
                ns: namespace.clone(),
                before: None,
                after: Some(bytes.clone()),
            }],
        );
        let inverse = doc.apply(&set).expect("Ext applies");
        assert_eq!(
            doc.object(id).expect("object").ext.get(&namespace),
            Some(&bytes)
        );
        assert_eq!(doc.generation(), 2);
        assert_eq!(
            inverse.ops,
            vec![Op::Ext {
                id,
                ns: namespace.clone(),
                before: Some(bytes.clone()),
                after: None,
            }]
        );

        // Exactly MAX_OPAQUE_BYTES is accepted.
        let largest = vec![7_u8; MAX_OPAQUE_BYTES];
        let set = change(
            &doc,
            vec![Op::Ext {
                id,
                ns: namespace.clone(),
                before: Some(bytes),
                after: Some(largest.clone()),
            }],
        );
        doc.apply(&set).expect("4096 opaque bytes apply");
        assert_eq!(
            doc.object(id).expect("object").ext.get(&namespace),
            Some(&largest)
        );
        assert_eq!(doc.generation(), 3);
    }

    fn style_boundaries_accept_the_exact_limits() {
        let mut doc = document();
        let largest = stroke(
            2,
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            style(MAX_STYLE_SIZE, 1.0, Vec::new()),
            vec![Sample::new(5.0, 5.0, 0.5, 0.0, 0.0, 1)],
        );
        let set = change(&doc, add_ops(largest));
        doc.apply(&set).expect("size 1024.0 is accepted");
        let id = ObjId::new(actor(), 2).expect("valid id");
        let Payload::Stroke(payload) = &doc.object(id).expect("object").payload else {
            panic!("stroke expected");
        };
        assert_eq!(payload.style.size, MAX_STYLE_SIZE);

        // Canonical CBOR byte string of exactly MAX_OPAQUE_BYTES bytes.
        let extra = cbor_bstr(MAX_OPAQUE_BYTES - 3);
        assert_eq!(extra.len(), MAX_OPAQUE_BYTES);
        assert!(is_canonical_cbor(&extra));
        let with_extra = stroke(
            3,
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            style(2.0, 1.0, extra.clone()),
            vec![Sample::new(5.0, 5.0, 0.5, 0.0, 0.0, 1)],
        );
        let set = change(&doc, add_ops(with_extra));
        doc.apply(&set)
            .expect("4096-byte canonical extra is accepted");
        let extra_id = ObjId::new(actor(), 3).expect("valid id");
        let Payload::Stroke(payload) = &doc.object(extra_id).expect("object").payload else {
            panic!("stroke expected");
        };
        assert_eq!(payload.style.extra, extra);
        assert_eq!(doc.generation(), 2);
    }
    fn public_apply_rejects_nonfinite_sample_axes_as_malformed() {
        for sample in [
            Sample::new(f32::NAN, 5.0, 0.5, 0.0, 0.0, 1),
            Sample::new(5.0, f32::NAN, 0.5, 0.0, 0.0, 1),
            Sample::new(f32::INFINITY, 5.0, 0.5, 0.0, 0.0, 1),
            Sample::new(5.0, f32::NEG_INFINITY, 0.5, 0.0, 0.0, 1),
        ] {
            let mut doc = document();
            let before = snapshot(&doc);
            let object = stroke(
                2,
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 10.0, 10.0),
                style(2.0, 1.0, Vec::new()),
                vec![sample],
            );
            let set = change(&doc, add_ops(object));
            assert_eq!(doc.apply(&set), Err(ApplyError::Malformed));
            assert_unchanged(&doc, &before);
        }
    }

    #[test]
    fn added_mutation_guard_cases() {
        add_rejects_the_65th_level_of_nesting();
        apply_accepts_exactly_the_maximum_operation_count();
        envelope_of_exactly_max_bytes_is_accepted();
        ext_update_writes_reads_and_inverts_opaque_bytes();
        local_counters_must_match_the_next_sequence_and_start_op();
        move_checks_the_new_depth_plus_subtree_height();
        parent_precondition_checks_the_stored_parent();
        record_at_precondition_checks_both_lamport_and_actor();
        public_apply_rejects_nonfinite_sample_axes_as_malformed();
        style_boundaries_accept_the_exact_limits();
    }
}
