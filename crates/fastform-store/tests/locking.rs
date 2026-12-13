//! Single-writer semantics of `Store::open` and lock-free report mode
//! (`design/47 §2.4`).

use fastform_store::{BundleInventory, OpenOptions, ProfileName, Store, StoreError};

fn profile(name: &str) -> ProfileName {
    ProfileName::new(name).expect("valid profile")
}

fn opts() -> OpenOptions {
    OpenOptions {
        allow_local_sources: true,
    }
}

fn open(root: &std::path::Path) -> Result<Store, StoreError> {
    Store::open(root, profile("default"), BundleInventory::empty(), &opts())
}

#[test]
fn locking_second_open() {
    let root = tempfile::tempdir().expect("tempdir");
    let _first = open(root.path()).expect("first open");

    assert!(matches!(open(root.path()), Err(StoreError::AlreadyOpen)));
}

#[test]
fn lock_is_released_on_drop() {
    let root = tempfile::tempdir().expect("tempdir");
    drop(open(root.path()).expect("first open"));

    drop(open(root.path()).expect("second open after drop"));
}

#[test]
fn open_for_report_does_not_take_the_lock() {
    let root = tempfile::tempdir().expect("tempdir");
    let writer = open(root.path()).expect("writer open");

    let report = Store::open_for_report(root.path(), profile("default")).expect("report mode");

    drop(report);
    drop(writer);
}
