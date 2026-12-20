# T-0058 — отчёт

Задача 20 плана M4.

Итог: Порядок по `ActorId`, детерминированный `actorColor`, overlay не hit-testable, remote selection не selectable, Collaborate disabled с причиной; presence вне документа/undo/export.

Проверки: `cargo run -q -p xtask -- ios arch-check`, `cargo run -q -p xtask -- ios test-guard`, 8 именованных Swift-тестов; host-SwiftPM 87/87 (по сообщению коммита).

Коммиты: `3a7d1d1`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
