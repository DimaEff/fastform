//! Плагин 05. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin05;

impl Plugin for Plugin05 {
    fn name(&self) -> &'static str {
        "plugin05"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 5.0
    }
}
