//! Unit tests for the pure domain helpers.

use fastform_api::{BrushError, BrushParams, CommonBrushParams};

use super::MIN_WIDTH;
use super::filter::{clamp01, smoothstep};
use super::params::Params;
use super::taper::{clamp_unit, spacing, width};

fn common() -> CommonBrushParams {
    CommonBrushParams {
        size: 8.0,
        opacity: 1.0,
        color: 0x00FF_FFFF,
        _reserved: 0,
    }
}

fn params() -> Params {
    Params::from_brush(&BrushParams {
        common: common(),
        extra: &[],
    })
    .expect("the defaults are valid")
}

#[test]
fn defaults_match_the_parameter_table() {
    let params = params();
    assert_eq!(params.w_min_ratio, 0.15);
    assert_eq!(params.spacing_ratio, 0.10);
    assert_eq!(params.min_spacing, 0.75);
    assert_eq!(params.smooth_min, 0.35);
    assert_eq!(params.smooth_max, 0.90);
    assert_eq!(params.smooth_speed, 4_000.0);
    assert_eq!(params.taper_in, 2.0);
    assert_eq!(params.taper_out, 2.0);
    assert_eq!(params.max_width, 4_096.0);
    assert_eq!(params.tilt_gain, 0.0);
    assert_eq!(params.cap_segments, 8);
}

#[test]
fn size_and_opacity_are_validated() {
    let zero_size = BrushParams {
        common: CommonBrushParams {
            size: 0.0,
            ..common()
        },
        extra: &[],
    };
    assert!(matches!(
        Params::from_brush(&zero_size),
        Err(BrushError::BadParams("size"))
    ));

    let wide_opacity = BrushParams {
        common: CommonBrushParams {
            opacity: 1.5,
            ..common()
        },
        extra: &[],
    };
    assert!(matches!(
        Params::from_brush(&wide_opacity),
        Err(BrushError::BadParams("opacity"))
    ));
}

#[test]
fn smoothstep_is_exact_at_the_ends_and_symmetric_in_the_middle() {
    assert_eq!(smoothstep(0.0), 0.0);
    assert_eq!(smoothstep(1.0), 1.0);
    assert!((smoothstep(0.5) - 0.5).abs() < 1e-6);
}

#[test]
fn clamps_stay_in_range() {
    assert_eq!(clamp01(-3.0), 0.0);
    assert_eq!(clamp01(0.25), 0.25);
    assert_eq!(clamp01(9.0), 1.0);
    assert_eq!(clamp_unit(-0.5), 0.0);
    assert_eq!(clamp_unit(1.5), 1.0);
}

#[test]
fn width_follows_the_square_root_of_pressure() {
    let params = params();
    let full = width(&params, 1.0, 100.0);
    let none = width(&params, 0.0, 100.0);
    assert!((full - 8.0).abs() < 1e-6);
    assert!((none - 1.2).abs() < 1e-6);
    assert_eq!(width(&params, 0.0, 0.0), MIN_WIDTH);
}

#[test]
fn spacing_has_a_floor() {
    let params = params();
    assert!((spacing(&params, 8.0) - 0.8).abs() < 1e-6);
    assert!((spacing(&params, 2.0) - 0.75).abs() < 1e-6);
}
