//! Плагин 12. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin12;

impl Plugin for Plugin12 {
    fn name(&self) -> &'static str {
        "plugin12"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 12.0
    }
}
