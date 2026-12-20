# T-0044 — отчёт

Задача 6 плана M4.

Итог: Dirty ranges по generation, full_rebuild на структурной перестройке, selection sub-frame без мутации, чтение ресурсов чанками ≤64 КиБ; host-proxy benchmark помечен proxy, device-гейт — Task 22.

Проверки: `cargo test --locked -p fastform-ffi --test ffi_scene_v2`, `cargo test --locked -p fastform-ffi --test ffi_resource`.

Коммиты: `cc34506`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
