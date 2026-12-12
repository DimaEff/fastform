//! The ribbon, the semicircular caps, the single-point disc and its indices
//! (`design/46 §3.3`).

use fastform_api::{BrushError, GeometryBuf, Vertex};
use fastform_math::{Rect, Vec2};

/// Unit semicircle samples at `i * PI / 8`, `i` in `0..=8`.
///
/// The table is spelled out so no `sin`/`cos` reaches the geometry path. The
/// validated `cap_segments` range is `2..=8`, exactly the segments the table
/// provides (`design/46 §3.1–3.3`).
const CAP_UNIT: [(f32, f32); 9] = [
    (1.0, 0.0),
    (0.923_879_5, 0.382_683_43),
    (0.707_106_77, 0.707_106_77),
    (0.382_683_43, 0.923_879_5),
    (0.0, 1.0),
    (-0.382_683_43, 0.923_879_5),
    (-0.707_106_77, 0.707_106_77),
    (-0.923_879_5, 0.382_683_43),
    (-1.0, 0.0),
];

/// One emitted ribbon point, kept for the output fade.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EmittedPoint {
    pub(crate) p: Vec2,
    pub(crate) normal: Vec2,
    pub(crate) d: f64,
    pub(crate) width: f32,
    pub(crate) left: u32,
    pub(crate) right: u32,
}

/// The point plus the number of vertices this emission appended.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EmitResult {
    pub(crate) point: EmittedPoint,
    pub(crate) appended: u32,
}

/// An accumulating AABB over emitted vertices.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    any: bool,
}

impl Bounds {
    /// An empty box that has seen no vertex.
    pub(crate) const fn empty() -> Self {
        Self {
            min_x: f32::MAX,
            min_y: f32::MAX,
            max_x: f32::MIN,
            max_y: f32::MIN,
            any: false,
        }
    }

    /// Expands the box to include `(x, y)`.
    pub(crate) fn add(&mut self, x: f32, y: f32) {
        if x < self.min_x {
            self.min_x = x;
        }
        if y < self.min_y {
            self.min_y = y;
        }
        if x > self.max_x {
            self.max_x = x;
        }
        if y > self.max_y {
            self.max_y = y;
        }
        self.any = true;
    }

    /// The box as a `Rect`; all-zero when nothing was emitted.
    pub(crate) fn rect(self) -> Rect {
        if self.any {
            Rect {
                x: self.min_x,
                y: self.min_y,
                w: self.max_x - self.min_x,
                h: self.max_y - self.min_y,
            }
        } else {
            Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            }
        }
    }
}

/// Builds a vertex, normalising `-0.0` to `+0.0`.
pub(crate) fn vertex(pos: Vec2, width: f32, u: f32, v: f32, color: u32) -> Vertex {
    debug_assert!(pos.x.is_finite() && pos.y.is_finite() && width.is_finite());
    Vertex {
        pos: [normalise_zero(pos.x), normalise_zero(pos.y)],
        width: normalise_zero(width),
        uv: [normalise_zero(u), normalise_zero(v)],
        color,
    }
}

/// Appends one ribbon point and, for the first point, the input cap.
///
/// `previous` is the pair of vertex indices of the last emitted point; when it
/// is `None` this is the first point of the ribbon.
#[allow(
    clippy::too_many_arguments,
    reason = "the emitter needs the host buffer, the point, its width and the cap settings"
)]
pub(crate) fn emit_point(
    out: &mut GeometryBuf<'_>,
    bounds: &mut Bounds,
    color: u32,
    previous: Option<(u32, u32)>,
    q: Vec2,
    d: f64,
    width: f32,
    direction: Vec2,
    cap_segments: u32,
) -> Result<EmitResult, BrushError> {
    let tangent = unit(direction);
    let normal = Vec2::new(-tangent.y, tangent.x);
    let half = width * 0.5;
    let left_pos = q + normal * half;
    let right_pos = q - normal * half;
    let u = d as f32;

    ensure_vertices(out, 2)?;
    let left = out.used() as u32;
    out.push_vertex(vertex(left_pos, width, u, 0.0, color))
        .map_err(|_| BrushError::BufferFull(1))?;
    let right = out.used() as u32;
    out.push_vertex(vertex(right_pos, width, u, 1.0, color))
        .map_err(|_| BrushError::BufferFull(1))?;
    bounds.add(left_pos.x, left_pos.y);
    bounds.add(right_pos.x, right_pos.y);

    let appended = if let Some((previous_left, previous_right)) = previous {
        push_triangle(out, previous_left, previous_right, left)?;
        push_triangle(out, previous_right, left, right)?;
        2
    } else {
        2 + emit_cap(out, bounds, color, q, tangent, half, u, cap_segments, false)?
    };

    Ok(EmitResult {
        point: EmittedPoint {
            p: q,
            normal,
            d,
            width,
            left,
            right,
        },
        appended,
    })
}

/// Appends a semicircular cap fan and returns the vertex count.
///
/// The fan is a centre plus `segments + 1` arc vertices; the endpoints
/// coincide with the ribbon's left and right vertices. `forward` bulges the
/// arc along the tangent (the output cap), otherwise against it (the input
/// cap).
#[allow(
    clippy::too_many_arguments,
    reason = "the fan writes into the host buffer and needs its colour, radius and orientation"
)]
pub(crate) fn emit_cap(
    out: &mut GeometryBuf<'_>,
    bounds: &mut Bounds,
    color: u32,
    center: Vec2,
    tangent: Vec2,
    radius: f32,
    u: f32,
    cap_segments: u32,
    forward: bool,
) -> Result<u32, BrushError> {
    let segments = fan_segments(cap_segments);
    let count = u32::try_from(segments + 2).unwrap_or(u32::MAX);
    ensure_vertices(out, count)?;

    let tangent = unit(tangent);
    let normal = Vec2::new(-tangent.y, tangent.x);
    let sign = if forward { 1.0 } else { -1.0 };
    let diameter = radius * 2.0;

    let center_index = out.used() as u32;
    out.push_vertex(vertex(center, diameter, u, 0.5, color))
        .map_err(|_| BrushError::BufferFull(1))?;
    bounds.add(center.x, center.y);

    let arc_start = out.used() as u32;
    for step in 0..=segments {
        let (cosine, sine) = cap_unit(step, segments);
        let direction = normal * cosine + tangent * (sine * sign);
        let point = center + direction * radius;
        out.push_vertex(vertex(point, diameter, u, 0.0, color))
            .map_err(|_| BrushError::BufferFull(1))?;
        bounds.add(point.x, point.y);
    }

    for step in 0..segments {
        let first = arc_start + step as u32;
        let second = first + 1;
        push_triangle(out, center_index, first, second)?;
    }
    Ok(count)
}

/// Appends the full circle used by a single-point stroke.
pub(crate) fn emit_disc(
    out: &mut GeometryBuf<'_>,
    bounds: &mut Bounds,
    color: u32,
    center: Vec2,
    radius: f32,
    u: f32,
    cap_segments: u32,
) -> Result<u32, BrushError> {
    let segments = fan_segments(cap_segments);
    let arc = segments * 2;
    let count = u32::try_from(1 + arc).unwrap_or(u32::MAX);
    ensure_vertices(out, count)?;

    let diameter = radius * 2.0;
    let center_index = out.used() as u32;
    out.push_vertex(vertex(center, diameter, u, 0.5, color))
        .map_err(|_| BrushError::BufferFull(1))?;
    bounds.add(center.x, center.y);

    let arc_start = out.used() as u32;
    for step in 0..arc {
        let (cosine, sine) = if step < segments {
            cap_unit(step, segments)
        } else {
            let (cosine, sine) = cap_unit(step - segments, segments);
            (-cosine, -sine)
        };
        let point = center + Vec2::new(cosine, sine) * radius;
        out.push_vertex(vertex(point, diameter, u, 0.0, color))
            .map_err(|_| BrushError::BufferFull(1))?;
        bounds.add(point.x, point.y);
    }

    for step in 0..arc {
        let first = arc_start + step as u32;
        let second = arc_start + u32::try_from((step + 1) % arc).unwrap_or(0);
        push_triangle(out, center_index, first, second)?;
    }
    Ok(count)
}

/// The number of fan triangles; `create` validated it into `2..=8`.
fn fan_segments(cap_segments: u32) -> usize {
    debug_assert!((2..=8).contains(&cap_segments));
    cap_segments as usize
}

/// Looks up the unit semicircle at `step` of `segments`.
fn cap_unit(step: usize, segments: usize) -> (f32, f32) {
    CAP_UNIT[step * 8 / segments]
}

/// Normalises a direction; a zero vector falls back to `+x`.
fn unit(direction: Vec2) -> Vec2 {
    let length = direction.length();
    if length < 1e-6 {
        Vec2::new(1.0, 0.0)
    } else {
        direction / length
    }
}

/// Maps `-0.0` to `+0.0`, leaving every other value untouched.
fn normalise_zero(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value }
}

/// Fails before writing when the vertex buffer cannot hold `needed` more.
fn ensure_vertices(out: &GeometryBuf<'_>, needed: u32) -> Result<(), BrushError> {
    let remaining = out.capacity() - out.used();
    if remaining >= usize::try_from(needed).unwrap_or(usize::MAX) {
        Ok(())
    } else {
        Err(BrushError::BufferFull(needed.saturating_sub(
            u32::try_from(remaining).unwrap_or(u32::MAX),
        )))
    }
}

/// Appends one triangle.
fn push_triangle(out: &mut GeometryBuf<'_>, a: u32, b: u32, c: u32) -> Result<(), BrushError> {
    for index in [a, b, c] {
        out.push_index(index)
            .map_err(|_| BrushError::BufferFull(1))?;
    }
    Ok(())
}
