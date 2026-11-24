//! Плагин 23. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin23;

impl Plugin for Plugin23 {
    fn name(&self) -> &'static str {
        "plugin23"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 23.0
    }
}
