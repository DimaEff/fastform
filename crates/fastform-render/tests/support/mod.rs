#![allow(
    dead_code,
    reason = "each integration test uses a different subset of these fixtures"
)]

//! Shared fixtures: a read-only document tree and a mesh per object.
//!
//! The document here is deliberately hand-built instead of using
//! `fastform-core`: `render` must not depend on the core, and a fixture keeps
//! the tree shape under the test's control.

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, DocView, DocumentHeader, DocumentId, GroupPayload, Mat2x3, ObjId, ObjectRecord,
    OrderKey, Payload, Rect, ResourceError, ResourceId, ResourceView, Vertex,
};
use fastform_render::{Mesh, MeshSource};

/// The parent object of the nested fixture.
pub(crate) const PARENT: u64 = 2;
/// The first child of [`PARENT`].
pub(crate) const CHILD_A: u64 = 3;
/// The second child of [`PARENT`].
pub(crate) const CHILD_B: u64 = 4;

/// Builds an object id from a per-actor counter.
///
/// # Panics
///
/// Panics when `counter` is a sentinel (`0` or `1`).
#[must_use]
pub(crate) fn oid(counter: u64) -> ObjId {
    let actor = ActorId::new(1).expect("actor 1 is valid");
    ObjId::new(actor, counter).expect("fixture counters start at 2")
}

/// A vertex with the given position and predictable remaining fields.
#[must_use]
pub(crate) fn vertex(x: f32, y: f32) -> Vertex {
    Vertex {
        pos: [x, y],
        width: 2.0,
        uv: [0.0, 1.0],
        color: 0x1122_3344,
    }
}

/// Maps a counter to a distinct, exactly representable x coordinate.
#[must_use]
pub(crate) fn x_of(counter: u64) -> f32 {
    f32::from(u16::try_from(counter * 10).expect("fixture counters fit u16"))
}

/// A quad at `x`: four vertices and two triangles (six indices).
#[must_use]
pub(crate) fn quad_at(x: f32) -> Mesh {
    Mesh {
        vertices: vec![
            vertex(x, 0.0),
            vertex(x + 1.0, 0.0),
            vertex(x, 1.0),
            vertex(x + 1.0, 1.0),
        ],
        indices: vec![0, 1, 2, 2, 1, 3],
        bounds: Rect::new(x, 0.0, 1.0, 1.0),
    }
}

/// A document whose objects are groups; z-order comes from the slice order.
#[derive(Debug)]
pub(crate) struct TestDoc {
    header: DocumentHeader,
    objects: BTreeMap<ObjId, ObjectRecord>,
    children: BTreeMap<ObjId, Vec<ObjId>>,
}

impl TestDoc {
    /// Builds a tree from `(id, parent, pos)` rows.
    ///
    /// The row order is the sibling order, so a caller can put a high id
    /// before a low one and prove that traversal follows `children`, not
    /// `ObjId`.
    #[must_use]
    pub(crate) fn new(rows: &[(ObjId, ObjId, &str)]) -> Self {
        let mut children: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        children.insert(ObjId::ROOT, Vec::new());
        let mut objects = BTreeMap::new();
        for &(id, parent, pos) in rows {
            objects.insert(id, record(id, parent, pos));
            children.entry(parent).or_default().push(id);
            children.entry(id).or_default();
        }
        Self {
            header: DocumentHeader {
                format_version: 1,
                data_schema: 1,
                document_id: DocumentId::new([0; 16]),
                generation: 1,
                lamport: 1,
                frontier: Vec::new(),
                actors: Vec::new(),
                produced_by: Vec::new(),
                requires: Vec::new(),
                unknown: Vec::new(),
            },
            objects,
            children,
        }
    }

    /// ROOT → parent → (`child_a`, `child_b`).
    #[must_use]
    pub(crate) fn nested() -> Self {
        Self::new(&[
            (oid(PARENT), ObjId::ROOT, "V"),
            (oid(CHILD_A), oid(PARENT), "A"),
            (oid(CHILD_B), oid(PARENT), "B"),
        ])
    }

    /// Three top-level objects whose sibling order is the reverse of `ObjId`.
    #[must_use]
    pub(crate) fn reversed_siblings() -> Self {
        Self::new(&[
            (oid(CHILD_B), ObjId::ROOT, "A"),
            (oid(PARENT), ObjId::ROOT, "B"),
            (oid(CHILD_A), ObjId::ROOT, "C"),
        ])
    }

    /// Every live object id, sorted as `core::query` returns it.
    #[must_use]
    pub(crate) fn visible(&self) -> Vec<ObjId> {
        self.objects.keys().copied().collect()
    }
}

impl DocView for TestDoc {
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
        self.children.get(&parent).map_or(&[], Vec::as_slice)
    }

    fn parent(&self, id: ObjId) -> Option<ObjId> {
        self.objects.get(&id).map(|record| record.parent)
    }

    fn generation(&self) -> u64 {
        self.header.generation
    }

    fn resources(&self) -> &dyn ResourceView {
        &EMPTY_RESOURCES
    }
}

fn record(id: ObjId, parent: ObjId, pos: &str) -> ObjectRecord {
    ObjectRecord {
        id,
        parent,
        pos: OrderKey::parse(pos.as_bytes()).expect("fixture order keys are valid"),
        at: fastform_api::ObjStamp {
            lamport: 1,
            actor: ActorId::new(1).expect("actor 1 is valid"),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect::new(0.0, 0.0, 1.0, 1.0),
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// A document with no resources.
#[derive(Debug)]
struct EmptyResources;

static EMPTY_RESOURCES: EmptyResources = EmptyResources;

impl ResourceView for EmptyResources {
    fn len(&self, _id: ResourceId) -> Option<u64> {
        None
    }

    fn read(&self, _id: ResourceId, _offset: u64, _dst: &mut [u8]) -> Result<usize, ResourceError> {
        Err(ResourceError::Missing)
    }
}

/// One quad per object; its x coordinate is derived from the object counter.
#[derive(Debug)]
pub(crate) struct TestMeshes {
    meshes: BTreeMap<ObjId, Mesh>,
}

impl TestMeshes {
    /// Builds a quad for every given id.
    #[must_use]
    pub(crate) fn for_ids(ids: &[ObjId]) -> Self {
        let meshes = ids
            .iter()
            .map(|&id| (id, quad_at(x_of(id.counter()))))
            .collect();
        Self { meshes }
    }

    /// Builds a quad for every object in `doc`.
    #[must_use]
    pub(crate) fn for_doc(doc: &TestDoc) -> Self {
        Self::for_ids(&doc.visible())
    }
}

impl MeshSource for TestMeshes {
    fn mesh(&self, id: ObjId) -> Option<&Mesh> {
        self.meshes.get(&id)
    }
}

/// The bit pattern of every vertex field, in `Vertex` order.
#[must_use]
pub(crate) fn vertex_words(vertices: &[Vertex]) -> Vec<u32> {
    vertices
        .iter()
        .flat_map(|vertex| {
            [
                vertex.pos[0].to_bits(),
                vertex.pos[1].to_bits(),
                vertex.width.to_bits(),
                vertex.uv[0].to_bits(),
                vertex.uv[1].to_bits(),
                vertex.color,
            ]
        })
        .collect()
}
