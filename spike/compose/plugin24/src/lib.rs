//! Плагин 24. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin24;

impl Plugin for Plugin24 {
    fn name(&self) -> &'static str {
        "plugin24"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 24.0
    }
}
