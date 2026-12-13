//! `Hash` parsing and the raw BLAKE3 helpers (`design/47 §1.5`, `§3.1`).

use fastform_store::{Hash, artifact_hash, bytes_hash};

#[test]
fn hash_parses_exactly_blake3_lowercase_hex() {
    let text = format!("blake3:{}", "ab".repeat(32));
    let hash: Hash = text.parse().unwrap();
    assert_eq!(hash.to_string(), text);
    for bad in [
        "blake3:",
        "BLAKE3:abcd",
        "blake3:ABCD",
        "blake3:abc",
        "blake3:zz",
    ] {
        assert!(bad.parse::<Hash>().is_err(), "{bad}");
    }
}

#[test]
fn artifact_hash_is_raw_blake3_and_bytes_hash_matches_it() {
    assert_eq!(artifact_hash(b"x"), bytes_hash(b"x"));
    assert_eq!(
        artifact_hash(b"x").as_bytes(),
        blake3::hash(b"x").as_bytes()
    );
}
