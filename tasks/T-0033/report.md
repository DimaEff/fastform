# T-0033 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-12-report.md`.

Итог: `export_diagnostics` с allowlist, редакцией sentinel-секрета, отказом
на `$APP_DATA`, файлом `0600` через `create_new`; `last_errors` из
определённого источника; полный allowlist кодов и статусы.

Проверки: `cargo nextest run -p fastform-store --test report`.

Коммиты: `40e74d0`, `4b8be0f`.
