//! Плагин 08. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin08;

impl Plugin for Plugin08 {
    fn name(&self) -> &'static str {
        "plugin08"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 8.0
    }
}
