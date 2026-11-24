//! Плагин 19. Тело меняется в инкрементальном прогоне W7.

use compose_core::Plugin;

pub struct Plugin19;

impl Plugin for Plugin19 {
    fn name(&self) -> &'static str {
        "plugin19"
    }

    fn apply(&self, x: f32) -> f32 {
        x + 19.0
    }
}
