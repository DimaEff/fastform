//! Width, spacing and the input/output fades (`design/46 §3.3`).

use fastform_math::sqrt;

use super::MIN_WIDTH;
use super::filter::{clamp01, smoothstep};
use super::params::Params;

/// The ribbon width at pressure `pressure` and travelled distance `distance`.
pub(crate) fn width(params: &Params, pressure: f32, distance: f64) -> f32 {
    let pressure = clamp01(pressure);
    let size = params.common.size;
    let mut width = size * (params.w_min_ratio + (1.0 - params.w_min_ratio) * sqrt(pressure));
    if params.taper_in > 0.0 {
        let span = f64::from(params.taper_in) * f64::from(size);
        let progress = clamp_unit(distance / span);
        width *= smoothstep(progress as f32);
    }
    clamp(width, MIN_WIDTH, params.max_width)
}

/// The distance between emitted points for a ribbon of `width`.
pub(crate) fn spacing(params: &Params, width: f32) -> f32 {
    let candidate = width * params.spacing_ratio;
    if candidate > params.min_spacing {
        candidate
    } else {
        params.min_spacing
    }
}

/// Clamps a `f64` progress into `0.0..=1.0`.
pub(crate) fn clamp_unit(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

/// Clamps `value` into `low..=high`.
fn clamp(value: f32, low: f32, high: f32) -> f32 {
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}
