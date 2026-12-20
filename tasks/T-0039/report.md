# T-0039 — отчёт

Задача 1 плана M4.

Итог: Read API с size-query/BufferFull, all-or-nothing `selection_bounds`, пропуск missing в `object_infos`, topmost hit-test.

Проверки: `cargo test --locked -p fastform-core --test read_api`, `cargo test --locked -p fastform-ffi --test ffi_read`.

Коммиты: `9d767f5`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
