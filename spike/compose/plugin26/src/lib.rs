//! Плагин 26. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin26;

impl Plugin for Plugin26 {
    fn name(&self) -> &'static str {
        "plugin26"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 26.0
    }
}
