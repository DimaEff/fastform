//! `SafeRelPath` and the canonical tree walk (`design/47 §3.2`, §9.3).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fastform_store::{SafeRelPath, StoreError, tree_hash};
use tempfile::TempDir;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate lives under crates/")
        .to_path_buf()
}

fn read_tsv() -> Vec<(String, bool, String)> {
    let path = workspace_root().join("contracts/fixtures/store/safe_rel_path.tsv");
    let text = fs::read_to_string(&path).expect("shared fixture must be committed");
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.splitn(3, '\t');
        let input = unescape(fields.next().expect("input column"));
        let accept = fields.next().expect("accept column") == "1";
        let normalized = unescape(fields.next().expect("normalized column"));
        rows.push((input, accept, normalized));
    }
    assert!(!rows.is_empty(), "fixture has no vectors");
    rows
}

/// Decodes the documented TSV escapes: `\\`, `\0`, `\t`, `\n`, `\r`.
fn unescape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('0') => out.push('\0'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') | None => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

#[test]
fn safe_rel_path_vectors() {
    for (input, accept, normalized) in read_tsv() {
        let got = SafeRelPath::parse(&input);
        assert_eq!(got.is_ok(), accept, "input {input:?}");
        if let Ok(path) = got {
            assert_eq!(path.as_str(), normalized, "input {input:?}");
        }
    }
}

#[test]
fn manifest_path_escape_is_rejected() {
    for bad in [
        "../x",
        "/abs",
        "a/../../b",
        "a//b",
        "a\\b",
        "a\0b",
        "",
        ".",
        "..",
    ] {
        assert!(SafeRelPath::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn safe_rel_path_never_normalizes_unicode() {
    let nfc = SafeRelPath::parse("\u{e9}.txt").expect("NFC path");
    let nfd = SafeRelPath::parse("e\u{301}.txt").expect("NFD path");
    assert_eq!(nfc.as_str(), "\u{e9}.txt");
    assert_eq!(nfd.as_str(), "e\u{301}.txt");
    assert_ne!(nfc.as_str(), nfd.as_str());
}

#[test]
fn safe_rel_path_length_limits_are_bytes() {
    let component_255 = "c".repeat(255);
    let component_256 = "c".repeat(256);
    assert!(SafeRelPath::parse(&component_255).is_ok());
    assert!(matches!(
        SafeRelPath::parse(&component_256),
        Err(StoreError::LimitExceeded { .. })
    ));

    let path_4096 = vec![component_255; 15]
        .into_iter()
        .chain(["d".repeat(254), String::from("e")])
        .collect::<Vec<_>>()
        .join("/");
    assert_eq!(path_4096.len(), 4096);
    assert!(SafeRelPath::parse(&path_4096).is_ok());

    let path_4097 = format!("{path_4096}f");
    assert_eq!(path_4097.len(), 4097);
    assert!(matches!(
        SafeRelPath::parse(&path_4097),
        Err(StoreError::LimitExceeded { .. })
    ));
}

fn fixture_tree() -> TempDir {
    let root = tempfile::tempdir().expect("temp dir");
    fs::create_dir(root.path().join("assets")).expect("assets dir");
    fs::write(
        root.path().join("plugin.toml"),
        b"id = \"com.example.plugin\"\n",
    )
    .expect("plugin.toml");
    fs::write(root.path().join("assets/asset.bin"), b"asset-bytes").expect("asset");
    fs::write(root.path().join("run"), b"#!/bin/sh\n").expect("run");
    set_mode(&root.path().join("run"), 0o755);
    root
}

fn fixture_tree_with_signature() -> TempDir {
    let root = fixture_tree();
    fs::write(root.path().join("plugin.minisig"), b"first signature").expect("signature");
    root
}

fn fixture_tree_with_creation_order(order: &[&str]) -> TempDir {
    let root = tempfile::tempdir().expect("temp dir");
    fs::create_dir(root.path().join("nested")).expect("nested dir");
    for name in order {
        fs::write(root.path().join(name), name.as_bytes()).expect("file");
    }
    root
}

#[test]
fn tree_hash_is_independent_of_walk_order_mtime_and_uid() {
    let a = fixture_tree_with_creation_order(&["z", "a", "m"]);
    let b = fixture_tree_with_creation_order(&["m", "z", "a"]);
    set_mtime_and_uid(b.path(), 42, 1000);
    assert_eq!(
        tree_hash(a.path(), None).expect("hash a"),
        tree_hash(b.path(), None).expect("hash b")
    );
}

#[test]
fn truncated_tree_file_is_hash_mismatch() {
    let root = fixture_tree();
    let before = tree_hash(root.path(), None).expect("hash");
    fs::write(root.path().join("assets/asset.bin"), b"short").expect("truncate");
    let after = tree_hash(root.path(), None).expect("hash");
    assert_ne!(after, before);
}

#[test]
fn tree_hash_invariant_to_signature_bytes() {
    let root = fixture_tree_with_signature();
    let exclude = SafeRelPath::parse("plugin.minisig").expect("signature path");
    let before = tree_hash(root.path(), Some(&exclude)).expect("hash");
    fs::write(root.path().join("plugin.minisig"), b"other signature bytes")
        .expect("replace signature");
    assert_eq!(
        tree_hash(root.path(), Some(&exclude)).expect("hash"),
        before
    );
}

#[test]
fn tree_hash_excludes_exactly_the_named_path() {
    let root = fixture_tree_with_signature();
    let exclude = SafeRelPath::parse("plugin.minisig").expect("signature path");
    let before = tree_hash(root.path(), Some(&exclude)).expect("hash");
    fs::write(
        root.path().join("plugin.toml"),
        b"id = \"com.example.other\"\n",
    )
    .expect("replace manifest");
    assert_ne!(
        tree_hash(root.path(), Some(&exclude)).expect("hash"),
        before
    );
}

#[test]
fn tree_hash_requires_an_existing_exclude() {
    let root = fixture_tree();
    let exclude = SafeRelPath::parse("plugin.minisig").expect("signature path");
    assert!(tree_hash(root.path(), Some(&exclude)).is_err());
}

#[test]
fn tree_hash_rejects_a_directory_exclude() {
    let root = fixture_tree();
    fs::create_dir(root.path().join("plugin.minisig")).expect("directory");
    fs::write(root.path().join("plugin.minisig/inner"), b"x").expect("inner");
    let exclude = SafeRelPath::parse("plugin.minisig").expect("signature path");
    assert!(tree_hash(root.path(), Some(&exclude)).is_err());
}

#[cfg(unix)]
#[test]
fn tree_hash_rejects_a_symlink_exclude() {
    use std::os::unix::fs::symlink;

    let root = fixture_tree();
    symlink("/etc/passwd", root.path().join("plugin.minisig")).expect("symlink");
    let exclude = SafeRelPath::parse("plugin.minisig").expect("signature path");
    assert!(tree_hash(root.path(), Some(&exclude)).is_err());
}

#[test]
fn tree_hash_tracks_the_executable_bit() {
    let root = fixture_tree();
    let before = tree_hash(root.path(), None).expect("hash");
    set_mode(&root.path().join("run"), 0o644);
    assert_ne!(tree_hash(root.path(), None).expect("hash"), before);
}

#[cfg(unix)]
#[test]
fn tree_hash_rejects_a_symlink() {
    use std::os::unix::fs::symlink;

    let root = fixture_tree();
    symlink("/etc/passwd", root.path().join("escape")).expect("symlink");
    assert!(tree_hash(root.path(), None).is_err());
}

#[test]
fn tree_hash_rejects_an_absolute_exclude() {
    assert!(SafeRelPath::parse("/plugin.minisig").is_err());
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path).expect("metadata").permissions();
        permissions.set_mode(mode);
        fs::set_permissions(path, permissions).expect("set mode");
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

fn set_mtime_and_uid(root: &Path, mtime: u64, uid: u32) {
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(mtime);
    visit(root, &mut |path| {
        let file = fs::File::open(path).expect("open for times");
        file.set_times(
            fs::FileTimes::new()
                .set_accessed(modified)
                .set_modified(modified),
        )
        .expect("set times");
        #[cfg(unix)]
        {
            // Unprivileged tests cannot change the owner; the hash must not
            // read uid/gid either way, and mtime/creation order still differ.
            let _ = std::os::unix::fs::chown(path, Some(uid), Some(uid + 1));
        }
        #[cfg(not(unix))]
        let _ = uid;
    });
}

fn visit(root: &Path, action: &mut impl FnMut(&Path)) {
    action(root);
    let entries = fs::read_dir(root).expect("read dir");
    for entry in entries {
        let path = entry.expect("entry").path();
        let metadata = fs::symlink_metadata(&path).expect("metadata");
        if metadata.is_dir() {
            visit(&path, action);
        } else {
            action(&path);
        }
    }
}
