//! Плагин 01. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin01;

impl Plugin for Plugin01 {
    fn name(&self) -> &'static str {
        "plugin01"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 1.0
    }
}
