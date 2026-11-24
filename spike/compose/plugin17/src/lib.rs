//! Плагин 17. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin17;

impl Plugin for Plugin17 {
    fn name(&self) -> &'static str {
        "plugin17"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 17.0
    }
}
