//! Плагин 04. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin04;

impl Plugin for Plugin04 {
    fn name(&self) -> &'static str {
        "plugin04"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 4.0
    }
}
