# T-0054 — отчёт

Задача 16 плана M4.

Итог: Object/stroke-level `EraseMode::Object`; preview через `ff_tool_update`; finger long press — context menu, не скрытая мутация.

Проверки: `cargo run -q -p xtask -- ios arch-check`, `cargo run -q -p xtask -- ios test-guard`, Swift-тесты `EraserTests.swift` в `apps/ios/test-manifest.toml`.

Коммиты: `5589c99`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
