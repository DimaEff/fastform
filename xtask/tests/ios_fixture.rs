//! Task 22 deterministic 10k-stroke fixture gate (`plan/59` Task 22,
//! `design/48 §7.3`): `xtask ios fixture --strokes 10000 --seed 7 --out`.

use std::collections::BTreeSet;

use assert_cmd::Command;
use fastform_api::{DocumentId, Payload, decode_container};
use predicates::str::contains;

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Runs `xtask ios fixture` with explicit arguments.
fn run_fixture(out: &std::path::Path, strokes: &str, seed: &str) -> assert_cmd::assert::Assert {
    xtask()
        .args([
            "ios",
            "fixture",
            "--strokes",
            strokes,
            "--seed",
            seed,
            "--out",
        ])
        .arg(out)
        .assert()
}

#[test]
fn ios_fixture_10000_strokes_is_deterministic() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let first_path = directory.path().join("first.fastform");
    let second_path = directory.path().join("second.fastform");

    run_fixture(&first_path, "10000", "7")
        .success()
        .stdout(contains("10000"));
    run_fixture(&second_path, "10000", "7").success();

    let first = std::fs::read(&first_path).expect("first fixture is written");
    let second = std::fs::read(&second_path).expect("second fixture is written");
    assert!(!first.is_empty(), "the 10k fixture is not empty");
    assert_eq!(
        first, second,
        "seed 7 must produce byte-identical 10k-stroke fixture bytes"
    );

    // The bytes are a real `.fastform` container, not an opaque blob.
    let container = decode_container(&first).expect("fixture decodes as a container");
    assert_eq!(container.document.objects.len(), 10_000);
    assert_eq!(
        container.document.header.document_id,
        DocumentId::new([7; 16])
    );
    assert_eq!(container.resources.len(), 0);

    let mut ids = BTreeSet::new();
    let mut positions = BTreeSet::new();
    for object in &container.document.objects {
        assert!(ids.insert(object.id), "object ids are unique");
        assert!(
            positions.insert(object.pos.clone()),
            "object order keys are unique"
        );
        assert!(
            matches!(object.payload, Payload::Stroke(_)),
            "every fixture object is a stroke"
        );
        assert!(object.bounds.w > 0.0 && object.bounds.h > 0.0);
        assert!(object.bounds.x.is_finite() && object.bounds.y.is_finite());
    }
    assert_eq!(ids.len(), 10_000);
    assert_eq!(positions.len(), 10_000);

    // The supported 1k fixture is deterministic too.
    let first_k = xtask::ios::generate_fixture(1_000, 7).expect("1k fixture generates");
    let second_k = xtask::ios::generate_fixture(1_000, 7).expect("1k fixture regenerates");
    assert_eq!(first_k, second_k);
    assert_eq!(
        decode_container(&first_k)
            .expect("1k fixture decodes")
            .document
            .objects
            .len(),
        1_000
    );
    assert_eq!(xtask::ios::FIXTURE_SEED, 7);
    assert_eq!(xtask::ios::FIXTURE_SIZES, [1_000, 10_000]);
}

#[test]
fn ios_fixture_rejects_unknown_seed_or_size() {
    let directory = tempfile::tempdir().expect("temporary directory");
    for (strokes, seed) in [("5000", "7"), ("10000", "8"), ("0", "7"), ("10000", "0")] {
        let out = directory
            .path()
            .join(format!("rejected-{strokes}-{seed}.fastform"));
        run_fixture(&out, strokes, seed)
            .failure()
            .stderr(contains("unsupported fixture"));
        assert!(
            !out.exists(),
            "a rejected fixture must not write {strokes}/{seed}"
        );
    }

    assert!(xtask::ios::generate_fixture(5_000, 7).is_err());
    assert!(xtask::ios::generate_fixture(10_000, 8).is_err());
    assert!(xtask::ios::generate_fixture(1_000, 7).is_ok());
    assert!(xtask::ios::generate_fixture(10_000, 7).is_ok());
}
