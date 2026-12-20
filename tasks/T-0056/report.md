# T-0056 — отчёт

Задача 18 плана M4.

Итог: Autosave 2 с, атомарная запись через temp/fsync/rename, файловый I/O off-main, `ff_doc_create_ex`/`ff_doc_clone`; Export = content bounds + 24 pt с каждой стороны, PNG/PDF, ≤64 МиБ, theme-independent, пустой disabled.

Проверки: `cargo run -q -p xtask -- ios arch-check`, `cargo run -q -p xtask -- ios test-guard`, 20 именованных Swift-тестов; host-SwiftPM 79 тестов (по сообщению коммита).

Коммиты: `258b431`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
