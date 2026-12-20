# T-0043 — отчёт

Задача 5 плана M4.

Итог: Fixtures `pencil_schema.json` и `pencil_defaults.cbor`; неизвестный ключ → InvalidArgument; finish — size query/retry.

Проверки: `cargo test --locked -p fastform-ffi --test ffi_brush`, `cargo run -q -p xtask -- verify --only forbidden_api`.

Коммиты: `20047eb`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
