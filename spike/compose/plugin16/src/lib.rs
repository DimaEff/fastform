//! Плагин 16. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin16;

impl Plugin for Plugin16 {
    fn name(&self) -> &'static str {
        "plugin16"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 16.0
    }
}
