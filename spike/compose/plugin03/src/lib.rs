//! Плагин 03. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin03;

impl Plugin for Plugin03 {
    fn name(&self) -> &'static str {
        "plugin03"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 3.0
    }
}
