//! Pure geometry and rules of the pencil; no host, I/O, clocks or randomness.

pub(crate) mod filter;
pub(crate) mod params;
pub(crate) mod stroke;
pub(crate) mod taper;
pub(crate) mod tess;

#[cfg(test)]
mod tests;

/// The largest number of samples accepted by one stroke (`design/46 §3.2`).
pub(crate) const MAX_STROKE_SAMPLES: usize = 16_384;

/// The largest number of emitted ribbon points (`design/46 §3.2`).
///
/// Two vertices per point plus two 10-vertex cap fans stay within
/// `MAX_VERTICES`: `2 * 32_758 + 20 == 65_536`.
pub(crate) const MAX_POINTS: usize = 32_758;

/// The lower width clamp, in points (`design/46 §3.2`).
pub(crate) const MIN_WIDTH: f32 = 0.25;
