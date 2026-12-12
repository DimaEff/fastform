#![allow(
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "the synthetic stream is built from small indices; exact zero comparisons name fixed limits"
)]

//! Contract tests for the T0 pencil: parameters, failures, caps, clamps and
//! the metadata that crosses `fastform-api` (`design/46 §3.1–3.6`).

use core::mem::size_of;

use fastform_api::{
    BrushEngine, BrushError, BrushInfo, BrushParams, CommonBrushParams, CostHint, FrameStats,
    GeometryBuf, Sample, Vertex,
};
use fastform_plugin_brush_pencil::Pencil;

const MAX_VERTICES: usize = 65_536;
const MAX_INDICES: usize = 196_656;
const MIN_WIDTH: f32 = 0.25;

fn common() -> CommonBrushParams {
    CommonBrushParams {
        size: 8.0,
        opacity: 1.0,
        color: 0x0011_2233,
        _reserved: 0,
    }
}

fn params() -> BrushParams<'static> {
    BrushParams {
        common: common(),
        extra: &[],
    }
}

fn encoded(pairs: &[(&str, cbor2::Value)]) -> Vec<u8> {
    let map = pairs
        .iter()
        .map(|(key, value)| (cbor2::Value::Text(String::from(*key)), value.clone()))
        .collect();
    cbor2::to_vec(&cbor2::Value::Map(map)).expect("the fixture map encodes")
}

fn float(value: f64) -> cbor2::Value {
    cbor2::Value::Float(value)
}

fn text(value: &str) -> cbor2::Value {
    cbor2::Value::Text(String::from(value))
}

fn integer(value: u64) -> cbor2::Value {
    cbor2::Value::from(value)
}

fn sentinel_vertex() -> Vertex {
    Vertex {
        pos: [f32::NAN, f32::NAN],
        width: f32::NAN,
        uv: [f32::NAN, f32::NAN],
        color: 0,
    }
}

fn straight(count: usize) -> Vec<Sample> {
    (0..count)
        .map(|index| {
            let x = index as f32 * 2.0;
            Sample::new(x, 0.0, 1.0, 0.0, 0.0, (index as u64 + 1) * 1_000)
        })
        .collect()
}

fn assert_finite(vertices: &[Vertex]) {
    for vertex in vertices {
        assert!(vertex.pos[0].is_finite(), "pos.x is finite");
        assert!(vertex.pos[1].is_finite(), "pos.y is finite");
        assert!(vertex.width.is_finite(), "width is finite");
        assert!(vertex.uv[0].is_finite(), "uv.x is finite");
        assert!(vertex.uv[1].is_finite(), "uv.y is finite");
    }
}

#[test]
fn metadata_matches_the_design() {
    let engine = Pencil;
    assert_eq!(engine.id().as_str(), "com.fastform.brush.pencil");
    let BrushInfo {
        name,
        icon,
        params_schema,
    } = engine.info();
    assert_eq!(name, "Pencil");
    assert_eq!(icon.len(), 0);
    assert!(params_schema.contains("w_min_ratio"));
    assert!(params_schema.contains("cap_segments"));
    let hint = engine.cost_hint();
    assert_eq!(hint.ns_per_sample, 250);
    assert_eq!(hint.max_samples_per_call, 480);
    assert!(!hint.restyle_is_cheap);
    assert!(!hint.allocates_in_push);
    assert_eq!(size_of::<FrameStats>(), 8);
    assert_eq!(size_of::<CostHint>(), 12);
}

#[test]
fn finish_without_flush_is_internal_and_params_are_validated() {
    let engine = Pencil;
    let invalid = BrushParams {
        common: CommonBrushParams {
            size: 0.0,
            ..common()
        },
        extra: &[],
    };
    assert!(matches!(
        engine.create(&invalid, 0),
        Err(BrushError::BadParams(_))
    ));

    let mut stroke = engine.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    stroke.push(&straight(4), &mut out).expect("valid samples");
    assert!(matches!(stroke.finish(), Err(BrushError::Internal(1))));
}

#[test]
fn non_finite_sample_is_bad_params() {
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let sample = Sample::new(f32::NAN, 0.0, 0.5, 0.0, 0.0, 1);
    assert!(matches!(
        stroke.push(&[sample], &mut out),
        Err(BrushError::BadParams(_))
    ));
}

#[test]
fn reserved_nonzero_and_decreasing_time_are_bad_params() {
    let mut reserved = Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 1);
    reserved._reserved = 1.0;
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    assert!(matches!(
        stroke.push(&[reserved], &mut out),
        Err(BrushError::BadParams(_))
    ));

    let backward = [
        Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 10),
        Sample::new(1.0, 0.0, 0.5, 0.0, 0.0, 5),
    ];
    assert!(matches!(
        stroke.push(&backward, &mut out),
        Err(BrushError::BadParams(_))
    ));
}

#[test]
fn restyle_is_unsupported() {
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    stroke.push(&straight(4), &mut out).expect("valid samples");
    assert_eq!(stroke.restyle(&mut out), Err(BrushError::Unsupported));
}

#[test]
fn unknown_parameter_type_is_bad_params() {
    let bytes = encoded(&[("w_min_ratio", text("wide"))]);
    let params = BrushParams {
        common: common(),
        extra: &bytes,
    };
    assert!(matches!(
        Pencil.create(&params, 0),
        Err(BrushError::BadParams(_))
    ));
}

#[test]
fn unknown_keys_are_ignored_and_known_keys_apply() {
    let bytes = encoded(&[
        ("spacing_ratio", float(0.25)),
        ("taper_in", float(0.0)),
        ("taper_out", float(0.0)),
        ("future_knob", integer(7)),
    ]);
    let params = BrushParams {
        common: common(),
        extra: &bytes,
    };
    assert!(Pencil.create(&params, 0).is_ok());
}

#[test]
fn every_validated_parameter_rejects_out_of_range_values() {
    let cases: &[(&str, cbor2::Value)] = &[
        ("w_min_ratio", float(-0.1)),
        ("w_min_ratio", float(1.1)),
        ("spacing_ratio", float(0.0)),
        ("min_spacing", float(-1.0)),
        ("smooth_speed", float(0.0)),
        ("smooth_min", float(0.0)),
        ("smooth_max", float(1.1)),
        ("taper_in", float(-0.1)),
        ("taper_out", float(-0.1)),
        ("max_width", float(0.1)),
        ("cap_segments", integer(1)),
        ("cap_segments", integer(9)),
    ];
    for (key, value) in cases {
        let bytes = encoded(&[(key, value.clone())]);
        let params = BrushParams {
            common: common(),
            extra: &bytes,
        };
        assert!(
            matches!(Pencil.create(&params, 0), Err(BrushError::BadParams(_))),
            "`{key}` accepted {value:?}"
        );
    }
}

#[test]
fn empty_stroke_writes_nothing() {
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let stats = stroke.push(&[], &mut out).expect("flush succeeds");
    assert_eq!(stats.vertices_appended, 0);
    let result = stroke.finish().expect("flushed stroke finishes");
    assert_eq!(result.sample_count, 0);
    assert_eq!(result.vertex_count, 0);
    assert_eq!(result.bounds.w, 0.0);
    assert_eq!(result.bounds.h, 0.0);
}

#[test]
fn single_point_draws_a_full_circle() {
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let sample = Sample::new(10.0, 20.0, 1.0, 0.0, 0.0, 1);
    stroke.push(&[sample], &mut out).expect("valid sample");
    let stats = stroke.push(&[], &mut out).expect("flush succeeds");
    assert_eq!(stats.vertices_appended, 17, "center + 2 * cap_segments");
    let used = out.used();
    let result = stroke.finish().expect("flushed stroke finishes");
    assert_eq!(result.sample_count, 1);
    assert_eq!(result.vertex_count, 17);
    assert_eq!(used, 17);
    assert!((result.bounds.x - (10.0 - MIN_WIDTH / 2.0)).abs() < 1e-5);
    assert!((result.bounds.w - MIN_WIDTH).abs() < 1e-5);
}

#[test]
fn width_is_clamped_to_max_width() {
    let bytes = encoded(&[("taper_in", float(0.0)), ("taper_out", float(0.0))]);
    let params = BrushParams {
        common: CommonBrushParams {
            size: 100_000.0,
            ..common()
        },
        extra: &bytes,
    };
    let mut stroke = Pencil.create(&params, 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    stroke.push(&straight(64), &mut out).expect("valid samples");
    stroke.push(&[], &mut out).expect("flush succeeds");
    let used = out.used();
    let stroke_result = stroke.finish().expect("flushed stroke finishes");
    assert_eq!(stroke_result.vertex_count as usize, used);
    assert_finite(&vertices[..used]);
    assert!(
        vertices[..used].iter().all(|vertex| vertex.width <= 4096.0),
        "width exceeded max_width"
    );
}

#[test]
fn width_has_a_floor_of_min_width() {
    let bytes = encoded(&[("taper_in", float(0.0)), ("taper_out", float(0.0))]);
    let params = BrushParams {
        common: CommonBrushParams {
            size: 0.01,
            ..common()
        },
        extra: &bytes,
    };
    let mut stroke = Pencil.create(&params, 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    stroke.push(&straight(16), &mut out).expect("valid samples");
    stroke.push(&[], &mut out).expect("flush succeeds");
    let used = out.used();
    stroke.finish().expect("flushed stroke finishes");
    assert_finite(&vertices[..used]);
    assert!(
        vertices[..used]
            .iter()
            .all(|vertex| vertex.width == MIN_WIDTH),
        "width fell below or above the clamp"
    );
}

#[test]
fn vertex_buffer_overflow_is_buffer_full() {
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); 1];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let samples = straight(2);
    stroke.push(&samples[..1], &mut out).expect("first sample");
    assert!(matches!(
        stroke.push(&samples[1..], &mut out),
        Err(BrushError::BufferFull(_))
    ));
}

#[test]
fn index_buffer_overflow_is_buffer_full() {
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; 0];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    assert!(matches!(
        stroke.push(&straight(2), &mut out),
        Err(BrushError::BufferFull(_))
    ));
}

#[test]
fn sample_limit_is_reported_with_the_limit_name() {
    // Coincident samples keep the stroke pending, so only the sample limit can
    // fire; the geometry buffer stays untouched.
    let samples: Vec<Sample> = (0..=16_384_u64)
        .map(|index| Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, index + 1))
        .collect();
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    assert_eq!(
        stroke.push(&samples, &mut out),
        Err(BrushError::LimitExceeded {
            limit: "stroke_samples"
        })
    );
}

#[test]
fn point_limit_is_reported_with_the_limit_name() {
    let samples: Vec<Sample> = (0..64_u64)
        .map(|index| Sample::new(index as f32 * 1_000.0, 0.0, 1.0, 0.0, 0.0, index + 1))
        .collect();
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    assert_eq!(
        stroke.push(&samples, &mut out),
        Err(BrushError::LimitExceeded {
            limit: "stroke_length"
        })
    );
}

#[test]
fn equal_timestamps_do_not_produce_nan_geometry() {
    let samples = [
        Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 5),
        Sample::new(3.0, 4.0, 0.5, 0.0, 0.0, 5),
        Sample::new(6.0, 8.0, 1.0, 0.0, 0.0, 5),
    ];
    let mut stroke = Pencil.create(&params(), 0).expect("valid parameters");
    let mut vertices = vec![sentinel_vertex(); MAX_VERTICES];
    let mut indices = vec![0_u32; MAX_INDICES];
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    stroke.push(&samples, &mut out).expect("valid samples");
    stroke.push(&[], &mut out).expect("flush succeeds");
    let used = out.used();
    stroke.finish().expect("flushed stroke finishes");
    assert_finite(&vertices[..used]);
}
