//! Плагин 10. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin10;

impl Plugin for Plugin10 {
    fn name(&self) -> &'static str {
        "plugin10"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 10.0
    }
}
