//! The live document: objects, the sibling index, tombstones and resources.
//!
//! The state follows `design/46 §1.1`: `BTreeMap`/`Vec` only, sorted children,
//! tombstones that survive a removal, and the local sidecar counters the host
//! supplied. Fields are crate-private; the outside world sees [`DocView`] and
//! the explicit accessors.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use fastform_api::{
    ActorId, ChangeSet, DecodedDocument, DocView, DocumentHeader, DocumentId, MAX_DOCUMENT_BYTES,
    MAX_OPAQUE_BYTES, MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, MAX_RESOURCE_BYTES, Mat2x3,
    MediaType, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Payload, PluginId, PluginRef,
    Precondition, PrefixVersion, ResourceBytes, ResourceError, ResourceId, ResourceMeta,
    ResourceView, Sample, StrokePayload, StrokeStyle, Tombstone, TxId, Unknown, parent_world_for,
    rect_under, unknown_encoded_cost,
};
use fastform_math::{Rect, Vec2, max, min};

use crate::error::{ApplyError, InvariantError};
use crate::history::History;
use crate::index::{BoundsIndex, DocumentState, UNBUILT};
use crate::replica::{self, Replica};

/// The maximum tree depth from `ROOT` (`design/45 §4.3`).
pub(crate) const MAX_DEPTH: usize = 64;

/// The document format version understood by this build.
const FORMAT_VERSION: u16 = 1;

/// The maximum number of resources in one document (`design/50 §14`).
const MAX_RESOURCES: usize = 4096;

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

/// How many generations the dirty journal keeps.
pub(crate) const DIRTY_JOURNAL_LIMIT: usize = 64;

/// Above this many changed ids a dirty report asks for a full rebuild.
pub(crate) const DIRTY_REBUILD_THRESHOLD: usize = 1024;

/// One generation's dirty record (`design/48 §1.8`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirtyEntry {
    /// The generation the change set produced.
    pub(crate) generation: u64,
    /// True when a structural operation forces a full scene rebuild.
    pub(crate) full_rebuild: bool,
    /// The changed object ids, sorted and deduplicated.
    pub(crate) changed: Vec<ObjId>,
}

/// The answer of [`Document::dirty_since`] (`design/48 §1.8`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirtyReport {
    /// The ids changed since the requested generation, sorted.
    pub changed: Vec<ObjId>,
    /// True when the host must rebuild the whole frame instead of ranges.
    pub full_rebuild: bool,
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
    pub(crate) dirty_journal: Vec<DirtyEntry>,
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
            dirty_journal: Vec::new(),
            poisoned: false,
        })
    }

    /// Attaches a decoded document and its resource bytes to the core.
    ///
    /// The decoded shapes are the only bridge to CBOR: the core keeps no
    /// second DTO. Resource bytes are preserved verbatim; the logical document
    /// keeps resource metadata for the next [`Self::to_decoded`].
    ///
    /// This is the legacy reopen path: the local actor is the first actor
    /// record of the header (M1 is monoactor), `next_seq` starts after the
    /// last frontier leaf of that actor, and `next_op` starts at `2`, because
    /// the operation counter is sidecar state that the logical document does
    /// not persist. Use [`Self::create_ex`] when a replica sidecar exists.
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
        let parsed = ParsedDecoded::parse(decoded, blobs)?;
        let local_actor = parsed
            .header
            .actors
            .first()
            .map(|record| record.id)
            .ok_or(ApplyError::Conflict)?;
        let next_seq = parsed
            .header
            .frontier
            .iter()
            .filter(|leaf| leaf.tx.actor == local_actor)
            .map(|leaf| leaf.tx.seq)
            .max()
            .map_or(1, |seq| seq.saturating_add(1));
        Ok(Self::finish(parsed, local_actor, next_seq, 2))
    }

    /// Attaches a decoded document with an optional replica sidecar.
    ///
    /// With `replica = Some(sidecar)`, the local actor and both counters come
    /// from the sidecar and are not reset. With `None`, the document gets a
    /// fresh actor and the default `1/2` counters; the fresh actor record is
    /// appended to the header so local edits can allocate ids.
    ///
    /// # Errors
    ///
    /// Returns the same document errors as [`Self::from_decoded`] and
    /// [`ApplyError::InvalidArgument`] for a sidecar with an invalid counter.
    pub fn create_ex(
        decoded: DecodedDocument,
        blobs: Vec<ResourceBytes>,
        replica: Option<Replica>,
    ) -> Result<Self, ApplyError> {
        let mut parsed = ParsedDecoded::parse(decoded, blobs)?;
        let replica = match replica {
            Some(replica) => {
                replica.validate()?;
                replica
            }
            None => replica::fresh_replica(&parsed.header),
        };
        let max_existing = parsed.max_counter_for(replica.actor);
        replica::ensure_actor(&mut parsed.header, replica.actor, max_existing);
        Ok(Self::finish(
            parsed,
            replica.actor,
            replica.next_seq,
            replica.next_op,
        ))
    }

    /// Returns the current replica identity and counters for the sidecar.
    #[must_use]
    pub const fn replica(&self) -> Replica {
        Replica {
            actor: self.local_actor,
            next_seq: self.next_seq,
            next_op: self.next_op,
        }
    }

    /// Clone re-encodes the document under a new `DocumentId` and fresh
    /// replica.
    ///
    /// Objects, tombstones and resource bytes are preserved; the local
    /// history is empty and a fresh actor record is added so duplicate
    /// documents cannot issue colliding object ids.
    ///
    /// # Errors
    ///
    /// Returns any error of [`Self::create_ex`] for the re-encoded document.
    #[allow(
        clippy::should_implement_trait,
        reason = "`design/48 §1.10` names the clone operation; it takes a new document id"
    )]
    pub fn clone(&self, new_document_id: DocumentId) -> Result<Self, ApplyError> {
        let (mut decoded, resources) = self.to_decoded();
        decoded.header.document_id = new_document_id;
        Self::create_ex(decoded, resources, None)
    }

    /// Builds a live document from the validated decoded parts.
    fn finish(parsed: ParsedDecoded, local_actor: ActorId, next_seq: u64, next_op: u64) -> Self {
        let ParsedDecoded {
            header,
            objects,
            children,
            tombstones,
            ext,
            resources,
            resource_bytes,
            unknown,
        } = parsed;
        let applied = header.frontier.iter().map(|leaf| leaf.tx).collect();
        let lamport = header.lamport;
        Self {
            header,
            objects,
            children,
            tombstones,
            ext,
            history: History::default(),
            local_actor,
            next_seq,
            next_op,
            lamport,
            applied,
            index: BoundsIndex::new(),
            resources,
            resource_bytes,
            unknown,
            dirty_journal: Vec::new(),
            poisoned: false,
        }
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

    /// Returns true when `ancestor` is a strict ancestor of `id`.
    #[must_use]
    pub(crate) fn is_ancestor_of(&self, ancestor: ObjId, id: ObjId) -> bool {
        let mut current = id;
        while current != ObjId::ROOT && current != ObjId::NONE {
            let Some(record) = self.objects.get(&current) else {
                return false;
            };
            if record.parent == ancestor {
                return true;
            }
            current = record.parent;
        }
        false
    }

    /// Returns the chain from `ROOT` down to `id`, inclusive.
    ///
    /// `None` when `id` is not live or its parent chain is broken.
    #[must_use]
    pub(crate) fn ancestor_chain_inclusive(&self, id: ObjId) -> Option<Vec<ObjId>> {
        let mut chain = Vec::new();
        let mut current = id;
        loop {
            chain.push(current);
            if current == ObjId::ROOT {
                break;
            }
            let record = self.objects.get(&current)?;
            current = record.parent;
        }
        chain.reverse();
        Some(chain)
    }

    /// Returns the local actor that issues this replica's change sets.
    #[must_use]
    pub const fn local_actor(&self) -> ActorId {
        self.local_actor
    }

    /// Returns the union of every live object's world-space bounds, or `None`
    /// when the document is empty.
    ///
    /// Each record's bounds are stored in parent coordinates, so they are
    /// mapped by the parent chain only (`parent_world_for`); the record's own
    /// transform is not applied again.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let mut union: Option<Rect> = None;
        for (&id, record) in &self.objects {
            let world = rect_under(parent_world_for(self, id), record.bounds);
            union = Some(match union {
                None => world,
                Some(current) => union_rect(current, world),
            });
        }
        union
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

    /// Returns the metadata of one stored resource, if present.
    ///
    /// The metadata is `id/media_type/size`; the core never decodes the
    /// bytes, so no dimensions appear here (`design/48 §1.9`).
    #[must_use]
    pub fn resource_meta(&self, id: ResourceId) -> Option<&ResourceMeta> {
        self.resources.iter().find(|meta| meta.id == id)
    }

    /// Adds one immutable resource, returning its content address.
    ///
    /// `bytes` is moved into the document without a copy, hashed once through
    /// [`ResourceId::of_bytes`], and checked against the resource count,
    /// per-resource and total-document limits. A duplicate id with the same
    /// media type is idempotent; a different media type is rejected.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for empty bytes or a media
    /// conflict, [`ApplyError::LimitExceeded`] for count or size limits, and
    /// [`ApplyError::Poisoned`] for a poisoned document.
    pub fn add_resource(
        &mut self,
        media_type: MediaType,
        bytes: Vec<u8>,
    ) -> Result<ResourceId, ApplyError> {
        if self.poisoned {
            return Err(ApplyError::Poisoned);
        }
        if bytes.is_empty() {
            return Err(ApplyError::InvalidArgument);
        }
        let size = u64::try_from(bytes.len())
            .map_err(|_| ApplyError::LimitExceeded { limit: "resource" })?;
        if size > MAX_RESOURCE_BYTES {
            return Err(ApplyError::LimitExceeded { limit: "resource" });
        }
        let id = ResourceId::of_bytes(&bytes);
        if let Some(existing) = self.resources.iter().find(|meta| meta.id == id) {
            if existing.media_type != media_type || existing.size != size {
                return Err(ApplyError::InvalidArgument);
            }
            return Ok(id);
        }
        if self.resources.len() >= MAX_RESOURCES {
            return Err(ApplyError::LimitExceeded { limit: "resources" });
        }
        let total = self
            .resources
            .iter()
            .try_fold(0_u64, |sum, meta| sum.checked_add(meta.size))
            .and_then(|sum| sum.checked_add(size));
        match total {
            Some(total) if total <= MAX_DOCUMENT_BYTES => {}
            _ => {
                return Err(ApplyError::LimitExceeded {
                    limit: "document_bytes",
                });
            }
        }
        self.resources.push(ResourceMeta {
            id,
            media_type,
            size,
            unknown: Vec::new(),
        });
        self.resources.sort_by_key(|meta| meta.id);
        self.resource_bytes.insert(id, bytes);
        Ok(id)
    }

    /// Records the dirty set of one committed generation.
    ///
    /// Structural operations (`Add`, `Remove`, `Move`) force a full rebuild;
    /// `Modify` and `Ext` only change the object itself. The journal keeps
    /// the newest [`DIRTY_JOURNAL_LIMIT`] generations so a host that missed
    /// more falls back to a full rebuild instead of guessing.
    pub(crate) fn record_dirty_for_ops(&mut self, generation: u64, ops: &[Op]) {
        let mut changed = BTreeSet::new();
        let mut full_rebuild = false;
        for op in ops {
            match op {
                Op::Add { object } => {
                    changed.insert(object.id);
                    full_rebuild = true;
                }
                Op::Remove { id } | Op::Move { id, .. } => {
                    changed.insert(*id);
                    full_rebuild = true;
                }
                Op::Modify { id, .. } | Op::Ext { id, .. } => {
                    changed.insert(*id);
                }
            }
        }
        self.dirty_journal.push(DirtyEntry {
            generation,
            full_rebuild,
            changed: changed.into_iter().collect(),
        });
        while self.dirty_journal.len() > DIRTY_JOURNAL_LIMIT {
            self.dirty_journal.remove(0);
        }
    }

    /// Returns the ids changed since `since_generation` and whether the host
    /// must rebuild the whole frame (`design/48 §1.8`).
    ///
    /// `since_generation == generation` is an empty report. A generation in
    /// the future, a journal hole (after reopen or truncation), a structural
    /// generation or too many changed ids sets `full_rebuild`.
    #[must_use]
    pub fn dirty_since(&self, since_generation: u64) -> DirtyReport {
        let current = self.header.generation;
        if since_generation == current {
            return DirtyReport {
                changed: Vec::new(),
                full_rebuild: false,
            };
        }
        if since_generation > current {
            return DirtyReport {
                changed: Vec::new(),
                full_rebuild: true,
            };
        }
        let mut changed = BTreeSet::new();
        let mut full_rebuild = false;
        let mut expected = since_generation.saturating_add(1);
        let mut covered = since_generation;
        for entry in &self.dirty_journal {
            if entry.generation <= since_generation {
                continue;
            }
            if entry.generation != expected {
                break;
            }
            full_rebuild |= entry.full_rebuild;
            changed.extend(entry.changed.iter().copied());
            covered = entry.generation;
            expected = entry.generation.saturating_add(1);
        }
        if covered != current {
            full_rebuild = true;
        }
        if changed.len() > DIRTY_REBUILD_THRESHOLD {
            full_rebuild = true;
        }
        DirtyReport {
            changed: changed.into_iter().collect(),
            full_rebuild,
        }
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

    /// Appends the live ids within `tolerance` of `point`, topmost first.
    ///
    /// Topmost follows the renderer's draw order in reverse: children above
    /// their parents and later siblings (`pos, actor, counter`) above earlier
    /// ones. Candidate lookup uses the lazy R-tree, so the same lazy rebuild
    /// as [`Self::query`] applies.
    pub fn query_hit(&mut self, point: Vec2, tolerance: f32, out: &mut Vec<ObjId>) {
        self.ensure_index();
        self.index.query_hit(point, tolerance, out);
    }

    /// Returns the live ids within `tolerance` of `point`, topmost first.
    #[must_use]
    pub fn hit_test(&mut self, point: Vec2, tolerance: f32) -> Vec<ObjId> {
        let mut out = Vec::new();
        self.query_hit(point, tolerance, &mut out);
        out
    }

    /// Returns the ABI-facing read model of one live object
    /// (`design/48 §1.3`).
    #[must_use]
    pub fn object_info(&self, id: ObjId) -> Option<ObjectInfo> {
        let record = self.objects.get(&id)?;
        let world = rect_under(parent_world_for(self, id), record.bounds);
        let mut info = ObjectInfo {
            id,
            parent: record.parent,
            kind: ObjectKind::Group,
            flags: object_flags::AVAILABLE,
            bounds_parent: record.bounds,
            bounds_world: world,
            transform_parent: record.transform,
            brush_id: String::new(),
            brush_version: PrefixVersion::new(0, 0, 0),
            provider_id: String::new(),
            provider_version: PrefixVersion::new(0, 0, 0),
            media_type: String::new(),
            type_id: String::new(),
            original_type: String::new(),
            unavailable_reason: 0,
            natural_wh: [0, 0],
            resource_id: None,
            poster_id: None,
            schema: 0,
        };
        match &record.payload {
            Payload::Stroke(stroke) => {
                info.kind = ObjectKind::Stroke;
                info.flags =
                    object_flags::CAN_EDIT | object_flags::CAN_RESIZE | object_flags::AVAILABLE;
                info.brush_id = String::from(stroke.brush.id.as_str());
                info.brush_version = stroke.brush.version;
            }
            Payload::Image(image) => {
                info.kind = ObjectKind::Image;
                info.flags =
                    object_flags::CAN_EDIT | object_flags::CAN_RESIZE | object_flags::AVAILABLE;
                info.natural_wh = image.natural;
                info.resource_id = Some(image.resource);
            }
            Payload::Group(_) => {
                info.kind = ObjectKind::Group;
                info.flags =
                    object_flags::CAN_EDIT | object_flags::CAN_RESIZE | object_flags::AVAILABLE;
            }
            Payload::Embedded(embedded) => {
                info.kind = ObjectKind::Embedded;
                info.flags = object_flags::CAN_RESIZE | object_flags::AVAILABLE;
                info.media_type = String::from(embedded.media_type.as_str());
                if let Some(provider) = &embedded.provider {
                    info.provider_id = String::from(provider.id.as_str());
                    info.provider_version = provider.version;
                }
                info.natural_wh = embedded.natural;
                info.resource_id = Some(embedded.resource);
                info.poster_id = embedded.poster;
            }
            Payload::Plugin(plugin) => {
                info.kind = ObjectKind::Plugin;
                info.flags = object_flags::CAN_RESIZE | object_flags::AVAILABLE;
                info.type_id =
                    format!("{}:{}", plugin.type_id.plugin.as_str(), plugin.type_id.name);
                info.schema = u32::from(plugin.schema);
                if let Some(provider) = &plugin.provider {
                    info.provider_id = String::from(provider.id.as_str());
                    info.provider_version = provider.version;
                }
            }
            Payload::Unavailable(unavailable) => {
                info.kind = ObjectKind::Unavailable;
                info.flags = 0;
                info.original_type.clone_from(&unavailable.original_type);
                info.unavailable_reason = match unavailable.reason {
                    fastform_api::UnavailableReason::UnknownType => {
                        unavailable_reason::UNKNOWN_TYPE
                    }
                    fastform_api::UnavailableReason::ProviderMissing => {
                        unavailable_reason::PROVIDER_MISSING
                    }
                    fastform_api::UnavailableReason::SchemaMismatch => {
                        unavailable_reason::SCHEMA_MISMATCH
                    }
                };
            }
        }
        Some(info)
    }

    /// Returns the world-space AABB union of `ids` (`design/48 §1.3`).
    ///
    /// All-or-nothing: any id that is not live yields
    /// [`ApplyError::NotFound`]. An empty selection yields a zero rectangle.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::NotFound`] when one of `ids` is absent.
    pub fn selection_bounds(&self, ids: &[ObjId]) -> Result<Rect, ApplyError> {
        if ids.is_empty() {
            return Ok(Rect::new(0.0, 0.0, 0.0, 0.0));
        }
        let mut union = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for &id in ids {
            let record = self.objects.get(&id).ok_or(ApplyError::NotFound)?;
            let world = rect_under(parent_world_for(self, id), record.bounds);
            union[0] = union[0].min(world.x);
            union[1] = union[1].min(world.y);
            union[2] = union[2].max(world.x + world.w);
            union[3] = union[3].max(world.y + world.h);
        }
        Ok(Rect::new(
            union[0],
            union[1],
            union[2] - union[0],
            union[3] - union[1],
        ))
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
        // The brush bounds cover the emitted geometry, which can lag behind
        // the raw samples (smoothing); include every sample centre so the
        // strict parent-space bounds invariant holds for the committed Add.
        let mut bounds = commit.bounds;
        for sample in commit.samples {
            if !sample.x.is_finite() || !sample.y.is_finite() {
                continue;
            }
            let right = bounds.x + bounds.w;
            let bottom = bounds.y + bounds.h;
            let left = min(bounds.x, sample.x);
            let top = min(bounds.y, sample.y);
            let max_x = max(right, sample.x);
            let max_y = max(bottom, sample.y);
            bounds = Rect::new(left, top, max_x - left, max_y - top);
        }
        let object = ObjectRecord {
            id,
            parent: ObjId::ROOT,
            pos,
            at: ObjStamp {
                lamport,
                actor: self.local_actor,
            },
            transform: Mat2x3::IDENTITY,
            bounds,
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

/// The validated parts shared by the decoded-document constructors.
struct ParsedDecoded {
    header: DocumentHeader,
    objects: BTreeMap<ObjId, ObjectRecord>,
    children: BTreeMap<ObjId, Vec<ObjId>>,
    tombstones: BTreeMap<ObjId, ObjStamp>,
    ext: BTreeMap<(ObjId, PluginId), Vec<u8>>,
    resources: Vec<ResourceMeta>,
    resource_bytes: BTreeMap<ResourceId, Vec<u8>>,
    unknown: Unknown,
}

impl ParsedDecoded {
    /// Validates the decoded tree, resources and resource blobs.
    fn parse(decoded: DecodedDocument, blobs: Vec<ResourceBytes>) -> Result<Self, ApplyError> {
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

        Ok(Self {
            header,
            objects,
            children,
            tombstones,
            ext,
            resources,
            resource_bytes,
            unknown,
        })
    }

    /// Returns the highest id counter already issued by `actor`.
    fn max_counter_for(&self, actor: ActorId) -> Option<u64> {
        self.objects
            .values()
            .filter(|record| record.id.actor() == actor)
            .map(|record| record.id.counter())
            .chain(
                self.tombstones
                    .keys()
                    .filter(|id| id.actor() == actor)
                    .map(|id| id.counter()),
            )
            .max()
    }
}

/// The payload kind reported by `FfObjInfo.kind` (`design/48 §1.3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum ObjectKind {
    /// `Payload::Stroke`.
    Stroke = 0,
    /// `Payload::Image`.
    Image = 1,
    /// `Payload::Group`.
    Group = 2,
    /// `Payload::Embedded`.
    Embedded = 3,
    /// `Payload::Plugin`.
    Plugin = 4,
    /// `Payload::Unavailable`.
    Unavailable = 5,
}

/// Bit values of `FfObjInfo.flags` (`design/49 §2`).
pub mod object_flags {
    /// Bit 0: the object content may be edited.
    pub const CAN_EDIT: u32 = 1 << 0;
    /// Bit 1: the object may be resized.
    pub const CAN_RESIZE: u32 = 1 << 1;
    /// Bit 2: the object may be bound.
    pub const CAN_BIND: u32 = 1 << 2;
    /// Bit 3: the object can be presented without the unavailable placeholder.
    pub const AVAILABLE: u32 = 1 << 3;
    /// Bit 4: the stroke's brush is not registered.
    pub const MISSING_BRUSH: u32 = 1 << 4;
    /// Bit 5: at least one string field was truncated to its ABI buffer.
    pub const TRUNCATED: u32 = 1 << 5;
}

/// Numeric `FfObjInfo.unavailable_reason` values (`design/48 §1.3`).
pub mod unavailable_reason {
    /// The payload type is unknown to this build.
    pub const UNKNOWN_TYPE: u32 = 0;
    /// No installed provider can present the payload.
    pub const PROVIDER_MISSING: u32 = 1;
    /// The plugin data schema does not match.
    pub const SCHEMA_MISMATCH: u32 = 2;
}

/// One object's ABI-facing read model (`design/48 §1.3`).
///
/// Strings are full UTF-8; the FFI boundary copies them into the fixed
/// `FfObjInfo` buffers and sets the `truncated` flag when a copy is shortened.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectInfo {
    /// The object id.
    pub id: ObjId,
    /// The parent id, `ROOT` for top-level objects.
    pub parent: ObjId,
    /// The payload kind.
    pub kind: ObjectKind,
    /// The `FfObjInfo.flags` bits.
    pub flags: u32,
    /// Bounds in parent coordinates.
    pub bounds_parent: Rect,
    /// Bounds in world coordinates, after composing ancestor transforms.
    pub bounds_world: Rect,
    /// The object's transform in parent coordinates.
    pub transform_parent: Mat2x3,
    /// The stroke brush id, empty for other kinds.
    pub brush_id: String,
    /// The stroke brush version; zero when absent.
    pub brush_version: PrefixVersion,
    /// The embedded/plugin provider id, empty when absent.
    pub provider_id: String,
    /// The provider version; zero when absent.
    pub provider_version: PrefixVersion,
    /// The embedded media type, empty for other kinds.
    pub media_type: String,
    /// The plugin type id as `<plugin>:<name>`, empty for other kinds.
    pub type_id: String,
    /// The unavailable payload's original type, empty for other kinds.
    pub original_type: String,
    /// The numeric unavailable reason; `0` for available kinds.
    pub unavailable_reason: u32,
    /// Natural width and height for image and embedded payloads.
    pub natural_wh: [u32; 2],
    /// The payload's resource reference, when it has one.
    pub resource_id: Option<ResourceId>,
    /// The embedded poster reference, when it has one.
    pub poster_id: Option<ResourceId>,
    /// The plugin payload's data schema; zero for other kinds.
    pub schema: u32,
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
        validate_record_legacy(record)?;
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
pub(crate) fn validate_record_legacy(record: &ObjectRecord) -> Result<(), ApplyError> {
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

/// The union bounding box of two rectangles.
fn union_rect(left: Rect, right: Rect) -> Rect {
    let x = min(left.x, right.x);
    let y = min(left.y, right.y);
    let max_x = max(left.x + left.w, right.x + right.w);
    let max_y = max(left.y + left.h, right.y + right.h);
    Rect::new(x, y, max_x - x, max_y - y)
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

#[cfg(test)]
mod tests {
    extern crate std;

    use super::{DIRTY_REBUILD_THRESHOLD, DirtyEntry, Document, StrokeCommit, object_flags};
    use crate::Replica;
    use crate::error::InvariantError;
    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use fastform_api::{
        ActorId, ActorRecord, Base, CHANGESET_SCHEMA_V1, ChangeRef, ChangeSet, Color,
        DecodedDocument, DocView, DocumentHeader, DocumentId, EmbeddedPayload, GroupPayload,
        ImagePayload, MAX_DOCUMENT_BYTES, MAX_OPAQUE_BYTES, MAX_PAYLOAD_BYTES, Mat2x3, MediaType,
        ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Payload, PluginId, PluginPayload,
        PluginRef, PluginTypeId, PrefixVersion, Rect, ResourceId, ResourceMeta, Sample, Sampling,
        StrokePayload, StrokeStyle, Tombstone, TxId, UnavailablePayload, UnavailableReason,
        decode_container, encode_container,
    };
    use std::sync::Mutex;

    static HOOK_LOCK: Mutex<()> = Mutex::new(());

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn id(counter: u64) -> ObjId {
        ObjId::new(actor(), counter).expect("valid object id")
    }

    fn key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
    }

    fn header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([3; 16]),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: actor(),
                name: None,
                color: None,
                next_counter: 1000,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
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
        Document::from_decoded(decoded, Vec::new()).expect("fixture opens")
    }

    fn group(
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
            payload: Payload::Group(GroupPayload {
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
        bounds: Rect,
        samples: Vec<Sample>,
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
            payload: Payload::Stroke(StrokePayload {
                brush: PluginRef {
                    id: PluginId::new("com.fastform.brush.pencil").expect("valid brush id"),
                    version: PrefixVersion::new(0, 1, 0),
                },
                seed: 7,
                samples,
                style: StrokeStyle {
                    size: 2.0,
                    color: Color(0xff00_0000),
                    opacity: 1.0,
                    extra: Vec::new(),
                },
                unknown: Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: Vec::new(),
        }
    }

    fn assert_rect(actual: Rect, expected: Rect) {
        let eps = 1e-4;
        assert!(
            (actual.x - expected.x).abs() <= eps
                && (actual.y - expected.y).abs() <= eps
                && (actual.w - expected.w).abs() <= eps
                && (actual.h - expected.h).abs() <= eps,
            "expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn document_bounds_composes_parent_transforms() {
        let translate = Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 50.0]);
        let rotate90 = Mat2x3::new([0.0, -1.0, 0.0, 1.0, 0.0, 0.0]);
        let scale = Mat2x3::new([2.0, 0.0, 3.0, 0.0, 3.0, 4.0]);
        let doc = open(vec![
            group(
                2,
                ObjId::ROOT,
                "A",
                translate,
                Rect::new(0.0, 0.0, 10.0, 20.0),
            ),
            group(3, id(2), "A", rotate90, Rect::new(0.0, 0.0, 10.0, 20.0)),
            group(4, id(3), "A", scale, Rect::new(0.0, 0.0, 4.0, 6.0)),
            group(
                5,
                id(2),
                "B",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ]);

        // Expected world AABBs computed from the parent-only chain. Root-level
        // bounds are already in ROOT (world) space; children map through their
        // parent chain only.
        assert_rect(
            doc.object_info(id(2)).expect("info").bounds_world,
            Rect::new(0.0, 0.0, 10.0, 20.0),
        );
        assert_rect(
            doc.object_info(id(3)).expect("info").bounds_world,
            Rect::new(100.0, 50.0, 10.0, 20.0),
        );
        assert_rect(
            doc.object_info(id(4)).expect("info").bounds_world,
            Rect::new(94.0, 50.0, 6.0, 4.0),
        );
        assert_rect(
            doc.object_info(id(5)).expect("info").bounds_world,
            Rect::new(100.0, 50.0, 1.0, 1.0),
        );

        let bounds = doc.bounds().expect("non-empty");
        assert_rect(bounds, Rect::new(0.0, 0.0, 110.0, 70.0));

        let mut union = doc.object_info(id(2)).expect("info").bounds_world;
        for counter in [3_u64, 4, 5] {
            let world = doc.object_info(id(counter)).expect("info").bounds_world;
            let left = union.x.min(world.x);
            let top = union.y.min(world.y);
            let right = (union.x + union.w).max(world.x + world.w);
            let bottom = (union.y + union.h).max(world.y + world.h);
            union = Rect::new(left, top, right - left, bottom - top);
        }
        assert_rect(bounds, union);
    }

    #[test]
    fn document_bounds_does_not_double_apply_child_transform() {
        // Identity parent: the child's own transform must not touch bounds.
        let child_transform = Mat2x3::new([2.0, 0.0, 5.0, 0.0, 3.0, 7.0]);
        let identity_parent = open(vec![
            group(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 10.0, 20.0),
            ),
            group(
                3,
                id(2),
                "A",
                child_transform,
                Rect::new(0.0, 0.0, 10.0, 20.0),
            ),
        ]);
        assert_rect(
            identity_parent
                .object_info(id(3))
                .expect("info")
                .bounds_world,
            Rect::new(0.0, 0.0, 10.0, 20.0),
        );
        assert_rect(
            identity_parent.bounds().expect("bounds"),
            Rect::new(0.0, 0.0, 10.0, 20.0),
        );

        // Rotated parent: bounds are mapped by the parent chain only.
        let rotate90 = Mat2x3::new([0.0, -1.0, 0.0, 1.0, 0.0, 0.0]);
        let child_translate = Mat2x3::new([1.0, 0.0, 100.0, 0.0, 1.0, 0.0]);
        let rotated_parent = open(vec![
            group(
                4,
                ObjId::ROOT,
                "A",
                rotate90,
                Rect::new(0.0, 0.0, 10.0, 20.0),
            ),
            group(
                5,
                id(4),
                "A",
                child_translate,
                Rect::new(0.0, 0.0, 10.0, 20.0),
            ),
        ]);
        assert_rect(
            rotated_parent
                .object_info(id(5))
                .expect("info")
                .bounds_world,
            Rect::new(-20.0, 0.0, 20.0, 10.0),
        );
        assert_rect(
            rotated_parent.bounds().expect("bounds"),
            Rect::new(-20.0, 0.0, 30.0, 20.0),
        );
        // The double-transformed result would be (-20, 100, 20, 10).
        assert_ne!(
            rotated_parent
                .object_info(id(5))
                .expect("info")
                .bounds_world,
            Rect::new(-20.0, 100.0, 20.0, 10.0)
        );
    }

    #[test]
    fn legacy_document_with_loose_bounds_still_roundtrips() {
        let decoded = DecodedDocument {
            header: header(),
            objects: vec![stroke_record(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
                vec![Sample::new(5.0, 5.0, 0.5, 0.0, 0.0, 10)],
            )],
            tombstones: Vec::new(),
            resources: Vec::new(),
            unknown: Vec::new(),
        };
        let first = encode_container(&decoded, &[]).expect("legacy container encodes");
        let container = decode_container(&first).expect("legacy container decodes");
        let document =
            Document::from_decoded(container.document, container.resources).expect("legacy opens");
        let (saved, resources) = document.to_decoded();
        let second = encode_container(&saved, &resources).expect("save after open encodes");
        assert_eq!(first, second);
        assert_eq!(saved.objects.len(), 1);
        let Payload::Stroke(stroke) = &saved.objects[0].payload else {
            panic!("stroke payload preserved");
        };
        assert_eq!(stroke.samples.len(), 1);
    }

    #[test]
    fn resource_add_path_hashes_once() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        fastform_api::test_hooks::reset_hash_count();
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        doc.add_resource(
            MediaType::new("image/png").expect("valid media type"),
            b"single-hash-core".to_vec(),
        )
        .expect("resource adds");
        assert_eq!(
            fastform_api::test_hooks::hash_count(),
            1,
            "Document::add_resource hashes the bytes exactly once"
        );
    }

    #[test]
    fn m5_document_with_imported_image_roundtrips_bytes() {
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let bytes = vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x01, 0x02, 0x03, 0x04,
        ];
        let resource = doc
            .add_resource(
                MediaType::new("image/png").expect("valid media type"),
                bytes.clone(),
            )
            .expect("resource adds");
        let frame = Rect::new(12.0, -4.0, 120.0, 60.0);
        let (change, object_id) = doc
            .edit_insert_image(resource, [64, 32], frame, Sampling::Mipmap)
            .expect("image insert builds");
        doc.apply(&change).expect("image insert applies");

        let (decoded, resources) = doc.to_decoded();
        let saved = encode_container(&decoded, &resources).expect("saves");
        let reopened = decode_container(&saved).expect("opens");
        assert_eq!(reopened.resources.len(), 1);
        assert_eq!(reopened.resources[0].id, resource);
        assert_eq!(reopened.resources[0].bytes, bytes);
        let reopened_doc =
            Document::from_decoded(reopened.document, reopened.resources).expect("reopens");
        let (decoded_again, resources_again) = reopened_doc.to_decoded();
        let saved_again = encode_container(&decoded_again, &resources_again).expect("saves again");
        assert_eq!(saved, saved_again, "save-open-save is byte-identical");
        let record = decoded_again
            .objects
            .iter()
            .find(|record| record.id == object_id)
            .expect("image object preserved");
        let Payload::Image(image) = &record.payload else {
            panic!("image payload expected");
        };
        assert_eq!(image.resource, resource);
        assert_eq!(image.natural, [64, 32]);
        assert_eq!(image.sampling, Sampling::Mipmap);
        assert_eq!(record.bounds, frame);
    }

    #[test]
    fn resource_add_single_hash_moves_and_is_idempotent() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        fastform_api::test_hooks::reset_hash_count();
        let content: Vec<u8> = (0..1024_u32)
            .map(|index| u8::try_from(index % 251).expect("fits"))
            .collect();
        let expected = ResourceId::of_bytes(&content);
        let pointer = content.as_ptr();
        let capacity = content.capacity();
        let len = content.len();
        fastform_api::test_hooks::reset_hash_count();

        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let id = doc
            .add_resource(
                MediaType::new("image/png").expect("valid media type"),
                content,
            )
            .expect("resource adds");
        assert_eq!(fastform_api::test_hooks::hash_count(), 1);
        assert_eq!(id, expected);
        assert_eq!(doc.resources.len(), 1);
        let stored = doc.resource_bytes.get(&id).expect("bytes stored");
        assert_eq!(
            stored.as_ptr(),
            pointer,
            "the input Vec is moved, not copied"
        );
        assert_eq!(stored.capacity(), capacity);
        assert_eq!(stored.len(), len);

        // Same content again: same id, no duplicate, one hash per call.
        let duplicate: Vec<u8> = (0..1024_u32)
            .map(|index| u8::try_from(index % 251).expect("fits"))
            .collect();
        let duplicate_pointer = duplicate.as_ptr();
        fastform_api::test_hooks::reset_hash_count();
        let same = doc
            .add_resource(
                MediaType::new("image/png").expect("valid media type"),
                duplicate,
            )
            .expect("duplicate is idempotent");
        assert_eq!(same, id);
        assert_eq!(fastform_api::test_hooks::hash_count(), 1);
        assert_eq!(doc.resources.len(), 1);
        assert_eq!(doc.resource_bytes.len(), 1);
        let stored = doc.resource_bytes.get(&id).expect("bytes stored");
        assert_eq!(stored.as_ptr(), pointer);
        assert_ne!(stored.as_ptr(), duplicate_pointer);
    }

    #[test]
    fn resource_add_rejects_media_conflict_and_limits() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let png = MediaType::new("image/png").expect("valid media type");
        let pdf = MediaType::new("application/pdf").expect("valid media type");

        assert_eq!(
            doc.add_resource(png.clone(), Vec::new()),
            Err(crate::ApplyError::InvalidArgument)
        );
        let id = doc
            .add_resource(png.clone(), b"same".to_vec())
            .expect("first add");
        assert_eq!(
            doc.add_resource(pdf, b"same".to_vec()),
            Err(crate::ApplyError::InvalidArgument)
        );

        for seed in 0..4094_u32 {
            let mut bytes = [0_u8; 32];
            bytes[..4].copy_from_slice(&seed.to_be_bytes());
            doc.resources.push(ResourceMeta {
                id: ResourceId::new(bytes),
                media_type: png.clone(),
                size: 1,
                unknown: Vec::new(),
            });
        }
        doc.resources.sort_by_key(|meta| meta.id);
        assert_eq!(doc.resources.len(), 4095);
        doc.add_resource(png.clone(), b"below-cap".to_vec())
            .expect("resource below the cap");
        assert_eq!(doc.resources.len(), 4096);
        // 4097th distinct resource is rejected.
        assert!(matches!(
            doc.add_resource(png, b"one-more".to_vec()),
            Err(crate::ApplyError::LimitExceeded { .. })
        ));
        assert_eq!(doc.resource_meta(id).map(|meta| meta.size), Some(4));
    }

    fn watchdog() {
        use std::sync::Once;
        static START: Once = Once::new();
        const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
        START.call_once(|| {
            std::thread::spawn(|| {
                std::thread::sleep(DEADLINE);
                std::eprintln!("test watchdog: deadline exceeded, aborting");
                std::process::abort();
            });
        });
    }

    fn plugin_ref() -> PluginRef {
        PluginRef {
            id: PluginId::new("com.example.plugin").expect("valid plugin id"),
            version: PrefixVersion::new(1, 2, 3),
        }
    }

    fn plugin_type() -> PluginTypeId {
        PluginTypeId::new(
            PluginId::new("com.example.plugin").expect("valid plugin id"),
            "thing",
        )
        .expect("valid type name")
    }

    fn decoded(objects: Vec<ObjectRecord>, tombstones: Vec<Tombstone>) -> DecodedDocument {
        DecodedDocument {
            header: header(),
            objects,
            tombstones,
            resources: Vec::new(),
            unknown: Vec::new(),
        }
    }

    fn try_open(decoded: DecodedDocument) -> Result<Document, crate::ApplyError> {
        Document::from_decoded(decoded, Vec::new())
    }

    fn record_with_payload(payload: Payload) -> ObjectRecord {
        let mut record = group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        record.payload = payload;
        record
    }

    fn embedded_payload(settings: Vec<u8>, unknown: Vec<(String, Vec<u8>)>) -> EmbeddedPayload {
        EmbeddedPayload {
            media_type: MediaType::new("application/pdf").expect("valid media type"),
            provider: None,
            resource: ResourceId::new([1; 32]),
            natural: [640, 480],
            poster: None,
            settings,
            unknown,
        }
    }

    fn plugin_payload(
        type_id: PluginTypeId,
        schema: u16,
        data: Vec<u8>,
        unknown: Vec<(String, Vec<u8>)>,
    ) -> PluginPayload {
        PluginPayload {
            type_id,
            schema,
            provider: None,
            data,
            unknown,
        }
    }

    fn chain(depth: usize) -> Result<Document, crate::ApplyError> {
        let mut objects = Vec::new();
        for index in 0..depth {
            let counter = u64::try_from(index).expect("fits") + 2;
            let parent = if index == 0 {
                ObjId::ROOT
            } else {
                id(counter - 1)
            };
            objects.push(group(
                counter,
                parent,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ));
        }
        try_open(decoded(objects, Vec::new()))
    }

    fn from_decoded_next_seq_follows_only_local_frontier_leaves() {
        let mut h = header();
        let remote_actor = ActorId::new(2).expect("valid actor");
        h.actors.push(ActorRecord {
            id: remote_actor,
            name: None,
            color: None,
            next_counter: 100,
        });
        h.frontier = vec![
            ChangeRef {
                tx: TxId {
                    actor: actor(),
                    seq: 5,
                },
                lamport: 5,
            },
            ChangeRef {
                tx: TxId {
                    actor: remote_actor,
                    seq: 9,
                },
                lamport: 9,
            },
        ];
        let doc = Document::from_decoded(
            DecodedDocument {
                header: h,
                objects: Vec::new(),
                tombstones: Vec::new(),
                resources: Vec::new(),
                unknown: Vec::new(),
            },
            Vec::new(),
        )
        .expect("document opens");
        assert_eq!(doc.replica().next_seq, 6);
    }

    fn max_counter_for_accounts_for_objects_and_tombstones_of_the_replica_actor() {
        let replica_actor = ActorId::new(2).expect("valid actor");

        // Objects alone: another actor's live object must not hide the
        // replica actor's highest counter.
        let replica_object = ObjId::new(replica_actor, 7).expect("valid id");
        let other_object = id(2);
        let mut object_record = group(
            7,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        object_record.id = replica_object;
        object_record.at.actor = replica_actor;
        let other_record = group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        let replica = Replica {
            actor: replica_actor,
            next_seq: 4,
            next_op: 5,
        };
        let doc = Document::create_ex(
            decoded(vec![other_record, object_record], Vec::new()),
            Vec::new(),
            Some(replica),
        )
        .expect("opens with sidecar");
        let record = doc
            .header()
            .actors
            .iter()
            .find(|record| record.id == replica_actor)
            .expect("actor appended");
        assert_eq!(
            record.next_counter, 8,
            "object {other_object:?} does not win"
        );

        // Tombstones alone: another actor's tombstone must not hide the
        // replica actor's removed id counter.
        let mut tombstone_record = group(
            3,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        tombstone_record.id = ObjId::new(replica_actor, 3).expect("valid id");
        tombstone_record.at.actor = replica_actor;
        let mut other_object = group(
            20,
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        other_object.at.actor = actor();
        let removed_replica_id = ObjId::new(replica_actor, 9).expect("valid id");
        let removed_other_id = id(15);
        let tombstones = vec![
            Tombstone {
                id: removed_other_id,
                at: ObjStamp {
                    lamport: 1,
                    actor: actor(),
                },
            },
            Tombstone {
                id: removed_replica_id,
                at: ObjStamp {
                    lamport: 1,
                    actor: replica_actor,
                },
            },
        ];
        let doc = Document::create_ex(
            decoded(vec![other_object, tombstone_record], tombstones),
            Vec::new(),
            Some(replica),
        )
        .expect("opens with sidecar");
        let record = doc
            .header()
            .actors
            .iter()
            .find(|record| record.id == replica_actor)
            .expect("actor appended");
        assert_eq!(record.next_counter, 10);
    }

    fn resource_add_enforces_the_document_bytes_budget() {
        let png = MediaType::new("image/png").expect("valid media type");
        let existing_id = ResourceId::new([9; 32]);

        let exact_meta = ResourceMeta {
            id: existing_id,
            media_type: png.clone(),
            size: MAX_DOCUMENT_BYTES - 1,
            unknown: Vec::new(),
        };
        let decoded = DecodedDocument {
            header: header(),
            objects: Vec::new(),
            tombstones: Vec::new(),
            resources: vec![exact_meta.clone()],
            unknown: Vec::new(),
        };
        let mut doc = Document::from_decoded(decoded, Vec::new()).expect("opens");
        let added = doc
            .add_resource(png.clone(), b"x".to_vec())
            .expect("exact total is accepted");
        assert_eq!(doc.resources.len(), 2);
        assert_eq!(doc.resource_meta(added).map(|meta| meta.size), Some(1));

        let over_meta = ResourceMeta {
            id: existing_id,
            media_type: png.clone(),
            size: MAX_DOCUMENT_BYTES,
            unknown: Vec::new(),
        };
        let decoded = DecodedDocument {
            header: header(),
            objects: Vec::new(),
            tombstones: Vec::new(),
            resources: vec![over_meta],
            unknown: Vec::new(),
        };
        let mut doc = Document::from_decoded(decoded, Vec::new()).expect("opens");
        assert_eq!(
            doc.add_resource(png, b"x".to_vec()),
            Err(crate::ApplyError::LimitExceeded {
                limit: "document_bytes"
            })
        );
        assert_eq!(doc.resources.len(), 1);
        assert!(doc.resource_bytes.is_empty());
    }

    fn object_flags_bit_values_are_fixed() {
        assert_eq!(object_flags::CAN_EDIT, 1);
        assert_eq!(object_flags::CAN_RESIZE, 2);
        assert_eq!(object_flags::CAN_BIND, 4);
        assert_eq!(object_flags::AVAILABLE, 8);
        assert_eq!(object_flags::MISSING_BRUSH, 16);
        assert_eq!(object_flags::TRUNCATED, 32);
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one observable-mutation regression scenario"
    )]
    fn object_info_reports_payload_fields_and_flags() {
        let resource = ResourceId::new([1; 32]);
        let poster = ResourceId::new([2; 32]);
        let stroke = stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)],
        );
        let mut image = group(
            3,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        image.payload = Payload::Image(ImagePayload {
            resource,
            natural: [64, 32],
            sampling: Sampling::Linear,
            unknown: Vec::new(),
        });
        let group_record = group(
            4,
            ObjId::ROOT,
            "C",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        let mut embedded = group(
            5,
            ObjId::ROOT,
            "D",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        embedded.payload = Payload::Embedded(EmbeddedPayload {
            media_type: MediaType::new("application/pdf").expect("valid media type"),
            provider: Some(plugin_ref()),
            resource,
            natural: [640, 480],
            poster: Some(poster),
            settings: Vec::new(),
            unknown: Vec::new(),
        });
        let mut plugin = group(
            6,
            ObjId::ROOT,
            "E",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        plugin.payload = Payload::Plugin(PluginPayload {
            type_id: plugin_type(),
            schema: 7,
            provider: Some(plugin_ref()),
            data: Vec::new(),
            unknown: Vec::new(),
        });
        let mut unavailable = group(
            7,
            ObjId::ROOT,
            "F",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        unavailable.payload = Payload::Unavailable(UnavailablePayload {
            original_type: String::from("x.y:z"),
            original_bytes: Vec::new(),
            reason: UnavailableReason::ProviderMissing,
            unknown: Vec::new(),
        });
        let doc = open(vec![
            stroke,
            image,
            group_record,
            embedded,
            plugin,
            unavailable,
        ]);

        let info = doc.object_info(id(2)).expect("stroke info");
        assert_eq!(info.kind, super::ObjectKind::Stroke);
        assert_eq!(info.flags, 11);
        assert_eq!(info.brush_id, "com.fastform.brush.pencil");
        assert_eq!(info.brush_version, PrefixVersion::new(0, 1, 0));

        let info = doc.object_info(id(3)).expect("image info");
        assert_eq!(info.kind, super::ObjectKind::Image);
        assert_eq!(info.flags, 11);
        assert_eq!(info.natural_wh, [64, 32]);
        assert_eq!(info.resource_id, Some(resource));

        let info = doc.object_info(id(4)).expect("group info");
        assert_eq!(info.kind, super::ObjectKind::Group);
        assert_eq!(info.flags, 11);

        let info = doc.object_info(id(5)).expect("embedded info");
        assert_eq!(info.kind, super::ObjectKind::Embedded);
        assert_eq!(info.flags, 10);
        assert_eq!(info.media_type, "application/pdf");
        assert_eq!(info.provider_id, "com.example.plugin");
        assert_eq!(info.provider_version, PrefixVersion::new(1, 2, 3));
        assert_eq!(info.natural_wh, [640, 480]);
        assert_eq!(info.resource_id, Some(resource));
        assert_eq!(info.poster_id, Some(poster));

        let info = doc.object_info(id(6)).expect("plugin info");
        assert_eq!(info.kind, super::ObjectKind::Plugin);
        assert_eq!(info.flags, 10);
        assert_eq!(info.type_id, "com.example.plugin:thing");
        assert_eq!(info.schema, 7);
        assert_eq!(info.provider_id, "com.example.plugin");
        assert_eq!(info.provider_version, PrefixVersion::new(1, 2, 3));

        let info = doc.object_info(id(7)).expect("unavailable info");
        assert_eq!(info.kind, super::ObjectKind::Unavailable);
        assert_eq!(info.flags, 0);
        assert_eq!(info.original_type, "x.y:z");
        assert_eq!(info.unavailable_reason, 1);
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one observable-mutation regression scenario"
    )]
    fn build_stroke_change_covers_samples_with_finite_points_and_limits() {
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let brush = PluginRef {
            id: PluginId::new("com.fastform.brush.pencil").expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        };
        let style = StrokeStyle {
            size: 2.0,
            color: Color(0xff00_0000),
            opacity: 1.0,
            extra: Vec::new(),
        };
        let bounds = Rect::new(10.0, 20.0, 4.0, 6.0);
        let samples = vec![
            Sample::new(12.0, 22.0, 0.5, 0.0, 0.0, 0),
            Sample::new(f32::INFINITY, 30.0, 0.5, 0.0, 0.0, 1),
            Sample::new(12.0, f32::NEG_INFINITY, 0.5, 0.0, 0.0, 2),
            Sample::new(20.0, 30.0, 0.5, 0.0, 0.0, 3),
        ];
        let commit = StrokeCommit {
            brush: brush.clone(),
            seed: 1,
            samples: &samples,
            style: &style,
            bounds,
        };
        let set = doc.build_stroke_change(&commit).expect("builds");
        let Op::Add { object } = &set.ops[0] else {
            panic!("one add");
        };
        assert_eq!(object.bounds, Rect::new(10.0, 20.0, 10.0, 10.0));

        // A sample inside the bounds must leave the width and height intact,
        // exercising the right/bottom edge arithmetic on its own.
        let inside = vec![Sample::new(12.0, 22.0, 0.5, 0.0, 0.0, 0)];
        let commit = StrokeCommit {
            brush: brush.clone(),
            seed: 1,
            samples: &inside,
            style: &style,
            bounds,
        };
        let set = doc.build_stroke_change(&commit).expect("builds");
        let Op::Add { object } = &set.ops[0] else {
            panic!("one add");
        };
        assert_eq!(object.bounds, bounds);

        // Exact sample budget: 32,736 samples plus the 1,024 framing bytes.
        let max_samples = (MAX_PAYLOAD_BYTES - 1024) / core::mem::size_of::<Sample>();
        assert_eq!(max_samples, 32_736);
        let samples_at_limit = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); max_samples];
        let commit = StrokeCommit {
            brush: brush.clone(),
            seed: 1,
            samples: &samples_at_limit,
            style: &style,
            bounds,
        };
        assert!(doc.build_stroke_change(&commit).is_ok());
        let samples_over = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); max_samples + 1];
        let commit = StrokeCommit {
            brush,
            seed: 1,
            samples: &samples_over,
            style: &style,
            bounds,
        };
        assert_eq!(
            doc.build_stroke_change(&commit).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "samples" })
        );

        // Exact style extra budget and the combined sample + extra budget.
        let style_exact = StrokeStyle {
            size: 2.0,
            color: Color(0xff00_0000),
            opacity: 1.0,
            extra: vec![0; MAX_OPAQUE_BYTES],
        };
        let empty: Vec<Sample> = Vec::new();
        let commit = StrokeCommit {
            brush: plugin_ref_stroke_brush(),
            seed: 1,
            samples: &empty,
            style: &style_exact,
            bounds,
        };
        assert!(doc.build_stroke_change(&commit).is_ok());
        let mut style_over = style_exact.clone();
        style_over.extra.push(0);
        let commit = StrokeCommit {
            brush: plugin_ref_stroke_brush(),
            seed: 1,
            samples: &empty,
            style: &style_over,
            bounds,
        };
        assert_eq!(
            doc.build_stroke_change(&commit).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "style" })
        );

        let samples_with_extra = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); 32_608];
        let commit = StrokeCommit {
            brush: plugin_ref_stroke_brush(),
            seed: 1,
            samples: &samples_with_extra,
            style: &style_exact,
            bounds,
        };
        assert!(doc.build_stroke_change(&commit).is_ok());
        let samples_with_extra_over = vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); 32_609];
        let commit = StrokeCommit {
            brush: plugin_ref_stroke_brush(),
            seed: 1,
            samples: &samples_with_extra_over,
            style: &style_exact,
            bounds,
        };
        assert_eq!(
            doc.build_stroke_change(&commit).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "samples" })
        );
    }

    fn plugin_ref_stroke_brush() -> PluginRef {
        PluginRef {
            id: PluginId::new("com.fastform.brush.pencil").expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        }
    }

    fn debug_check_detects_invalid_bounds_and_size_limits() {
        watchdog();
        let base = || {
            open(vec![group(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            )])
        };
        let good = base();
        assert_eq!(good.debug_check(), Ok(()));
        let invalid_bounds = [
            Rect::new(f32::NAN, 0.0, 1.0, 1.0),
            Rect::new(0.0, f32::NAN, 1.0, 1.0),
            Rect::new(0.0, 0.0, f32::NAN, 1.0),
            Rect::new(0.0, 0.0, 1.0, f32::NAN),
            Rect::new(0.0, 0.0, -1.0, 1.0),
            Rect::new(0.0, 0.0, 1.0, -1.0),
        ];
        for bad in invalid_bounds {
            let mut doc = base();
            doc.objects.get_mut(&id(2)).expect("record").bounds = bad;
            assert_eq!(doc.debug_check(), Err(InvariantError::BoundsInvalid));
        }

        let mut record = group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        record.ext.insert(
            PluginId::new("com.example.plugin").expect("valid plugin"),
            vec![0; MAX_OPAQUE_BYTES],
        );
        let mut doc = open(vec![record]);
        assert_eq!(doc.debug_check(), Ok(()));
        doc.objects
            .get_mut(&id(2))
            .expect("record")
            .ext
            .get_mut(&PluginId::new("com.example.plugin").expect("valid plugin"))
            .expect("ext")
            .push(0);
        assert_eq!(doc.debug_check(), Err(InvariantError::OpaqueTooLarge));

        let max_samples = (MAX_PAYLOAD_BYTES - 1024) / core::mem::size_of::<Sample>();
        let stroke = stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); max_samples],
        );
        let mut doc = open(vec![stroke]);
        assert_eq!(doc.debug_check(), Ok(()));
        let Payload::Stroke(stroke) = &mut doc.objects.get_mut(&id(2)).expect("record").payload
        else {
            panic!("stroke");
        };
        stroke.samples.push(Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0));
        assert_eq!(doc.debug_check(), Err(InvariantError::SamplesTooLarge));

        let mut stroke = stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)],
        );
        if let Payload::Stroke(payload) = &mut stroke.payload {
            payload.style.extra = vec![0; MAX_OPAQUE_BYTES];
        }
        let mut doc = open(vec![stroke]);
        assert_eq!(doc.debug_check(), Ok(()));
        let Payload::Stroke(stroke) = &mut doc.objects.get_mut(&id(2)).expect("record").payload
        else {
            panic!("stroke");
        };
        stroke.style.extra.push(0);
        assert_eq!(doc.debug_check(), Err(InvariantError::OpaqueTooLarge));

        let mut doc = open(vec![stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)],
        )]);
        let Payload::Stroke(stroke) = &mut doc.objects.get_mut(&id(2)).expect("record").payload
        else {
            panic!("stroke");
        };
        stroke.samples[0]._reserved = 1.0;
        assert_eq!(doc.debug_check(), Err(InvariantError::SampleReserved));
    }

    fn debug_check_detects_parent_and_tombstone_invariants() {
        watchdog();
        // Self-parent: a valid-looking child map but a cycle through the
        // record itself.
        let mut doc = open(vec![
            group(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
            group(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ]);
        doc.objects.get_mut(&id(2)).expect("record").parent = id(2);
        doc.children
            .get_mut(&ObjId::ROOT)
            .expect("root")
            .retain(|child| *child != id(2));
        doc.children.insert(id(2), vec![id(2)]);
        assert_eq!(doc.debug_check(), Err(InvariantError::ParentNotLive));

        let mut doc = open(vec![group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        )]);
        doc.header.lamport = 1;
        doc.lamport = 1;
        doc.tombstones.insert(
            ObjId::NONE,
            ObjStamp {
                lamport: 1,
                actor: actor(),
            },
        );
        assert_eq!(doc.debug_check(), Err(InvariantError::TombstoneInvalid));

        let mut doc = open(vec![group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        )]);
        doc.tombstones.insert(
            id(50),
            ObjStamp {
                lamport: 0,
                actor: actor(),
            },
        );
        assert_eq!(doc.debug_check(), Err(InvariantError::TombstoneInvalid));

        let mut doc = open(vec![group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        )]);
        doc.header.lamport = 1;
        doc.lamport = 1;
        doc.tombstones.insert(
            id(50),
            ObjStamp {
                lamport: 1,
                actor: ActorId::new(9).expect("valid actor"),
            },
        );
        assert_eq!(doc.debug_check(), Err(InvariantError::TombstoneInvalid));
    }

    fn debug_check_detects_a_stale_index_entry_with_the_same_length() {
        watchdog();
        let mut doc = open(vec![group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        )]);
        doc.ensure_index();
        assert_eq!(doc.debug_check(), Ok(()));
        doc.index.entries[0].id = id(99);
        assert_eq!(doc.debug_check(), Err(InvariantError::IndexMismatch));
    }

    fn debug_check_enforces_depth_and_cycles() {
        watchdog();
        let doc = chain(64).expect("depth 64 is valid");
        assert_eq!(doc.debug_check(), Ok(()));

        let mut doc = chain(64).expect("depth 64 is valid");
        let mut leaf = group(
            66,
            id(65),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        leaf.at.lamport = 0;
        doc.objects.insert(id(66), leaf);
        doc.children.entry(id(65)).or_default().push(id(66));
        assert_eq!(doc.debug_check(), Err(InvariantError::DepthExceeded));

        let mut doc = open(vec![
            group(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
            group(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ]);
        doc.objects.get_mut(&id(2)).expect("record").parent = id(3);
        doc.objects.get_mut(&id(3)).expect("record").parent = id(2);
        doc.children.get_mut(&ObjId::ROOT).expect("root").clear();
        doc.children.insert(id(2), vec![id(3)]);
        doc.children.insert(id(3), vec![id(2)]);
        assert_eq!(doc.debug_check(), Err(InvariantError::Cycle));
    }

    fn header_validation_rejects_versions_duplicates_and_small_counters() {
        let mut h = header();
        h.format_version = 0;
        assert_eq!(
            Document::new(h, actor(), 1, 2).err(),
            Some(crate::ApplyError::Unsupported)
        );
        let mut h = header();
        h.format_version = 2;
        assert_eq!(
            Document::new(h, actor(), 1, 2).err(),
            Some(crate::ApplyError::Unsupported)
        );
        let mut h = header();
        let duplicate = h.actors[0].clone();
        h.actors.push(duplicate);
        assert_eq!(
            Document::new(h, actor(), 1, 2).err(),
            Some(crate::ApplyError::Malformed)
        );
        for next_counter in [0, 1] {
            let mut h = header();
            h.actors[0].next_counter = next_counter;
            assert_eq!(
                Document::new(h, actor(), 1, 2).err(),
                Some(crate::ApplyError::Malformed)
            );
        }
        assert!(Document::new(header(), actor(), 1, 2).is_ok());
    }

    fn tree_validation_rejects_reserved_object_ids() {
        let mut reserved = group(
            2,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        reserved.id = ObjId::ROOT;
        reserved.parent = id(3);
        let normal = group(
            3,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        assert_eq!(
            try_open(decoded(vec![reserved, normal], Vec::new())).err(),
            Some(crate::ApplyError::Conflict)
        );

        let mut reserved = group(
            2,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        reserved.id = ObjId::NONE;
        reserved.parent = id(3);
        let normal = group(
            3,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        assert_eq!(
            try_open(decoded(vec![reserved, normal], Vec::new())).err(),
            Some(crate::ApplyError::Conflict)
        );
    }

    fn legacy_record_validation_checks_finite_fields_and_ext_budget() {
        let base = group(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        let mut cases = Vec::new();
        let mut record = base.clone();
        record.transform = Mat2x3::new([f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]);
        cases.push(record);
        for bounds in [
            Rect::new(f32::NAN, 0.0, 1.0, 1.0),
            Rect::new(0.0, f32::NAN, 1.0, 1.0),
            Rect::new(0.0, 0.0, f32::NAN, 1.0),
            Rect::new(0.0, 0.0, 1.0, f32::NAN),
            Rect::new(0.0, 0.0, -1.0, 1.0),
            Rect::new(0.0, 0.0, 1.0, -1.0),
        ] {
            let mut record = base.clone();
            record.bounds = bounds;
            cases.push(record);
        }
        for record in cases {
            assert_eq!(
                try_open(decoded(vec![record], Vec::new())).err(),
                Some(crate::ApplyError::Malformed)
            );
        }

        let mut record = base.clone();
        let plugin = PluginId::new("com.example.plugin").expect("valid plugin");
        record.ext.insert(plugin.clone(), vec![0; MAX_OPAQUE_BYTES]);
        assert!(try_open(decoded(vec![record.clone()], Vec::new())).is_ok());
        record.ext.get_mut(&plugin).expect("ext").push(0);
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "ext" })
        );
    }

    fn payload_validation_checks_stroke_style_and_sample_budgets() {
        let base = stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            Vec::new(),
        );
        for (size, opacity) in [(f32::NAN, 1.0), (2.0, f32::INFINITY)] {
            let mut record = base.clone();
            let Payload::Stroke(stroke) = &mut record.payload else {
                panic!("stroke");
            };
            stroke.style.size = size;
            stroke.style.opacity = opacity;
            assert_eq!(
                try_open(decoded(vec![record], Vec::new())).err(),
                Some(crate::ApplyError::Malformed)
            );
        }

        let mut record = base.clone();
        let Payload::Stroke(stroke) = &mut record.payload else {
            panic!("stroke");
        };
        stroke.style.extra = vec![0; MAX_OPAQUE_BYTES];
        assert!(try_open(decoded(vec![record.clone()], Vec::new())).is_ok());
        let Payload::Stroke(stroke) = &mut record.payload else {
            panic!("stroke");
        };
        stroke.style.extra.push(0);
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "style" })
        );

        let max_samples = (MAX_PAYLOAD_BYTES - 1024) / core::mem::size_of::<Sample>();
        let exact = stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); max_samples],
        );
        assert!(try_open(decoded(vec![exact], Vec::new())).is_ok());
        let over = stroke_record(
            2,
            ObjId::ROOT,
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
            vec![Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0); max_samples + 1],
        );
        assert_eq!(
            try_open(decoded(vec![over], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );

        let mut record = base;
        let Payload::Stroke(stroke) = &mut record.payload else {
            panic!("stroke");
        };
        stroke.samples.push(Sample {
            _reserved: 1.0,
            ..Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0)
        });
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::Malformed)
        );
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one observable-mutation regression scenario"
    )]
    fn payload_validation_checks_embedded_plugin_and_other_budgets() {
        let huge_unknown = || vec![(String::from("x"), vec![0; 1_048_000])];

        let record = record_with_payload(Payload::Embedded(embedded_payload(
            vec![0; MAX_OPAQUE_BYTES],
            Vec::new(),
        )));
        assert!(try_open(decoded(vec![record], Vec::new())).is_ok());
        let record = record_with_payload(Payload::Embedded(embedded_payload(
            vec![0; MAX_OPAQUE_BYTES + 1],
            Vec::new(),
        )));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );
        let record = record_with_payload(Payload::Embedded(embedded_payload(
            Vec::new(),
            huge_unknown(),
        )));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );

        let valid = plugin_payload(plugin_type(), 1, Vec::new(), Vec::new());
        assert!(
            try_open(decoded(
                vec![record_with_payload(Payload::Plugin(valid.clone()))],
                Vec::new()
            ))
            .is_ok()
        );
        let record = record_with_payload(Payload::Plugin(plugin_payload(
            plugin_type(),
            0,
            Vec::new(),
            Vec::new(),
        )));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::Malformed)
        );
        let invalid_type = PluginTypeId {
            plugin: PluginId::new("com.example.plugin").expect("valid plugin id"),
            name: String::from("Bad Name"),
        };
        let record = record_with_payload(Payload::Plugin(plugin_payload(
            invalid_type,
            1,
            Vec::new(),
            Vec::new(),
        )));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::Malformed)
        );
        let record = record_with_payload(Payload::Plugin(plugin_payload(
            plugin_type(),
            1,
            vec![0; MAX_PAYLOAD_BYTES],
            Vec::new(),
        )));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );
        let record = record_with_payload(Payload::Plugin(plugin_payload(
            plugin_type(),
            1,
            Vec::new(),
            huge_unknown(),
        )));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );

        let record = record_with_payload(Payload::Image(ImagePayload {
            resource: ResourceId::new([1; 32]),
            natural: [1, 1],
            sampling: Sampling::Nearest,
            unknown: huge_unknown(),
        }));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );
        let record = record_with_payload(Payload::Group(GroupPayload {
            unknown: huge_unknown(),
        }));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );
        let record = record_with_payload(Payload::Unavailable(UnavailablePayload {
            original_type: String::from("x.y:z"),
            original_bytes: vec![0; MAX_PAYLOAD_BYTES],
            reason: UnavailableReason::UnknownType,
            unknown: Vec::new(),
        }));
        assert_eq!(
            try_open(decoded(vec![record], Vec::new())).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "payload" })
        );
    }

    fn union_bounds_uses_nonzero_minimum_coordinates() {
        let doc = open(vec![
            group(
                2,
                ObjId::ROOT,
                "A",
                Mat2x3::IDENTITY,
                Rect::new(10.0, 20.0, 4.0, 6.0),
            ),
            group(
                3,
                ObjId::ROOT,
                "B",
                Mat2x3::IDENTITY,
                Rect::new(30.0, 50.0, 2.0, 3.0),
            ),
        ]);
        assert_eq!(doc.bounds(), Some(Rect::new(10.0, 20.0, 22.0, 33.0)));
    }

    fn depth_limits_and_cycles_are_rejected_on_open() {
        watchdog();
        assert!(chain(64).is_ok());
        assert_eq!(
            chain(65).err(),
            Some(crate::ApplyError::LimitExceeded { limit: "depth" })
        );
        let cycle = vec![
            group(
                2,
                id(3),
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
            group(
                3,
                id(2),
                "A",
                Mat2x3::IDENTITY,
                Rect::new(0.0, 0.0, 1.0, 1.0),
            ),
        ];
        assert_eq!(
            try_open(decoded(cycle, Vec::new())).err(),
            Some(crate::ApplyError::Conflict)
        );
    }

    fn tree_validation_checks_self_parent_before_later_record_errors() {
        let self_parent = group(
            2,
            id(2),
            "A",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        let mut malformed = group(
            3,
            ObjId::ROOT,
            "B",
            Mat2x3::IDENTITY,
            Rect::new(0.0, 0.0, 1.0, 1.0),
        );
        malformed.transform = Mat2x3::new([f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(
            try_open(decoded(vec![self_parent, malformed], Vec::new())).err(),
            Some(crate::ApplyError::Conflict)
        );
    }

    #[test]
    fn resource_add_does_not_change_generation_or_history() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        let mut doc = Document::new(header(), actor(), 1, 2).expect("document");
        let change = ChangeSet {
            schema: CHANGESET_SCHEMA_V1,
            doc: DocumentId::new([3; 16]),
            tx: TxId {
                actor: actor(),
                seq: 1,
            },
            lamport: 1,
            base: Base {
                rev: 0,
                deps: Vec::new(),
            },
            start_op: 2,
            origin: Origin::User,
            gesture: None,
            pre: Vec::new(),
            ops: vec![Op::Add {
                object: group(
                    2,
                    ObjId::ROOT,
                    "A",
                    Mat2x3::IDENTITY,
                    Rect::new(0.0, 0.0, 10.0, 10.0),
                ),
            }],
            unknown: Vec::new(),
        };
        doc.apply(&change).expect("seed change applies");

        let generation = doc.generation();
        let lamport = doc.header().lamport;
        let frontier = doc.header().frontier.clone();
        let history = doc.history_state();
        let next_seq = doc.next_seq;
        let next_op = doc.next_op;
        let id = doc
            .add_resource(
                MediaType::new("image/png").expect("valid media type"),
                b"bytes".to_vec(),
            )
            .expect("resource adds");
        assert_eq!(doc.generation(), generation);
        assert_eq!(doc.header().lamport, lamport);
        assert_eq!(doc.header().frontier, frontier);
        assert_eq!(doc.history_state(), history);
        assert_eq!(doc.next_seq, next_seq);
        assert_eq!(doc.next_op, next_op);
        assert_eq!(doc.resource_meta(id).map(|meta| meta.size), Some(5));
        let (decoded, resources) = doc.to_decoded();
        assert_eq!(decoded.resources.len(), 1);
        assert_eq!(resources.len(), 1);
    }

    fn dirty_since_reports_full_rebuild_above_the_changed_id_threshold() {
        for count in [1023_usize, 1024, 1025] {
            let mut doc = open(Vec::new());
            doc.header.generation = 1;
            doc.dirty_journal.push(DirtyEntry {
                generation: 1,
                full_rebuild: false,
                changed: (0..count)
                    .map(|index| id(u64::try_from(index).expect("fits") + 2))
                    .collect(),
            });
            let report = doc.dirty_since(0);
            assert_eq!(report.changed.len(), count);
            assert_eq!(
                report.full_rebuild,
                count > DIRTY_REBUILD_THRESHOLD,
                "count {count}"
            );
        }
    }
    #[test]
    fn added_mutation_guard_cases() {
        build_stroke_change_covers_samples_with_finite_points_and_limits();
        debug_check_detects_a_stale_index_entry_with_the_same_length();
        debug_check_detects_invalid_bounds_and_size_limits();
        debug_check_detects_parent_and_tombstone_invariants();
        debug_check_enforces_depth_and_cycles();
        depth_limits_and_cycles_are_rejected_on_open();
        dirty_since_reports_full_rebuild_above_the_changed_id_threshold();
        from_decoded_next_seq_follows_only_local_frontier_leaves();
        header_validation_rejects_versions_duplicates_and_small_counters();
        legacy_record_validation_checks_finite_fields_and_ext_budget();
        max_counter_for_accounts_for_objects_and_tombstones_of_the_replica_actor();
        object_flags_bit_values_are_fixed();
        object_info_reports_payload_fields_and_flags();
        payload_validation_checks_embedded_plugin_and_other_budgets();
        payload_validation_checks_stroke_style_and_sample_budgets();
        resource_add_enforces_the_document_bytes_budget();
        tree_validation_rejects_reserved_object_ids();
        tree_validation_checks_self_parent_before_later_record_errors();
        union_bounds_uses_nonzero_minimum_coordinates();
    }
}
