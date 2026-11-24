//! Плагин 28. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin28;

impl Plugin for Plugin28 {
    fn name(&self) -> &'static str {
        "plugin28"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 28.0
    }
}
