//! Roundtrip properties of the identifiers, `Hash` and the canonical tree
//! (`design/47 §1.5`, §3.2).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fastform_api::{PluginId, PrefixVersion};
use fastform_store::{
    GenerationId, GenerationIdentity, GenerationPlugin, Hash, ProfileName, QuarantineEntry,
    QuarantineReason, SafeRelPath, SourceClass, quarantine_hash, target_set_hash, tree_hash,
};
use proptest::prelude::*;

fn plugin(id: &str, enabled: bool) -> GenerationPlugin {
    GenerationPlugin {
        id: PluginId::new(id).expect("plugin id"),
        version: PrefixVersion::new(1, 0, 0),
        source: SourceClass::File,
        tier_label: String::from("local"),
        required: true,
        enabled,
        api_level: 1,
        artifact_hash: Hash::from_bytes([1; 32]),
        tree_hash: Hash::from_bytes([2; 32]),
        interfaces: Vec::new(),
        capabilities: Vec::new(),
        dependencies: Vec::new(),
        optional_dependencies: Vec::new(),
        settings_hash: Hash::from_bytes([3; 32]),
    }
}

fn quarantine(id: &str) -> QuarantineEntry {
    QuarantineEntry {
        id: PluginId::new(id).expect("plugin id"),
        version: PrefixVersion::new(1, 0, 0),
        reason: QuarantineReason::ActivationFailed,
        first_seen_at_unix: 0,
        failures: 0,
    }
}

fn identity(plugins: &[GenerationPlugin], entries: &[QuarantineEntry]) -> GenerationIdentity {
    GenerationIdentity {
        config_hash: Hash::from_bytes([4; 32]),
        lock_hash: Hash::from_bytes([5; 32]),
        target_set_hash: target_set_hash(plugins),
        quarantine_hash: quarantine_hash(entries),
    }
}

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
    fn target_set_hash_is_order_independent(reverse in any::<bool>()) {
        let mut plugins = vec![plugin("com.example.a", true), plugin("com.example.b", false)];
        if reverse {
            plugins.reverse();
        }
        let canonical = [plugin("com.example.a", true), plugin("com.example.b", false)];
        prop_assert_eq!(target_set_hash(&plugins), target_set_hash(&canonical));
    }

    #[test]
    fn target_set_hash_includes_enabled(enabled in any::<bool>()) {
        let on = plugin("com.example.a", enabled);
        let off = plugin("com.example.a", !enabled);
        prop_assert_ne!(target_set_hash(&[on]), target_set_hash(&[off]));
    }

    #[test]
    fn quarantine_hash_is_order_independent(reverse in any::<bool>()) {
        let mut entries = vec![quarantine("com.example.a"), quarantine("com.example.b")];
        if reverse {
            entries.reverse();
        }
        let canonical = [quarantine("com.example.a"), quarantine("com.example.b")];
        prop_assert_eq!(quarantine_hash(&entries), quarantine_hash(&canonical));
    }

    #[test]
    fn identity_changes_when_quarantine_gains_an_entry(extra in "[a-z0-9]{1,16}") {
        let plugins = [plugin("com.example.a", true)];
        let base = [quarantine("com.example.base")];
        let mut extended = base.to_vec();
        extended.push(quarantine(&format!("com.example.extra.{extra}")));
        prop_assert_ne!(
            identity(&plugins, &base),
            identity(&plugins, &extended)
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
