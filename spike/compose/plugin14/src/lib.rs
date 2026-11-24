//! Плагин 14. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin14;

impl Plugin for Plugin14 {
    fn name(&self) -> &'static str {
        "plugin14"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 14.0
    }
}
