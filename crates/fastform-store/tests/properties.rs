//! Roundtrip properties of the identifiers, `Hash` and the canonical tree
//! (`design/47 §1.5`, §3.2).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fastform_store::{GenerationId, Hash, ProfileName, SafeRelPath, tree_hash};
use proptest::prelude::*;

proptest! {
    #[test]
    fn hash_roundtrips_through_display_and_from_str(bytes in prop::array::uniform32(any::<u8>())) {
        let hash = Hash::from_bytes(bytes);
        let parsed: Hash = hash.to_string().parse().expect("display output must parse");
        prop_assert_eq!(parsed, hash);
    }

    #[test]
    fn generation_id_roundtrips(value in 1u32..=999_999) {
        let id = GenerationId::new(value).expect("property range is valid");
        let parsed: GenerationId = id.to_string().parse().expect("display output must parse");
        prop_assert_eq!(parsed, id);
    }

    #[test]
    fn hash_accepts_only_sixty_four_lowercase_hex_digits(text in "[ -~]{0,80}") {
        let candidate = format!("blake3:{text}");
        let valid = text.len() == 64
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        prop_assert_eq!(candidate.parse::<Hash>().is_ok(), valid, "{}", candidate);
    }

    #[test]
    fn profile_name_roundtrips(name in "[a-z0-9][a-z0-9-]{0,31}") {
        let profile = ProfileName::new(&name).expect("strategy emits the grammar");
        prop_assert_eq!(profile.as_str(), name);
    }

    #[test]
    fn tree_hash_is_independent_of_creation_order_and_mtime(
        files in prop::collection::btree_map(
            "[a-z0-9]{1,8}",
            prop::collection::vec(any::<u8>(), 0..64),
            0..8,
        )
    ) {
        let a = tempfile::tempdir().expect("tree a");
        let b = tempfile::tempdir().expect("tree b");
        for (name, bytes) in &files {
            fs::write(a.path().join(name), bytes).expect("file a");
        }
        for (name, bytes) in files.iter().rev() {
            fs::write(b.path().join(name), bytes).expect("file b");
        }
        set_mtime(b.path(), &files.keys().cloned().collect::<Vec<_>>());
        prop_assert_eq!(
            tree_hash(a.path(), None).expect("hash a"),
            tree_hash(b.path(), None).expect("hash b")
        );
    }

    #[test]
    fn tree_hash_ignores_only_the_excluded_signature_bytes(
        files in prop::collection::btree_map(
            "[a-z0-9]{1,8}",
            prop::collection::vec(any::<u8>(), 0..64),
            0..8,
        ),
        signature in prop::collection::vec(any::<u8>(), 0..64),
        replacement in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let root = tempfile::tempdir().expect("tree");
        for (name, bytes) in &files {
            fs::write(root.path().join(name), bytes).expect("file");
        }
        fs::write(root.path().join("plugin.minisig"), &signature).expect("signature");
        let exclude = SafeRelPath::parse("plugin.minisig").expect("signature path");
        let before = tree_hash(root.path(), Some(&exclude)).expect("hash");
        fs::write(root.path().join("plugin.minisig"), &replacement).expect("replace");
        prop_assert_eq!(
            tree_hash(root.path(), Some(&exclude)).expect("hash"),
            before
        );
    }
}

fn set_mtime(root: &Path, names: &[String]) {
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(42);
    for name in names {
        let path: PathBuf = root.join(name);
        let file = fs::File::open(&path).expect("open for times");
        file.set_times(
            fs::FileTimes::new()
                .set_accessed(modified)
                .set_modified(modified),
        )
        .expect("set times");
        #[cfg(unix)]
        {
            // Unprivileged runs cannot change the owner; the hash must not
            // read uid/gid either way.
            let _ = std::os::unix::fs::chown(&path, Some(42), Some(43));
        }
    }
}
