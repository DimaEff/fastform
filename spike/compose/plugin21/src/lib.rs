//! Плагин 21. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin21;

impl Plugin for Plugin21 {
    fn name(&self) -> &'static str {
        "plugin21"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 21.0
    }
}
