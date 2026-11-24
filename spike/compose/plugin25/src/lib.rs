//! Плагин 25. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin25;

impl Plugin for Plugin25 {
    fn name(&self) -> &'static str {
        "plugin25"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 25.0
    }
}
