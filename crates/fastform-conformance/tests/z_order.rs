//! D3: object and batch order come from `OrderKey`, never from insertion or
//! `ObjId` order (`design/46 §1.2`, §2.3–2.4).
//!
//! The same three objects are added in different orders. The document must
//! keep its children sorted by `(pos, actor, counter)`, and a frame built from
//! either document must be byte-identical.

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, Base, CHANGESET_SCHEMA_V1, ChangeSet, DocView, DocumentHeader,
    DocumentId, GroupPayload, Mat2x3, ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Origin, Payload,
    Rect, TxId, Vertex,
};
use fastform_core::Document;
use fastform_render::{
    FRAME_BATCHES, FRAME_INDICES, FRAME_VERTICES, Frame, Mesh, MeshSource, build,
};

/// The actor that owns undo/redo sets.
fn local() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// The actor that applies the fixture change sets.
fn writer() -> ActorId {
    ActorId::new(2).expect("2 is a valid actor")
}

/// A header with both actors and room for the fixture object counters.
fn header() -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([9; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![
            ActorRecord {
                id: local(),
                name: None,
                color: None,
                next_counter: 2,
            },
            ActorRecord {
                id: writer(),
                name: None,
                color: None,
                next_counter: 16,
            },
        ],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

/// One fixture object: `pos` order and `ObjId` counter deliberately disagree.
struct Row {
    id: ObjId,
    pos: &'static str,
    x: f32,
}

/// The three objects, ordered by `pos` as `A`, `B`, `C`.
fn rows() -> [Row; 3] {
    [
        Row {
            id: ObjId::new(writer(), 4).expect("fixture counter starts at 2"),
            pos: "A",
            x: 10.0,
        },
        Row {
            id: ObjId::new(writer(), 2).expect("fixture counter starts at 2"),
            pos: "B",
            x: 20.0,
        },
        Row {
            id: ObjId::new(writer(), 3).expect("fixture counter starts at 2"),
            pos: "C",
            x: 30.0,
        },
    ]
}

/// Builds the document, adding the rows in `insertion` order.
fn document(insertion: &[usize]) -> Document {
    let mut document = Document::new(header(), local(), 1, 2).expect("fixture header is valid");
    for (seq, &index) in (1_u64..).zip(insertion.iter()) {
        let row = &rows()[index];
        let set = ChangeSet {
            schema: CHANGESET_SCHEMA_V1,
            doc: document.header().document_id,
            tx: TxId {
                actor: writer(),
                seq,
            },
            lamport: document.header().lamport + 1,
            base: Base {
                rev: document.generation(),
                deps: document.header().frontier.clone(),
            },
            start_op: seq + 1,
            origin: Origin::User,
            gesture: None,
            pre: Vec::new(),
            ops: vec![Op::Add {
                object: record(row),
            }],
            unknown: Vec::new(),
        };
        document.apply(&set).expect("the add applies");
    }
    document
}

/// A group object placed at `pos`.
fn record(row: &Row) -> ObjectRecord {
    ObjectRecord {
        id: row.id,
        parent: ObjId::ROOT,
        pos: OrderKey::parse(row.pos.as_bytes()).expect("fixture keys are base-62"),
        at: ObjStamp {
            lamport: 1,
            actor: writer(),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect::new(row.x, 0.0, 1.0, 1.0),
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// A quad per object, positioned by its row.
struct Meshes(BTreeMap<ObjId, Mesh>);

impl Meshes {
    fn new() -> Self {
        let mut meshes = BTreeMap::new();
        for row in rows() {
            meshes.insert(row.id, quad_at(row.x));
        }
        Self(meshes)
    }
}

impl MeshSource for Meshes {
    fn mesh(&self, id: ObjId) -> Option<&Mesh> {
        self.0.get(&id)
    }
}

/// A quad at `x`: four vertices and two triangles.
fn quad_at(x: f32) -> Mesh {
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

/// A vertex with predictable remaining fields.
fn vertex(x: f32, y: f32) -> Vertex {
    Vertex {
        pos: [x, y],
        width: 1.0,
        uv: [0.0, 1.0],
        color: 0x1122_3344,
    }
}

/// Builds the frame from the document's own query result.
fn frame(document: &mut Document) -> Frame {
    let visible = document.query(Rect::new(-100.0, -100.0, 1_000.0, 1_000.0));
    let meshes = Meshes::new();
    let mut frame = Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, FRAME_BATCHES);
    build(&mut frame, document, &meshes, &visible).expect("the fixture frame fits");
    frame
}

#[test]
fn insertion_order_does_not_change_children_or_the_frame() {
    let mut forward = document(&[0, 1, 2]);
    let mut shuffled = document(&[2, 0, 1]);

    let expected = rows().map(|row| row.id);
    assert_eq!(forward.children(ObjId::ROOT), expected);
    assert_eq!(shuffled.children(ObjId::ROOT), expected);

    let first = frame(&mut forward);
    let second = frame(&mut shuffled);
    assert_eq!(first, second);
}

#[test]
fn frame_order_follows_pos_not_obj_id_or_insertion() {
    let mut document = document(&[2, 0, 1]);

    // `query` is sorted by `ObjId`; the frame must ignore that order.
    let visible = document.query(Rect::new(-100.0, -100.0, 1_000.0, 1_000.0));
    let mut sorted = visible.clone();
    sorted.sort();
    assert_eq!(visible, sorted);
    assert_eq!(visible[0], rows()[1].id, "`B` has the lowest `ObjId`");

    let frame = frame(&mut document);
    assert_eq!(frame.vertices[0].pos[0].to_bits(), 10.0_f32.to_bits());
    assert_eq!(frame.vertices[4].pos[0].to_bits(), 20.0_f32.to_bits());
    assert_eq!(frame.vertices[8].pos[0].to_bits(), 30.0_f32.to_bits());

    // Equal pipelines merge into one batch whose `z` is the first tree index.
    assert_eq!(frame.batches.len(), 1);
    assert_eq!(frame.batches[0].z, 0);
    assert_eq!(frame.batches[0].index_count, 18);
}
