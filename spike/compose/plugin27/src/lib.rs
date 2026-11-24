//! Плагин 27. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin27;

impl Plugin for Plugin27 {
    fn name(&self) -> &'static str {
        "plugin27"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 27.0
    }
}
