//! Плагин 15. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin15;

impl Plugin for Plugin15 {
    fn name(&self) -> &'static str {
        "plugin15"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 15.0
    }
}
