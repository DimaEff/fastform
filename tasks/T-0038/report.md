# T-0038 — отчёт

Задача 0 плана M4.

Итог: `design/49-edit-abi.md`, ADR-0002, `contracts/ui/*`, `contracts/schema/capabilities.schema.json`, schema v2 plugin, `ff_api_version() == 2`, `mise ffi-smoke`.

Проверки: `cargo test -p xtask --test codegen_ui`, `cargo run -q -p xtask -- codegen --check`, `mise run ffi-smoke`.

Коммиты: `0d9d548`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
