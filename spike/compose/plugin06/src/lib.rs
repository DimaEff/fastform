//! Плагин 06. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin06;

impl Plugin for Plugin06 {
    fn name(&self) -> &'static str {
        "plugin06"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 6.0
    }
}
