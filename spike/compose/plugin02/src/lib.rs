//! Плагин 02. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin02;

impl Plugin for Plugin02 {
    fn name(&self) -> &'static str {
        "plugin02"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 2.0
    }
}
