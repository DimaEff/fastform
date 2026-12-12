//! The brush parameter table and its validation (`design/46 §3.1`).

#![allow(
    clippy::module_name_repetitions,
    reason = "the module owns `Params`; the name is the contract name"
)]
#![allow(
    clippy::struct_field_names,
    reason = "field names follow the parameter table in `design/46 §3.1`"
)]

use fastform_api::{BrushError, BrushParams, CommonBrushParams};

use super::MIN_WIDTH;

/// The validated parameters of one pencil stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Params {
    pub(crate) common: CommonBrushParams,
    pub(crate) w_min_ratio: f32,
    pub(crate) spacing_ratio: f32,
    pub(crate) min_spacing: f32,
    pub(crate) smooth_min: f32,
    pub(crate) smooth_max: f32,
    pub(crate) smooth_speed: f32,
    pub(crate) taper_in: f32,
    pub(crate) taper_out: f32,
    pub(crate) max_width: f32,
    pub(crate) tilt_gain: f32,
    pub(crate) cap_segments: u32,
}

impl Params {
    /// Parses `extra` over the defaults and validates the result.
    pub(crate) fn from_brush(params: &BrushParams<'_>) -> Result<Self, BrushError> {
        let mut parsed = Self {
            common: params.common,
            w_min_ratio: 0.15,
            spacing_ratio: 0.10,
            min_spacing: 0.75,
            smooth_min: 0.35,
            smooth_max: 0.90,
            smooth_speed: 4_000.0,
            taper_in: 2.0,
            taper_out: 2.0,
            max_width: 4_096.0,
            tilt_gain: 0.0,
            cap_segments: 8,
        };
        if !params.extra.is_empty() {
            parsed.apply_extra(params.extra)?;
        }
        parsed.validate()?;
        Ok(parsed)
    }

    /// Applies known keys; unknown keys are ignored and unknown types rejected.
    fn apply_extra(&mut self, extra: &[u8]) -> Result<(), BrushError> {
        let value: cbor2::Value =
            cbor2::from_slice(extra).map_err(|_| BrushError::BadParams("extra"))?;
        let cbor2::Value::Map(entries) = value else {
            return Err(BrushError::BadParams("extra"));
        };
        for (key, value) in entries {
            let cbor2::Value::Text(key) = key else {
                return Err(BrushError::BadParams("extra"));
            };
            match key.as_str() {
                "w_min_ratio" => self.w_min_ratio = take_f32(&value, "w_min_ratio")?,
                "spacing_ratio" => self.spacing_ratio = take_f32(&value, "spacing_ratio")?,
                "min_spacing" => self.min_spacing = take_f32(&value, "min_spacing")?,
                "smooth_min" => self.smooth_min = take_f32(&value, "smooth_min")?,
                "smooth_max" => self.smooth_max = take_f32(&value, "smooth_max")?,
                "smooth_speed" => self.smooth_speed = take_f32(&value, "smooth_speed")?,
                "taper_in" => self.taper_in = take_f32(&value, "taper_in")?,
                "taper_out" => self.taper_out = take_f32(&value, "taper_out")?,
                "max_width" => self.max_width = take_f32(&value, "max_width")?,
                "tilt_gain" => self.tilt_gain = take_f32(&value, "tilt_gain")?,
                "cap_segments" => self.cap_segments = take_u32(value, "cap_segments")?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Rejects parameters that would divide by zero or leave the range.
    fn validate(&self) -> Result<(), BrushError> {
        let common = self.common;
        finite(common.size, "size")?;
        finite(common.opacity, "opacity")?;
        if common.size <= 0.0 {
            return Err(BrushError::BadParams("size"));
        }
        if !(0.0..=1.0).contains(&common.opacity) {
            return Err(BrushError::BadParams("opacity"));
        }
        if common._reserved != 0 {
            return Err(BrushError::BadParams("_reserved"));
        }
        if !(0.0..=1.0).contains(&self.w_min_ratio) {
            return Err(BrushError::BadParams("w_min_ratio"));
        }
        if self.spacing_ratio <= 0.0 {
            return Err(BrushError::BadParams("spacing_ratio"));
        }
        if self.min_spacing <= 0.0 {
            return Err(BrushError::BadParams("min_spacing"));
        }
        if self.smooth_speed <= 0.0 {
            return Err(BrushError::BadParams("smooth_speed"));
        }
        if self.smooth_min <= 0.0 || self.smooth_min > 1.0 {
            return Err(BrushError::BadParams("smooth_min"));
        }
        if self.smooth_max <= 0.0 || self.smooth_max > 1.0 {
            return Err(BrushError::BadParams("smooth_max"));
        }
        if self.taper_in < 0.0 {
            return Err(BrushError::BadParams("taper_in"));
        }
        if self.taper_out < 0.0 {
            return Err(BrushError::BadParams("taper_out"));
        }
        if self.max_width < MIN_WIDTH {
            return Err(BrushError::BadParams("max_width"));
        }
        if !(2..=32).contains(&self.cap_segments) {
            return Err(BrushError::BadParams("cap_segments"));
        }
        finite(self.w_min_ratio, "w_min_ratio")?;
        finite(self.spacing_ratio, "spacing_ratio")?;
        finite(self.min_spacing, "min_spacing")?;
        finite(self.smooth_min, "smooth_min")?;
        finite(self.smooth_max, "smooth_max")?;
        finite(self.smooth_speed, "smooth_speed")?;
        finite(self.taper_in, "taper_in")?;
        finite(self.taper_out, "taper_out")?;
        finite(self.max_width, "max_width")?;
        finite(self.tilt_gain, "tilt_gain")?;
        Ok(())
    }

    /// The opacity alpha byte, precomputed for vertex emission.
    pub(crate) fn alpha_byte(&self) -> u32 {
        // `opacity` is validated into `0.0..=1.0`, so the cast stays in range.
        let byte = (self.common.opacity * 255.0 + 0.5) as u32;
        byte.min(255)
    }
}

/// Rejects a non-finite `f32`, naming the parameter.
fn finite(value: f32, name: &'static str) -> Result<(), BrushError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(BrushError::BadParams(name))
    }
}

/// Reads an `f32` key; any other CBOR type is a parameter error.
fn take_f32(value: &cbor2::Value, name: &'static str) -> Result<f32, BrushError> {
    match value {
        cbor2::Value::Float(number) => {
            let narrowed = *number as f32;
            if narrowed.is_finite() {
                Ok(narrowed)
            } else {
                Err(BrushError::BadParams(name))
            }
        }
        _ => Err(BrushError::BadParams(name)),
    }
}

/// Reads a `u32` key; any other CBOR type is a parameter error.
fn take_u32(value: cbor2::Value, name: &'static str) -> Result<u32, BrushError> {
    u32::try_from(value).map_err(|_| BrushError::BadParams(name))
}
