//! Плагин 07. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin07;

impl Plugin for Plugin07 {
    fn name(&self) -> &'static str {
        "plugin07"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 7.0
    }
}
