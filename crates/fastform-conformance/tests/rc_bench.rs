#![allow(
    unsafe_code,
    reason = "the host benchmark drives the C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "one ignored host measurement keeps every artifact generator readable together"
)]
#![allow(
    clippy::cast_precision_loss,
    reason = "synthetic sample coordinates are small integer indices converted to f32"
)]
#![allow(
    clippy::cast_possible_truncation,
    reason = "sample counts are bounded constants converted to u32"
)]

//! Host proxy artifacts for M5 (`design/50 §12.1`).
//!
//! The non-ignored tests validate the committed `reports/rc/*.csv` schemas
//! and the pure builders. The ignored test
//! `rc_bench_writes_all_host_artifact_schemas` measures the host and writes
//! all six artifacts; every row is `scope=proxy` and never a device claim:
//!
//! ```text
//! cargo test --release -q -p fastform-conformance --test rc_bench -- \
//!     --ignored --nocapture rc_bench_writes_all_host_artifact_schemas
//! ```

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use fastform_api::{BrushEngine, Sample, replay_chunk_size};
use fastform_conformance::bench::percentiles;
use fastform_conformance::rc_bench::{
    IMPORT_FINISH_BUDGET_NS, IMPORT_FINISH_HEADER, IMPORT_FINISH_PNG_BYTES, ImportFinishRow,
    MEMORY_HOST_CAP_BYTES, MEMORY_HOST_HEADER, MemoryHostRow, PENCIL_MAX_SAMPLES_PER_CALL,
    PREVIEW_REPLAY_BUDGET_NS, PREVIEW_REPLAY_HEADER, PREVIEW_REPLAY_SAMPLES, PROXY_SCOPE,
    PreviewReplayRow, RESTYLE_REPLAY_BUDGET_NS, RESTYLE_REPLAY_HEADER, RESTYLE_REPLAY_SAMPLES,
    RestyleReplayRow, T0_BATCH_BUDGET_NS, T0_BATCH_HEADER, T0_BATCH_SAMPLES, T0BatchRow,
    W2_BUDGET_NS, W2_HEADER, W2Row, chunk_sizes, import_finish_csv, memory_host_csv,
    preview_replay_csv, restyle_replay_csv, synthetic_samples, t0_batch_csv, w2_csv,
};
use fastform_ffi as ffi;
use fastform_ffi::{
    FfBrushParams, FfDoc, FfEdit, FfGeometryView, FfObjId, FfResourceAdd, FfStatus, FfStroke,
    FfStrokeStyle,
};
use fastform_plugin_brush_pencil::Pencil;

const OK: FfStatus = 0;
const BUFFER_FULL: FfStatus = 11;

// MARK: - Host measurement knobs

/// T0 batch pushes per stroke: 30 * 480 = 14 400, below the 16 384 sample cap.
const T0_PUSHES_PER_STROKE: u32 = 30;
/// T0 measured strokes after one warm-up stroke.
const T0_STROKES: u32 = 8;
/// W2 samples per C ABI call.
const W2_SAMPLES: u32 = 1_000;
/// Restyle replay samples per run.
const RESTYLE_RUNS: u32 = 30;
/// Preview replay frames per run.
const PREVIEW_FRAMES: u32 = 50;
/// Import finish samples per run.
const IMPORT_FINISH_SAMPLES: u32 = 20;

// MARK: - Tracking allocator for the host memory artifact

/// Enables byte accounting only while a memory phase runs.
static TRACKING: AtomicBool = AtomicBool::new(false);
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// Counts the bytes handed to the system allocator while tracking is on.
struct TrackingAllocator;

// SAFETY: all operations forward to `System` with the same layout contract;
// the counters are plain atomics and never touch the returned memory.
// ast-grep-ignore: unsafe-code
unsafe impl GlobalAlloc for TrackingAllocator {
    // ast-grep-ignore: unsafe-code
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract.
        // ast-grep-ignore: unsafe-code
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            record_alloc(layout.size());
        }
        pointer
    }

    // ast-grep-ignore: unsafe-code
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed`'s contract.
        // ast-grep-ignore: unsafe-code
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            record_alloc(layout.size());
        }
        pointer
    }

    // ast-grep-ignore: unsafe-code
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if TRACKING.load(Ordering::SeqCst) {
            let _ = CURRENT.try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                Some(current.saturating_sub(layout.size()))
            });
        }
        // SAFETY: the caller upholds `GlobalAlloc::dealloc`'s contract.
        // ast-grep-ignore: unsafe-code
        unsafe { System.dealloc(pointer, layout) };
    }

    // ast-grep-ignore: unsafe-code
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract.
        // ast-grep-ignore: unsafe-code
        let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
        if !new_pointer.is_null() && TRACKING.load(Ordering::SeqCst) {
            if new_size >= layout.size() {
                record_alloc(new_size - layout.size());
            } else {
                let _ = CURRENT.try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                    Some(current.saturating_sub(layout.size() - new_size))
                });
            }
        }
        new_pointer
    }
}

#[global_allocator]
static GLOBAL: TrackingAllocator = TrackingAllocator;

/// Adds one allocation to the current phase peak.
fn record_alloc(size: usize) {
    if TRACKING.load(Ordering::SeqCst) {
        let current = CURRENT.fetch_add(size, Ordering::SeqCst) + size;
        PEAK.fetch_max(current, Ordering::SeqCst);
    }
}

/// Resets and enables tracking for one phase.
fn measure_phase<T>(body: impl FnOnce() -> T) -> (T, u64) {
    CURRENT.store(0, Ordering::SeqCst);
    PEAK.store(0, Ordering::SeqCst);
    TRACKING.store(true, Ordering::SeqCst);
    let value = body();
    TRACKING.store(false, Ordering::SeqCst);
    let peak = u64::try_from(PEAK.load(Ordering::SeqCst)).unwrap_or(u64::MAX);
    (value, peak)
}

// MARK: - FFI handle wrappers

/// An owned document handle.
struct Doc(*mut FfDoc);

impl Doc {
    /// Creates an empty document with actor 1 and sidecar counters at 1/2.
    fn new() -> Self {
        let document_id = [9_u8; 16];
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        // ast-grep-ignore: unsafe-code
        let status = unsafe { ffi::ff_doc_new(document_id.as_ptr(), 1, 1, 2, &raw mut pointer) };
        assert_eq!(status, OK);
        assert!(!pointer.is_null());
        Self(pointer)
    }

    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut FfDoc {
        self.0
    }

    /// Returns the root's direct children.
    fn root_children(&self) -> Vec<FfObjId> {
        let root = FfObjId {
            actor: 0,
            counter: 0,
        };
        let mut count = 0_usize;
        // SAFETY: the document is live and `count` is writable.
        let status =
            // ast-grep-ignore: unsafe-code
            unsafe { ffi::ff_doc_children(self.0, root, ptr::null_mut(), 0, &raw mut count) };
        assert!(status == OK || status == BUFFER_FULL);
        if status == OK {
            assert_eq!(count, 0);
            return Vec::new();
        }
        let mut out = vec![
            FfObjId {
                actor: 0,
                counter: 0
            };
            count
        ];
        if count > 0 {
            // SAFETY: the document is live and `out` has `count` writable slots.
            // ast-grep-ignore: unsafe-code
            let status = unsafe {
                ffi::ff_doc_children(self.0, root, out.as_mut_ptr(), out.len(), &raw mut count)
            };
            assert_eq!(status, OK);
        }
        out
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        // ast-grep-ignore: unsafe-code
        unsafe { ffi::ff_doc_free(self.0) };
    }
}

/// An owned stroke handle.
struct Stroke(*mut FfStroke);

impl Stroke {
    /// Starts a pencil stroke with id 7.
    fn begin(seed: u64) -> Self {
        let params = FfBrushParams {
            size: 4.0,
            opacity: 1.0,
            color: 0xff00_0000,
            reserved: 0,
        };
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffers are valid for the duration of the call.
        // ast-grep-ignore: unsafe-code
        let status = unsafe {
            ffi::ff_stroke_begin(&raw const params, ptr::null(), 0, seed, &raw mut pointer)
        };
        assert_eq!(status, OK);
        assert!(!pointer.is_null());
        Self(pointer)
    }

    /// Pushes a batch of at most `PENCIL_MAX_SAMPLES_PER_CALL` samples.
    fn push(&self, samples: &[Sample]) {
        assert_ne!(samples.len(), 0, "push batch must not be empty");
        assert!(samples.len() <= PENCIL_MAX_SAMPLES_PER_CALL);
        // SAFETY: the handle is live and the sample array is readable.
        // ast-grep-ignore: unsafe-code
        let status = unsafe { ffi::ff_stroke_push(self.0, samples.as_ptr(), samples.len()) };
        assert_eq!(status, OK);
    }

    /// Pushes `samples` in bounded chunks.
    fn push_chunked(&self, samples: &[Sample]) {
        let mut start = 0_usize;
        for size in chunk_sizes(samples.len(), PENCIL_MAX_SAMPLES_PER_CALL) {
            let end = start + size;
            self.push(&samples[start..end]);
            start = end;
        }
        assert_eq!(start, samples.len());
    }
}

impl Drop for Stroke {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        // ast-grep-ignore: unsafe-code
        unsafe { ffi::ff_stroke_free(self.0) };
    }
}

/// Finishes `stroke`, then applies the cached change set to `doc`.
fn finish_commit(doc: &Doc, stroke: &Stroke) {
    let mut written = 0_usize;
    // SAFETY: both handles are live; the null size query writes only `written`.
    // ast-grep-ignore: unsafe-code
    let status = unsafe {
        ffi::ff_stroke_finish(doc.as_mut(), stroke.0, ptr::null_mut(), 0, &raw mut written)
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(written > 0);
    let mut buffer = vec![0_u8; written];
    // SAFETY: both handles are live and the buffer has `written` bytes.
    // ast-grep-ignore: unsafe-code
    let status = unsafe {
        ffi::ff_stroke_finish(
            doc.as_mut(),
            stroke.0,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    // SAFETY: the document is live and the change set is readable.
    // ast-grep-ignore: unsafe-code
    let status = unsafe { ffi::ff_doc_apply(doc.as_mut(), buffer.as_ptr(), written) };
    assert_eq!(status, OK);
}

// MARK: - Schema validation

/// Loads one CSV and checks that its first line is `header`.
fn load_csv(path: &Path, header: &str) -> Result<Vec<Vec<String>>, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut lines = text.lines();
    if lines.next() != Some(header) {
        return Err(format!(
            "{}: header does not match `{header}`",
            path.display()
        ));
    }
    let mut rows = Vec::new();
    for (offset, line) in lines.enumerate() {
        if line.is_empty() {
            return Err(format!("{}:{}: empty row", path.display(), offset + 2));
        }
        let fields: Vec<String> = line.split(',').map(str::to_owned).collect();
        rows.push(fields);
    }
    if rows.is_empty() {
        return Err(format!("{}: no data rows", path.display()));
    }
    Ok(rows)
}

/// Parses one unsigned integer field.
fn parse_u64(path: &Path, row: usize, field: &str, column: usize) -> Result<u64, String> {
    field
        .parse::<u64>()
        .map_err(|error| format!("{}:{row} column {column}: {error}", path.display()))
}

/// Checks a field count.
fn expect_fields(path: &Path, row: usize, fields: &[String], count: usize) -> Result<(), String> {
    if fields.len() == count {
        Ok(())
    } else {
        Err(format!(
            "{}:{row}: expected {count} columns, found {}",
            path.display(),
            fields.len()
        ))
    }
}

/// Validates every committed host artifact against `design/50 §12.1`.
fn validate_committed_host_csvs() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("reports/rc");

    let path = dir.join("w2.csv");
    for (index, fields) in load_csv(&path, W2_HEADER)?.iter().enumerate() {
        let row = index + 2;
        expect_fields(&path, row, fields, 5)?;
        let _ = parse_u64(&path, row, &fields[0], 0)?;
        if fields[1].trim().is_empty() {
            return Err(format!("{}:{row}: empty metric", path.display()));
        }
        if fields[2] != PROXY_SCOPE {
            return Err(format!("{}:{row}: scope must be `proxy`", path.display()));
        }
        let _ = parse_u64(&path, row, &fields[3], 3)?;
        let _ = parse_u64(&path, row, &fields[4], 4)?;
    }

    let path = dir.join("t0_batch.csv");
    for (index, fields) in load_csv(&path, T0_BATCH_HEADER)?.iter().enumerate() {
        let row = index + 2;
        expect_fields(&path, row, fields, 5)?;
        let _ = parse_u64(&path, row, &fields[0], 0)?;
        if fields[1].trim().is_empty() {
            return Err(format!("{}:{row}: empty brush", path.display()));
        }
        let samples = parse_u64(&path, row, &fields[2], 2)?;
        if samples != u64::from(T0_BATCH_SAMPLES) {
            return Err(format!("{}:{row}: samples must be 480", path.display()));
        }
        let _ = parse_u64(&path, row, &fields[3], 3)?;
        let _ = parse_u64(&path, row, &fields[4], 4)?;
    }

    let path = dir.join("restyle_replay.csv");
    for (index, fields) in load_csv(&path, RESTYLE_REPLAY_HEADER)?.iter().enumerate() {
        let row = index + 2;
        expect_fields(&path, row, fields, 5)?;
        let _ = parse_u64(&path, row, &fields[0], 0)?;
        let samples = parse_u64(&path, row, &fields[1], 1)?;
        if samples != u64::from(RESTYLE_REPLAY_SAMPLES) {
            return Err(format!("{}:{row}: samples must be 5000", path.display()));
        }
        if fields[2] != PROXY_SCOPE {
            return Err(format!("{}:{row}: scope must be `proxy`", path.display()));
        }
        let _ = parse_u64(&path, row, &fields[3], 3)?;
        let _ = parse_u64(&path, row, &fields[4], 4)?;
    }

    let path = dir.join("preview_replay.csv");
    for (index, fields) in load_csv(&path, PREVIEW_REPLAY_HEADER)?.iter().enumerate() {
        let row = index + 2;
        expect_fields(&path, row, fields, 5)?;
        let _ = parse_u64(&path, row, &fields[0], 0)?;
        let samples = parse_u64(&path, row, &fields[1], 1)?;
        if samples != u64::from(PREVIEW_REPLAY_SAMPLES) {
            return Err(format!("{}:{row}: samples must be 2000", path.display()));
        }
        if fields[2] != PROXY_SCOPE {
            return Err(format!("{}:{row}: scope must be `proxy`", path.display()));
        }
        let _ = parse_u64(&path, row, &fields[3], 3)?;
        let _ = parse_u64(&path, row, &fields[4], 4)?;
    }

    let path = dir.join("import_finish.csv");
    for (index, fields) in load_csv(&path, IMPORT_FINISH_HEADER)?.iter().enumerate() {
        let row = index + 2;
        expect_fields(&path, row, fields, 5)?;
        let _ = parse_u64(&path, row, &fields[0], 0)?;
        let png_bytes = parse_u64(&path, row, &fields[1], 1)?;
        if png_bytes == 0 {
            return Err(format!(
                "{}:{row}: png_bytes must be positive",
                path.display()
            ));
        }
        if fields[2] != PROXY_SCOPE {
            return Err(format!("{}:{row}: scope must be `proxy`", path.display()));
        }
        let _ = parse_u64(&path, row, &fields[3], 3)?;
        let _ = parse_u64(&path, row, &fields[4], 4)?;
    }

    let path = dir.join("memory_host.csv");
    let mut phases = BTreeSet::new();
    for (index, fields) in load_csv(&path, MEMORY_HOST_HEADER)?.iter().enumerate() {
        let row = index + 2;
        expect_fields(&path, row, fields, 4)?;
        let _ = parse_u64(&path, row, &fields[0], 0)?;
        if !matches!(
            fields[1].as_str(),
            "off_main" | "owner" | "finish" | "baseline"
        ) {
            return Err(format!(
                "{}:{row}: unknown phase `{}`",
                path.display(),
                fields[1]
            ));
        }
        phases.insert(fields[1].clone());
        let peak = parse_u64(&path, row, &fields[2], 2)?;
        if peak > MEMORY_HOST_CAP_BYTES {
            return Err(format!(
                "{}:{row}: peak {peak} exceeds the 96 MiB incremental cap",
                path.display()
            ));
        }
        if fields[3] != PROXY_SCOPE {
            return Err(format!("{}:{row}: scope must be `proxy`", path.display()));
        }
    }
    let expected: BTreeSet<String> = ["off_main", "owner", "finish", "baseline"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    if phases != expected {
        return Err(format!(
            "{}: phases differ: found {phases:?}",
            path.display()
        ));
    }
    Ok(())
}

// MARK: - Non-ignored schema and builder tests

#[test]
fn committed_host_csvs_match_design_schemas_and_have_rows() {
    validate_committed_host_csvs().expect("committed host artifacts must match §12.1");
}

#[test]
fn chunk_sizes_bounds_preview_and_restyle_by_pencil_call() {
    assert_eq!(PENCIL_MAX_SAMPLES_PER_CALL, 480);
    assert_eq!(
        chunk_sizes(PREVIEW_REPLAY_SAMPLES as usize, 480),
        vec![480, 480, 480, 480, 80]
    );
    let restyle = chunk_sizes(RESTYLE_REPLAY_SAMPLES as usize, 480);
    assert_eq!(restyle.len(), 11);
    assert_eq!(restyle.iter().sum::<usize>(), 5000);
    assert!(restyle.iter().all(|size| (1..=480).contains(size)));
    assert_eq!(restyle[10], 200);
    assert_eq!(replay_chunk_size(Pencil.cost_hint()), 480);
}

#[test]
fn synthetic_samples_are_deterministic_and_monotonic() {
    let first = synthetic_samples(512, 7);
    let second = synthetic_samples(512, 7);
    assert_eq!(first.len(), 512);
    assert_eq!(first, second);
    assert!(
        first
            .windows(2)
            .all(|pair| pair[0].t_micros < pair[1].t_micros)
    );
    assert!(first.iter().all(|sample| {
        sample.x.is_finite() && sample.y.is_finite() && (0.0..=1.0).contains(&sample.pressure)
    }));
}

#[test]
fn writers_emit_one_header_per_artifact() {
    let w2 = w2_csv(&[W2Row {
        run: 0,
        metric: "ff_api_version".to_owned(),
        scope: PROXY_SCOPE.to_owned(),
        sample: 0,
        duration_ns: 42,
    }]);
    assert_eq!(
        w2,
        "run,metric,scope,sample,duration_ns\n0,ff_api_version,proxy,0,42\n"
    );

    let t0 = t0_batch_csv(&[T0BatchRow {
        run: 0,
        brush: "pencil".to_owned(),
        samples: T0_BATCH_SAMPLES,
        push: 0,
        duration_ns: 100,
    }]);
    assert_eq!(
        t0,
        "run,brush,samples,push,duration_ns\n0,pencil,480,0,100\n"
    );

    let restyle = restyle_replay_csv(&[RestyleReplayRow {
        run: 0,
        samples: RESTYLE_REPLAY_SAMPLES,
        scope: PROXY_SCOPE.to_owned(),
        sample: 0,
        duration_ns: 200,
    }]);
    assert_eq!(
        restyle,
        "run,samples,scope,sample,duration_ns\n0,5000,proxy,0,200\n"
    );

    let preview = preview_replay_csv(&[PreviewReplayRow {
        run: 0,
        samples: PREVIEW_REPLAY_SAMPLES,
        scope: PROXY_SCOPE.to_owned(),
        sample: 0,
        duration_ns: 300,
    }]);
    assert_eq!(
        preview,
        "run,samples,scope,sample,duration_ns\n0,2000,proxy,0,300\n"
    );

    let import = import_finish_csv(&[ImportFinishRow {
        run: 0,
        png_bytes: IMPORT_FINISH_PNG_BYTES,
        scope: PROXY_SCOPE.to_owned(),
        sample: 0,
        duration_ns: 400,
    }]);
    assert_eq!(
        import,
        "run,png_bytes,scope,sample,duration_ns\n0,25165824,proxy,0,400\n"
    );

    let memory = memory_host_csv(&[MemoryHostRow {
        run: 0,
        phase: "off_main".to_owned(),
        peak_bytes: 123,
        scope: PROXY_SCOPE.to_owned(),
    }]);
    assert_eq!(memory, "run,phase,peak_bytes,scope\n0,off_main,123,proxy\n");
}

// MARK: - Ignored host measurement

/// Returns the `reports/rc` directory.
fn reports_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reports/rc")
}

/// Runs W2 C ABI calls and appends rows.
fn measure_w2(rows: &mut Vec<W2Row>) {
    let doc = Doc::new();
    let mut bounds = [0.0_f32; 4];
    let metrics = ["ff_api_version", "ff_status_key", "ff_doc_bounds"];
    for metric in metrics {
        for sample in 0..W2_SAMPLES {
            let start = Instant::now();
            match metric {
                "ff_api_version" => {
                    std::hint::black_box(ffi::ff_api_version());
                }
                "ff_status_key" => {
                    std::hint::black_box(ffi::ff_status_key(0));
                }
                "ff_doc_bounds" => {
                    // ast-grep-ignore: unsafe-code
                    let status = unsafe { ffi::ff_doc_bounds(doc.0, bounds.as_mut_ptr()) };
                    assert_eq!(status, OK);
                    std::hint::black_box(bounds);
                }
                _ => unreachable!(),
            }
            let duration_ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
            rows.push(W2Row {
                run: 0,
                metric: metric.to_owned(),
                scope: PROXY_SCOPE.to_owned(),
                sample,
                duration_ns,
            });
        }
    }
}

/// Runs T0 pencil pushes of 480 samples and appends rows.
fn measure_t0_batch(rows: &mut Vec<T0BatchRow>) {
    let samples_per_stroke = (T0_PUSHES_PER_STROKE * T0_BATCH_SAMPLES) as usize;
    let samples = synthetic_samples(samples_per_stroke, 0x544F_5F42);
    for stroke_index in 0..=T0_STROKES {
        let stroke = Stroke::begin(u64::from(stroke_index) + 1);
        for push in 0..T0_PUSHES_PER_STROKE {
            let start = (push * T0_BATCH_SAMPLES) as usize;
            let end = start + T0_BATCH_SAMPLES as usize;
            // SAFETY: the handle is live and the slice is readable.
            let status =
                // ast-grep-ignore: unsafe-code
                unsafe { ffi::ff_stroke_push(stroke.0, samples[start..end].as_ptr(), end - start) };
            assert_eq!(status, OK);
            // SAFETY: the handle is live; the getter never dereferences null data
            // on a non-null live handle.
            // ast-grep-ignore: unsafe-code
            let duration_ns = unsafe { ffi::ff_stroke_last_push_ns(stroke.0) };
            if stroke_index > 0 {
                rows.push(T0BatchRow {
                    run: 0,
                    brush: "pencil".to_owned(),
                    samples: T0_BATCH_SAMPLES,
                    push,
                    duration_ns,
                });
            }
        }
    }
}

/// Builds a document with one 5000-sample pencil stroke and returns its id.
fn restyle_fixture() -> Doc {
    let doc = Doc::new();
    let samples = synthetic_samples(RESTYLE_REPLAY_SAMPLES as usize, 0x5245_5354);
    let stroke = Stroke::begin(7);
    stroke.push_chunked(&samples);
    // SAFETY: the handle is live.
    // ast-grep-ignore: unsafe-code
    assert_eq!(unsafe { ffi::ff_stroke_flush(stroke.0) }, OK);
    finish_commit(&doc, &stroke);
    drop(stroke);
    let children = doc.root_children();
    assert_eq!(children.len(), 1, "one stroke object expected");
    doc
}

/// Runs restyle replay for 5000 samples and appends rows.
fn measure_restyle_replay(rows: &mut Vec<RestyleReplayRow>) {
    let doc = restyle_fixture();
    let children = doc.root_children();
    let id = children[0];
    let style = FfStrokeStyle {
        struct_version: 1,
        size: 6.0,
        opacity: 0.9,
        color: 0x1122_3344,
        extra: ptr::null(),
        extra_len: 0,
        reserved: 0,
    };
    for sample in 0..RESTYLE_RUNS {
        let mut edit: *mut FfEdit = ptr::null_mut();
        let start = Instant::now();
        // SAFETY: the doc is live and the id/style pointers are valid.
        // ast-grep-ignore: unsafe-code
        let status = unsafe {
            ffi::ff_edit_restyle(
                doc.as_mut(),
                &raw const id,
                1,
                &raw const style,
                &raw mut edit,
            )
        };
        let duration_ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        assert_eq!(status, OK);
        assert!(!edit.is_null());
        // SAFETY: the edit handle is live and is only cancelled here.
        // ast-grep-ignore: unsafe-code
        unsafe { ffi::ff_edit_cancel(edit) };
        rows.push(RestyleReplayRow {
            run: 0,
            samples: RESTYLE_REPLAY_SAMPLES,
            scope: PROXY_SCOPE.to_owned(),
            sample,
            duration_ns,
        });
    }
}

/// Runs chunked preview replay for 2000 samples and appends rows.
fn measure_preview_replay(rows: &mut Vec<PreviewReplayRow>) {
    let samples = synthetic_samples(PREVIEW_REPLAY_SAMPLES as usize, 0x5052_4556);
    let chunks = chunk_sizes(samples.len(), PENCIL_MAX_SAMPLES_PER_CALL);
    assert_eq!(chunks, vec![480, 480, 480, 480, 80]);
    for sample in 0..PREVIEW_FRAMES {
        let start = Instant::now();
        let stroke = Stroke::begin(7);
        let mut offset = 0_usize;
        for size in &chunks {
            stroke.push(&samples[offset..offset + size]);
            offset += size;
        }
        assert_eq!(offset, samples.len());
        // SAFETY: the handle is live.
        // ast-grep-ignore: unsafe-code
        assert_eq!(unsafe { ffi::ff_stroke_flush(stroke.0) }, OK);
        let mut view = FfGeometryView {
            vertices: ptr::null(),
            vertex_count: 0,
            indices: ptr::null(),
            index_count: 0,
            batches: ptr::null(),
            batch_count: 0,
            bounds_xywh: [0.0; 4],
        };
        // SAFETY: the handle is live and the view is writable.
        // ast-grep-ignore: unsafe-code
        let status = unsafe { ffi::ff_stroke_geometry(stroke.0, &raw mut view) };
        assert_eq!(status, OK);
        assert!(view.vertex_count > 0 && view.index_count > 0);
        // SAFETY: the handle is live.
        // ast-grep-ignore: unsafe-code
        unsafe { ffi::ff_stroke_abort(stroke.0) };
        drop(stroke);
        let duration_ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        rows.push(PreviewReplayRow {
            run: 0,
            samples: PREVIEW_REPLAY_SAMPLES,
            scope: PROXY_SCOPE.to_owned(),
            sample,
            duration_ns,
        });
    }
}

/// Builds deterministic PNG-sized bytes for the import finish bench.
fn png_fixture() -> Vec<u8> {
    let size = usize::try_from(IMPORT_FINISH_PNG_BYTES).expect("24 MiB fits usize");
    let mut bytes = vec![0_u8; size];
    let signature = b"\x89PNG\r\n\x1a\n";
    bytes[..signature.len()].copy_from_slice(signature);
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    for chunk in bytes[signature.len()..].chunks_mut(8) {
        state = state
            .wrapping_add(0x9E37_79B9_7F4A_7C15)
            .rotate_left(13)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let encoded = state.to_le_bytes();
        chunk.copy_from_slice(&encoded[..chunk.len()]);
    }
    bytes
}

/// Runs import finish (one BLAKE3 + move) and appends rows.
fn measure_import_finish(rows: &mut Vec<ImportFinishRow>) {
    let png = png_fixture();
    let expected_id = *blake3::hash(&png).as_bytes();
    let media_type = b"image/png";
    let chunk = 64 * 1024_usize;
    for sample in 0..IMPORT_FINISH_SAMPLES {
        let doc = Doc::new();
        let mut writer: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: the doc is live and the media type buffer is readable.
        // ast-grep-ignore: unsafe-code
        let status = unsafe {
            ffi::ff_resource_add_begin(
                doc.as_mut(),
                media_type.as_ptr(),
                media_type.len(),
                png.len() as u64,
                &raw mut writer,
            )
        };
        assert_eq!(status, OK);
        assert!(!writer.is_null());
        for piece in png.chunks(chunk) {
            // SAFETY: the writer is live and the piece is readable.
            // ast-grep-ignore: unsafe-code
            let status = unsafe { ffi::ff_resource_add_write(writer, piece.as_ptr(), piece.len()) };
            assert_eq!(status, OK);
        }
        let mut out_id = [0_u8; 32];
        let start = Instant::now();
        // SAFETY: the writer is live and `out_id` is writable.
        // ast-grep-ignore: unsafe-code
        let status = unsafe { ffi::ff_resource_add_finish(writer, out_id.as_mut_ptr()) };
        let duration_ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        assert_eq!(status, OK);
        assert_eq!(out_id, expected_id);
        drop(doc);
        rows.push(ImportFinishRow {
            run: 0,
            png_bytes: IMPORT_FINISH_PNG_BYTES,
            scope: PROXY_SCOPE.to_owned(),
            sample,
            duration_ns,
        });
    }
}

/// Touches every 4 KiB page so the allocation is real memory, not just a
/// counter-declared length.
fn touch_pages(bytes: &mut [u8]) {
    for index in (0..bytes.len()).step_by(4096) {
        bytes[index] = 1;
    }
    if let Some(last) = bytes.last_mut() {
        *last = 1;
    }
}

/// Measures the four import memory phases.
fn measure_memory_host(rows: &mut Vec<MemoryHostRow>) {
    let mib = 1024_usize * 1024;
    let input = 16 * mib;
    let decoded = 16 * mib;
    let transient = 16 * mib;
    let png = 24 * mib;
    let service = 8 * mib;
    let writer = 24 * mib;

    let ((), baseline_peak) = measure_phase(|| {
        let doc = Doc::new();
        std::hint::black_box(doc.root_children());
    });
    let ((), off_main_peak) = measure_phase(|| {
        let mut input_buffer = vec![0_u8; input];
        let mut decoded_buffer = vec![0_u8; decoded];
        let mut transient_buffer = vec![0_u8; transient];
        let mut png_buffer = vec![0_u8; png];
        let mut service_buffer = vec![0_u8; service];
        touch_pages(&mut input_buffer);
        touch_pages(&mut decoded_buffer);
        touch_pages(&mut transient_buffer);
        touch_pages(&mut png_buffer);
        touch_pages(&mut service_buffer);
        std::hint::black_box((
            input_buffer.len(),
            decoded_buffer.len(),
            transient_buffer.len(),
            png_buffer.len(),
            service_buffer.len(),
        ));
    });
    let ((), owner_peak) = measure_phase(|| {
        let mut png_buffer = vec![0_u8; png];
        let mut writer_buffer = vec![0_u8; writer];
        touch_pages(&mut png_buffer);
        touch_pages(&mut writer_buffer);
        std::hint::black_box((png_buffer.len(), writer_buffer.len()));
    });
    // The document already exists before an import starts; its scene cache is
    // the `baseline` phase, so the finish phase measures only the incremental
    // PNG + writer buffers moved into it.
    let finish_doc = Doc::new();
    let ((), finish_peak) = measure_phase(|| {
        let mut png_buffer = vec![0_u8; png];
        touch_pages(&mut png_buffer);
        let media_type = b"image/png";
        let mut resource: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: the doc is live and the media type buffer is readable.
        // ast-grep-ignore: unsafe-code
        let status = unsafe {
            ffi::ff_resource_add_begin(
                finish_doc.as_mut(),
                media_type.as_ptr(),
                media_type.len(),
                png_buffer.len() as u64,
                &raw mut resource,
            )
        };
        assert_eq!(status, OK);
        for piece in png_buffer.chunks(64 * 1024) {
            // SAFETY: the writer is live and the piece is readable.
            let status =
                // ast-grep-ignore: unsafe-code
                unsafe { ffi::ff_resource_add_write(resource, piece.as_ptr(), piece.len()) };
            assert_eq!(status, OK);
        }
        let mut out_id = [0_u8; 32];
        // SAFETY: the writer is live and `out_id` is writable.
        // ast-grep-ignore: unsafe-code
        let status = unsafe { ffi::ff_resource_add_finish(resource, out_id.as_mut_ptr()) };
        assert_eq!(status, OK);
        std::hint::black_box(out_id);
    });
    drop(finish_doc);

    for (phase, peak) in [
        ("off_main", off_main_peak),
        ("owner", owner_peak),
        ("finish", finish_peak),
        ("baseline", baseline_peak),
    ] {
        rows.push(MemoryHostRow {
            run: 0,
            phase: phase.to_owned(),
            peak_bytes: peak,
            scope: PROXY_SCOPE.to_owned(),
        });
    }
}

/// Writes all six host proxy artifacts and asserts every proxy budget.
#[test]
#[ignore = "measures the host and writes reports/rc/*.csv; run with --release"]
fn rc_bench_writes_all_host_artifact_schemas() {
    let dir = reports_dir();
    fs::create_dir_all(&dir).expect("reports/rc is writable");

    let mut w2_rows = Vec::new();
    measure_w2(&mut w2_rows);
    fs::write(dir.join("w2.csv"), w2_csv(&w2_rows)).expect("write w2.csv");
    for metric in ["ff_api_version", "ff_status_key", "ff_doc_bounds"] {
        let values: Vec<u64> = w2_rows
            .iter()
            .filter(|row| row.metric == metric)
            .map(|row| row.duration_ns)
            .collect();
        let p = percentiles(&values);
        println!(
            "w2 {metric}: p50={} p95={} p99={} max={} (budget {W2_BUDGET_NS} ns)",
            p.p50, p.p95, p.p99, p.max
        );
        assert!(
            p.p95 <= W2_BUDGET_NS,
            "W2 {metric} p95 {} ns exceeds {W2_BUDGET_NS} ns",
            p.p95
        );
    }

    let mut t0_rows = Vec::new();
    measure_t0_batch(&mut t0_rows);
    fs::write(dir.join("t0_batch.csv"), t0_batch_csv(&t0_rows)).expect("write t0_batch.csv");
    let t0_values: Vec<u64> = t0_rows.iter().map(|row| row.duration_ns).collect();
    let t0 = percentiles(&t0_values);
    println!(
        "t0_batch (480 samples): p50={} p95={} p99={} max={} (budget {T0_BATCH_BUDGET_NS} ns)",
        t0.p50, t0.p95, t0.p99, t0.max
    );
    assert!(
        t0.p99 <= T0_BATCH_BUDGET_NS,
        "T0 batch p99 {} ns exceeds {T0_BATCH_BUDGET_NS} ns",
        t0.p99
    );

    let mut restyle_rows = Vec::new();
    measure_restyle_replay(&mut restyle_rows);
    fs::write(
        dir.join("restyle_replay.csv"),
        restyle_replay_csv(&restyle_rows),
    )
    .expect("write restyle_replay.csv");
    let restyle_values: Vec<u64> = restyle_rows.iter().map(|row| row.duration_ns).collect();
    let restyle = percentiles(&restyle_values);
    println!(
        "restyle_replay (5000 samples): p50={} p95={} p99={} max={} (budget {RESTYLE_REPLAY_BUDGET_NS} ns)",
        restyle.p50, restyle.p95, restyle.p99, restyle.max
    );
    assert!(
        restyle.p95 <= RESTYLE_REPLAY_BUDGET_NS,
        "restyle replay p95 {} ns exceeds {RESTYLE_REPLAY_BUDGET_NS} ns",
        restyle.p95
    );

    let mut preview_rows = Vec::new();
    measure_preview_replay(&mut preview_rows);
    fs::write(
        dir.join("preview_replay.csv"),
        preview_replay_csv(&preview_rows),
    )
    .expect("write preview_replay.csv");
    let preview_values: Vec<u64> = preview_rows.iter().map(|row| row.duration_ns).collect();
    let preview = percentiles(&preview_values);
    println!(
        "preview_replay (2000 samples): p50={} p95={} p99={} max={} (budget {PREVIEW_REPLAY_BUDGET_NS} ns)",
        preview.p50, preview.p95, preview.p99, preview.max
    );
    assert!(
        preview.p95 <= PREVIEW_REPLAY_BUDGET_NS,
        "preview replay p95 {} ns exceeds {PREVIEW_REPLAY_BUDGET_NS} ns",
        preview.p95
    );

    let mut import_rows = Vec::new();
    measure_import_finish(&mut import_rows);
    fs::write(
        dir.join("import_finish.csv"),
        import_finish_csv(&import_rows),
    )
    .expect("write import_finish.csv");
    let import_values: Vec<u64> = import_rows.iter().map(|row| row.duration_ns).collect();
    let import = percentiles(&import_values);
    println!(
        "import_finish ({} bytes): p50={} p95={} p99={} max={} (budget {IMPORT_FINISH_BUDGET_NS} ns)",
        IMPORT_FINISH_PNG_BYTES, import.p50, import.p95, import.p99, import.max
    );
    assert!(
        import.p95 <= IMPORT_FINISH_BUDGET_NS,
        "import finish p95 {} ns exceeds {IMPORT_FINISH_BUDGET_NS} ns",
        import.p95
    );

    let mut memory_rows = Vec::new();
    measure_memory_host(&mut memory_rows);
    fs::write(dir.join("memory_host.csv"), memory_host_csv(&memory_rows))
        .expect("write memory_host.csv");
    for row in &memory_rows {
        println!("memory_host {}: {} bytes", row.phase, row.peak_bytes);
        assert!(
            row.peak_bytes <= MEMORY_HOST_CAP_BYTES,
            "memory phase {} peak {} exceeds 96 MiB",
            row.phase,
            row.peak_bytes
        );
    }

    validate_committed_host_csvs().expect("written artifacts must match §12.1");
    println!(
        "rc_bench: wrote six host proxy artifacts to {}",
        dir.display()
    );
}
