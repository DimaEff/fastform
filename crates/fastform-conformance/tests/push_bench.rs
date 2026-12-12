//! `push` benchmark harness (`design/46 §4.3`).
//!
//! `mise run bench-push` drives the ignored `push_bench` test, which measures
//! the pencil brush on the host and writes
//! `reports/bench/push_<target>_<mode>.csv`. `mise run bench-compare` reads
//! those CSVs and compares them with `reports/bench/push_baseline.csv`;
//! `mise run bench-baseline` refreshes the baseline.
//!
//! The host numbers are a proxy (`design/46 §4.2`): the M2 gate is the device
//! run. The baseline comparison is advisory, while a p99 above the 0.8 ms
//! proxy budget fails the command.
//!
//! The baseline helpers and their contract run in the normal suite; only the
//! two measuring tests are `#[ignore]`.

use std::fs;
use std::path::{Path, PathBuf};

use fastform_conformance::bench::{
    self, BASELINE_HEADER, BENCH_HEADER, BaselineRow, BenchConfig, Clock, MODES, PUSH_BUDGET_NS,
};
use fastform_plugin_brush_pencil::Pencil;

/// Environment variable that turns `bench_compare` into a baseline writer.
const WRITE_BASELINE_ENV: &str = "BENCH_WRITE_BASELINE";

/// The proxy budget applies to the 480 Hz cell (`design/46 §4.2`).
const GATED_MODE: u32 = 480;

/// What [`load_baseline`] did.
#[derive(Debug)]
enum BaselineLoad {
    /// The baseline existed and was parsed.
    Loaded(Vec<BaselineRow>),
    /// The current run replaced the missing or requested baseline.
    Written,
}

/// Returns the target triple the harness runs on.
///
/// The library stays target-agnostic: only the host harness names the triple
/// for the CSV (`design/46 §4.3`).
fn host_target() -> &'static str {
    if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "wasm32", target_os = "wasi")) {
        "wasm32-wasip1"
    } else {
        "unknown"
    }
}

/// A monotonic clock backed by `std::time::Instant`.
struct InstantClock(std::time::Instant);

impl Clock for InstantClock {
    fn now_ns(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

/// Returns the repository `reports/bench` directory.
fn reports_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reports/bench")
}

/// Returns the repository `bench` directory.
fn bench_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench")
}

/// Reads the baseline or writes it when `write` is set.
///
/// Fail-closed: a missing baseline without `write` is an error, so a
/// comparison never silently passes against nothing.
fn load_baseline(
    path: &Path,
    write: bool,
    current: &[BaselineRow],
) -> Result<BaselineLoad, String> {
    if write {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::write(path, bench::baseline_csv(current))
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        return Ok(BaselineLoad::Written);
    }
    match fs::read_to_string(path) {
        Ok(text) => bench::parse_baseline_csv(&text)
            .map(BaselineLoad::Loaded)
            .map_err(|error| format!("{}: malformed baseline: {error:?}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "missing baseline {}; rerun with --write-baseline \
             (`mise run bench-baseline`)",
            path.display()
        )),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

/// True when the caller asked to rewrite the baseline.
fn write_baseline_requested() -> bool {
    std::env::var(WRITE_BASELINE_ENV).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    }) || std::env::args().any(|argument| argument == "--write-baseline")
}

/// Reads the `duration_ns` column of one measured CSV.
fn durations(path: &Path) -> Result<Vec<u64>, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut lines = text.lines();
    if lines.next() != Some(BENCH_HEADER) {
        return Err(format!("{}: not a push CSV", path.display()));
    }
    let mut values = Vec::new();
    for (offset, line) in lines.enumerate() {
        let line_number = offset + 2;
        let fields: Vec<&str> = line.split(',').collect();
        if fields.len() != 6 {
            return Err(format!(
                "{}:{line_number}: expected 6 fields, found {}",
                path.display(),
                fields.len()
            ));
        }
        let duration = fields[5]
            .parse::<u64>()
            .map_err(|error| format!("{}:{line_number}: {error}", path.display()))?;
        values.push(duration);
    }
    Ok(values)
}

/// Summarises every per-mode CSV in `dir` into a baseline row.
fn summarise(dir: &Path) -> Result<Vec<BaselineRow>, String> {
    let mut rows = Vec::new();
    for mode in MODES {
        let path = dir.join(format!(
            "push_{}_{}.csv",
            host_target(),
            bench::mode_label(mode)
        ));
        let values = durations(&path)?;
        let p = bench::percentiles(&values);
        rows.push(BaselineRow {
            mode: bench::mode_label(mode),
            target: host_target().to_string(),
            p50_ns: p.p50,
            p95_ns: p.p95,
            p99_ns: p.p99,
            count: u64::try_from(p.count).unwrap_or(u64::MAX),
        });
    }
    Ok(rows)
}

/// Distinguishes concurrent scratch directories without reading a clock.
static SCRATCH_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A temporary directory under the system temp path that removes itself on
/// drop.
struct Scratch(PathBuf);

impl Scratch {
    /// Creates a uniquely named scratch directory.
    fn new(label: &str) -> Self {
        let sequence = SCRATCH_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fastform-bench-{label}-{}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("the scratch directory is creatable");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The checked-in baseline file parsed by serde.
#[derive(Debug, serde::Deserialize)]
struct BaselineFile {
    /// The `[push]` table.
    push: PushBaseline,
}

/// The `[push]` table of `bench/baseline.toml`.
#[derive(Debug, serde::Deserialize)]
struct PushBaseline {
    /// The reference target triple.
    target: String,
    /// The proxy p99 budget in nanoseconds.
    p99_ns: u64,
    /// The number of measurements per cell.
    n: u64,
    /// The measurement level marker.
    note: String,
    /// The measured sample-rate modes.
    modes: Vec<u32>,
}

#[test]
fn baseline_missing_fails_closed_and_write_creates_it() {
    let scratch = Scratch::new("missing");
    let path = scratch.0.join("push_baseline.csv");
    let current = vec![BaselineRow {
        mode: String::from("480hz"),
        target: String::from("aarch64-apple-darwin"),
        p50_ns: 100,
        p95_ns: 200,
        p99_ns: 300,
        count: 10_000,
    }];

    let missing = load_baseline(&path, false, &current);
    let message = missing.expect_err("a missing baseline must fail closed");
    assert!(message.contains("missing baseline"), "{message}");
    assert!(message.contains("write-baseline"), "{message}");

    let written = load_baseline(&path, true, &current).expect("the baseline is writable");
    assert!(matches!(written, BaselineLoad::Written));
    let text = fs::read_to_string(&path).expect("the baseline was written");
    assert_eq!(text.lines().next().unwrap(), BASELINE_HEADER);

    let loaded = load_baseline(&path, false, &current).expect("the baseline is readable");
    match loaded {
        BaselineLoad::Loaded(rows) => assert_eq!(rows, current),
        BaselineLoad::Written => panic!("a present baseline must be read, not overwritten"),
    }
}

#[test]
fn the_checked_in_baseline_declares_the_proxy_budget() {
    let path = bench_dir().join("baseline.toml");
    let text = fs::read_to_string(&path).expect("bench/baseline.toml exists");
    let file: BaselineFile = toml::from_str(&text).expect("bench/baseline.toml parses");
    assert_eq!(file.push.target, "aarch64-apple-darwin");
    assert_eq!(file.push.p99_ns, PUSH_BUDGET_NS);
    assert_eq!(file.push.n, 10_000);
    assert_eq!(file.push.note, "proxy");
    assert_eq!(file.push.modes, MODES);
}

#[test]
fn durations_reject_a_foreign_csv() {
    let scratch = Scratch::new("schema");
    let path = scratch.0.join("push.csv");
    fs::write(&path, "run,target\n0,aarch64-apple-darwin\n").expect("the fixture is writable");
    let error = durations(&path).expect_err("a foreign header must be rejected");
    assert!(error.contains("not a push CSV"), "{error}");
}

#[test]
#[ignore = "measures the host; run through `mise run bench-push`"]
fn push_bench() {
    let directory = reports_dir();
    fs::create_dir_all(&directory).expect("reports/bench is creatable");
    let clock = InstantClock(std::time::Instant::now());
    let engine = Pencil;
    for mode in MODES {
        let config = BenchConfig::mode(mode);
        let rows = bench::run(&config, &engine, &clock, host_target());
        assert_eq!(
            u64::try_from(rows.len()).unwrap_or(u64::MAX),
            config.row_count(),
            "one row per measured push"
        );
        let path = directory.join(format!(
            "push_{}_{}.csv",
            host_target(),
            bench::mode_label(mode)
        ));
        fs::write(&path, bench::to_csv(&rows)).expect("the CSV is writable");
        let values: Vec<u64> = rows.iter().map(|row| row.duration_ns).collect();
        let p = bench::percentiles(&values);
        println!(
            "mode={} csv={} p50={}ns p95={}ns p99={}ns min={}ns max={}ns count={}",
            bench::mode_label(mode),
            path.display(),
            p.p50,
            p.p95,
            p.p99,
            p.min,
            p.max,
            p.count
        );
        let verdict = bench::verdict(p.p99, PUSH_BUDGET_NS);
        println!(
            "threshold={PUSH_BUDGET_NS}ns fact={}ns verdict={verdict}",
            p.p99
        );
        if mode == GATED_MODE {
            assert_eq!(
                verdict, "ok",
                "the 480 Hz push p99 budget is a proxy gate; the device gate is human"
            );
        }
    }
}

#[test]
#[ignore = "reads reports/bench; run through `mise run bench-compare`"]
fn bench_compare() {
    let directory = reports_dir();
    let current = summarise(&directory)
        .unwrap_or_else(|error| panic!("{error}; run `mise run bench-push` first"));
    let path = directory.join("push_baseline.csv");
    match load_baseline(&path, write_baseline_requested(), &current) {
        Ok(BaselineLoad::Written) => {
            println!("baseline written: {}", path.display());
        }
        Ok(BaselineLoad::Loaded(rows)) => {
            for row in &current {
                match rows.iter().find(|baseline| baseline.mode == row.mode) {
                    Some(baseline) => println!(
                        "mode={} target={} baseline={}ns current={}ns verdict={}",
                        row.mode,
                        row.target,
                        baseline.p99_ns,
                        row.p99_ns,
                        bench::compare_p99(row.p99_ns, baseline.p99_ns)
                    ),
                    None => println!(
                        "mode={} advisory: no baseline row; run `mise run bench-baseline`",
                        row.mode
                    ),
                }
            }
        }
        Err(message) => panic!("{message}"),
    }
    for row in &current {
        let verdict = bench::verdict(row.p99_ns, PUSH_BUDGET_NS);
        println!(
            "mode={} threshold={PUSH_BUDGET_NS}ns fact={}ns verdict={verdict}",
            row.mode, row.p99_ns
        );
        assert_eq!(
            verdict, "ok",
            "mode {} p99 {} ns exceeds the proxy budget",
            row.mode, row.p99_ns
        );
    }
}
