//! The `fastform-api` adapter: the static brush metadata and the trait impls.
//!
//! No geometry lives here; every computation is delegated to `domain`.

use alloc::boxed::Box;

use fastform_api::{
    BrushEngine, BrushError, BrushInfo, BrushParams, BrushResult, BrushStroke, CostHint,
    FrameStats, GeometryBuf, PluginIdRef, PrefixVersion, Sample,
};

use crate::domain::params::Params;
use crate::domain::stroke::PencilStroke;

/// The plugin id, fixed forever by `design/46 §3.1`.
const ID: &str = "com.fastform.brush.pencil";

/// The JSON Schema of the `extra` parameter map (`design/46 §3.1`).
const PARAMS_SCHEMA: &str = r#"{

  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Pencil parameters",
  "type": "object",
  "additionalProperties": true,
  "properties": {
    "w_min_ratio": { "type": "number", "minimum": 0, "maximum": 1, "default": 0.15 },
    "spacing_ratio": { "type": "number", "exclusiveMinimum": 0, "default": 0.1 },
    "min_spacing": { "type": "number", "exclusiveMinimum": 0, "default": 0.75 },
    "smooth_min": { "type": "number", "exclusiveMinimum": 0, "maximum": 1, "default": 0.35 },
    "smooth_max": { "type": "number", "exclusiveMinimum": 0, "maximum": 1, "default": 0.9 },
    "smooth_speed": { "type": "number", "exclusiveMinimum": 0, "default": 4000 },
    "taper_in": { "type": "number", "minimum": 0, "default": 2 },
    "taper_out": { "type": "number", "minimum": 0, "default": 2 },
    "max_width": { "type": "number", "minimum": 0.25, "default": 4096 },
    "tilt_gain": { "type": "number", "default": 0 },
    "cap_segments": { "type": "integer", "minimum": 2, "maximum": 8, "default": 8 }
  }
}"#;

/// The T0 pencil brush.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pencil;

impl Pencil {
    /// The plugin version recorded in `FfBrushId` (`design/49 §5`).
    pub const VERSION: PrefixVersion = PrefixVersion::new(0, 1, 0);

    /// The exact plugin API level (`plugin.toml`).
    pub const API_LEVEL: u32 = 1;

    /// The panel's default stroke width (`design/48 §2.5`).
    pub const DEFAULT_SIZE: f32 = 4.0;

    /// The panel's default opacity (`design/48 §2.5`).
    pub const DEFAULT_OPACITY: f32 = 1.0;

    /// The panel's default opaque colour `#1C1815` as `RGBA8`.
    pub const DEFAULT_COLOR: u32 = 0xFF1C_1815;
}

impl BrushEngine for Pencil {
    fn id(&self) -> PluginIdRef<'_> {
        PluginIdRef(ID)
    }

    fn info(&self) -> BrushInfo<'_> {
        BrushInfo {
            name: "Pencil",
            icon: &[],
            params_schema: PARAMS_SCHEMA,
        }
    }

    fn cost_hint(&self) -> CostHint {
        CostHint {
            ns_per_sample: 250,
            max_samples_per_call: 480,
            restyle_is_cheap: false,
            allocates_in_push: false,
        }
    }

    fn create(
        &self,
        params: &BrushParams<'_>,
        _seed: u64,
    ) -> Result<Box<dyn BrushStroke>, BrushError> {
        let parsed = Params::from_brush(params)?;
        Ok(Box::new(PencilStroke::new(parsed)))
    }
}

impl BrushStroke for PencilStroke {
    fn push(
        &mut self,
        samples: &[Sample],
        out: &mut GeometryBuf<'_>,
    ) -> Result<FrameStats, BrushError> {
        PencilStroke::push(self, samples, out)
    }

    fn restyle(&mut self, _out: &mut GeometryBuf<'_>) -> Result<(), BrushError> {
        Err(BrushError::Unsupported)
    }

    fn finish(self: Box<Self>) -> Result<BrushResult, BrushError> {
        PencilStroke::finish(&self)
    }

    fn abort(&mut self) {
        PencilStroke::abort(self);
    }
}
