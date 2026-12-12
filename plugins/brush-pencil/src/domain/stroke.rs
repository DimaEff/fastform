//! Stroke state and the batch-invariant `push`/`flush` algorithm
//! (`design/46 §3.3`).

#![allow(
    clippy::module_name_repetitions,
    reason = "the module owns `PencilStroke`; the prefix names the brush"
)]
#![allow(
    clippy::similar_names,
    reason = "`smooth_min`/`smooth_max` and `p_prev`/`prev_t` follow `design/46 §3.3`"
)]
#![allow(
    clippy::too_many_lines,
    reason = "`accept` mirrors the algorithm in `design/46 §3.3` step by step"
)]

use alloc::vec::Vec;

use fastform_api::{BrushError, BrushResult, FrameStats, GeometryBuf, Sample};
use fastform_math::Vec2;

use super::filter::clamp01;
use super::params::Params;
use super::taper::{clamp_unit, spacing, width};
use super::tess::{self, Bounds, EmittedPoint};
use super::{MAX_POINTS, MAX_STROKE_SAMPLES, MIN_WIDTH};

/// The live state of one pencil stroke.
///
/// Every field survives between `push` calls; that is exactly what makes the
/// geometry independent of batch boundaries.
pub(crate) struct PencilStroke {
    params: Params,
    color: u32,
    /// Accepted samples, returned as `BrushResult::sample_count`.
    raw: Vec<Sample>,
    /// Emitted ribbon points, kept for the output fade.
    points: Vec<EmittedPoint>,
    /// Smoothed sample positions.
    path: Vec<Vec2>,
    /// The first point, held until a direction is known.
    pending: Option<(Vec2, f32)>,
    /// Distance carried from the previous segment.
    carry: f32,
    /// Accumulated stroke length, in `f64` to keep precision.
    d_prev: f64,
    /// Length of the last emitted point.
    total_d: f64,
    /// Pressure at the last emitted point.
    p_prev: f32,
    /// Width at the last emitted point; sets the next spacing.
    last_w: f32,
    /// Timestamp and sample of the previous input.
    prev_t: u64,
    prev_raw: Sample,
    /// Smoothing alpha; `dt == 0` keeps the previous value.
    alpha: f32,
    started: bool,
    flushed: bool,
    /// Vertices appended over the whole stroke.
    vertex_count: u32,
    bounds: Bounds,
}

impl PencilStroke {
    /// Reserves every buffer once; `push` never grows them.
    pub(crate) fn new(params: Params) -> Self {
        let alpha_byte = params.alpha_byte();
        let color = (params.common.color & 0x00FF_FFFF) | (alpha_byte << 24);
        Self {
            params,
            color,
            raw: Vec::with_capacity(MAX_STROKE_SAMPLES),
            points: Vec::with_capacity(MAX_POINTS),
            path: Vec::with_capacity(MAX_STROKE_SAMPLES),
            pending: None,
            carry: 0.0,
            d_prev: 0.0,
            total_d: 0.0,
            p_prev: 0.0,
            last_w: 0.0,
            prev_t: 0,
            prev_raw: Sample::new(0.0, 0.0, 0.0, 0.0, 0.0, 0),
            alpha: params.smooth_min,
            started: false,
            flushed: false,
            vertex_count: 0,
            bounds: Bounds::empty(),
        }
    }

    /// Appends geometry for one batch; `samples.is_empty()` is the flush.
    pub(crate) fn push(
        &mut self,
        samples: &[Sample],
        out: &mut GeometryBuf<'_>,
    ) -> Result<FrameStats, BrushError> {
        if samples.is_empty() {
            let appended = self.flush(out)?;
            return Ok(FrameStats {
                vertices_appended: appended,
                cpu_micros: 0,
            });
        }
        let before = self.vertex_count;
        for sample in samples {
            self.accept(*sample, out)?;
        }
        Ok(FrameStats {
            vertices_appended: self.vertex_count - before,
            cpu_micros: 0,
        })
    }

    /// Accepts one sample: validation, smoothing, the first point and the
    /// resampling of the segment that ends at it.
    fn accept(&mut self, sample: Sample, out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
        if self.raw.len() >= MAX_STROKE_SAMPLES {
            return Err(limit("stroke_samples"));
        }
        validate_sample(&sample)?;
        if self.started && sample.t_micros < self.prev_t {
            return Err(BrushError::BadParams("t_micros"));
        }
        let pressure = clamp01(sample.pressure);

        if !self.started {
            let smooth = Vec2::new(sample.x, sample.y);
            self.path.push(smooth);
            self.pending = Some((smooth, pressure));
            self.prev_t = sample.t_micros;
            self.prev_raw = sample;
            self.alpha = self.params.smooth_min;
            self.started = true;
            self.raw.push(sample);
            return Ok(());
        }

        let dt = (sample.t_micros - self.prev_t) as f32 / 1_000_000.0;
        if dt > 0.0 {
            let travel = super::filter::distance(
                Vec2::new(self.prev_raw.x, self.prev_raw.y),
                Vec2::new(sample.x, sample.y),
            );
            self.alpha = super::filter::alpha(&self.params, travel / dt);
        }
        let target = Vec2::new(sample.x, sample.y);
        let previous_smooth = self.path.last().copied().unwrap_or(target);
        let smooth = previous_smooth + (target - previous_smooth) * self.alpha;
        self.raw.push(sample);

        if let Some((first_point, first_pressure)) = self.pending {
            let direction = smooth - first_point;
            if direction.length() < 1e-6 {
                self.prev_t = sample.t_micros;
                self.prev_raw = sample;
                return Ok(());
            }
            self.path.push(smooth);
            let first_width = width(&self.params, first_pressure, 0.0);
            self.emit(out, first_point, 0.0, first_width, direction)?;
            self.d_prev = 0.0;
            self.total_d = 0.0;
            self.p_prev = first_pressure;
            self.last_w = first_width;
            self.carry = 0.0;
            self.pending = None;
        } else {
            self.path.push(smooth);
        }

        self.resample(pressure, out)?;
        self.prev_t = sample.t_micros;
        self.prev_raw = sample;
        Ok(())
    }

    /// Walks the segment `path[-2] -> path[-1]`, emitting every due point.
    fn resample(&mut self, pressure: f32, out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
        let count = self.path.len();
        if count < 2 {
            return Ok(());
        }
        let mut seg_start = self.path[count - 2];
        let seg_end = self.path[count - 1];
        let mut p_start = self.p_prev;
        let step = spacing(&self.params, self.last_w);

        loop {
            let segment = seg_end - seg_start;
            let length = segment.length();
            if length < 1e-6 {
                self.carry += length;
                return Ok(());
            }
            let need = step - self.carry;
            if need > length {
                self.carry += length;
                return Ok(());
            }
            let t = if need <= 0.0 { 0.0 } else { need / length };
            let q = seg_start + segment * t;
            let emitted_pressure = p_start + (pressure - p_start) * t;
            let emitted_d = self.d_prev + f64::from(step);
            let emitted_width = width(&self.params, emitted_pressure, emitted_d);
            self.emit(out, q, emitted_d, emitted_width, segment)?;
            self.d_prev = emitted_d;
            self.total_d = emitted_d;
            self.p_prev = emitted_pressure;
            self.last_w = emitted_width;
            self.carry = 0.0;
            seg_start = q;
            p_start = emitted_pressure;
        }
    }

    /// Emits one point, enforcing the point budget.
    fn emit(
        &mut self,
        out: &mut GeometryBuf<'_>,
        q: Vec2,
        d: f64,
        point_width: f32,
        direction: Vec2,
    ) -> Result<(), BrushError> {
        if self.points.len() >= MAX_POINTS {
            return Err(limit("stroke_length"));
        }
        let previous = self.points.last().map(|point| (point.left, point.right));
        let emitted = tess::emit_point(
            out,
            &mut self.bounds,
            self.color,
            previous,
            q,
            d,
            point_width,
            direction,
            self.params.cap_segments,
        )?;
        self.vertex_count += emitted.appended;
        self.points.push(emitted.point);
        Ok(())
    }

    /// Ends the input: a lone point becomes a disc, otherwise apply the output
    /// fade and the output cap.
    fn flush(&mut self, out: &mut GeometryBuf<'_>) -> Result<u32, BrushError> {
        let before = self.vertex_count;
        if let Some((position, pressure)) = self.pending.take() {
            let point_width = width(&self.params, pressure, 0.0);
            let radius = if point_width > MIN_WIDTH {
                point_width * 0.5
            } else {
                MIN_WIDTH * 0.5
            };
            let appended = tess::emit_disc(
                out,
                &mut self.bounds,
                self.color,
                position,
                radius,
                0.0,
                self.params.cap_segments,
            )?;
            self.vertex_count += appended;
            self.flushed = true;
            return Ok(self.vertex_count - before);
        }

        if !self.points.is_empty() {
            self.apply_taper_out(out);
            if let Some(last) = self.points.last().copied() {
                let tangent = Vec2::new(last.normal.y, -last.normal.x);
                let radius = last.width * 0.5;
                let appended = tess::emit_cap(
                    out,
                    &mut self.bounds,
                    self.color,
                    last.p,
                    tangent,
                    radius,
                    self.total_d as f32,
                    self.params.cap_segments,
                    true,
                )?;
                self.vertex_count += appended;
            }
        }
        self.flushed = true;
        Ok(self.vertex_count - before)
    }

    /// Rewrites the tail vertices with the output fade applied.
    fn apply_taper_out(&mut self, out: &mut GeometryBuf<'_>) {
        if self.params.taper_out <= 0.0 {
            return;
        }
        let span = f64::from(self.params.taper_out) * f64::from(self.params.common.size);
        let threshold = self.total_d - span;
        let total_d = self.total_d;
        let color = self.color;
        for point in &mut self.points {
            if point.d <= threshold {
                continue;
            }
            let progress = clamp_unit((total_d - point.d) / span);
            let factor = super::filter::smoothstep(progress as f32);
            let faded = point.width * factor;
            let half = faded * 0.5;
            let left = point.p + point.normal * half;
            let right = point.p - point.normal * half;
            let u = point.d as f32;
            point.width = faded;
            let vertices = out.vertices_mut();
            if let Some(slot) = vertices.get_mut(point.left as usize) {
                *slot = tess::vertex(left, faded, u, 0.0, color);
            }
            if let Some(slot) = vertices.get_mut(point.right as usize) {
                *slot = tess::vertex(right, faded, u, 1.0, color);
            }
        }
    }

    /// Reports the stroke metadata; only valid after a flush.
    pub(crate) fn finish(&self) -> Result<BrushResult, BrushError> {
        if !self.flushed {
            return Err(BrushError::Internal(1));
        }
        Ok(BrushResult {
            bounds: self.bounds.rect(),
            sample_count: u32::try_from(self.raw.len()).unwrap_or(u32::MAX),
            vertex_count: self.vertex_count,
        })
    }

    /// Drops the stroke state; the host geometry is left untouched.
    pub(crate) fn abort(&mut self) {
        self.raw.clear();
        self.points.clear();
        self.path.clear();
        self.pending = None;
    }
}

/// Rejects non-finite fields and a non-zero reserved value.
fn validate_sample(sample: &Sample) -> Result<(), BrushError> {
    let finite = sample.x.is_finite()
        && sample.y.is_finite()
        && sample.pressure.is_finite()
        && sample.tilt_x.is_finite()
        && sample.tilt_y.is_finite()
        && sample._reserved.is_finite();
    if !finite || sample._reserved != 0.0 {
        return Err(BrushError::BadParams("sample"));
    }
    Ok(())
}

/// The frozen M1 `BrushError` has no `LimitExceeded`; the limit name travels in
/// `BadParams`, matching `ErrorCode::LimitExceeded`'s `error.limit` key.
fn limit(name: &'static str) -> BrushError {
    BrushError::BadParams(name)
}
