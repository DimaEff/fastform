//! Shared fixtures and a reference oracle for the `fastform-core` tests.
//!
//! Every integration target compiles this module on its own, so a target uses
//! only a subset of it. Fixtures build change sets as a second actor: the
//! document's local actor is reserved for the undo/redo sets the core issues
//! itself, which keeps the tests independent of the internal `(seq, start_op)`
//! counters the core advances on every applied set.
#![allow(
    dead_code,
    unreachable_pub,
    clippy::must_use_candidate,
    clippy::missing_panics_doc,
    reason = "test helpers are compiled per target behind a private module"
)]

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, Base, CHANGESET_SCHEMA_V1, ChangeSet, DocView, DocumentHeader,
    DocumentId, GroupPayload, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Patch,
    Payload, Precondition, Rect, TxId,
};
use fastform_core::{ApplyError, Document};

/// The `base-62` sibling alphabet.
pub const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// The actor that owns undo/redo sets.
pub fn local() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// The actor the fixtures use to drive ordinary change sets.
pub fn remote() -> ActorId {
    ActorId::new(2).expect("2 is a valid actor")
}

/// The remote counter the `Driver` ids stay below.
///
/// `apply` requires `id.counter() < actor.next_counter` (`design/46 §1.5`);
/// the driver issues dense ids from `2`, so the header reserves a wide range.
const REMOTE_NEXT_COUNTER: u64 = 1_000_000;

/// One header actor record with its next free counter.
pub fn actor_record_with(actor: ActorId, next_counter: u64) -> ActorRecord {
    ActorRecord {
        id: actor,
        name: None,
        color: None,
        next_counter,
    }
}

/// One header actor record at the smallest valid counter.
pub fn actor_record(actor: ActorId) -> ActorRecord {
    actor_record_with(actor, 2)
}

/// A header with both fixture actors.
pub fn header() -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([7; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![
            actor_record(local()),
            actor_record_with(remote(), REMOTE_NEXT_COUNTER),
        ],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

/// An empty document whose local actor owns undo/redo.
pub fn document() -> Document {
    Document::new(header(), local(), 1, 2).expect("fixture header is valid")
}

/// Parses a fixture key.
pub fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key is base-62")
}

/// Builds a distinct, parseable `base-62` key from `value`.
pub fn key_for(value: u64) -> String {
    let mut remaining = value;
    let mut text = String::new();
    for _ in 0..4 {
        let index = usize::try_from(remaining % 62).expect("modulo fits usize");
        text.push(char::from(ALPHABET[index]));
        remaining /= 62;
    }
    text
}

/// An identity transform.
pub fn identity() -> Mat2x3 {
    Mat2x3::IDENTITY
}

/// A group object with the given placement and geometry.
pub fn group_object(
    id: ObjId,
    parent: ObjId,
    pos: &str,
    transform: Mat2x3,
    bounds: Rect,
) -> ObjectRecord {
    ObjectRecord {
        id,
        parent,
        pos: key(pos),
        at: ObjStamp {
            lamport: 1,
            actor: id.actor(),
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

/// True when the two world-space AABBs overlap, borders included.
pub fn intersects(left: [f32; 4], right: Rect) -> bool {
    left[0] <= right.x + right.w
        && left[2] >= right.x
        && left[1] <= right.y + right.h
        && left[3] >= right.y
}

/// The world-space AABB of a parent-space rectangle under `matrix`.
pub fn rect_aabb(matrix: Mat2x3, rect: Rect) -> [f32; 4] {
    let corners = [
        fastform_api::Vec2::new(rect.x, rect.y),
        fastform_api::Vec2::new(rect.x + rect.w, rect.y),
        fastform_api::Vec2::new(rect.x, rect.y + rect.h),
        fastform_api::Vec2::new(rect.x + rect.w, rect.y + rect.h),
    ];
    let mut aabb = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for corner in corners {
        let point = matrix.transform_point(corner);
        aabb[0] = aabb[0].min(point.x);
        aabb[1] = aabb[1].min(point.y);
        aabb[2] = aabb[2].max(point.x);
        aabb[3] = aabb[3].max(point.y);
    }
    aabb
}

/// The world-space AABB of every live object, derived independently of the
/// R-tree: a parent-space rectangle is mapped by the composed matrix from
/// `ROOT`.
pub fn world_aabbs(doc: &Document) -> BTreeMap<ObjId, [f32; 4]> {
    let mut aabbs = BTreeMap::new();
    let mut stack: Vec<(ObjId, Mat2x3)> = vec![(ObjId::ROOT, Mat2x3::IDENTITY)];
    while let Some((parent, world)) = stack.pop() {
        for child in doc.children(parent) {
            let Some(record) = doc.object(*child) else {
                continue;
            };
            aabbs.insert(*child, rect_aabb(world, record.bounds));
            stack.push((*child, world.compose(record.transform)));
        }
    }
    aabbs
}

/// The linear-scan oracle for [`Document::query`]: live objects intersecting
/// `rect`, sorted by id.
pub fn query_oracle(doc: &Document, rect: Rect) -> Vec<ObjId> {
    let mut ids: Vec<ObjId> = world_aabbs(doc)
        .into_iter()
        .filter(|(_, aabb)| intersects(*aabb, rect))
        .map(|(id, _)| id)
        .collect();
    ids.sort_unstable();
    ids
}

/// The same linear-scan oracle over an already captured [`Canonical`] state,
/// so tests that compare the state can reuse it without reading the document
/// again.
pub fn query_oracle_in_canonical(state: &Canonical, rect: Rect) -> Vec<ObjId> {
    let objects: BTreeMap<ObjId, &ObjectRecord> = state
        .objects
        .iter()
        .map(|record| (record.id, record))
        .collect();
    let mut ids = Vec::new();
    let mut stack: Vec<(ObjId, Mat2x3)> = vec![(ObjId::ROOT, Mat2x3::IDENTITY)];
    while let Some((parent, world)) = stack.pop() {
        let Some(children) = state.children.get(&parent) else {
            continue;
        };
        for child in children {
            let Some(record) = objects.get(child) else {
                continue;
            };
            if intersects(rect_aabb(world, record.bounds), rect) {
                ids.push(*child);
            }
            stack.push((*child, world.compose(record.transform)));
        }
    }
    ids.sort_unstable();
    ids
}

/// The observable state used for comparisons: objects with the last-write
/// stamp normalized, sorted children and tombstone ids. `at` is a clock, not
/// content (`design/46 §1.8`); the tombstone test checks it explicitly.
#[derive(Clone, Debug, PartialEq)]
pub struct Canonical {
    /// Live objects in id order.
    pub objects: Vec<ObjectRecord>,
    /// The sorted child list of every parent, `ROOT` included.
    pub children: BTreeMap<ObjId, Vec<ObjId>>,
    /// Tombstone ids in id order.
    pub tombstones: Vec<ObjId>,
}

/// Captures the observable state of `doc`.
pub fn canonical(doc: &Document) -> Canonical {
    let (mut decoded, _) = doc.to_decoded();
    let stamp = ObjStamp {
        lamport: 0,
        actor: local(),
    };
    for record in &mut decoded.objects {
        record.at = stamp;
    }
    let mut children = BTreeMap::new();
    children.insert(ObjId::ROOT, doc.children(ObjId::ROOT).to_vec());
    for record in &decoded.objects {
        children.insert(record.id, doc.children(record.id).to_vec());
    }
    let mut tombstones: Vec<ObjId> = decoded.tombstones.iter().map(|stone| stone.id).collect();
    tombstones.sort_unstable();
    Canonical {
        objects: decoded.objects,
        children,
        tombstones,
    }
}

/// The lamport time the next local set must carry.
pub fn next_lamport(doc: &Document) -> u64 {
    doc.header()
        .frontier
        .iter()
        .map(|leaf| leaf.lamport)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

/// A deterministic driver of ordinary `User` change sets.
pub struct Driver {
    actor: ActorId,
    seq: u64,
    op: u64,
    counter: u64,
}

impl Driver {
    /// Creates a driver that issues ids for `actor` starting at `counter`.
    pub fn new(actor: ActorId, counter: u64) -> Self {
        Self {
            actor,
            seq: 1,
            op: 2,
            counter,
        }
    }

    /// The driver used by most tests.
    pub fn remote() -> Self {
        Self::new(remote(), 2)
    }

    /// Issues the next object id.
    pub fn id(&mut self) -> ObjId {
        let id = ObjId::new(self.actor, self.counter).expect("counter starts at 2");
        self.counter = self.counter.saturating_add(1);
        id
    }

    /// Builds the next change set for `doc` without applying it.
    pub fn change(&mut self, doc: &Document, ops: Vec<Op>) -> ChangeSet {
        self.change_with(doc, ops, None, Vec::new())
    }

    /// Builds the next change set with an explicit gesture and preconditions.
    pub fn change_with(
        &mut self,
        doc: &Document,
        ops: Vec<Op>,
        gesture: Option<TxId>,
        pre: Vec<Precondition>,
    ) -> ChangeSet {
        let set = ChangeSet {
            schema: CHANGESET_SCHEMA_V1,
            doc: doc.header().document_id,
            tx: TxId {
                actor: self.actor,
                seq: self.seq,
            },
            lamport: next_lamport(doc),
            base: Base {
                rev: doc.generation(),
                deps: doc.header().frontier.clone(),
            },
            start_op: self.op,
            origin: Origin::User,
            gesture,
            pre,
            ops,
            unknown: Vec::new(),
        };
        self.seq = self.seq.saturating_add(1);
        self.op = self
            .op
            .saturating_add(u64::try_from(set.ops.len()).expect("operation count fits"));
        set
    }

    /// Builds and applies the next change set.
    ///
    /// # Errors
    ///
    /// Returns whatever [`Document::apply`] returned.
    pub fn apply(&mut self, doc: &mut Document, ops: Vec<Op>) -> Result<ChangeSet, ApplyError> {
        let set = self.change(doc, ops);
        doc.apply(&set)?;
        Ok(set)
    }
}

/// The patch used to change one declared field.
pub fn patch(field: fastform_api::FieldPatch) -> Patch {
    Patch {
        fields: vec![field],
    }
}

/// Aborts the test process when a fast test that exercises the lazy index
/// runs longer than five seconds.
///
/// Nextest runs each test in its own process, so a test that loops forever in
/// the bounds index must not leave the whole suite hanging: the watchdog turns
/// non-termination into a fast failed process before cargo-mutants' timeout.
pub fn watchdog() {
    watchdog_for(std::time::Duration::from_secs(5));
}

/// Aborts the test process after `deadline`, for tests with a larger normal
/// running time under parallel mutation workers.
pub fn watchdog_for(deadline: std::time::Duration) {
    use std::sync::Once;
    static START: Once = Once::new();
    START.call_once(move || {
        std::thread::spawn(move || {
            std::thread::sleep(deadline);
            eprintln!("test watchdog: deadline exceeded, aborting");
            std::process::abort();
        });
    });
}

/// A `SplitMix64` generator: small, deterministic and dependency-free.
pub struct SplitMix64(u64);

impl SplitMix64 {
    /// Seeds the generator.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Returns the next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// Returns the next 32-bit value.
    pub fn next_u32(&mut self) -> u32 {
        u32::try_from(self.next_u64() >> 32).expect("the high half fits u32")
    }

    /// Returns a value below `bound`.
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next_u64() % bound
    }

    /// Returns a finite coordinate in `-2000.0..=2000.0`.
    pub fn coord(&mut self) -> f32 {
        let raw = i16::try_from(self.below(4001)).expect("below 4001 fits i16");
        f32::from(raw - 2000)
    }

    /// Returns a finite, non-negative size in `0.0..=500.0`.
    pub fn size(&mut self) -> f32 {
        f32::from(u16::try_from(self.below(501)).expect("below 501 fits u16"))
    }
}
