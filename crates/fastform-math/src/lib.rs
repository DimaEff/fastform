#![no_std]
#![forbid(unsafe_code)]

//! Deterministic, allocation-free math for `FastForm`.
//!
//! Every transcendental function wraps the soft-float implementation from
//! `libm` (built without the `arch` feature), so the result bits do not depend
//! on the target architecture. Direct `f32::sin`/`f32::cos`/`f32::powf`/
//! `f32::powi` calls in `api`, `math` and `core` are forbidden by
//! `design/41 §7.3` and `clippy.toml`; those crates call the wrappers here
//! instead. `sqrt` is correctly rounded by IEEE 754, but it still goes through
//! this module so there is one path to audit.

use core::ops::{Add, Div, Mul, Sub};

/// Archimedes' constant, `π`, as an `f32`.
pub const PI: f32 = core::f32::consts::PI;

/// Square root of `x`.
///
/// Returns `NaN` for negative finite input and for negative infinity.
#[must_use]
pub fn sqrt(x: f32) -> f32 {
    libm::sqrtf(x)
}

/// Sine of `x` radians.
///
/// Returns `NaN` for an infinite argument.
#[must_use]
pub fn sin(x: f32) -> f32 {
    libm::sinf(x)
}

/// Cosine of `x` radians.
///
/// Returns `NaN` for an infinite argument.
#[must_use]
pub fn cos(x: f32) -> f32 {
    libm::cosf(x)
}

/// `x` raised to the power `y`.
///
/// Follows the C `powf` special cases: `pow(NaN, 0)` and `pow(1, NaN)` are
/// `1.0`, and a negative base with a non-integer exponent is `NaN`.
#[must_use]
pub fn pow(x: f32, y: f32) -> f32 {
    libm::powf(x, y)
}

/// Absolute value of `x`; `abs(-0.0)` is `+0.0`.
#[must_use]
pub fn abs(x: f32) -> f32 {
    libm::fabsf(x)
}

/// Smaller of `x` and `y`, ignoring a single `NaN` operand.
#[must_use]
pub fn min(x: f32, y: f32) -> f32 {
    libm::fminf(x, y)
}

/// Larger of `x` and `y`, ignoring a single `NaN` operand.
#[must_use]
pub fn max(x: f32, y: f32) -> f32 {
    libm::fmaxf(x, y)
}

/// Largest integer less than or equal to `x`.
#[must_use]
pub fn floor(x: f32) -> f32 {
    libm::floorf(x)
}

/// Smallest integer greater than or equal to `x`.
#[must_use]
pub fn ceil(x: f32) -> f32 {
    libm::ceilf(x)
}

/// Nearest integer to `x`, with halves rounded away from zero.
#[must_use]
pub fn round(x: f32) -> f32 {
    libm::roundf(x)
}

/// A two-dimensional vector.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec2 {
    /// Horizontal component.
    pub x: f32,
    /// Vertical component.
    pub y: f32,
}

impl Vec2 {
    /// The zero vector.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// Creates a vector from its components.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// Dot product of `self` and `other`.
    #[must_use]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    /// Squared length, without the square root.
    #[must_use]
    pub fn length_squared(self) -> f32 {
        self.dot(self)
    }

    /// Euclidean length, via the deterministic [`sqrt`].
    #[must_use]
    pub fn length(self) -> f32 {
        sqrt(self.length_squared())
    }
}

impl Add for Vec2 {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }
}

impl Sub for Vec2 {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
}

impl Mul<f32> for Vec2 {
    type Output = Self;

    fn mul(self, scalar: f32) -> Self {
        Self::new(self.x * scalar, self.y * scalar)
    }
}

impl Div<f32> for Vec2 {
    type Output = Self;

    fn div(self, scalar: f32) -> Self {
        Self::new(self.x / scalar, self.y / scalar)
    }
}

/// An axis-aligned rectangle in parent coordinates.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width; never negative in a valid document.
    pub w: f32,
    /// Height; never negative in a valid document.
    pub h: f32,
}

impl Rect {
    /// Creates a rectangle from its origin and size.
    ///
    /// The non-negative `w`/`h` invariant is checked where the rectangle
    /// enters the document, not here: this is the shape constructor.
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Whether the rectangle covers no area.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.w == 0.0 || self.h == 0.0
    }
}

/// A 2×3 affine transform laid out as `[a b tx; c d ty]`.
///
/// A point `(x, y)` maps to
/// `(a·x + b·y + tx, c·x + d·y + ty)`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat2x3 {
    /// Six coefficients in row-major order: `[a, b, tx, c, d, ty]`.
    pub m: [f32; 6],
}

impl Mat2x3 {
    /// The identity transform.
    pub const IDENTITY: Self = Self {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    };

    /// Creates a transform from its six coefficients.
    #[must_use]
    pub const fn new(m: [f32; 6]) -> Self {
        Self { m }
    }

    /// Maps `point` through this transform.
    #[must_use]
    pub fn transform_point(self, point: Vec2) -> Vec2 {
        Vec2::new(
            self.m[0] * point.x + self.m[1] * point.y + self.m[2],
            self.m[3] * point.x + self.m[4] * point.y + self.m[5],
        )
    }

    /// Composes two transforms, applying `rhs` first and `self` second.
    ///
    /// `self.compose(rhs).transform_point(p)` equals
    /// `self.transform_point(rhs.transform_point(p))`.
    #[must_use]
    pub fn compose(self, rhs: Self) -> Self {
        let [a1, b1, tx1, c1, d1, ty1] = self.m;
        let [a2, b2, tx2, c2, d2, ty2] = rhs.m;
        Self::new([
            a1 * a2 + b1 * c2,
            a1 * b2 + b1 * d2,
            a1 * tx2 + b1 * ty2 + tx1,
            c1 * a2 + d1 * c2,
            c1 * b2 + d1 * d2,
            c1 * tx2 + d1 * ty2 + ty1,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::{Mat2x3, PI, Rect, Vec2, abs, ceil, cos, floor, max, min, pow, round, sin, sqrt};
    use core::mem::{align_of, size_of};

    #[test]
    fn sizes_match_the_contract() {
        assert_eq!(size_of::<Vec2>(), 8);
        assert_eq!(align_of::<Vec2>(), 4);
        assert_eq!(size_of::<Rect>(), 16);
        assert_eq!(align_of::<Rect>(), 4);
        assert_eq!(size_of::<Mat2x3>(), 24);
        assert_eq!(align_of::<Mat2x3>(), 4);
    }

    #[test]
    fn sqrt_is_deterministic_and_matches_reference() {
        assert_eq!(sqrt(4.0).to_bits(), 2.0f32.to_bits());
        assert_eq!(sqrt(2.0).to_bits(), 0x3fb5_04f3);
        assert!(sqrt(-1.0).is_nan());
        assert!(sqrt(f32::NEG_INFINITY).is_nan());
        assert_eq!(sqrt(f32::INFINITY).to_bits(), f32::INFINITY.to_bits());
    }

    #[test]
    fn sin_and_cos_have_known_bits() {
        assert_eq!(sin(1.0).to_bits(), 0x3f57_6aa4);
        assert_eq!(cos(1.0).to_bits(), 0x3f0a_5140);
        assert_eq!(sin(PI / 2.0).to_bits(), 1.0f32.to_bits());
        assert_eq!(cos(PI).to_bits(), (-1.0f32).to_bits());
        assert_eq!(sin(-0.0).to_bits(), (-0.0f32).to_bits());
        assert!(sin(f32::INFINITY).is_nan());
        assert!(cos(f32::NEG_INFINITY).is_nan());
    }

    #[test]
    fn pow_matches_reference_and_handles_nan() {
        assert_eq!(pow(2.0, 10.0).to_bits(), 1024.0f32.to_bits());
        assert_eq!(pow(2.0, 0.5).to_bits(), 0x3fb5_04f3);
        assert_eq!(pow(9.0, 0.5).to_bits(), 3.0f32.to_bits());
        assert!(pow(-1.0, 0.5).is_nan());
        assert_eq!(pow(f32::NAN, 0.0).to_bits(), 1.0f32.to_bits());
        assert_eq!(pow(1.0, f32::NAN).to_bits(), 1.0f32.to_bits());
    }

    #[test]
    fn rounding_functions_follow_c_semantics() {
        assert_eq!(floor(-0.5).to_bits(), (-1.0f32).to_bits());
        assert_eq!(ceil(-0.5).to_bits(), (-0.0f32).to_bits());
        assert_eq!(round(0.5).to_bits(), 1.0f32.to_bits());
        assert_eq!(round(-0.5).to_bits(), (-1.0f32).to_bits());
        assert_eq!(floor(2.7).to_bits(), 2.0f32.to_bits());
        assert_eq!(ceil(2.1).to_bits(), 3.0f32.to_bits());
        assert_eq!(
            floor(f32::NEG_INFINITY).to_bits(),
            f32::NEG_INFINITY.to_bits()
        );
        assert_eq!(ceil(f32::INFINITY).to_bits(), f32::INFINITY.to_bits());
    }

    #[test]
    fn abs_min_and_max_handle_nan_like_their_c_counterparts() {
        assert_eq!(abs(-3.0).to_bits(), 3.0f32.to_bits());
        assert_eq!(abs(-0.0).to_bits(), 0.0f32.to_bits());
        assert_eq!(min(1.0, 2.0).to_bits(), 1.0f32.to_bits());
        assert_eq!(max(1.0, 2.0).to_bits(), 2.0f32.to_bits());
        assert_eq!(min(f32::NAN, 1.0).to_bits(), 1.0f32.to_bits());
        assert_eq!(max(f32::NAN, 1.0).to_bits(), 1.0f32.to_bits());
        assert!(min(f32::NAN, f32::NAN).is_nan());
        assert!(max(f32::NAN, f32::NAN).is_nan());
    }

    #[test]
    fn vec2_arithmetic_is_componentwise() {
        let a = Vec2::new(3.0, 4.0);
        assert_eq!(a.length_squared().to_bits(), 25.0f32.to_bits());
        assert_eq!(a.length().to_bits(), 5.0f32.to_bits());
        assert_eq!(a.dot(Vec2::new(1.0, 2.0)).to_bits(), 11.0f32.to_bits());
        assert_eq!(a + Vec2::new(1.0, 1.0), Vec2::new(4.0, 5.0));
        assert_eq!(a - Vec2::new(1.0, 1.0), Vec2::new(2.0, 3.0));
        assert_eq!(a * 2.0, Vec2::new(6.0, 8.0));
        assert_eq!(a / 2.0, Vec2::new(1.5, 2.0));
        assert_eq!(Vec2::ZERO, Vec2::new(0.0, 0.0));
    }

    #[test]
    fn mat2x3_maps_points_and_composes_right_to_left() {
        let point = Vec2::new(2.0, 3.0);
        assert_eq!(Mat2x3::IDENTITY.transform_point(point), point);

        let scale = Mat2x3::new([2.0, 0.0, 0.0, 0.0, 3.0, 0.0]);
        let translate = Mat2x3::new([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]);
        assert_eq!(scale.transform_point(point), Vec2::new(4.0, 9.0));
        assert_eq!(translate.transform_point(point), Vec2::new(7.0, 10.0));

        let combined = translate.compose(scale);
        assert_eq!(combined.transform_point(point), Vec2::new(9.0, 16.0));
        assert_eq!(
            combined.transform_point(point),
            translate.transform_point(scale.transform_point(point))
        );
    }

    #[test]
    fn rect_is_empty_when_either_side_is_zero() {
        assert!(Rect::new(1.0, 2.0, 0.0, 5.0).is_empty());
        assert!(Rect::new(1.0, 2.0, 5.0, 0.0).is_empty());
        assert!(!Rect::new(1.0, 2.0, 5.0, 5.0).is_empty());
    }
}
