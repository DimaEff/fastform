#![allow(
    clippy::cast_precision_loss,
    reason = "the synthetic stream is built from small indices; f32 coordinates are the contract"
)]

//! Batch invariance: splitting the same sample stream at any boundary must
//! produce byte-identical vertices and indices (`design/46 §3.3–3.4`).

use fastform_api::{BrushEngine, BrushParams, CommonBrushParams, GeometryBuf, Sample, Vertex};
use fastform_plugin_brush_pencil::Pencil;

const MAX_VERTICES: usize = 65_536;
const MAX_INDICES: usize = 196_656;

fn params() -> BrushParams<'static> {
    BrushParams {
        common: CommonBrushParams {
            size: 8.0,
            opacity: 1.0,
            color: 0x0011_2233,
            _reserved: 0,
        },
        extra: &[],
    }
}

fn sentinel_vertex() -> Vertex {
    Vertex {
        pos: [f32::NAN, f32::NAN],
        width: f32::NAN,
        uv: [f32::NAN, f32::NAN],
        color: 0,
    }
}

/// A deterministic pressure ramp with curved motion and strictly rising time.
fn pressure_ramp(count: usize) -> Vec<Sample> {
    (0..count)
        .map(|index| {
            let denominator = count.saturating_sub(1).max(1);
            let t = index as f32 / denominator as f32;
            Sample::new(
                100.0 + 300.0 * t,
                200.0 + 150.0 * t * t,
                t,
                0.0,
                0.0,
                (index as u64 + 1) * 1_000,
            )
        })
        .collect()
}

/// Splits `count` items into batches of `size`, with a short final batch.
fn split_lengths(count: usize, size: usize) -> Vec<usize> {
    let mut lengths = vec![size; count / size];
    let remainder = count % size;
    if remainder != 0 {
        lengths.push(remainder);
    }
    lengths
}

/// Renders the whole stream with the given batch boundaries.
fn render_all(samples: &[Sample], splits: &[usize]) -> (Vec<Vertex>, Vec<u32>) {
    let engine = Pencil;
    let mut stroke = engine.create(&params(), 7).expect("parameters are valid");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![u32::MAX; MAX_INDICES];
    let used;
    {
        let mut out = GeometryBuf::new(&mut vertices, &mut indices);
        let mut start = 0;
        for &length in splits {
            let end = (start + length).min(samples.len());
            stroke
                .push(&samples[start..end], &mut out)
                .expect("valid batch");
            start = end;
        }
        if start < samples.len() {
            stroke
                .push(&samples[start..], &mut out)
                .expect("valid tail");
        }
        stroke.push(&[], &mut out).expect("flush");
        used = out.used();
        let result = stroke.finish().expect("flushed stroke finishes");
        assert_eq!(result.vertex_count as usize, used);
        assert_eq!(result.sample_count as usize, samples.len());
    }
    vertices.truncate(used);
    let index_count = indices
        .iter()
        .position(|&index| index == u32::MAX)
        .unwrap_or(indices.len());
    indices.truncate(index_count);
    assert!(!vertices.is_empty(), "the ramp must emit geometry");
    assert!(!indices.is_empty(), "the ramp must emit indices");
    (vertices, indices)
}

#[test]
fn batch_split_does_not_change_a_byte() {
    let samples = pressure_ramp(480);
    let one = render_all(&samples, &[480]);
    for split in [1, 7, 32, 480] {
        let split_run = render_all(&samples, &split_lengths(480, split));
        assert_eq!(split_run.0, one.0, "vertices differ at split={split}");
        assert_eq!(split_run.1, one.1, "indices differ at split={split}");
    }
}

#[test]
fn a_flush_at_every_sample_is_still_the_same_stroke() {
    let samples = pressure_ramp(64);
    let one = render_all(&samples, &[64]);
    let split_run = render_all(&samples, &split_lengths(64, 1));
    assert_eq!(split_run, one);
}
