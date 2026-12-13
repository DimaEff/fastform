//! The live document: objects, the sibling index, tombstones and resources.
//!
//! The state follows `design/46 §1.1`: `BTreeMap`/`Vec` only, sorted children,
//! tombstones that survive a removal, and the local sidecar counters the host
//! supplied. Fields are crate-private; the outside world sees [`DocView`] and
//! the explicit accessors.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use fastform_api::{
    ActorId, ChangeSet, DecodedDocument, DocView, DocumentHeader, MAX_OPAQUE_BYTES,
    MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op, OrderKey,
    Origin, Payload, PluginId, PluginRef, Precondition, ResourceBytes, ResourceError, ResourceId,
    ResourceMeta, ResourceView, Sample, StrokePayload, StrokeStyle, Tombstone, TxId, Unknown,
    unknown_encoded_cost,
};
use fastform_math::{Rect, max, min};

use crate::error::{ApplyError, InvariantError};
use crate::history::History;
use crate::index::{BoundsIndex, DocumentState, UNBUILT};

/// The maximum tree depth from `ROOT` (`design/45 §4.3`).
pub(crate) const MAX_DEPTH: usize = 64;

/// The document format version understood by this build.
const FORMAT_VERSION: u16 = 1;

/// Everything the host supplies to build one stroke `Add` (`design/46 §1.1`).
#[derive(Debug)]
pub struct StrokeCommit<'a> {
    /// The brush that produced the payload.
    pub brush: PluginRef,
    /// The deterministic seed handed to the brush.
    pub seed: u64,
    /// The raw pen samples.
    pub samples: &'a [Sample],
    /// The appearance of the stroke.
    pub style: &'a StrokeStyle,
    /// The stroke bounds in `ROOT` space, as the brush measured them.
    pub bounds: Rect,
}

/// The single owner of the document state.
#[derive(Debug)]
pub struct Document {
    pub(crate) header: DocumentHeader,
    pub(crate) objects: BTreeMap<ObjId, ObjectRecord>,
    pub(crate) children: BTreeMap<ObjId, Vec<ObjId>>,
    pub(crate) tombstones: BTreeMap<ObjId, ObjStamp>,
    pub(crate) ext: BTreeMap<(ObjId, PluginId), Vec<u8>>,
    pub(crate) history: History,
    pub(crate) local_actor: ActorId,
    pub(crate) next_seq: u64,
    pub(crate) next_op: u64,
    pub(crate) lamport: u64,
    pub(crate) applied: BTreeSet<TxId>,
    pub(crate) index: BoundsIndex,
    pub(crate) resources: Vec<ResourceMeta>,
    pub(crate) resource_bytes: BTreeMap<ResourceId, Vec<u8>>,
    pub(crate) unknown: Unknown,
    pub(crate) poisoned: bool,
}

impl Document {
    /// Creates an empty document.
    ///
    /// The host supplies the actor, the next `(actor, seq)` and the next
    /// operation counter from the replica sidecar; the core never reads a
    /// clock or generates randomness (`design/45 §4.1`).
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::Unsupported`] for a format version this build
    /// does not read and [`ApplyError::Malformed`] for a header whose actor
    /// records are duplicated or carry a reserved counter.
    pub fn new(
        header: DocumentHeader,
        actor: ActorId,
        next_seq: u64,
        next_op: u64,
    ) -> Result<Self, ApplyError> {
        validate_header(&header)?;
        let lamport = header.lamport;
        let applied = header.frontier.iter().map(|leaf| leaf.tx).collect();
        let mut children = BTreeMap::new();
        children.insert(ObjId::ROOT, Vec::new());
        Ok(Self {
            header,
            objects: BTreeMap::new(),
            children,
            tombstones: BTreeMap::new(),
            ext: BTreeMap::new(),
            history: History::default(),
            local_actor: actor,
            next_seq,
            next_op,
            lamport,
            applied,
            index: BoundsIndex::new(),
            resources: Vec::new(),
            resource_bytes: BTreeMap::new(),
            unknown: Vec::new(),
            poisoned: false,
        })
    }

    /// Attaches a decoded document and its resource bytes to the core.
    ///
    /// The decoded shapes are the only bridge to CBOR: the core keeps no
    /// second DTO. Resource bytes are preserved verbatim; the logical document
    /// keeps resource metadata for the next [`Self::to_decoded`].
    ///
    /// The local actor is the first actor record of the header (M1 is
    /// monoactor). `next_seq` starts after the last frontier leaf of that
    /// actor; `next_op` starts at `2`, because the operation counter is
    /// sidecar state that the logical document does not persist.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::Unsupported`] for a newer format,
    /// [`ApplyError::Malformed`] for duplicate ids or a structurally invalid
    /// record, [`ApplyError::Conflict`] for a broken tree, and
    /// [`ApplyError::LimitExceeded`] for a depth or opaque-size overflow.
    pub fn from_decoded(
        decoded: DecodedDocument,
        blobs: Vec<ResourceBytes>,
    ) -> Result<Self, ApplyError> {
        let DecodedDocument {
            header,
            objects: records,
            tombstones: stones,
            resources: resources_meta,
            unknown,
        } = decoded;
        validate_header(&header)?;

        let mut objects = BTreeMap::new();
        for record in records {
            if objects.insert(record.id, record).is_some() {
                return Err(ApplyError::Malformed);
            }
        }
        let mut tombstones = BTreeMap::new();
        for stone in stones {
            if tombstones.insert(stone.id, stone.at).is_some() {
                return Err(ApplyError::Malformed);
            }
        }
        for id in tombstones.keys() {
            if objects.contains_key(id) {
                return Err(ApplyError::Malformed);
            }
        }
        validate_tree(&objects, &tombstones)?;
        let children = build_children(&objects)?;

        let mut ext = BTreeMap::new();
        for record in objects.values() {
            for (namespace, bytes) in &record.ext {
                ext.insert((record.id, namespace.clone()), bytes.clone());
            }
        }

        let mut resources = resources_meta;
        resources.sort_by_key(|meta| meta.id);
        for pair in resources.windows(2) {
            if pair[0].id == pair[1].id {
                return Err(ApplyError::Malformed);
            }
        }
        let mut resource_bytes = BTreeMap::new();
        for resource in blobs {
            if resource_bytes.insert(resource.id, resource.bytes).is_some() {
                return Err(ApplyError::Malformed);
            }
        }

        let local_actor = header
            .actors
            .first()
            .map(|record| record.id)
            .ok_or(ApplyError::Conflict)?;
        let next_seq = header
            .frontier
            .iter()
            .filter(|leaf| leaf.tx.actor == local_actor)
            .map(|leaf| leaf.tx.seq)
            .max()
            .map_or(1, |seq| seq.saturating_add(1));
        let applied = header.frontier.iter().map(|leaf| leaf.tx).collect();
        let lamport = header.lamport;

        Ok(Self {
            header,
            objects,
            children,
            tombstones,
            ext,
            history: History::default(),
            local_actor,
            next_seq,
            next_op: 2,
            lamport,
            applied,
            index: BoundsIndex::new(),
            resources,
            resource_bytes,
            unknown,
            poisoned: false,
        })
    }

    /// Returns the decoded document and the resource bytes it references.
    ///
    /// Objects, tombstones and resources come out in the canonical order the
    /// encoder writes: by id. This is the only bridge to CBOR.
    #[must_use]
    pub fn to_decoded(&self) -> (DecodedDocument, Vec<ResourceBytes>) {
        let mut header = self.header.clone();
        header.lamport = self.lamport;
        let objects = self.objects.values().cloned().collect();
        let tombstones = self
            .tombstones
            .iter()
            .map(|(id, at)| Tombstone { id: *id, at: *at })
            .collect();
        let mut resources = self.resources.clone();
        resources.sort_by_key(|meta| meta.id);
        let resource_bytes = self
            .resource_bytes
            .iter()
            .map(|(id, bytes)| ResourceBytes {
                id: *id,
                bytes: bytes.clone(),
            })
            .collect();
        (
            DecodedDocument {
                header,
                objects,
                tombstones,
                resources,
                unknown: self.unknown.clone(),
            },
            resource_bytes,
        )
    }

    /// Returns the live children of `parent`, sorted by
    /// `(pos, actor, counter)`.
    ///
    /// The slice comes from the stored index; no allocation happens.
    #[must_use]
    pub fn children(&self, parent: ObjId) -> &[ObjId] {
        self.children
            .get(&parent)
            .map_or(&[], |children| children.as_slice())
    }

    /// Returns the number of live objects.
    #[must_use]
    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    /// Returns the local actor that issues this replica's change sets.
    #[must_use]
    pub const fn local_actor(&self) -> ActorId {
        self.local_actor
    }

    /// Returns the union of every live object's bounds, or `None` when the
    /// document is empty.
    ///
    /// Bounds are stored in parent coordinates; M1 has no world transform
    /// index yet, so the union is the document-space rectangle of the stored
    /// values (M2 refines this with the R-tree and composed transforms).
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let mut records = self.objects.values();
        let first = records.next()?.bounds;
        let (mut left, mut top) = (first.x, first.y);
        let (mut right, mut bottom) = (first.x + first.w, first.y + first.h);
        for record in records {
            let bounds = record.bounds;
            left = min(left, bounds.x);
            top = min(top, bounds.y);
            right = max(right, bounds.x + bounds.w);
            bottom = max(bottom, bounds.y + bounds.h);
        }
        Some(Rect::new(left, top, right - left, bottom - top))
    }

    /// Issues the next object id for the local actor.
    ///
    /// The counter lives in the header actor record, so an id is never reused
    /// across a save/load cycle. A caller that drops the id simply leaves a
    /// gap; ids are opaque and ordering does not depend on being dense.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::Conflict`] when the header has no record for the
    /// local actor, [`ApplyError::LimitExceeded`] when the counter is
    /// exhausted, and [`ApplyError::Poisoned`] for a poisoned document.
    pub fn alloc_id(&mut self) -> Result<ObjId, ApplyError> {
        if self.poisoned {
            return Err(ApplyError::Poisoned);
        }
        let actor = self.local_actor;
        let record = self
            .header
            .actors
            .iter_mut()
            .find(|record| record.id == actor)
            .ok_or(ApplyError::Conflict)?;
        let counter = record.next_counter;
        record.next_counter = counter
            .checked_add(1)
            .ok_or(ApplyError::LimitExceeded { limit: "counter" })?;
        ObjId::new(actor, counter).ok_or(ApplyError::Internal)
    }

    /// Returns a sibling key above every current child of `parent`.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::NotFound`] for a parent that is not live and
    /// [`ApplyError::LimitExceeded`] when the order-key window is exhausted.
    pub fn next_pos_after(&self, parent: ObjId) -> Result<OrderKey, ApplyError> {
        if parent != ObjId::ROOT && !self.objects.contains_key(&parent) {
            return Err(ApplyError::NotFound);
        }
        let last = self
            .children
            .get(&parent)
            .and_then(|children| children.last())
            .and_then(|id| self.objects.get(id))
            .map(|record| &record.pos);
        OrderKey::append_after(last).map_err(|_| ApplyError::LimitExceeded { limit: "order_key" })
    }

    /// Appends the objects whose world AABB intersects `rect`, sorted by id.
    ///
    /// The index is rebuilt lazily on the first query after a change.
    pub fn query_into(&mut self, rect: Rect, out: &mut Vec<ObjId>) {
        self.ensure_index();
        self.index.query_into(rect, out);
    }

    /// Returns the live ids whose world AABB intersects `rect`, sorted.
    #[must_use]
    pub fn query(&mut self, rect: Rect) -> Vec<ObjId> {
        let mut out = Vec::new();
        self.query_into(rect, &mut out);
        out
    }

    /// Builds the one `Add` a finished stroke commits.
    ///
    /// This is the only place the host receives an `ObjId`, a sibling `pos`,
    /// the transaction identity and the lamport time for a stroke; the plugin
    /// never sees either (`design/45 §5`, I3). The counters are read but not
    /// advanced: a successful [`Self::apply`] advances them, so a rejected
    /// set leaves no gap in `(seq, start_op)`.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::LimitExceeded`] for oversized samples or style
    /// extras, [`ApplyError::Poisoned`] for a poisoned document, and the
    /// errors of [`Self::alloc_id`] and [`Self::next_pos_after`].
    pub fn build_stroke_change(
        &mut self,
        commit: &StrokeCommit<'_>,
    ) -> Result<ChangeSet, ApplyError> {
        if self.poisoned {
            return Err(ApplyError::Poisoned);
        }
        // `MAX_PAYLOAD_BYTES` caps the encoded payload, not the sample block:
        // reserve the framing fields and count the style extras (`I2`).
        let sample_bytes = commit
            .samples
            .len()
            .checked_mul(core::mem::size_of::<Sample>())
            .and_then(|bytes| bytes.checked_add(MAX_PAYLOAD_OVERHEAD))
            .ok_or(ApplyError::LimitExceeded { limit: "samples" })?;
        if sample_bytes > MAX_PAYLOAD_BYTES {
            return Err(ApplyError::LimitExceeded { limit: "samples" });
        }
        if commit.style.extra.len() > MAX_OPAQUE_BYTES {
            return Err(ApplyError::LimitExceeded { limit: "style" });
        }
        if sample_bytes.saturating_add(commit.style.extra.len()) > MAX_PAYLOAD_BYTES {
            return Err(ApplyError::LimitExceeded { limit: "samples" });
        }

        let id = self.alloc_id()?;
        let pos = self.next_pos_after(ObjId::ROOT)?;
        let lamport = self.next_lamport();
        let object = ObjectRecord {
            id,
            parent: ObjId::ROOT,
            pos,
            at: ObjStamp {
                lamport,
                actor: self.local_actor,
            },
            transform: Mat2x3::IDENTITY,
            bounds: commit.bounds,
            payload: Payload::Stroke(StrokePayload {
                brush: commit.brush.clone(),
                seed: commit.seed,
                samples: commit.samples.to_vec(),
                style: commit.style.clone(),
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        };
        Ok(self.local_change_set(
            Origin::Plugin(commit.brush.id.clone()),
            alloc::vec![Op::Add { object }],
            None,
            alloc::vec![Precondition::DocRev {
                rev: self.header.generation,
            }],
        ))
    }

    /// Checks every invariant of `design/46 §1.7`.
    ///
    /// This is a debug and test tool; release builds do not call it. It never
    /// rebuilds the index: a dirty index is legal, a stale one is not.
    ///
    /// # Errors
    ///
    /// Returns the first [`InvariantError`] it finds.
    pub fn debug_check(&self) -> Result<(), InvariantError> {
        if self.objects.contains_key(&ObjId::ROOT) {
            return Err(InvariantError::RootIsAnObject);
        }
        if self.tombstones.contains_key(&ObjId::ROOT) {
            return Err(InvariantError::RootHasTombstone);
        }
        if !self.children.contains_key(&ObjId::ROOT) {
            return Err(InvariantError::RootMissing);
        }

        let mut listed: BTreeMap<ObjId, usize> = BTreeMap::new();
        for (parent, children) in &self.children {
            let mut previous: Option<(OrderKey, u64, u64)> = None;
            for child in children {
                let Some(record) = self.objects.get(child) else {
                    return Err(InvariantError::ChildNotLive);
                };
                if record.parent != *parent {
                    return Err(InvariantError::ChildParentMismatch);
                }
                let key = (record.pos.clone(), child.actor().get(), child.counter());
                if previous.as_ref().is_some_and(|previous| previous >= &key) {
                    return Err(InvariantError::ChildrenUnsorted);
                }
                previous = Some(key);
                let count = listed.entry(*child).or_insert(0);
                *count += 1;
                if *count > 1 {
                    return Err(InvariantError::ChildListedTwice);
                }
            }
        }

        let mut maximum_stamp = 0_u64;
        for (id, record) in &self.objects {
            if *id == ObjId::NONE {
                return Err(InvariantError::ParentNotLive);
            }
            if *id != record.id {
                return Err(InvariantError::ChildParentMismatch);
            }
            if self.tombstones.contains_key(id) {
                return Err(InvariantError::ObjectAndTombstone);
            }
            match listed.get(id).copied() {
                Some(1) => {}
                Some(_) => return Err(InvariantError::ChildListedTwice),
                None => return Err(InvariantError::ChildMissing),
            }
            if record.parent == ObjId::NONE || record.parent == record.id {
                return Err(InvariantError::ParentNotLive);
            }
            if record.parent != ObjId::ROOT && !self.objects.contains_key(&record.parent) {
                return Err(InvariantError::ParentNotLive);
            }
            if self.tombstones.contains_key(&record.parent) {
                return Err(InvariantError::ParentNotLive);
            }
            depth_of_state(*id, &self.objects)?;
            maximum_stamp = maximum_stamp.max(record.at.lamport);
            check_record(record)?;
        }

        for (id, stamp) in &self.tombstones {
            if *id == ObjId::ROOT || *id == ObjId::NONE {
                return Err(InvariantError::TombstoneInvalid);
            }
            if stamp.lamport == 0
                || !self
                    .header
                    .actors
                    .iter()
                    .any(|record| record.id == stamp.actor)
            {
                return Err(InvariantError::TombstoneInvalid);
            }
            maximum_stamp = maximum_stamp.max(stamp.lamport);
        }

        if maximum_stamp > self.lamport {
            return Err(InvariantError::LamportTooSmall);
        }
        if self.header.lamport != self.lamport {
            return Err(InvariantError::ClockMismatch);
        }

        if self.index.revision != self.header.generation && self.index.revision != UNBUILT {
            return Err(InvariantError::IndexStale);
        }
        if self.index.revision == self.header.generation {
            let indexed: BTreeSet<ObjId> =
                self.index.entries.iter().map(|entry| entry.id).collect();
            let live: BTreeSet<ObjId> = self.objects.keys().copied().collect();
            if self.index.len() != self.objects.len() || indexed != live {
                return Err(InvariantError::IndexMismatch);
            }
        }

        Ok(())
    }

    /// Rebuilds the index when it was built for another generation.
    fn ensure_index(&mut self) {
        if self.index.revision == self.header.generation {
            return;
        }
        let state = DocumentState {
            objects: &self.objects,
            children: &self.children,
            generation: self.header.generation,
        };
        self.index.rebuild(&state);
    }
}

impl DocView for Document {
    fn header(&self) -> &DocumentHeader {
        &self.header
    }

    fn root(&self) -> ObjId {
        ObjId::ROOT
    }

    fn object(&self, id: ObjId) -> Option<&ObjectRecord> {
        self.objects.get(&id)
    }

    fn children(&self, parent: ObjId) -> &[ObjId] {
        Self::children(self, parent)
    }

    fn parent(&self, id: ObjId) -> Option<ObjId> {
        self.objects.get(&id).map(|record| record.parent)
    }

    fn generation(&self) -> u64 {
        self.header.generation
    }

    fn resources(&self) -> &dyn ResourceView {
        self
    }
}

impl ResourceView for Document {
    fn len(&self, id: ResourceId) -> Option<u64> {
        self.resource_bytes
            .get(&id)
            .and_then(|bytes| u64::try_from(bytes.len()).ok())
    }

    fn read(&self, id: ResourceId, offset: u64, dst: &mut [u8]) -> Result<usize, ResourceError> {
        let bytes = self.resource_bytes.get(&id).ok_or(ResourceError::Missing)?;
        let start = usize::try_from(offset).map_err(|_| ResourceError::OutOfRange)?;
        if start > bytes.len() {
            return Err(ResourceError::OutOfRange);
        }
        let end = bytes.len().min(start.saturating_add(dst.len()));
        let count = end - start;
        dst[..count].copy_from_slice(&bytes[start..end]);
        Ok(count)
    }
}

/// Walks the parent chain of `id`, rejecting cycles and deep trees.
fn depth_of_state(
    id: ObjId,
    objects: &BTreeMap<ObjId, ObjectRecord>,
) -> Result<(), InvariantError> {
    let mut current = id;
    let mut seen = BTreeSet::new();
    while current != ObjId::ROOT {
        if !seen.insert(current) {
            return Err(InvariantError::Cycle);
        }
        if seen.len() > MAX_DEPTH {
            return Err(InvariantError::DepthExceeded);
        }
        let record = objects.get(&current).ok_or(InvariantError::ParentNotLive)?;
        if record.parent == current {
            return Err(InvariantError::Cycle);
        }
        current = record.parent;
    }
    Ok(())
}

/// Checks the numeric and size invariants of one live record.
fn check_record(record: &ObjectRecord) -> Result<(), InvariantError> {
    let Rect { x, y, w, h } = record.bounds;
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || w < 0.0 || h < 0.0 {
        return Err(InvariantError::BoundsInvalid);
    }
    if !record.transform.m.iter().all(|value| value.is_finite()) {
        return Err(InvariantError::TransformInvalid);
    }
    if record
        .ext
        .values()
        .any(|bytes| bytes.len() > MAX_OPAQUE_BYTES)
    {
        return Err(InvariantError::OpaqueTooLarge);
    }
    if let Payload::Stroke(stroke) = &record.payload {
        if stroke_payload_bytes(stroke).is_none_or(|bytes| bytes > MAX_PAYLOAD_BYTES) {
            return Err(InvariantError::SamplesTooLarge);
        }
        if stroke.samples.iter().any(|sample| sample._reserved != 0.0) {
            return Err(InvariantError::SampleReserved);
        }
        if stroke.style.extra.len() > MAX_OPAQUE_BYTES {
            return Err(InvariantError::OpaqueTooLarge);
        }
    }
    Ok(())
}

/// Validates the parts of the header the core relies on.
fn validate_header(header: &DocumentHeader) -> Result<(), ApplyError> {
    if header.format_version != FORMAT_VERSION {
        return Err(ApplyError::Unsupported);
    }
    let mut actors = BTreeSet::new();
    for record in &header.actors {
        if !actors.insert(record.id) || record.next_counter < 2 {
            return Err(ApplyError::Malformed);
        }
    }
    Ok(())
}

/// Validates every live record and the tree that connects them.
fn validate_tree(
    objects: &BTreeMap<ObjId, ObjectRecord>,
    tombstones: &BTreeMap<ObjId, ObjStamp>,
) -> Result<(), ApplyError> {
    for (id, record) in objects {
        if *id == ObjId::ROOT || *id == ObjId::NONE {
            return Err(ApplyError::Conflict);
        }
        if record.id != *id {
            return Err(ApplyError::Malformed);
        }
        if record.parent == ObjId::NONE || record.parent == record.id {
            return Err(ApplyError::Conflict);
        }
        if record.parent != ObjId::ROOT && !objects.contains_key(&record.parent) {
            return Err(ApplyError::Conflict);
        }
        if tombstones.contains_key(&record.parent) {
            return Err(ApplyError::Conflict);
        }
        validate_record(record)?;
    }
    for id in objects.keys() {
        depth_of(*id, objects)?;
    }
    Ok(())
}

/// Checks the numeric and size invariants of one live record.
///
/// `Add` and `Modify` both funnel through this check so a patch cannot leave
/// the document in a state the encoder would refuse to save.
pub(crate) fn validate_record(record: &ObjectRecord) -> Result<(), ApplyError> {
    let transform_finite = record.transform.m.iter().all(|value| value.is_finite());
    let Rect { x, y, w, h } = record.bounds;
    if !transform_finite
        || !x.is_finite()
        || !y.is_finite()
        || !w.is_finite()
        || !h.is_finite()
        || w < 0.0
        || h < 0.0
    {
        return Err(ApplyError::Malformed);
    }
    for bytes in record.ext.values() {
        if bytes.len() > MAX_OPAQUE_BYTES {
            return Err(ApplyError::LimitExceeded { limit: "ext" });
        }
    }
    validate_record_payload(&record.payload)
}

/// The conservative encoded size of one stroke payload: the sample block, the
/// framing fields ([`MAX_PAYLOAD_OVERHEAD`]), the style extras and the unknown
/// map the encoder also writes.
///
/// `None` when the arithmetic overflows. This is the only size `Add`,
/// `Modify` and `debug_check` compare against [`MAX_PAYLOAD_BYTES`], so a
/// record the core accepts is one [`encode_document`](fastform_api::encode_document)
/// can write (`I2`).
fn stroke_payload_bytes(stroke: &StrokePayload) -> Option<usize> {
    stroke
        .samples
        .len()
        .checked_mul(core::mem::size_of::<Sample>())
        .and_then(|bytes| bytes.checked_add(MAX_PAYLOAD_OVERHEAD))
        .and_then(|bytes| bytes.checked_add(stroke.style.extra.len()))
        .and_then(|bytes| bytes.checked_add(unknown_encoded_cost(&stroke.unknown)))
}

/// True when a payload's declared bytes, framing reserve and unknown map fit
/// the 1 MiB cap the encoder enforces.
fn payload_fits_budget(bytes: usize, unknown: &Unknown) -> bool {
    bytes
        .checked_add(MAX_PAYLOAD_OVERHEAD)
        .and_then(|total| total.checked_add(unknown_encoded_cost(unknown)))
        .is_some_and(|total| total <= MAX_PAYLOAD_BYTES)
}

/// Checks the payload limits and numeric invariants of one record.
fn validate_record_payload(payload: &Payload) -> Result<(), ApplyError> {
    match payload {
        Payload::Stroke(stroke) => {
            if stroke_payload_bytes(stroke).is_none_or(|bytes| bytes > MAX_PAYLOAD_BYTES) {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            }
            if !stroke.style.size.is_finite() || !stroke.style.opacity.is_finite() {
                return Err(ApplyError::Malformed);
            }
            if stroke.style.extra.len() > MAX_OPAQUE_BYTES {
                return Err(ApplyError::LimitExceeded { limit: "style" });
            }
            if stroke.samples.iter().any(|sample| sample._reserved != 0.0) {
                return Err(ApplyError::Malformed);
            }
        }
        Payload::Embedded(embedded) => {
            if embedded.settings.len() > MAX_OPAQUE_BYTES
                || !payload_fits_budget(embedded.settings.len(), &embedded.unknown)
            {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            }
        }
        Payload::Plugin(plugin) => {
            if plugin.schema == 0 || !plugin.type_id.is_valid() {
                return Err(ApplyError::Malformed);
            }
            // `data` shares the 1 MiB payload budget with its framing and
            // unknown map; keep the same reserve as the stroke path so
            // `apply` never accepts a record the encoder cannot write (`I2`).
            if !payload_fits_budget(plugin.data.len(), &plugin.unknown) {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            }
        }
        Payload::Unavailable(unavailable) => {
            if !payload_fits_budget(unavailable.original_bytes.len(), &unavailable.unknown) {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            }
        }
        Payload::Image(image) => {
            if !payload_fits_budget(0, &image.unknown) {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            }
        }
        Payload::Group(group) => {
            if !payload_fits_budget(0, &group.unknown) {
                return Err(ApplyError::LimitExceeded { limit: "payload" });
            }
        }
    }
    Ok(())
}

/// Returns the depth of `id` from `ROOT`, rejecting cycles and deep trees.
pub(crate) fn depth_of(
    id: ObjId,
    objects: &BTreeMap<ObjId, ObjectRecord>,
) -> Result<usize, ApplyError> {
    let mut current = id;
    let mut seen = BTreeSet::new();
    while current != ObjId::ROOT {
        if !seen.insert(current) {
            return Err(ApplyError::Conflict);
        }
        if seen.len() > MAX_DEPTH {
            return Err(ApplyError::LimitExceeded { limit: "depth" });
        }
        let record = objects.get(&current).ok_or(ApplyError::Conflict)?;
        if record.parent == current {
            return Err(ApplyError::Conflict);
        }
        current = record.parent;
    }
    Ok(seen.len())
}

/// Builds the sorted sibling index for a decoded tree.
fn build_children(
    objects: &BTreeMap<ObjId, ObjectRecord>,
) -> Result<BTreeMap<ObjId, Vec<ObjId>>, ApplyError> {
    let mut children: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    children.insert(ObjId::ROOT, Vec::new());
    for record in objects.values() {
        children.entry(record.parent).or_default().push(record.id);
    }
    for list in children.values_mut() {
        let mut keyed: Vec<(OrderKey, u64, u64, ObjId)> = list
            .iter()
            .map(|id| {
                let record = objects.get(id).ok_or(ApplyError::Conflict)?;
                Ok((record.pos.clone(), id.actor().get(), id.counter(), *id))
            })
            .collect::<Result<_, ApplyError>>()?;
        keyed.sort_by(|left, right| (&left.0, left.1, left.2).cmp(&(&right.0, right.1, right.2)));
        *list = keyed.into_iter().map(|(_, _, _, id)| id).collect();
    }
    Ok(children)
}
