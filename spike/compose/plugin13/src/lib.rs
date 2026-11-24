//! Плагин 13. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin13;

impl Plugin for Plugin13 {
    fn name(&self) -> &'static str {
        "plugin13"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 13.0
    }
}
