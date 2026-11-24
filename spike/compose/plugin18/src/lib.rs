//! Плагин 18. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin18;

impl Plugin for Plugin18 {
    fn name(&self) -> &'static str {
        "plugin18"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 18.0
    }
}
