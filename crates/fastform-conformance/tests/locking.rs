//! Two-process single-writer semantics of `Store::open` (`design/47 §2.4`).
//!
//! The store crate cannot take a dev-dependency on this harness, so the child
//! process driver lives here. The test re-executes its own binary in child
//! mode: the child takes the store lock, signals readiness through a file, and
//! blocks until the parent kills it. Only test code spawns processes.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fastform_store::{BundleInventory, OpenOptions, ProfileName, Store, StoreError};

const CHILD_ENV: &str = "FASTFORM_LOCKING_CHILD";
const ROOT_ENV: &str = "FASTFORM_LOCKING_ROOT";
const READY_ENV: &str = "FASTFORM_LOCKING_READY";

fn open(root: &Path) -> Result<Store, StoreError> {
    Store::open(
        root,
        ProfileName::new("default").expect("valid profile"),
        BundleInventory::empty(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )
}

/// Child mode: hold the lock and wait to be killed.
fn child_holds_the_lock() {
    let root = std::env::var_os(ROOT_ENV).expect("child root");
    let ready = std::env::var_os(READY_ENV).expect("child ready marker");
    let _store = open(Path::new(&root)).expect("child opens the store");
    std::fs::write(&ready, b"ready").expect("signal readiness");
    // The store (and its flock guard) must stay alive until the parent kills
    // this process. `_store` is a named binding, so it drops at the end.
    std::thread::sleep(Duration::from_secs(120));
}

/// Kills and reaps the child on every path, including a test panic.
struct ChildGuard(Child);

impl ChildGuard {
    fn wait_until_ready(&mut self, ready: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            if let Some(status) = self.0.try_wait().expect("poll child") {
                panic!("child exited before taking the lock: {status}");
            }
            assert!(
                Instant::now() < deadline,
                "child did not take the lock within 10s"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn locking_two_processes() {
    if std::env::var_os(CHILD_ENV).is_some() {
        child_holds_the_lock();
        return;
    }

    let root = tempfile::tempdir().expect("tempdir");
    let ready = root.path().join("child-ready");
    let symbol = std::env::current_exe().expect("test binary");
    let child = Command::new(symbol)
        .args(["--exact", "locking_two_processes"])
        .env(CHILD_ENV, "1")
        .env(ROOT_ENV, root.path())
        .env(READY_ENV, &ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn child");
    let mut guard = ChildGuard(child);
    guard.wait_until_ready(&ready);

    let refused = open(root.path()).expect_err("the second process must be refused");
    assert!(matches!(refused, StoreError::AlreadyOpen), "{refused:?}");

    drop(guard);
    drop(open(root.path()).expect("the parent opens after the child dies"));
}
