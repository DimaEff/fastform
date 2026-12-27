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

/// Maps a parent-space rectangle through `matrix` into its axis-aligned bounds.
///
/// The four corners are transformed and the minimum/maximum extents are taken,
/// so rotation and non-uniform scale are handled without division or `fma`.
#[must_use]
pub fn rect_under(matrix: Mat2x3, rect: Rect) -> Rect {
    let corners = [
        matrix.transform_point(Vec2::new(rect.x, rect.y)),
        matrix.transform_point(Vec2::new(rect.x + rect.w, rect.y)),
        matrix.transform_point(Vec2::new(rect.x, rect.y + rect.h)),
        matrix.transform_point(Vec2::new(rect.x + rect.w, rect.y + rect.h)),
    ];
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for point in corners {
        left = min(left, point.x);
        top = min(top, point.y);
        right = max(right, point.x);
        bottom = max(bottom, point.y);
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// The Euclidean distance from `p` to the segment `a`–`b`.
///
/// A zero-length segment is the point test `|p - a|`; the projection clamps
/// to the segment ends and no division by zero happens.
#[must_use]
pub fn point_segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let length_squared = ab.length_squared();
    if length_squared == 0.0 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / length_squared).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Twice the signed area of the triangle `a`, `b`, `c`.
fn orientation(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

/// True when `point`, collinear with `a`–`b`, lies inside its bounding box.
fn on_segment(a: Vec2, b: Vec2, point: Vec2) -> bool {
    point.x >= min(a.x, b.x)
        && point.x <= max(a.x, b.x)
        && point.y >= min(a.y, b.y)
        && point.y <= max(a.y, b.y)
}

/// The Euclidean distance between the segments `a`–`b` and `c`–`d`.
///
/// Crossing or touching segments return `0.0`; otherwise the minimum of the
/// four endpoint-to-segment distances is returned.
#[must_use]
pub fn segment_segment_distance(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32 {
    let o1 = orientation(a, b, c);
    let o2 = orientation(a, b, d);
    let o3 = orientation(c, d, a);
    let o4 = orientation(c, d, b);
    let straddles =
        |left: f32, right: f32| (left > 0.0 && right < 0.0) || (left < 0.0 && right > 0.0);
    if (straddles(o1, o2) && straddles(o3, o4))
        || (o1 == 0.0 && on_segment(a, b, c))
        || (o2 == 0.0 && on_segment(a, b, d))
        || (o3 == 0.0 && on_segment(c, d, a))
        || (o4 == 0.0 && on_segment(c, d, b))
    {
        return 0.0;
    }
    let mut best = point_segment_distance(a, c, d);
    let candidate = point_segment_distance(b, c, d);
    if candidate < best {
        best = candidate;
    }
    let candidate = point_segment_distance(c, a, b);
    if candidate < best {
        best = candidate;
    }
    let candidate = point_segment_distance(d, a, b);
    if candidate < best {
        best = candidate;
    }
    best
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
    extern crate std;

    use super::{
        Mat2x3, PI, Rect, Vec2, abs, ceil, cos, floor, max, min, point_segment_distance, pow,
        rect_under, round, segment_segment_distance, sin, sqrt,
    };
    use core::mem::{align_of, size_of};
    use proptest::prelude::*;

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
    fn mat2x3_compose_multiplies_every_coefficient_term() {
        // Every coefficient is nonzero and distinct, so each mutated `+`, `*`
        // or `/` in one of the six formulas changes at least one entry.
        let outer = Mat2x3::new([2.0, 5.0, 23.0, 29.0, 31.0, 37.0]);
        let inner = Mat2x3::new([3.0, 11.0, 17.0, 7.0, 13.0, 19.0]);
        let composed = outer.compose(inner);
        assert_eq!(composed.m, [41.0, 87.0, 152.0, 304.0, 722.0, 1119.0]);
        let point = Vec2::new(2.0, 3.0);
        assert_eq!(
            composed.transform_point(point),
            outer.transform_point(inner.transform_point(point))
        );
    }

    #[test]
    fn rect_under_sheared_corners_use_both_max_x_edges() {
        let rect = Rect::new(2.0, 1.0, 3.0, 4.0);
        // x' = x - y: the (x + w, y) corner is the rightmost one.
        let leaning_left = Mat2x3::new([1.0, -1.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(
            rect_under(leaning_left, rect),
            Rect::new(-3.0, 1.0, 7.0, 4.0)
        );
        // x' = x + y: the (x + w, y + h) corner is the rightmost one.
        let leaning_right = Mat2x3::new([1.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(
            rect_under(leaning_right, rect),
            Rect::new(3.0, 1.0, 7.0, 4.0)
        );
    }

    #[test]
    fn rect_is_empty_when_either_side_is_zero() {
        assert!(Rect::new(1.0, 2.0, 0.0, 5.0).is_empty());
        assert!(Rect::new(1.0, 2.0, 5.0, 0.0).is_empty());
        assert!(!Rect::new(1.0, 2.0, 5.0, 5.0).is_empty());
    }
    #[test]
    fn rect_under_and_segment_distance_are_deterministic() {
        let rect = Rect::new(1.0, 2.0, 3.0, 4.0);
        assert_eq!(rect_under(Mat2x3::IDENTITY, rect), rect);
        let translate = Mat2x3::new([1.0, 0.0, 10.0, 0.0, 1.0, 20.0]);
        let moved = rect_under(translate, rect);
        assert_eq!(moved, Rect::new(11.0, 22.0, 3.0, 4.0));
        assert_eq!(moved.x.to_bits(), 11.0_f32.to_bits());
        assert_eq!(moved.w.to_bits(), 3.0_f32.to_bits());
        let rotate90 = Mat2x3::new([0.0, -1.0, 0.0, 1.0, 0.0, 0.0]);
        let rotated = rect_under(rotate90, Rect::new(0.0, 0.0, 10.0, 20.0));
        assert_eq!(rotated, Rect::new(-20.0, 0.0, 20.0, 10.0));
        assert_eq!(rotated.x.to_bits(), (-20.0_f32).to_bits());

        let a = Vec2::new(0.0, 0.0);
        let b = Vec2::new(10.0, 0.0);
        assert_eq!(
            point_segment_distance(Vec2::new(5.0, 3.0), a, b).to_bits(),
            3.0_f32.to_bits()
        );
        assert_eq!(
            point_segment_distance(Vec2::new(-2.0, 0.0), a, b).to_bits(),
            2.0_f32.to_bits()
        );
        assert_eq!(
            point_segment_distance(Vec2::new(13.0, 4.0), a, b).to_bits(),
            5.0_f32.to_bits()
        );
        // A zero-length segment is a point test.
        assert_eq!(
            point_segment_distance(Vec2::new(3.0, 4.0), a, a).to_bits(),
            (Vec2::new(3.0, 4.0) - a).length().to_bits()
        );
        assert_eq!(
            point_segment_distance(Vec2::new(3.0, 4.0), a, a).to_bits(),
            5.0_f32.to_bits()
        );

        // Zero-length segments, crossing segments, parallel segments, symmetry.
        assert_eq!(
            segment_segment_distance(a, a, b, b).to_bits(),
            10.0_f32.to_bits()
        );
        assert_eq!(
            segment_segment_distance(
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 10.0),
                Vec2::new(0.0, 10.0),
                Vec2::new(10.0, 0.0),
            )
            .to_bits(),
            0.0_f32.to_bits()
        );
        let c = Vec2::new(0.0, 5.0);
        let d = Vec2::new(10.0, 5.0);
        assert_eq!(
            segment_segment_distance(a, b, c, d).to_bits(),
            5.0_f32.to_bits()
        );
        assert_eq!(
            segment_segment_distance(a, b, c, d).to_bits(),
            segment_segment_distance(c, d, a, b).to_bits()
        );

        // The single shared helper is the only definition left in the tree.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let duplicates: [(&str, &str); 6] = [
            ("fastform-core/src/edit.rs", "fn rect_under("),
            ("fastform-core/src/tools/selection.rs", "fn rect_under("),
            ("fastform-core/src/index.rs", "fn rect_aabb("),
            ("fastform-core/src/document.rs", "fn world_aabb("),
            ("fastform-ffi/src/scene.rs", "fn transform_rect("),
            ("fastform-ffi/src/scene.rs", "fn world_transform("),
        ];
        for (relative, needle) in duplicates {
            let bytes = std::fs::read(root.join(relative)).expect("source file is readable");
            let text = std::str::from_utf8(&bytes).expect("source is utf-8");
            assert!(
                !text.contains(needle),
                "{relative} still defines `{needle}`"
            );
        }
    }

    #[test]
    fn point_segment_distance_zero_length_segment_at_nonzero_origin() {
        let a = Vec2::new(10.0, 0.0);
        let p = Vec2::new(13.0, 4.0);
        assert_eq!(point_segment_distance(p, a, a).to_bits(), 5.0f32.to_bits());
    }

    #[test]
    fn segment_segment_distance_keeps_nearby_segments_apart() {
        // `c` lies inside the bounding box of `a`–`b` but off its line; the
        // segments are disjoint, 1 / sqrt(2) apart.
        let distance = segment_segment_distance(
            Vec2::new(0.0, 0.0),
            Vec2::new(10.0, 10.0),
            Vec2::new(5.0, 6.0),
            Vec2::new(5.0, 8.0),
        );
        assert_eq!(distance.to_bits(), 0x3f35_04f3);
    }

    #[test]
    fn collinear_disjoint_vertical_segments_keep_their_gap() {
        let a = Vec2::new(5.0, 0.0);
        let b = Vec2::new(5.0, 10.0);
        let above = Vec2::new(5.0, 15.0);
        let further_above = Vec2::new(5.0, 20.0);
        assert_eq!(
            segment_segment_distance(a, b, above, further_above).to_bits(),
            5.0f32.to_bits()
        );
        let below = Vec2::new(5.0, -5.0);
        let further_below = Vec2::new(5.0, -10.0);
        assert_eq!(
            segment_segment_distance(a, b, below, further_below).to_bits(),
            5.0f32.to_bits()
        );
    }

    #[test]
    fn segment_segment_distance_requires_strict_straddles_on_both_segments() {
        // Segment c-d crosses the line of a-b at x = 11, beyond b, so only
        // the second orientation pair straddles and the segments do not touch.
        let distance = segment_segment_distance(
            Vec2::new(0.0, 0.0),
            Vec2::new(10.0, 0.0),
            Vec2::new(14.0, 4.0),
            Vec2::new(8.0, -4.0),
        );
        assert_eq!(distance.to_bits(), 0x3f4c_ccc5);
    }

    #[test]
    fn segment_segment_distance_does_not_treat_zero_orientation_as_straddle() {
        // In f32 an orientation can round to zero while the other endpoint of
        // the same line sits just off it. A zero orientation is not a strict
        // straddle, so these disjoint segments keep their computed distance.
        let cases = [
            // Extra `left >= 0.0`: (0, negative) on both calls.
            (
                Vec2::new(4.0, 4.0),
                Vec2::new(2.0, 2.0),
                Vec2::new(-5.000_000_5, -4.999_999_5),
                Vec2::new(-4.000_001, -4.0),
                0x4107_c3b7,
            ),
            // Extra `right <= 0.0`: (positive, 0) on both calls.
            (
                Vec2::new(1.0, -2.0),
                Vec2::new(2.0, -4.0),
                Vec2::new(-0.999_999_9, 1.999_999_9),
                Vec2::new(-1.999_999_9, 4.0),
                0x408f_1bbd,
            ),
            // Extra `left <= 0.0`: (0, positive) on both calls.
            (
                Vec2::new(3.0, 4.0),
                Vec2::new(2.0, 1.0),
                Vec2::new(0.0, -5.000_000_5),
                Vec2::new(1.000_000_2, -2.0),
                0x404a_62c2,
            ),
            // Extra `right >= 0.0`: (negative, 0) on both calls.
            (
                Vec2::new(1.0, -1.0),
                Vec2::new(3.0, -3.0),
                Vec2::new(-1.000_000_2, 1.000_000_1),
                Vec2::new(-3.000_000_2, 3.000_000_2),
                0x4035_04f4,
            ),
        ];
        for (a, b, c, d, expected_bits) in cases {
            let distance = segment_segment_distance(a, b, c, d);
            assert_eq!(
                distance.to_bits(),
                expected_bits,
                "a={a:?} b={b:?} c={c:?} d={d:?} distance={distance:?}"
            );
        }
    }

    #[test]
    fn touching_segments_return_exact_zero_with_inexact_projection() {
        // From -7 to 6, the origin's projection is t = 7 / 13, which is not
        // exactly representable in f32: `point_segment_distance` alone would
        // report one ulp (4.7683716e-7). A touching endpoint must still
        // return exactly 0.0 for each of the four zero-orientation branches.
        let horizontal_start = Vec2::new(-7.0, 0.0);
        let horizontal_end = Vec2::new(6.0, 0.0);
        let above = Vec2::new(0.0, 5.0);
        let touch = Vec2::new(0.0, 0.0);
        // d on a-b (and c not on the line).
        assert_eq!(
            segment_segment_distance(horizontal_start, horizontal_end, above, touch).to_bits(),
            0.0f32.to_bits()
        );
        // c on a-b.
        assert_eq!(
            segment_segment_distance(horizontal_start, horizontal_end, touch, above).to_bits(),
            0.0f32.to_bits()
        );
        // a on c-d.
        assert_eq!(
            segment_segment_distance(touch, above, horizontal_start, horizontal_end).to_bits(),
            0.0f32.to_bits()
        );
        // b on c-d.
        assert_eq!(
            segment_segment_distance(above, touch, horizontal_start, horizontal_end).to_bits(),
            0.0f32.to_bits()
        );
    }

    proptest! {
        #[test]
        fn distances_are_symmetric_and_non_negative(
            ax in -1000.0_f32..1000.0,
            ay in -1000.0_f32..1000.0,
            bx in -1000.0_f32..1000.0,
            by in -1000.0_f32..1000.0,
            cx in -1000.0_f32..1000.0,
            cy in -1000.0_f32..1000.0,
            dx in -1000.0_f32..1000.0,
            dy in -1000.0_f32..1000.0,
            px in -1000.0_f32..1000.0,
            py in -1000.0_f32..1000.0,
        ) {
            let a = Vec2::new(ax, ay);
            let b = Vec2::new(bx, by);
            let c = Vec2::new(cx, cy);
            let d = Vec2::new(dx, dy);
            let p = Vec2::new(px, py);
            let point = point_segment_distance(p, a, b);
            prop_assert!(point >= 0.0);
            let point_swapped = point_segment_distance(p, b, a);
            prop_assert!((point - point_swapped).abs() <= 1e-4 * (1.0 + point.abs()));
            let segment = segment_segment_distance(a, b, c, d);
            prop_assert!(segment >= 0.0);
            let segment_swapped = segment_segment_distance(c, d, a, b);
            prop_assert!((segment - segment_swapped).abs() <= 1e-4 * (1.0 + segment.abs()));
            let segment_reversed = segment_segment_distance(b, a, d, c);
            prop_assert!(
                (segment - segment_reversed).abs() <= 1e-4 * (1.0 + segment.abs())
            );
            let moved = rect_under(
                Mat2x3::new([1.0, 0.0, px, 0.0, 1.0, py]),
                Rect::new(ax, ay, 1.0, 2.0),
            );
            prop_assert!((moved.x - (ax + px)).abs() <= 1e-3 * (1.0 + moved.x.abs()));
            prop_assert!((moved.y - (ay + py)).abs() <= 1e-3 * (1.0 + moved.y.abs()));
            prop_assert!((moved.w - 1.0).abs() <= 1e-3);
            prop_assert!((moved.h - 2.0).abs() <= 1e-3);
        }
    }
}
