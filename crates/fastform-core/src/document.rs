//! The live document: objects, the sibling index, tombstones and resources.
//!
//! The state follows `design/46 §1.1`: `BTreeMap`/`Vec` only, sorted children,
//! tombstones that survive a removal, and the local sidecar counters the host
//! supplied. Fields are crate-private; the outside world sees [`DocView`] and
//! the explicit accessors.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use fastform_api::{
    ActorId, DecodedDocument, DocView, DocumentHeader, MAX_OPAQUE_BYTES, ObjId, ObjStamp,
    ObjectRecord, OrderKey, PluginId, ResourceBytes, ResourceError, ResourceId, ResourceMeta,
    ResourceView, Tombstone, Unknown,
};
use fastform_math::{Rect, max, min};

use crate::error::ApplyError;
use crate::inverse::History;

/// The maximum tree depth from `ROOT` (`design/45 §4.3`).
pub(crate) const MAX_DEPTH: usize = 64;

/// The document format version understood by this build.
const FORMAT_VERSION: u16 = 1;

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
    pub(crate) applied: BTreeSet<fastform_api::TxId>,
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
