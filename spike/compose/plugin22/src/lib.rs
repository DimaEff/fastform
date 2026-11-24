//! Плагин 22. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin22;

impl Plugin for Plugin22 {
    fn name(&self) -> &'static str {
        "plugin22"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 22.0
    }
}
