// Allowed edge: `host` may import `domain`.
use crate::domain::Engine;

pub fn engine() -> Engine {
    Engine::new()
}
