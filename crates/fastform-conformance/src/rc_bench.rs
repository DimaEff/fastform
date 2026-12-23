//! Host proxy benchmarks and CSV writers for the M5 release candidates
//! (`design/50 §12.1`).
//!
//! Every artifact has its own header and row type; there is no generic
//! writer. The commands that fill the CSVs live in the ignored integration
//! test `crates/fastform-conformance/tests/rc_bench.rs`. All host rows are
//! marked `proxy` and are never presented as device measurements.

#![allow(
    clippy::cast_precision_loss,
    reason = "the synthetic stream is f32 geometry driven by small integer indices; \
              every cast is bounded by the configured sample count"
)]

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use fastform_api::Sample;

/// `reports/rc/w2.csv`.
pub const W2_HEADER: &str = "run,metric,scope,sample,duration_ns";
/// `reports/rc/t0_batch.csv`.
pub const T0_BATCH_HEADER: &str = "run,brush,samples,push,duration_ns";
/// `reports/rc/restyle_replay.csv`.
pub const RESTYLE_REPLAY_HEADER: &str = "run,samples,scope,sample,duration_ns";
/// `reports/rc/preview_replay.csv`.
pub const PREVIEW_REPLAY_HEADER: &str = "run,samples,scope,sample,duration_ns";
/// `reports/rc/import_finish.csv`.
pub const IMPORT_FINISH_HEADER: &str = "run,png_bytes,scope,sample,duration_ns";
/// `reports/rc/memory_host.csv`.
pub const MEMORY_HOST_HEADER: &str = "run,phase,peak_bytes,scope";

/// The only scope a host proxy artifact may carry.
pub const PROXY_SCOPE: &str = "proxy";

/// W2 C ABI budget (`design/50 §12.1`): 1 microsecond.
pub const W2_BUDGET_NS: u64 = 1_000;
/// T0 batch sample count (`design/50 §12.1`).
pub const T0_BATCH_SAMPLES: u32 = 480;
/// T0 batch p99 budget: 0.8 ms.
pub const T0_BATCH_BUDGET_NS: u64 = 800_000;
/// Restyle replay sample count.
pub const RESTYLE_REPLAY_SAMPLES: u32 = 5_000;
/// Restyle replay p95 budget: 16.7 ms.
pub const RESTYLE_REPLAY_BUDGET_NS: u64 = 16_700_000;
/// Preview replay sample count.
pub const PREVIEW_REPLAY_SAMPLES: u32 = 2_000;
/// Preview replay p95 budget: 4 ms.
pub const PREVIEW_REPLAY_BUDGET_NS: u64 = 4_000_000;
/// Import finish PNG size: the 24 MiB cap from `design/50 §8.4`.
pub const IMPORT_FINISH_PNG_BYTES: u64 = 24 * 1024 * 1024;
/// Import finish p95 budget: 16.7 ms.
pub const IMPORT_FINISH_BUDGET_NS: u64 = 16_700_000;
/// Incremental import memory cap: 96 MiB.
pub const MEMORY_HOST_CAP_BYTES: u64 = 96 * 1024 * 1024;
/// Pencil cost hint (`max_samples_per_call`), the replay chunk size.
pub const PENCIL_MAX_SAMPLES_PER_CALL: usize = 480;

/// One W2 C ABI row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct W2Row {
    /// Run index.
    pub run: u32,
    /// C ABI call label.
    pub metric: String,
    /// Always [`PROXY_SCOPE`].
    pub scope: String,
    /// Sample index within the call.
    pub sample: u32,
    /// Measured call duration in nanoseconds.
    pub duration_ns: u64,
}

/// One T0 batch row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct T0BatchRow {
    /// Run index.
    pub run: u32,
    /// Brush label.
    pub brush: String,
    /// Samples in the batch; always 480.
    pub samples: u32,
    /// Push index within the stroke.
    pub push: u32,
    /// Measured push duration in nanoseconds.
    pub duration_ns: u64,
}

/// One restyle replay row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestyleReplayRow {
    /// Run index.
    pub run: u32,
    /// Replayed samples; always 5000.
    pub samples: u32,
    /// Always [`PROXY_SCOPE`].
    pub scope: String,
    /// Sample index.
    pub sample: u32,
    /// Measured replay duration in nanoseconds.
    pub duration_ns: u64,
}

/// One preview replay row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewReplayRow {
    /// Run index.
    pub run: u32,
    /// Replayed samples; always 2000.
    pub samples: u32,
    /// Always [`PROXY_SCOPE`].
    pub scope: String,
    /// Sample index.
    pub sample: u32,
    /// Measured replay duration in nanoseconds.
    pub duration_ns: u64,
}

/// One import finish row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportFinishRow {
    /// Run index.
    pub run: u32,
    /// PNG byte count of the imported resource.
    pub png_bytes: u64,
    /// Always [`PROXY_SCOPE`].
    pub scope: String,
    /// Sample index.
    pub sample: u32,
    /// Measured finish duration in nanoseconds.
    pub duration_ns: u64,
}

/// One host memory row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryHostRow {
    /// Run index.
    pub run: u32,
    /// Phase: `baseline`, `off_main`, `owner` or `finish`.
    pub phase: String,
    /// Peak incremental bytes in this phase.
    pub peak_bytes: u64,
    /// Always [`PROXY_SCOPE`].
    pub scope: String,
}

/// Serializes W2 rows with [`W2_HEADER`].
#[must_use]
pub fn w2_csv(rows: &[W2Row]) -> String {
    let mut csv = String::with_capacity(W2_HEADER.len() + 1 + rows.len() * 48);
    csv.push_str(W2_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{}",
            row.run, row.metric, row.scope, row.sample, row.duration_ns
        );
    }
    csv
}

/// Serializes T0 batch rows with [`T0_BATCH_HEADER`].
#[must_use]
pub fn t0_batch_csv(rows: &[T0BatchRow]) -> String {
    let mut csv = String::with_capacity(T0_BATCH_HEADER.len() + 1 + rows.len() * 40);
    csv.push_str(T0_BATCH_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{}",
            row.run, row.brush, row.samples, row.push, row.duration_ns
        );
    }
    csv
}

/// Serializes restyle replay rows with [`RESTYLE_REPLAY_HEADER`].
#[must_use]
pub fn restyle_replay_csv(rows: &[RestyleReplayRow]) -> String {
    let mut csv = String::with_capacity(RESTYLE_REPLAY_HEADER.len() + 1 + rows.len() * 48);
    csv.push_str(RESTYLE_REPLAY_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{}",
            row.run, row.samples, row.scope, row.sample, row.duration_ns
        );
    }
    csv
}

/// Serializes preview replay rows with [`PREVIEW_REPLAY_HEADER`].
#[must_use]
pub fn preview_replay_csv(rows: &[PreviewReplayRow]) -> String {
    let mut csv = String::with_capacity(PREVIEW_REPLAY_HEADER.len() + 1 + rows.len() * 48);
    csv.push_str(PREVIEW_REPLAY_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{}",
            row.run, row.samples, row.scope, row.sample, row.duration_ns
        );
    }
    csv
}

/// Serializes import finish rows with [`IMPORT_FINISH_HEADER`].
#[must_use]
pub fn import_finish_csv(rows: &[ImportFinishRow]) -> String {
    let mut csv = String::with_capacity(IMPORT_FINISH_HEADER.len() + 1 + rows.len() * 56);
    csv.push_str(IMPORT_FINISH_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{}",
            row.run, row.png_bytes, row.scope, row.sample, row.duration_ns
        );
    }
    csv
}

/// Serializes host memory rows with [`MEMORY_HOST_HEADER`].
#[must_use]
pub fn memory_host_csv(rows: &[MemoryHostRow]) -> String {
    let mut csv = String::with_capacity(MEMORY_HOST_HEADER.len() + 1 + rows.len() * 48);
    csv.push_str(MEMORY_HOST_HEADER);
    csv.push('\n');
    for row in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{}",
            row.run, row.phase, row.peak_bytes, row.scope
        );
    }
    csv
}

/// Splits `samples` into calls of at most `max_per_call` samples.
///
/// Used for chunked preview replay and as the shared chunking contract for
/// restyle replay; the final chunk carries the remainder.
#[must_use]
pub fn chunk_sizes(samples: usize, max_per_call: usize) -> Vec<usize> {
    let cap = max_per_call.max(1);
    let mut sizes = Vec::new();
    let mut remaining = samples;
    while remaining > 0 {
        let take = remaining.min(cap);
        sizes.push(take);
        remaining -= take;
    }
    sizes
}

/// Deterministic synthetic samples for host proxy measurements.
///
/// The stream mirrors the push benchmark's triangle-wave geometry so every
/// replay sees realistic pencil input without reading a clock or a fixture.
#[must_use]
pub fn synthetic_samples(count: usize, seed: u64) -> Vec<Sample> {
    let mut rng = Rng::new(seed);
    let interval_us = (1_000_000_u64 / u64::from(T0_BATCH_SAMPLES)).max(1);
    let origin_y = 256.0 * rng.unit();
    let amplitude = 128.0 + 384.0 * rng.unit();
    let pressure_bias = 0.15 + 0.25 * rng.unit();
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        let index_u64 = index as u64;
        let y = origin_y + amplitude * (triangle(index_u64, 4_096) - 0.5);
        let pressure = (pressure_bias + 0.6 * triangle(index_u64, 1_024)).clamp(0.0, 1.0);
        samples.push(Sample::new(
            index as f32,
            y,
            pressure,
            0.0,
            0.0,
            index_u64.saturating_mul(interval_us),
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
