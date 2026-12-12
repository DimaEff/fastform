#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]

//! Behavioural tests of the C ABI and the C smoke harness.
//!
//! The Rust tests cover ownership, the `BufferFull` contract, poisoning, the
//! thread contract, and invalid input. The last test compiles
//! `tests/c_smoke.c` with `clang -std=c11 -Wall -Werror`, links it against the
//! crate's `staticlib`, runs it on the fixture, and requires exit code 0.

use std::path::{Path, PathBuf};
use std::process::Command;

use fastform_ffi as ffi;

const OK: ffi::FfStatus = 0;
const INVALID_ARGUMENT: ffi::FfStatus = 2;
const POISONED: ffi::FfStatus = 7;
const MALFORMED: ffi::FfStatus = 10;
const BUFFER_FULL: ffi::FfStatus = 11;

#[test]
fn create_read_save_apply_undo_redo_free() {
    let doc = ffi::doc_fixture();
    assert_eq!(unsafe { ffi::ff_doc_generation(doc.as_ptr()) }, 5);
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);

    let mut bounds = [0.0_f32; 4];
    assert_eq!(
        unsafe { ffi::ff_doc_bounds(doc.as_ptr(), bounds.as_mut_ptr()) },
        OK
    );
    assert_eq!(bounds, [0.0, 0.0, 10.0, 20.0]);

    let change_set = ffi::empty_change_set();
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut_ptr(), change_set.as_ptr(), change_set.len()) },
        OK
    );
    assert_eq!(
        unsafe { ffi::ff_doc_generation(doc.as_ptr()) },
        5,
        "an empty change set is a no-op"
    );
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut_ptr()) }, OK);
    assert_eq!(unsafe { ffi::ff_doc_redo(doc.as_mut_ptr()) }, OK);

    let mut needed = 0_usize;
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_ptr(), std::ptr::null_mut(), 0, &raw mut needed) },
        BUFFER_FULL
    );
    assert!(needed > 0);
    let mut saved = vec![0_u8; needed];
    let mut written = 0_usize;
    assert_eq!(
        unsafe {
            ffi::ff_doc_save(
                doc.as_ptr(),
                saved.as_mut_ptr(),
                saved.len(),
                &raw mut written,
            )
        },
        OK
    );
    assert_eq!(written, needed);

    let mut reloaded = std::ptr::null_mut();
    assert_eq!(
        unsafe { ffi::ff_doc_create(saved.as_ptr(), written, &raw mut reloaded) },
        OK
    );
    assert!(!reloaded.is_null());
    assert_eq!(unsafe { ffi::ff_doc_object_count(reloaded) }, 1);
    unsafe { ffi::ff_doc_free(reloaded) };
}

#[test]
fn save_with_a_small_buffer_writes_nothing_and_reports_the_size() {
    let doc = ffi::doc_fixture();
    let mut buffer = [0_u8; 4];
    let mut written = 0_usize;
    let status = unsafe {
        ffi::ff_doc_save(
            doc.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(written > buffer.len());
    assert_eq!(buffer, [0_u8; 4]);
}

#[test]
fn an_empty_document_writes_zero_bounds() {
    let bytes = ffi::empty_container();
    let mut pointer = std::ptr::null_mut();
    assert_eq!(
        unsafe { ffi::ff_doc_create(bytes.as_ptr(), bytes.len(), &raw mut pointer) },
        OK
    );
    assert!(!pointer.is_null());
    assert_eq!(unsafe { ffi::ff_doc_object_count(pointer) }, 0);
    let mut bounds = [1.0_f32; 4];
    assert_eq!(
        unsafe { ffi::ff_doc_bounds(pointer, bounds.as_mut_ptr()) },
        OK
    );
    assert_eq!(bounds, [0.0_f32; 4]);
    unsafe { ffi::ff_doc_free(pointer) };
}

#[test]
fn a_poisoned_document_is_read_only_but_still_saves() {
    let doc = ffi::poisoning_doc_fixture();
    let change_set = ffi::empty_change_set();

    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut_ptr()) }, POISONED);
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut_ptr(), change_set.as_ptr(), change_set.len()) },
        POISONED
    );
    // Reads and saves keep working so the host can persist the last state.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);
    let mut bounds = [0.0_f32; 4];
    assert_eq!(
        unsafe { ffi::ff_doc_bounds(doc.as_ptr(), bounds.as_mut_ptr()) },
        OK
    );
    let mut written = 0_usize;
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_ptr(), std::ptr::null_mut(), 0, &raw mut written) },
        BUFFER_FULL
    );
    assert!(written > 0);
}

/// A raw handle that the thread test may move across threads.
struct SendPtr(*mut ffi::FfDoc);

// SAFETY: the test moves the handle to exactly one spawned thread and joins
// before touching it again. The FFI itself enforces the single-thread
// contract, which is what the test exercises.
unsafe impl Send for SendPtr {}

impl SendPtr {
    /// Calls `ff_doc_undo` through the raw handle.
    fn undo(self) -> ffi::FfStatus {
        // SAFETY: the wrapper owns a live handle for the duration of the call.
        unsafe { ffi::ff_doc_undo(self.0) }
    }
}

#[test]
fn a_call_from_another_thread_is_caught_and_poisons_the_document() {
    let doc = ffi::doc_fixture();
    let pointer = SendPtr(doc.as_mut_ptr());
    let status = std::thread::spawn(move || pointer.undo())
        .join()
        .expect("the panic is caught at the boundary");
    assert_eq!(status, POISONED);
    // The document is still readable on the owning thread, and mutating calls
    // now report Poisoned instead of panicking again.
    assert_eq!(unsafe { ffi::ff_doc_object_count(doc.as_ptr()) }, 1);
    assert_eq!(unsafe { ffi::ff_doc_undo(doc.as_mut_ptr()) }, POISONED);
}

#[test]
fn invalid_input_is_a_code_not_a_crash() {
    let junk = [0_u8, 1, 2, 3];
    let mut out = std::ptr::null_mut();
    assert_eq!(
        unsafe { ffi::ff_doc_create(junk.as_ptr(), junk.len(), &raw mut out) },
        MALFORMED
    );
    assert!(out.is_null());
    assert_eq!(
        unsafe { ffi::ff_doc_create(junk.as_ptr(), junk.len(), std::ptr::null_mut()) },
        INVALID_ARGUMENT
    );

    let doc = ffi::doc_fixture();
    assert_eq!(
        unsafe { ffi::ff_doc_apply(doc.as_mut_ptr(), junk.as_ptr(), junk.len()) },
        MALFORMED
    );
    assert_eq!(
        unsafe { ffi::ff_doc_bounds(doc.as_ptr(), std::ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { ffi::ff_doc_save(doc.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) },
        INVALID_ARGUMENT
    );
}

#[test]
fn c_smoke_compiles_links_and_runs() {
    let root = repository_root();
    let staticlib = build_staticlib(&root);
    let header = root.join("contracts/ffi");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/c_smoke.c");
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("c_smoke");

    let compiler = std::env::var("CC").unwrap_or_else(|_| "clang".to_owned());
    let output = Command::new(&compiler)
        .args(["-std=c11", "-Wall", "-Werror"])
        .arg("-I")
        .arg(&header)
        .arg(&source)
        .arg(&staticlib)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap_or_else(|error| panic!("failed to run {compiler}: {error}"));
    assert!(
        output.status.success(),
        "C smoke did not compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let container = directory.path().join("fixture.fastform");
    std::fs::write(&container, ffi::fixture_container()).expect("fixture is written");
    let change_set = directory.path().join("empty.cbor");
    std::fs::write(&change_set, ffi::empty_change_set()).expect("change set is written");

    let output = Command::new(&executable)
        .arg(&container)
        .arg(&change_set)
        .output()
        .expect("C smoke runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "C smoke failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Repository root from the crate manifest.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root resolves")
}

/// Builds the `staticlib` and returns its path.
fn build_staticlib(root: &Path) -> PathBuf {
    let output = Command::new(env!("CARGO"))
        .args(["build", "--locked", "-p", "fastform-ffi", "--lib"])
        .current_dir(root)
        .output()
        .expect("cargo build runs");
    assert!(
        output.status.success(),
        "cargo build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let directory = target_directory(root).join("debug");
    for candidate in ["libfastform_ffi.a", "fastform_ffi.lib"] {
        let path = directory.join(candidate);
        if path.is_file() {
            return path;
        }
    }
    panic!("no staticlib in {}", directory.display());
}

/// Cargo's target directory, parsed from `cargo metadata`.
fn target_directory(root: &Path) -> PathBuf {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(root)
        .output()
        .expect("cargo metadata runs");
    assert!(
        output.status.success(),
        "cargo metadata failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("metadata is JSON");
    PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .expect("target_directory is a string"),
    )
}
