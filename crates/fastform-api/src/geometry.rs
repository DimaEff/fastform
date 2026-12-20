//! Scalar geometry shared with the C ABI: colors, pen samples and vertices.

use alloc::vec::Vec;

/// The largest valid stroke width in document units (`design/50 §4.2`).
pub const MAX_STYLE_SIZE: f32 = 1024.0;

/// A packed color: eight bits per channel in `R`, `G`, `B`, `A` order.
///
/// The bytes are the little-endian bytes of the `u32`, so the value is
/// `R | G << 8 | B << 16 | A << 24`.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

/// One pen sample in its raw, pre-geometry form.
///
/// The layout is frozen by `design/45 §3`: it is stored as a 32-byte record in
/// the document and crosses the C ABI, so field order and size are contract.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Horizontal coordinate in document space.
    pub x: f32,
    /// Vertical coordinate in document space.
    pub y: f32,
    /// Pen pressure in `0.0..=1.0`.
    pub pressure: f32,
    /// Tilt along the x axis.
    pub tilt_x: f32,
    /// Tilt along the y axis.
    pub tilt_y: f32,
    /// Reserved; must read as `0.0`. [`Sample::new`] always writes `0.0`.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "`design/45 §3` fixes the field name as `_reserved`"
    )]
    pub _reserved: f32,
    /// Timestamp in microseconds.
    pub t_micros: u64,
}

impl Sample {
    /// Creates a sample with the reserved field set to `0.0`.
    #[must_use]
    pub const fn new(
        x: f32,
        y: f32,
        pressure: f32,
        tilt_x: f32,
        tilt_y: f32,
        t_micros: u64,
    ) -> Self {
        Self {
            x,
            y,
            pressure,
            tilt_x,
            tilt_y,
            _reserved: 0.0,
            t_micros,
        }
    }
}

/// A rendered vertex: 24 bytes, with opacity inside the color's alpha byte.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    /// Position in document space.
    pub pos: [f32; 2],
    /// Half-width of the stroke at this vertex.
    pub width: f32,
    /// Texture coordinate.
    pub uv: [f32; 2],
    /// `RGBA8` color; the alpha byte carries opacity.
    pub color: u32,
}

/// The appearance shared by every stroke of a brush.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeStyle {
    /// Stroke width in document units.
    pub size: f32,
    /// Stroke color.
    pub color: Color,
    /// Opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Brush-specific parameters encoded as opaque `CBOR`.
    ///
    /// The 4 KiB cap is enforced at the `CBOR`/FFI boundary (Tasks 4 and 9),
    /// not by this shape.
    pub extra: Vec<u8>,
}

/// Texture filtering used when an image payload is drawn.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sampling {
    /// Nearest-neighbour filtering.
    Nearest = 0,
    /// Bilinear filtering.
    Linear = 1,
    /// Trilinear filtering with mipmaps.
    Mipmap = 2,
}

#[cfg(test)]
mod tests {
    use super::{Color, Sample, Sampling, StrokeStyle, Vertex};
    use core::mem::{align_of, size_of};

    #[test]
    fn sample_matches_the_frozen_layout() {
        assert_eq!(size_of::<Sample>(), 32);
        assert_eq!(align_of::<Sample>(), 8);
        let sample = Sample::new(1.0, 2.0, 0.5, -0.25, 0.25, 7);
        assert_eq!(sample.x, 1.0);
        assert_eq!(sample.y, 2.0);
        assert_eq!(sample.pressure, 0.5);
        assert_eq!(sample.tilt_x, -0.25);
        assert_eq!(sample.tilt_y, 0.25);
        assert_eq!(sample.t_micros, 7);
        let Sample {
            _reserved: reserved,
            ..
        } = sample;
        assert_eq!(reserved.to_bits(), 0.0f32.to_bits());
    }

    #[test]
    fn vertex_has_no_separate_alpha() {
        assert_eq!(size_of::<Vertex>(), 24);
        assert_eq!(align_of::<Vertex>(), 4);
        let vertex = Vertex {
            pos: [1.0, 2.0],
            width: 3.0,
            uv: [0.0, 1.0],
            color: 0x1122_3344,
        };
        assert_eq!(vertex.pos, [1.0, 2.0]);
        assert_eq!(vertex.width, 3.0);
        assert_eq!(vertex.uv, [0.0, 1.0]);
        assert_eq!(vertex.color, 0x1122_3344);
    }

    #[test]
    fn color_is_exactly_four_bytes() {
        assert_eq!(size_of::<Color>(), 4);
        assert_eq!(align_of::<Color>(), 4);
        assert_eq!(Color(0x1122_3344).0, 0x1122_3344);
    }

    #[test]
    fn stroke_style_carries_size_color_opacity_and_extra() {
        let style = StrokeStyle {
            size: 4.0,
            color: Color(0x1122_3344),
            opacity: 0.75,
            extra: alloc::vec![1, 2, 3],
        };
        assert_eq!(style.size, 4.0);
        assert_eq!(style.color, Color(0x1122_3344));
        assert_eq!(style.opacity, 0.75);
        assert_eq!(style.extra, alloc::vec![1, 2, 3]);
    }

    #[test]
    fn sampling_discriminants_are_stable() {
        assert_eq!(Sampling::Nearest as u8, 0);
        assert_eq!(Sampling::Linear as u8, 1);
        assert_eq!(Sampling::Mipmap as u8, 2);
    }
}
