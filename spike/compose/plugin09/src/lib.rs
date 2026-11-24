//! Плагин 09. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin09;

impl Plugin for Plugin09 {
    fn name(&self) -> &'static str {
        "plugin09"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 9.0
    }
}
