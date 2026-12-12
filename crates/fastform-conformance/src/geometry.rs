//! `.ffgeom` golden geometry: encoding, domain-separated digest and replay.
//!
//! A fixture is one scenario replayed through a brush: the input samples, the
//! style and the brush parameters, plus the exact vertices and indices the
//! brush produced. The format and digest are frozen by `design/46 §5.1–5.2`;
//! the `name` and full [`StrokeStyle`] fields are part of this version because
//! `replay` is ambiguous without the style (`design/46 §5` task brief).
//!
//! All integers are little-endian on every platform. `Sample` is written as
//! six `f32` fields and one `u64`, and `Vertex` as five `f32` fields and one
//! `u32`, so the bytes never depend on `repr(C)` padding.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use fastform_api::{
    BrushEngine, BrushParams, Color, CommonBrushParams, GeometryBuf, Sample, StrokeStyle, Vertex,
};

/// The fixture magic: `FFGEOM`, a NUL byte and version 1.
const MAGIC: [u8; 8] = *b"FFGEOM\x00\x01";

/// Digest domain separator (`design/46 §5.1`).
pub const GEOMETRY_DIGEST_DOMAIN: &[u8] = b"fastform/geometry/v1";

/// Bytes per `Sample` in the fixture and in the hash.
const SAMPLE_BYTES: usize = 32;

/// Bytes per `Vertex` in the fixture and in the hash.
const VERTEX_BYTES: usize = 24;

/// Host vertex capacity used by [`replay`] (`design/46 §3.2`).
pub const MAX_VERTICES: usize = 65_536;

/// Host index capacity used by [`replay`] (`design/46 §3.2`).
pub const MAX_INDICES: usize = 196_656;

/// One `.ffgeom` v1 fixture.
#[derive(Clone, Debug, PartialEq)]
pub struct GeometryFixture {
    /// Scenario name, not the brush id.
    pub name: String,
    /// Plugin id that produced the geometry.
    pub brush_id: String,
    /// Exact plugin version as `(major, minor, patch)`.
    pub brush_version: (u16, u16, u16),
    /// Shared stroke style; without it replay is ambiguous.
    pub style: StrokeStyle,
    /// Brush-specific `CBOR` parameters passed as `extra`.
    pub params: Vec<u8>,
    /// How many samples one `push` receives during replay.
    pub batch_size: u32,
    /// Input samples.
    pub samples: Vec<Sample>,
    /// Expected vertices.
    pub vertices: Vec<Vertex>,
    /// Expected triangle indices.
    pub indices: Vec<u32>,
    /// BLAKE3 digest of the expected geometry.
    pub digest: [u8; 32],
}

/// Why a `.ffgeom` file could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixtureError {
    /// The magic or version prefix is wrong.
    BadMagic,
    /// A length, count or field runs past the end of the input.
    Truncated,
    /// A declared length does not fit the platform or the remaining bytes.
    LengthOverflow,
    /// A string field is not valid UTF-8.
    InvalidUtf8,
    /// Bytes remain after the digest.
    TrailingBytes,
    /// The stored digest does not match the geometry.
    DigestMismatch,
}

impl core::fmt::Display for FixtureError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = match self {
            Self::BadMagic => "bad .ffgeom magic or version",
            Self::Truncated => "truncated .ffgeom fixture",
            Self::LengthOverflow => "a .ffgeom length overflows the input",
            Self::InvalidUtf8 => "a .ffgeom string is not valid UTF-8",
            Self::TrailingBytes => "trailing bytes after the .ffgeom digest",
            Self::DigestMismatch => ".ffgeom digest does not match its geometry",
        };
        formatter.write_str(text)
    }
}

/// The first place two fixtures differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    /// A vertex field differs; `field` is `pos.x`, `pos.y`, `width`, `uv.x`,
    /// `uv.y`, `color`, `missing` or `extra`.
    Vertex {
        /// Vertex index.
        index: usize,
        /// Field name.
        field: &'static str,
    },
    /// An index differs or is missing.
    Index {
        /// Index position.
        index: usize,
    },
}

/// Encodes a fixture as `.ffgeom` v1.
///
/// # Panics
///
/// Panics when a collection length does not fit the format's `u32` field; a
/// fixture that large cannot be represented in `.ffgeom` v1.
#[must_use]
pub fn encode_fixture(fixture: &GeometryFixture) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + fixture.vertices.len() * VERTEX_BYTES);
    out.extend_from_slice(&MAGIC);
    push_bytes(&mut out, fixture.name.as_bytes());
    push_bytes(&mut out, fixture.brush_id.as_bytes());
    push_u16(&mut out, fixture.brush_version.0);
    push_u16(&mut out, fixture.brush_version.1);
    push_u16(&mut out, fixture.brush_version.2);
    push_f32(&mut out, fixture.style.size);
    push_u32(&mut out, fixture.style.color.0);
    push_f32(&mut out, fixture.style.opacity);
    push_bytes(&mut out, &fixture.style.extra);
    push_bytes(&mut out, &fixture.params);
    push_u32(&mut out, fixture.batch_size);
    push_u32(
        &mut out,
        u32::try_from(fixture.samples.len()).expect("a fixture fits `u32` samples"),
    );
    for sample in &fixture.samples {
        push_sample(&mut out, sample);
    }
    push_u32(
        &mut out,
        u32::try_from(fixture.vertices.len()).expect("a fixture fits `u32` vertices"),
    );
    for vertex in &fixture.vertices {
        push_vertex(&mut out, vertex);
    }
    push_u32(
        &mut out,
        u32::try_from(fixture.indices.len()).expect("a fixture fits `u32` indices"),
    );
    for index in &fixture.indices {
        push_u32(&mut out, *index);
    }
    out.extend_from_slice(&fixture.digest);
    out
}

/// Decodes a `.ffgeom` v1 fixture and verifies its digest.
///
/// # Errors
///
/// Returns a [`FixtureError`] for a bad magic, truncation, invalid UTF-8,
/// trailing bytes, or a digest that does not match the geometry.
pub fn decode_fixture(bytes: &[u8]) -> Result<GeometryFixture, FixtureError> {
    let mut cursor = Cursor::new(bytes);
    if cursor.take(MAGIC.len())? != MAGIC {
        return Err(FixtureError::BadMagic);
    }
    let name = String::from_utf8(Vec::from(cursor.length_prefixed()?))
        .map_err(|_| FixtureError::InvalidUtf8)?;
    let brush_id = String::from_utf8(Vec::from(cursor.length_prefixed()?))
        .map_err(|_| FixtureError::InvalidUtf8)?;
    let brush_version = (cursor.u16()?, cursor.u16()?, cursor.u16()?);
    let style = StrokeStyle {
        size: cursor.f32()?,
        color: Color(cursor.u32()?),
        opacity: cursor.f32()?,
        extra: Vec::from(cursor.length_prefixed()?),
    };
    let params = Vec::from(cursor.length_prefixed()?);
    let batch_size = cursor.u32()?;

    let sample_count = cursor.count(SAMPLE_BYTES)?;
    let mut samples = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        samples.push(Sample {
            x: cursor.f32()?,
            y: cursor.f32()?,
            pressure: cursor.f32()?,
            tilt_x: cursor.f32()?,
            tilt_y: cursor.f32()?,
            _reserved: cursor.f32()?,
            t_micros: cursor.u64()?,
        });
    }

    let vertex_count = cursor.count(VERTEX_BYTES)?;
    let mut vertices = Vec::with_capacity(vertex_count);
    for _ in 0..vertex_count {
        vertices.push(Vertex {
            pos: [cursor.f32()?, cursor.f32()?],
            width: cursor.f32()?,
            uv: [cursor.f32()?, cursor.f32()?],
            color: cursor.u32()?,
        });
    }

    let index_count = cursor.count(4)?;
    let mut indices = Vec::with_capacity(index_count);
    for _ in 0..index_count {
        indices.push(cursor.u32()?);
    }

    let digest: [u8; 32] = cursor
        .take(32)?
        .try_into()
        .map_err(|_| FixtureError::Truncated)?;
    if cursor.remaining() != 0 {
        return Err(FixtureError::TrailingBytes);
    }
    if digest != geometry_digest(&vertices, &indices) {
        return Err(FixtureError::DigestMismatch);
    }

    Ok(GeometryFixture {
        name,
        brush_id,
        brush_version,
        style,
        params,
        batch_size,
        samples,
        vertices,
        indices,
        digest,
    })
}

/// BLAKE3 over the domain separator, both counts and the explicit field bytes.
///
/// `-0.0` is normalized to `+0.0`, so two geometries that compare equal hash
/// equally (`design/46 §5.1`).
///
/// # Panics
///
/// Panics when a count does not fit the digest's `u32` length prefix.
#[must_use]
pub fn geometry_digest(vertices: &[Vertex], indices: &[u32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(GEOMETRY_DIGEST_DOMAIN);
    let vertex_count = u32::try_from(vertices.len()).expect("geometry fits `u32` vertices");
    hasher.update(&vertex_count.to_le_bytes());
    for vertex in vertices {
        hasher.update(&normalized_bits(vertex.pos[0]).to_le_bytes());
        hasher.update(&normalized_bits(vertex.pos[1]).to_le_bytes());
        hasher.update(&normalized_bits(vertex.width).to_le_bytes());
        hasher.update(&normalized_bits(vertex.uv[0]).to_le_bytes());
        hasher.update(&normalized_bits(vertex.uv[1]).to_le_bytes());
        hasher.update(&vertex.color.to_le_bytes());
    }
    let index_count = u32::try_from(indices.len()).expect("geometry fits `u32` indices");
    hasher.update(&index_count.to_le_bytes());
    for index in indices {
        hasher.update(&index.to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// Replays a fixture through `engine` and returns the produced geometry.
///
/// The samples are pushed in `batch_size` windows, then one empty `push` flushes
/// the tail before `finish`, exactly as the host drives a stroke
/// (`design/46 §3.3`). A `batch_size` of zero means one window over all samples.
///
/// # Panics
///
/// Panics when the brush rejects the fixture parameters or runs out of the
/// fixed host buffer; a broken fixture is a test failure, not a recoverable
/// state.
#[must_use]
pub fn replay(fixture: &GeometryFixture, engine: &dyn BrushEngine) -> (Vec<Vertex>, Vec<u32>) {
    let common = CommonBrushParams {
        size: fixture.style.size,
        opacity: fixture.style.opacity,
        color: fixture.style.color.0,
        _reserved: 0,
    };
    let params = BrushParams {
        common,
        extra: &fixture.params,
    };
    let mut stroke = engine
        .create(&params, 0)
        .expect("the fixture parameters are valid for the brush");

    let mut vertices = vec![empty_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);

    let batch = if fixture.batch_size == 0 {
        fixture.samples.len().max(1)
    } else {
        usize::try_from(fixture.batch_size).unwrap_or(usize::MAX)
    };
    for chunk in fixture.samples.chunks(batch) {
        stroke
            .push(chunk, &mut out)
            .expect("the brush accepts a fixture batch");
    }
    stroke.push(&[], &mut out).expect("the brush flushes");
    let result = stroke.finish().expect("the brush finishes after a flush");

    let produced_vertices = out.vertices().to_vec();
    let produced_indices = out.indices().to_vec();
    assert_eq!(
        usize::try_from(result.vertex_count).expect("a vertex count fits `usize`"),
        produced_vertices.len(),
        "brush result and geometry buffer disagree"
    );
    (produced_vertices, produced_indices)
}

/// Returns the first vertex field or index that differs, comparing full arrays
/// rather than only the digest (`design/46 §5.1`).
#[must_use]
pub fn first_difference(
    expected: &GeometryFixture,
    actual: &GeometryFixture,
) -> Option<Difference> {
    let shared = expected.vertices.len().min(actual.vertices.len());
    for index in 0..shared {
        if let Some(field) = differing_field(&expected.vertices[index], &actual.vertices[index]) {
            return Some(Difference::Vertex { index, field });
        }
    }
    if expected.vertices.len() != actual.vertices.len() {
        let field = if actual.vertices.len() < expected.vertices.len() {
            "missing"
        } else {
            "extra"
        };
        return Some(Difference::Vertex {
            index: shared,
            field,
        });
    }

    let shared = expected.indices.len().min(actual.indices.len());
    for index in 0..shared {
        if expected.indices[index] != actual.indices[index] {
            return Some(Difference::Index { index });
        }
    }
    if expected.indices.len() != actual.indices.len() {
        return Some(Difference::Index { index: shared });
    }
    None
}

/// The first field whose bits differ, in `Vertex` declaration order.
fn differing_field(expected: &Vertex, actual: &Vertex) -> Option<&'static str> {
    if normalized_bits(expected.pos[0]) != normalized_bits(actual.pos[0]) {
        return Some("pos.x");
    }
    if normalized_bits(expected.pos[1]) != normalized_bits(actual.pos[1]) {
        return Some("pos.y");
    }
    if normalized_bits(expected.width) != normalized_bits(actual.width) {
        return Some("width");
    }
    if normalized_bits(expected.uv[0]) != normalized_bits(actual.uv[0]) {
        return Some("uv.x");
    }
    if normalized_bits(expected.uv[1]) != normalized_bits(actual.uv[1]) {
        return Some("uv.y");
    }
    if expected.color != actual.color {
        return Some("color");
    }
    None
}

/// A blank vertex used to size the host buffer.
fn empty_vertex() -> Vertex {
    Vertex {
        pos: [0.0, 0.0],
        width: 0.0,
        uv: [0.0, 0.0],
        color: 0,
    }
}

/// `-0.0` and `+0.0` map to the same bits before hashing.
#[allow(
    clippy::float_cmp,
    reason = "the comparison against zero is exactly how both signed zeros are collapsed"
)]
fn normalized_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else {
        value.to_bits()
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    push_u32(out, value.to_bits());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    push_u32(
        out,
        u32::try_from(bytes.len()).expect("a fixture string fits `u32` bytes"),
    );
    out.extend_from_slice(bytes);
}

fn push_sample(out: &mut Vec<u8>, sample: &Sample) {
    push_f32(out, sample.x);
    push_f32(out, sample.y);
    push_f32(out, sample.pressure);
    push_f32(out, sample.tilt_x);
    push_f32(out, sample.tilt_y);
    push_f32(out, sample._reserved);
    push_u64(out, sample.t_micros);
}

fn push_vertex(out: &mut Vec<u8>, vertex: &Vertex) {
    push_f32(out, vertex.pos[0]);
    push_f32(out, vertex.pos[1]);
    push_f32(out, vertex.width);
    push_f32(out, vertex.uv[0]);
    push_f32(out, vertex.uv[1]);
    push_u32(out, vertex.color);
}

/// A bounds-checked reader over the fixture bytes.
struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    const fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], FixtureError> {
        let end = self
            .offset
            .checked_add(count)
            .ok_or(FixtureError::LengthOverflow)?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or(FixtureError::Truncated)?;
        self.offset = end;
        Ok(slice)
    }

    fn length_prefixed(&mut self) -> Result<&'a [u8], FixtureError> {
        let length = self.u32()?;
        let length = usize::try_from(length).map_err(|_| FixtureError::LengthOverflow)?;
        self.take(length)
    }

    /// Reads a `u32` count and proves the remaining bytes can hold that many
    /// `unit`-sized records, so a corrupt count cannot force a huge allocation.
    fn count(&mut self, unit: usize) -> Result<usize, FixtureError> {
        let count = self.u32()?;
        let count = usize::try_from(count).map_err(|_| FixtureError::LengthOverflow)?;
        let needed = count
            .checked_mul(unit)
            .ok_or(FixtureError::LengthOverflow)?;
        if needed > self.remaining() {
            return Err(FixtureError::Truncated);
        }
        Ok(count)
    }

    fn u16(&mut self) -> Result<u16, FixtureError> {
        let bytes: [u8; 2] = self
            .take(2)?
            .try_into()
            .map_err(|_| FixtureError::Truncated)?;
        Ok(u16::from_le_bytes(bytes))
    }

    fn u32(&mut self) -> Result<u32, FixtureError> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| FixtureError::Truncated)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, FixtureError> {
        let bytes: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| FixtureError::Truncated)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn f32(&mut self) -> Result<f32, FixtureError> {
        Ok(f32::from_bits(self.u32()?))
    }
}
