//! Плагин 29. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin29;

impl Plugin for Plugin29 {
    fn name(&self) -> &'static str {
        "plugin29"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 29.0
    }
}
