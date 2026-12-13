//! Boot-verification latency (`design/47 §10.6`, `design/41 §5.3`).
//!
//! Measures one hundred steady-state boots on a seeded store and writes
//! `reports/store/boot_verify_<target>.csv` with p50/p95/p99. The budget is
//! 400 ms for start-up; exceeding it is a separate D-10 decision, never a
//! silent pass. Run via `mise run store-boot-verify` (the test is `#[ignore]`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use fastform_store::fixtures::{self, Scenario};
use fastform_store::{BootInput, BootOptions, OpenOptions, ProfileName, Store};
use tempfile::TempDir;

/// Start-up budget from `design/41 §5.3`, in microseconds.
const BOOT_VERIFY_BUDGET_US: u64 = 400_000;
/// Measured boots.
const SAMPLES: usize = 100;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate lives under crates/")
        .to_path_buf()
}

fn target_triple() -> &'static str {
    if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        "x86_64-unknown-linux-gnu"
    } else {
        "unknown-target"
    }
}

fn open(root: &Path) -> Store {
    Store::open_harness(
        root,
        ProfileName::new("default").expect("valid profile"),
        fixtures::bundle(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )
    .expect("open store")
}

fn boot(store: &mut Store) {
    let spec = fixtures::recovery_spec(store).expect("host resolution");
    store
        .boot(&BootOptions::default(), BootInput::Resolved(&spec))
        .expect("boot returns Ok");
}

fn percentile(sorted: &[u64], percent: usize) -> u64 {
    let index = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
    sorted[index.min(sorted.len() - 1)]
}

fn tree_stats(root: &Path) -> (u64, u64) {
    fn walk(dir: &Path, count: &mut u64, bytes: &mut u64) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                walk(&entry.path(), count, bytes);
            } else {
                *count += 1;
                *bytes += metadata.len();
            }
        }
    }
    let trees = root.join("store/trees/blake3");
    let mut count = 0;
    let mut bytes = 0;
    walk(&trees, &mut count, &mut bytes);
    (count, bytes)
}

fn toolchain() -> String {
    Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map_or_else(|| String::from("unknown"), |text| text.trim().to_owned())
}

#[test]
#[ignore = "measures boot verification; run via mise run store-boot-verify"]
fn boot_verify_p99_within_budget() {
    let root = TempDir::new().expect("temp root");
    fixtures::seed(root.path(), Scenario::Default).expect("seed");
    let mut store = open(root.path());
    boot(&mut store);

    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        boot(&mut store);
        samples.push(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
    }
    let mut sorted = samples.clone();
    sorted.sort_unstable();
    let p50 = percentile(&sorted, 50);
    let p95 = percentile(&sorted, 95);
    let p99 = percentile(&sorted, 99);
    let (tree_count, tree_bytes) = tree_stats(root.path());
    write_csv(p50, p95, p99, tree_count, tree_bytes);
    assert!(
        p99 <= BOOT_VERIFY_BUDGET_US,
        "boot verification p99 {p99} us > {BOOT_VERIFY_BUDGET_US} us"
    );
}

fn write_csv(p50: u64, p95: u64, p99: u64, tree_count: u64, tree_bytes: u64) {
    let report = workspace_root().join("reports/store");
    std::fs::create_dir_all(&report).expect("reports dir");
    let path = report.join(format!("boot_verify_{}.csv", target_triple()));
    let header = "machine,os,toolchain,target,N,p50_us,p95_us,p99_us,tree_count,tree_bytes";
    let row = format!(
        "{},{},{},{},{SAMPLES},{p50},{p95},{p99},{tree_count},{tree_bytes}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        toolchain(),
        target_triple(),
    );
    std::fs::write(&path, format!("{header}\n{row}\n")).expect("write boot verify csv");
    eprintln!(
        "boot_verify: p50={p50}us p95={p95}us p99={p99}us -> {}",
        path.display()
    );
}
