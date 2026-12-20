# T-0050 — отчёт

Задача 12 плана M4.

Итог: `[host_requirements]` schema 2: exact `api_level`, `filesystem` permission, `arch` artifact; malicious `.wasm` фикстуры с ожиданиями; `contracts/wit/host.wit` и `contracts/wasm/limits.toml`.

Проверки: `cargo test -p xtask --test host_requirements`, `cargo test -p xtask --test wasm_limits`, `cargo test -p fastform-conformance --test wasm_limits`, 34 Swift + 19 Rust именованных тестов (по сообщению коммита).

Коммиты: `cf1d55f`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
