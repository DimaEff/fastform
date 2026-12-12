//! Speed-dependent exponential smoothing (`design/46 §3.3`).

use fastform_math::Vec2;

use super::params::Params;

/// Clamps `value` into `0.0..=1.0`.
pub(crate) fn clamp01(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

/// `t * t * (3 - 2 * t)`: only multiplications and additions.
pub(crate) fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Smoothing alpha for a pen speed in points per second.
///
/// The caller handles `dt == 0` by keeping the previous alpha; a zero speed
/// still maps to `smooth_min`.
pub(crate) fn alpha(params: &Params, speed: f32) -> f32 {
    let ratio = if speed >= params.smooth_speed {
        1.0
    } else {
        speed / params.smooth_speed
    };
    params.smooth_min + (params.smooth_max - params.smooth_min) * ratio
}

/// Euclidean distance between two samples, via the deterministic `sqrt`.
pub(crate) fn distance(from: Vec2, to: Vec2) -> f32 {
    (to - from).length()
}
