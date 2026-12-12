//! Push benchmark: deterministic sample stream, CSV rows, percentiles and
//! baseline comparison (`design/46 §4.2–4.3`).
//!
//! The module is deliberately host-agnostic: it never reads a clock itself.
//! [`run`] asks a [`Clock`] for the timestamps around each `push`, so the
//! `#[ignore]` harness in `tests/push_bench.rs` can pass `std::time::Instant`
//! while this `no_std` crate stays buildable for the bare target.
//!
//! Only CPU time inside `BrushEngine::push` is measured: no FFI copy, no
//! Metal, no compositor (`design/46 §4.3`). Host numbers are a proxy for the
//! device gate.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the synthetic stream is f32 geometry driven by small integer indices; \
              every cast is bounded by the configured sample count"
)]

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

use fastform_api::{
    BrushEngine, BrushError, BrushParams, CommonBrushParams, GeometryBuf, Sample, Vertex,
};

use crate::geometry::{MAX_INDICES, MAX_VERTICES};

/// The `push` budget for 480 samples (`design/46 §4.2`), in nanoseconds.
pub const PUSH_BUDGET_NS: u64 = 800_000;

/// The sample-rate modes measured by the harness: 120, 240 and 480 Hz.
pub const MODES: [u32; 3] = [120, 240, 480];

/// The CSV header of one measured `push` row.
pub const BENCH_HEADER: &str = "run,target,stroke,push,samples,duration_ns";

/// The CSV header of the baseline snapshot.
pub const BASELINE_HEADER: &str = "mode,target,p50_ns,p95_ns,p99_ns,count";

/// Shape of one benchmark cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BenchConfig {
    /// Measured strokes per run.
    pub strokes: u32,
    /// `push` calls per stroke.
    pub pushes_per_stroke: u32,
    /// Samples in one `push` batch; also the synthetic sample rate in Hz.
    pub samples_per_push: u32,
    /// Strokes run before measurement to warm caches and buffers.
    pub warmup_strokes: u32,
    /// Repetitions of the measured cell.
    pub runs: u32,
    /// Seed of the deterministic sample stream.
    pub seed: u64,
}

impl Default for BenchConfig {
    /// The M2 cell: 100 strokes × 100 pushes × 480 samples, ten warm-up
    /// strokes, one run (`design/46 §4.3`).
    fn default() -> Self {
        Self {
            strokes: 100,
            pushes_per_stroke: 100,
            samples_per_push: 480,
            warmup_strokes: 10,
            runs: 1,
            seed: 0x005E_ED0F_FA57,
        }
    }
}

impl BenchConfig {
    /// The default cell at one sample-rate mode.
    #[must_use]
    pub fn mode(samples_per_push: u32) -> Self {
        Self {
            samples_per_push,
            ..Self::default()
        }
    }

    /// The number of measured `push` rows this configuration produces.
    #[must_use]
    pub fn row_count(&self) -> u64 {
        u64::from(self.runs) * u64::from(self.strokes) * u64::from(self.pushes_per_stroke)
    }
}

/// A monotonic nanosecond clock supplied by the host.
pub trait Clock {
    /// Returns the current monotonic time in nanoseconds.
    fn now_ns(&self) -> u64;
}

/// One measured `push` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushSample {
    /// Repetition index.
    pub run: u32,
    /// Target triple the numbers came from.
    pub target: String,
    /// Stroke index inside the run.
    pub stroke: u32,
    /// `push` index inside the stroke.
    pub push: u32,
    /// Samples in this batch.
    pub samples: u32,
    /// CPU duration of the measured `push`, in nanoseconds.
    pub duration_ns: u64,
}

/// Nearest-rank percentiles plus the extremes of one cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Percentiles {
    /// 50th percentile.
    pub p50: u64,
    /// 95th percentile.
    pub p95: u64,
    /// 99th percentile.
    pub p99: u64,
    /// Smallest measurement.
    pub min: u64,
    /// Largest measurement.
    pub max: u64,
    /// Number of measurements.
    pub count: usize,
}

/// One row of the baseline snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaselineRow {
    /// Sample-rate mode, for example `480hz`.
    pub mode: String,
    /// Target triple the baseline was recorded on.
    pub target: String,
    /// 50th percentile in nanoseconds.
    pub p50_ns: u64,
    /// 95th percentile in nanoseconds.
    pub p95_ns: u64,
    /// 99th percentile in nanoseconds.
    pub p99_ns: u64,
    /// Number of measurements.
    pub count: u64,
}

/// Why a baseline snapshot could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BaselineError {
    /// The header is not exactly [`BASELINE_HEADER`].
    Header,
    /// A data row has the wrong number of fields or a non-numeric value.
    Row {
        /// One-based line number in the input.
        line: usize,
    },
}

/// Returns the deterministic synthetic stream: one sample vector per stroke.
#[must_use]
pub fn stream(config: &BenchConfig) -> Vec<Vec<Sample>> {
    (0..config.strokes)
        .map(|stroke| samples_for_stroke(config, stroke))
        .collect()
}

/// Runs the measured cells and returns one row per `push`.
///
/// `target` is the triple the host reports for the CSV; the library never
/// branches on the compilation target itself.
///
/// Warm-up strokes are driven through the same path but are not recorded.
/// A brush that reports a stroke limit is restarted so the cell always
/// produces exactly `runs × strokes × pushes_per_stroke` rows.
///
/// # Panics
///
/// Panics when the brush rejects the synthetic parameters or reports an
/// unexpected error: a benchmark must fail loudly instead of silently
/// measuring an error path.
#[must_use]
pub fn run(
    config: &BenchConfig,
    engine: &dyn BrushEngine,
    clock: &dyn Clock,
    target: &str,
) -> Vec<PushSample> {
    let common = CommonBrushParams {
        size: 4.0,
        opacity: 1.0,
        color: 0x1122_3344,
        _reserved: 0,
    };
    let params = BrushParams { common, extra: &[] };
    let batch = usize::try_from(config.samples_per_push.max(1)).unwrap_or(1);
    let mut vertices = vec![empty_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let target = target.to_string();
    let mut rows = Vec::with_capacity(usize::try_from(config.row_count()).unwrap_or(0));

    let measured =
        (0..config.runs).flat_map(|run| (0..config.strokes).map(move |stroke| (Some(run), stroke)));
    let warmup =
        (0..config.warmup_strokes).map(|offset| (None, config.strokes.saturating_add(offset)));
    for (run_index, stroke_index) in warmup.chain(measured) {
        let samples = samples_for_stroke(config, stroke_index);
        let mut stroke = engine
            .create(&params, config.seed)
            .expect("the benchmark parameters are valid for the brush");
        for (push_index, chunk) in samples.chunks(batch).enumerate() {
            let start = clock.now_ns();
            let mut outcome = stroke.push(chunk, &mut out);
            let end = clock.now_ns();
            if matches!(outcome, Err(BrushError::LimitExceeded { .. })) {
                // The pencil caps a single stroke's samples and points. A
                // fresh stroke keeps the cell at `pushes_per_stroke` rows
                // while still measuring a warm `push` path.
                stroke.abort();
                out.clear();
                stroke = engine
                    .create(&params, config.seed)
                    .expect("the benchmark parameters are valid for the brush");
                let retry_start = clock.now_ns();
                outcome = stroke.push(chunk, &mut out);
                let retry_end = clock.now_ns();
                match outcome {
                    Ok(_) => {
                        if let Some(run) = run_index {
                            rows.push(row(
                                run,
                                &target,
                                stroke_index,
                                push_index,
                                chunk.len(),
                                retry_end.saturating_sub(retry_start),
                            ));
                        }
                    }
                    Err(error) => panic!("the brush rejected a benchmark batch: {error:?}"),
                }
            } else if let Err(error) = outcome {
                panic!("the brush rejected a benchmark batch: {error:?}");
            } else if let Some(run) = run_index {
                rows.push(row(
                    run,
                    &target,
                    stroke_index,
                    push_index,
                    chunk.len(),
                    end.saturating_sub(start),
                ));
            }
            out.clear();
        }
        let _ = stroke.push(&[], &mut out);
        let _ = stroke.finish();
        out.clear();
    }
    rows
}

/// Builds one CSV row, narrowing the chunk length for the report.
fn row(
    run: u32,
    target: &str,
    stroke: u32,
    push: usize,
    samples: usize,
    duration_ns: u64,
) -> PushSample {
    PushSample {
        run,
        target: target.to_string(),
        stroke,
        push: u32::try_from(push).unwrap_or(u32::MAX),
        samples: u32::try_from(samples).unwrap_or(u32::MAX),
        duration_ns,
    }
}

/// Serializes measured rows to CSV with [`BENCH_HEADER`].
#[must_use]
pub fn to_csv(rows: &[PushSample]) -> String {
    let mut csv = String::with_capacity(BENCH_HEADER.len() + 1 + rows.len() * 48);
    csv.push_str(BENCH_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{}",
            row.run, row.target, row.stroke, row.push, row.samples, row.duration_ns
        );
    }
    csv
}

/// Computes nearest-rank percentiles.
#[must_use]
pub fn percentiles(values: &[u64]) -> Percentiles {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let count = sorted.len();
    let Some(last) = count.checked_sub(1) else {
        return Percentiles::default();
    };
    let at = |percent: u64| -> u64 {
        let total = count as u64;
        let rank = (percent * total).div_ceil(100).max(1);
        let index = usize::try_from(rank - 1).unwrap_or(0).min(last);
        sorted[index]
    };
    Percentiles {
        p50: at(50),
        p95: at(95),
        p99: at(99),
        min: sorted[0],
        max: sorted[last],
        count,
    }
}

/// Returns `"ok"` at or below the threshold and `"exceeded"` above it.
#[must_use]
pub fn verdict(p99_ns: u64, threshold_ns: u64) -> &'static str {
    if p99_ns <= threshold_ns {
        "ok"
    } else {
        "exceeded"
    }
}

/// Returns the filename mode label, for example `480hz`.
#[must_use]
pub fn mode_label(samples_per_push: u32) -> String {
    format!("{samples_per_push}hz")
}

/// Serializes baseline rows to CSV with [`BASELINE_HEADER`], sorted by mode.
#[must_use]
pub fn baseline_csv(rows: &[BaselineRow]) -> String {
    let mut sorted: Vec<&BaselineRow> = rows.iter().collect();
    sorted.sort_by(|left, right| {
        left.mode
            .cmp(&right.mode)
            .then_with(|| left.target.cmp(&right.target))
    });
    let mut csv = String::with_capacity(BASELINE_HEADER.len() + 1 + sorted.len() * 48);
    csv.push_str(BASELINE_HEADER);
    csv.push('\n');
    for row in sorted {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{}",
            row.mode, row.target, row.p50_ns, row.p95_ns, row.p99_ns, row.count
        );
    }
    csv
}

/// Parses a baseline snapshot.
///
/// # Errors
///
/// Returns [`BaselineError::Header`] when the header is not exactly
/// [`BASELINE_HEADER`] and [`BaselineError::Row`] for a malformed data row.
pub fn parse_baseline_csv(text: &str) -> Result<Vec<BaselineRow>, BaselineError> {
    let mut lines = text.lines();
    match lines.next() {
        Some(header) if header.trim_end_matches('\r') == BASELINE_HEADER => {}
        _ => return Err(BaselineError::Header),
    }
    let mut rows = Vec::new();
    for (offset, line) in lines.enumerate() {
        let line_number = offset + 2;
        let mut fields = line.split(',');
        let mode = fields
            .next()
            .ok_or(BaselineError::Row { line: line_number })?;
        let target = fields
            .next()
            .ok_or(BaselineError::Row { line: line_number })?;
        let p50_ns = number(fields.next(), line_number)?;
        let p95_ns = number(fields.next(), line_number)?;
        let p99_ns = number(fields.next(), line_number)?;
        let count = number(fields.next(), line_number)?;
        if mode.is_empty() || target.is_empty() || fields.next().is_some() {
            return Err(BaselineError::Row { line: line_number });
        }
        rows.push(BaselineRow {
            mode: mode.to_string(),
            target: target.to_string(),
            p50_ns,
            p95_ns,
            p99_ns,
            count,
        });
    }
    Ok(rows)
}

/// Parses one numeric baseline field.
fn number(field: Option<&str>, line: usize) -> Result<u64, BaselineError> {
    field
        .ok_or(BaselineError::Row { line })?
        .parse::<u64>()
        .map_err(|_| BaselineError::Row { line })
}

/// Compares the current p99 with the baseline p99.
#[must_use]
pub fn compare_p99(current_ns: u64, baseline_ns: u64) -> &'static str {
    use core::cmp::Ordering;
    match current_ns.cmp(&baseline_ns) {
        Ordering::Less => "better",
        Ordering::Equal => "equal",
        Ordering::Greater => "worse",
    }
}

/// An all-zero vertex for the reusable host buffer.
const fn empty_vertex() -> Vertex {
    Vertex {
        pos: [0.0, 0.0],
        width: 0.0,
        uv: [0.0, 0.0],
        color: 0,
    }
}

/// Builds the samples of one stroke.
///
/// Each stroke is a long, gently curving line: the x advance is constant, the
/// y offset is a triangle wave and the pressure is a slower triangle wave.
/// The seed shifts the wave amplitude and phase, so a different seed yields a
/// different — still deterministic — stream.
fn samples_for_stroke(config: &BenchConfig, stroke: u32) -> Vec<Sample> {
    let count = usize::try_from(config.pushes_per_stroke).unwrap_or(0)
        * usize::try_from(config.samples_per_push).unwrap_or(0);
    let mut rng = Rng::new(
        config
            .seed
            .wrapping_add(u64::from(stroke).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
    );
    let rate = u64::from(config.samples_per_push.max(1));
    let interval_us = (1_000_000 / rate).max(1);
    let origin_x = f32::from(u16::try_from(stroke % 128).unwrap_or(0)) * 16_384.0;
    let origin_y = 256.0 * rng.unit();
    let amplitude = 128.0 + 384.0 * rng.unit();
    let pressure_bias = 0.15 + 0.25 * rng.unit();
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        let index = u64::try_from(index).unwrap_or(u64::MAX);
        let y = origin_y + amplitude * (triangle(index, 4_096) - 0.5);
        let pressure = (pressure_bias + 0.6 * triangle(index, 1_024)).clamp(0.0, 1.0);
        samples.push(Sample::new(
            origin_x + index as f32,
            y,
            pressure,
            0.0,
            0.0,
            index.saturating_mul(interval_us),
        ));
    }
    samples
}

/// A triangle wave in `0.0..=1.0` with the given period in samples.
fn triangle(index: u64, period: u64) -> f32 {
    let period = period.max(2);
    let half = period / 2;
    let phase = index % period;
    let rising = if phase < half { phase } else { period - phase };
    rising as f32 / half as f32
}

/// `SplitMix64`: a tiny deterministic generator with no allocation.
struct Rng(u64);

impl Rng {
    /// Seeds the generator.
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Returns the next 64-bit value.
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// Returns a value in `0.0..1.0` with 24 bits of precision.
    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BASELINE_HEADER, BENCH_HEADER, BaselineError, BaselineRow, BenchConfig, Clock, PushSample,
        baseline_csv, compare_p99, parse_baseline_csv, percentiles, stream, to_csv, verdict,
    };
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use fastform_api::{
        BrushEngine, BrushError, BrushInfo, BrushParams, BrushResult, BrushStroke, CostHint,
        FrameStats, GeometryBuf, PluginIdRef, Rect, Sample, Vertex,
    };

    /// The bit pattern of one stream, used to compare exact `f32` values.
    type StrokeBits = Vec<Vec<(u32, u32, u32, u32, u32, u64)>>;

    fn fixture_rows(strokes: u32, pushes: u32) -> Vec<PushSample> {
        let mut rows = Vec::new();
        for stroke in 0..strokes {
            for push in 0..pushes {
                rows.push(PushSample {
                    run: 0,
                    target: String::from("aarch64-apple-darwin"),
                    stroke,
                    push,
                    samples: 480,
                    duration_ns: 1_000,
                });
            }
        }
        rows
    }

    #[test]
    fn csv_has_the_contract_header_and_one_row_per_push() {
        let rows = fixture_rows(2, 3);
        let csv = to_csv(&rows);
        assert_eq!(csv.lines().next().unwrap(), BENCH_HEADER);
        assert_eq!(csv.lines().count(), 1 + 6);
        assert_eq!(
            csv.lines().nth(1).unwrap(),
            "0,aarch64-apple-darwin,0,0,480,1000"
        );
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        let values = (1..=100).collect::<Vec<_>>();
        let p = percentiles(&values);
        assert_eq!((p.p50, p.p95, p.p99), (50, 95, 99));
        assert_eq!((p.min, p.max, p.count), (1, 100, 100));
    }

    #[test]
    fn percentiles_of_one_value_and_of_none_are_defined() {
        let one = percentiles(&[7]);
        assert_eq!((one.p50, one.p95, one.p99, one.count), (7, 7, 7, 1));
        let none = percentiles(&[]);
        assert_eq!((none.p50, none.p99, none.count), (0, 0, 0));
    }

    #[test]
    fn verdict_is_ok_at_the_threshold_and_exceeded_above() {
        assert_eq!(verdict(800_000, 800_000), "ok");
        assert_eq!(verdict(800_001, 800_000), "exceeded");
    }

    #[test]
    fn stream_is_deterministic_for_the_same_seed() {
        let config = BenchConfig {
            strokes: 3,
            pushes_per_stroke: 2,
            samples_per_push: 120,
            warmup_strokes: 0,
            runs: 1,
            seed: 0x5EED,
        };
        let first = stream(&config);
        let second = stream(&config);
        assert_eq!(first, second);
        assert_eq!(first.len(), 3);
        assert_eq!(first[0].len(), 240);
        let bits = |rows: &[Vec<Sample>]| -> StrokeBits {
            rows.iter()
                .map(|stroke| {
                    stroke
                        .iter()
                        .map(|sample| {
                            (
                                sample.x.to_bits(),
                                sample.y.to_bits(),
                                sample.pressure.to_bits(),
                                sample.tilt_x.to_bits(),
                                sample.tilt_y.to_bits(),
                                sample.t_micros,
                            )
                        })
                        .collect()
                })
                .collect()
        };
        assert_eq!(bits(&first), bits(&second));
    }

    #[test]
    fn stream_changes_when_the_seed_changes() {
        let mut config = BenchConfig {
            strokes: 1,
            pushes_per_stroke: 1,
            samples_per_push: 120,
            warmup_strokes: 0,
            runs: 1,
            seed: 1,
        };
        let first = stream(&config);
        config.seed = 2;
        let second = stream(&config);
        assert_ne!(first, second);
    }

    /// A stroke that accepts every sample and emits one vertex per sample.
    struct CountingStroke;

    impl BrushStroke for CountingStroke {
        fn push(
            &mut self,
            samples: &[Sample],
            out: &mut GeometryBuf<'_>,
        ) -> Result<FrameStats, BrushError> {
            for sample in samples {
                out.push_vertex(Vertex {
                    pos: [sample.x, sample.y],
                    width: 1.0,
                    uv: [0.0, 0.0],
                    color: 0,
                })
                .map_err(|_| BrushError::BufferFull(1))?;
            }
            out.push_index(0).map_err(|_| BrushError::BufferFull(1))?;
            Ok(FrameStats {
                vertices_appended: u32::try_from(samples.len()).unwrap_or(u32::MAX),
                cpu_micros: 0,
            })
        }

        fn restyle(&mut self, _out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
            Err(BrushError::Unsupported)
        }

        fn finish(self: Box<Self>) -> Result<BrushResult, BrushError> {
            Ok(BrushResult {
                bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
                sample_count: 0,
                vertex_count: 0,
            })
        }

        fn abort(&mut self) {}
    }

    /// A brush that creates [`CountingStroke`] instances.
    struct CountingEngine;

    impl BrushEngine for CountingEngine {
        fn id(&self) -> PluginIdRef<'_> {
            PluginIdRef("test.counting")
        }

        fn info(&self) -> BrushInfo<'_> {
            BrushInfo {
                name: "Counting",
                icon: &[],
                params_schema: "{}",
            }
        }

        fn cost_hint(&self) -> CostHint {
            CostHint {
                ns_per_sample: 1,
                max_samples_per_call: 480,
                restyle_is_cheap: false,
                allocates_in_push: false,
            }
        }

        fn create(
            &self,
            _params: &BrushParams<'_>,
            _seed: u64,
        ) -> Result<Box<dyn BrushStroke>, BrushError> {
            Ok(Box::new(CountingStroke))
        }
    }

    /// A clock frozen at zero, so every measured duration is exactly zero.
    struct ZeroClock;

    impl Clock for ZeroClock {
        fn now_ns(&self) -> u64 {
            0
        }
    }

    #[test]
    fn ten_thousand_measurements_have_one_row_each() {
        let config = BenchConfig {
            strokes: 100,
            pushes_per_stroke: 100,
            samples_per_push: 480,
            warmup_strokes: 0,
            runs: 1,
            seed: 0x5EED,
        };
        let rows = super::run(&config, &CountingEngine, &ZeroClock, "aarch64-apple-darwin");
        assert_eq!(rows.len(), 10_000);
        assert!(rows.iter().all(|row| row.target == "aarch64-apple-darwin"));
        assert!(
            rows.iter()
                .all(|row| row.duration_ns == 0 && row.samples == 480)
        );
        assert!(
            rows.iter()
                .enumerate()
                .all(|(index, row)| usize::try_from(row.push).unwrap() == index % 100)
        );
    }

    #[test]
    fn baseline_csv_round_trips_and_compares() {
        let rows = vec![
            BaselineRow {
                mode: String::from("480hz"),
                target: String::from("aarch64-apple-darwin"),
                p50_ns: 100,
                p95_ns: 200,
                p99_ns: 300,
                count: 10_000,
            },
            BaselineRow {
                mode: String::from("120hz"),
                target: String::from("aarch64-apple-darwin"),
                p50_ns: 10,
                p95_ns: 20,
                p99_ns: 30,
                count: 10_000,
            },
        ];
        let csv = baseline_csv(&rows);
        assert_eq!(csv.lines().next().unwrap(), BASELINE_HEADER);
        assert_eq!(csv.lines().count(), 3);
        assert!(csv.lines().nth(1).unwrap().starts_with("120hz,"));
        let parsed = parse_baseline_csv(&csv).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].mode, "120hz");
        assert_eq!(parsed[1].p99_ns, 300);
        assert_eq!(compare_p99(250, 300), "better");
        assert_eq!(compare_p99(300, 300), "equal");
        assert_eq!(compare_p99(301, 300), "worse");
    }

    #[test]
    fn baseline_parser_rejects_a_bad_header_and_a_bad_row() {
        let bad_header = parse_baseline_csv("mode,p99\n");
        assert_eq!(bad_header, Err(BaselineError::Header));
        let bad_row = parse_baseline_csv(
            "mode,target,p50_ns,p95_ns,p99_ns,count\n120hz,target,1,2,three,4\n",
        );
        assert_eq!(bad_row, Err(BaselineError::Row { line: 2 }));
    }
}
