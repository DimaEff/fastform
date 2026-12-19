#![allow(clippy::float_cmp, reason = "fixture bounds are exact small integers")]

//! Contract tests for the T0 eraser (`design/41 §6.2`, `design/48 §4.3`):
//! hit-testing is pure and never mints an [`ObjId`], and planning is an
//! object-level `EraseOp::Delete` for the hit objects only.

use std::collections::BTreeMap;

use fastform_api::{
    ActorId, ActorRecord, DocView, DocumentHeader, DocumentId, EraseMode, EraseOp, Eraser,
    EraserId, GroupPayload, Hit, Mat2x3, ObjId, ObjStamp, ObjectRecord, OrderKey, Payload, Probe,
    Rect, ResourceError, ResourceId, ResourceView, Sample,
};
use fastform_plugin_brush_eraser::Eraser as EraserTool;

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// An object id for actor 1.
fn id(counter: u64) -> ObjId {
    ObjId::new(actor(), counter).expect("valid object id")
}

/// A fixture order key.
fn key(text: &str) -> OrderKey {
    OrderKey::parse(text.as_bytes()).expect("fixture key")
}

/// A group record at `pos` with the supplied bounds.
fn record(counter: u64, pos: &str, bounds: Rect) -> ObjectRecord {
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
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    }
}

/// A read-only document view backed by in-memory records.
struct TestDoc {
    /// The header.
    header: DocumentHeader,
    /// Live objects by id.
    objects: BTreeMap<ObjId, ObjectRecord>,
    /// Sorted child lists.
    children: BTreeMap<ObjId, Vec<ObjId>>,
}

impl TestDoc {
    /// Builds a document with `root` children.
    fn new(records: Vec<ObjectRecord>) -> Self {
        let mut objects = BTreeMap::new();
        let mut children = BTreeMap::new();
        children.insert(ObjId::ROOT, Vec::new());
        for record in records {
            children.entry(record.parent).or_default().push(record.id);
            objects.insert(record.id, record);
        }
        Self {
            header: DocumentHeader {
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
                    next_counter: 10,
                }],
                produced_by: Vec::new(),
                requires: Vec::new(),
                unknown: Vec::new(),
            },
            objects,
            children,
        }
    }
}

/// A document with no resources.
struct NoResources;

impl ResourceView for NoResources {
    fn len(&self, _id: ResourceId) -> Option<u64> {
        None
    }

    fn read(&self, _id: ResourceId, _offset: u64, _dst: &mut [u8]) -> Result<usize, ResourceError> {
        Err(ResourceError::Missing)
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
        self.children
            .get(&parent)
            .map_or(&[], |children| children.as_slice())
    }

    fn parent(&self, id: ObjId) -> Option<ObjId> {
        self.objects.get(&id).map(|record| record.parent)
    }

    fn generation(&self) -> u64 {
        self.header.generation
    }

    fn resources(&self) -> &dyn ResourceView {
        &NoResources
    }
}

/// Two separated objects: `(1, 2)` at `[0,0,10,10]` and `(1, 3)` at
/// `[100,0,10,10]`.
fn two_object_doc() -> TestDoc {
    TestDoc::new(vec![
        record(2, "A", Rect::new(0.0, 0.0, 10.0, 10.0)),
        record(3, "B", Rect::new(100.0, 0.0, 10.0, 10.0)),
    ])
}

/// A probe at `(x, y)` with the supplied radius.
fn probe(x: f32, y: f32, radius: f32) -> Probe {
    let mut points = [Sample::new(0.0, 0.0, 0.0, 0.0, 0.0, 0); 8];
    points[0] = Sample::new(x, y, 1.0, 0.0, 0.0, 1_000);
    Probe {
        points,
        count: 1,
        radius,
        _pad: 0,
    }
}

#[test]
fn eraser_hit_test_is_pure_and_does_not_create_ids() {
    let eraser = EraserTool;
    assert_eq!(eraser.id(), EraserId("com.fastform.eraser"));
    let doc = two_object_doc();
    let before: Vec<ObjId> = doc.objects.keys().copied().collect();

    let first = eraser.hit_test(&doc, probe(5.0, 5.0, 0.0));
    let second = eraser.hit_test(&doc, probe(5.0, 5.0, 0.0));
    assert_eq!(first, second, "hit-test must be pure and deterministic");
    assert_eq!(first, vec![Hit { id: id(2) }]);
    assert!(
        first.iter().all(|hit| doc.objects.contains_key(&hit.id)),
        "hit ids must be existing document ids, never minted"
    );
    assert_eq!(
        doc.objects.keys().copied().collect::<Vec<_>>(),
        before,
        "hit-test must not mutate the document view"
    );

    let far = eraser.hit_test(&doc, probe(50.0, 50.0, 2.0));
    assert!(far.is_empty(), "no object lies near the far probe");

    // One probe batch can span several points.
    let mut points = [Sample::new(0.0, 0.0, 0.0, 0.0, 0.0, 0); 8];
    points[0] = Sample::new(5.0, 5.0, 1.0, 0.0, 0.0, 1_000);
    points[1] = Sample::new(105.0, 5.0, 1.0, 0.0, 0.0, 2_000);
    let both = eraser.hit_test(
        &doc,
        Probe {
            points,
            count: 2,
            radius: 0.0,
            _pad: 0,
        },
    );
    let mut ids: Vec<ObjId> = both.iter().map(|hit| hit.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![id(2), id(3)]);
}

#[test]
fn eraser_plan_is_object_level_delete() {
    let eraser = EraserTool;
    let hits = [Hit { id: id(2) }, Hit { id: id(3) }, Hit { id: id(2) }];

    let plan = eraser.plan(&hits, EraseMode::Object);
    assert_eq!(
        plan.ops,
        vec![EraseOp::Delete {
            ids: vec![id(2), id(3)],
        }],
        "M4 object erase yields one Delete over the hit objects only"
    );
    assert!(plan.confidence >= 0.5, "object erase needs no confirmation");

    let forbidden = eraser.plan(&hits, EraseMode::Split);
    assert!(
        forbidden.ops.is_empty(),
        "M4 does not split strokes; Split is M5"
    );
    let masked = eraser.plan(&hits, EraseMode::Mask { strength: 0.5 });
    assert!(masked.ops.is_empty(), "M4 does not raster-mask; Mask is M5");
    let empty = eraser.plan(&[], EraseMode::Object);
    assert!(empty.ops.is_empty(), "no hits delete nothing");
}
