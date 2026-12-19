//! P2b: replica sidecar across a real process boundary (`design/48 §1.10`,
//! `design/49 §7`).
//!
//! The parent test is process one: it opens a fixture document with a
//! sidecar, edits it, saves the container and `replica.json`. It then
//! re-executes its own binary for process two, which reopens the saved
//! container with the sidecar, edits it and saves again. Both edit change
//! sets are inspected: `start_op` must strictly advance rather than restart.
//!
//! The harness drives `fastform-core` directly; only `fastform-ffi` may hold
//! `unsafe` (`design/42`), so the file I/O and counter persistence are the
//! same operations the FFI performs over the same core methods.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocumentHeader, DocumentId, GroupPayload, Mat2x3, ObjId,
    ObjStamp, ObjectRecord, OrderKey, Payload, Rect, decode_container, encode_container,
};
use fastform_core::{Document, Replica, Transform, TransformKind};
use tempfile::TempDir;

/// Environment switch that turns this test into process two.
const CHILD_ENV: &str = "FASTFORM_REPLICA_TWO_PROCESS_CHILD";
/// Environment variable carrying the temporary root.
const ROOT_ENV: &str = "FASTFORM_REPLICA_TWO_PROCESS_ROOT";

const DOCUMENT_ID: [u8; 16] = [0xAB; 16];

/// Actor 1.
fn actor() -> ActorId {
    ActorId::new(1).expect("1 is a valid actor")
}

/// An object id for actor 1.
fn id(counter: u64) -> ObjId {
    ObjId::new(actor(), counter).expect("valid object id")
}

/// Builds the initial one-object container.
fn initial_container() -> Vec<u8> {
    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new(DOCUMENT_ID),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: actor(),
            name: None,
            color: None,
            next_counter: 5,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    };
    let object = ObjectRecord {
        id: id(2),
        parent: ObjId::ROOT,
        pos: OrderKey::parse(b"A").expect("valid key"),
        at: ObjStamp {
            lamport: 0,
            actor: actor(),
        },
        transform: Mat2x3::IDENTITY,
        bounds: Rect::new(0.0, 0.0, 10.0, 20.0),
        payload: Payload::Group(GroupPayload {
            unknown: Vec::new(),
        }),
        ext: BTreeMap::new(),
        unknown: Vec::new(),
    };
    let decoded = DecodedDocument {
        header,
        objects: vec![object],
        tombstones: Vec::new(),
        resources: Vec::new(),
        unknown: Vec::new(),
    };
    encode_container(&decoded, &[]).expect("fixture container encodes")
}

/// Opens a container with an explicit replica sidecar.
fn open(bytes: &[u8], replica: Replica) -> Document {
    let container = decode_container(bytes).expect("container decodes");
    Document::create_ex(container.document, container.resources, Some(replica))
        .expect("document opens with sidecar")
}

/// Saves a document container.
fn save(document: &Document) -> Vec<u8> {
    let (decoded, resources) = document.to_decoded();
    encode_container(&decoded, &resources).expect("container encodes")
}

/// A translation of one object.
fn translate() -> Transform {
    Transform {
        kind: TransformKind::Translate,
        dx: 4.0,
        dy: 5.0,
        sx: 0.0,
        sy: 0.0,
        scale: 0.0,
        angle_rad: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
    }
}

/// Builds, applies and returns the `start_op` of one semantic edit.
fn edit_once(document: &mut Document) -> u64 {
    let change = document
        .edit_transform(&[id(2)], &translate())
        .expect("translate builds a change set");
    assert_eq!(change.doc, DocumentId::new(DOCUMENT_ID));
    assert_eq!(change.tx.actor, actor());
    let start_op = change.start_op;
    document.apply(&change).expect("edit applies");
    start_op
}

/// Writes the host-side `replica.json` sidecar.
fn write_replica(path: &Path, replica: Replica) {
    let text = format!(
        "{{\n  \"actor\": {},\n  \"next_seq\": {},\n  \"next_op\": {}\n}}\n",
        replica.actor.get(),
        replica.next_seq,
        replica.next_op
    );
    std::fs::write(path, text).expect("write replica.json");
}

/// Parses the host-side `replica.json` sidecar.
fn read_replica(path: &Path) -> Replica {
    let text = std::fs::read_to_string(path).expect("read replica.json");
    let value: serde_json::Value = serde_json::from_str(&text).expect("parse replica.json");
    Replica::from_sidecar(
        value["actor"].as_u64().expect("actor field"),
        value["next_seq"].as_u64().expect("next_seq field"),
        value["next_op"].as_u64().expect("next_op field"),
    )
    .expect("valid sidecar fields")
}

/// Paths handed from process one to process two.
fn paths(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    (
        root.join("doc.fastform"),
        root.join("replica.json"),
        root.join("child-result.txt"),
    )
}

/// Process two: reopen, verify the sidecar, edit, save and report `start_op`.
fn child_reopen_edit_save(root: &Path) {
    let (document_path, sidecar_path, result_path) = paths(root);
    let bytes = std::fs::read(&document_path).expect("read saved container");
    let sidecar = read_replica(&sidecar_path);
    assert_eq!(
        sidecar,
        Replica {
            actor: actor(),
            next_seq: 2,
            next_op: 3,
        }
    );
    let mut document = open(&bytes, sidecar);
    assert_eq!(document.replica(), sidecar);

    let start_op = edit_once(&mut document);
    assert_eq!(start_op, 3, "reopen must continue at the sidecar next_op");

    let after = document.replica();
    assert_eq!(
        after,
        Replica {
            actor: actor(),
            next_seq: 3,
            next_op: 4,
        }
    );
    std::fs::write(&document_path, save(&document)).expect("save second container");
    write_replica(&sidecar_path, after);
    std::fs::write(&result_path, format!("{start_op}\n")).expect("write child result");
}

#[test]
fn two_process_save_reopen_edit_does_not_reuse_start_op() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let root = std::env::var_os(ROOT_ENV).expect("child root");
        child_reopen_edit_save(Path::new(&root));
        return;
    }

    let root = TempDir::new().expect("tempdir");
    let (document_path, sidecar_path, result_path) = paths(root.path());

    // Process one: open the fixture with a fresh sidecar, edit and save.
    let initial = initial_container();
    let initial_sidecar = Replica {
        actor: actor(),
        next_seq: 1,
        next_op: 2,
    };
    let mut document = open(&initial, initial_sidecar);
    assert_eq!(document.replica(), initial_sidecar);
    let first_start_op = edit_once(&mut document);
    assert_eq!(first_start_op, 2);
    let saved_replica = document.replica();
    assert_eq!(
        saved_replica,
        Replica {
            actor: actor(),
            next_seq: 2,
            next_op: 3,
        }
    );
    let saved_container = save(&document);
    drop(document);
    std::fs::write(&document_path, &saved_container).expect("save first container");
    write_replica(&sidecar_path, saved_replica);

    // Process two: a separate process reopens, edits and saves.
    let executable = std::env::current_exe().expect("test binary");
    let output = Command::new(executable)
        .args([
            "--exact",
            "two_process_save_reopen_edit_does_not_reuse_start_op",
        ])
        .env(CHILD_ENV, "1")
        .env(ROOT_ENV, root.path())
        .output()
        .expect("spawn child process");
    assert!(
        output.status.success(),
        "child process failed: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("test result: ok"),
        "child ran the exact test: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    let child_start_op: u64 = std::fs::read_to_string(&result_path)
        .expect("read child result")
        .trim()
        .parse()
        .expect("child start_op");
    assert!(
        child_start_op > first_start_op,
        "start_op was reused across processes: {child_start_op} <= {first_start_op}"
    );
    assert_eq!(child_start_op, 3);
    assert_eq!(
        read_replica(&sidecar_path),
        Replica {
            actor: actor(),
            next_seq: 3,
            next_op: 4,
        }
    );
}
