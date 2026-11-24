//! Плагин 30. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin30;

impl Plugin for Plugin30 {
    fn name(&self) -> &'static str {
        "plugin30"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 30.0
    }
}
