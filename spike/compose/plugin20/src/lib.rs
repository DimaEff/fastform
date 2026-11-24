//! Плагин 20. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin20;

impl Plugin for Plugin20 {
    fn name(&self) -> &'static str {
        "plugin20"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 20.0
    }
}
