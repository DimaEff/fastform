# T-0030 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-9-report.md`.

Итог: `rollback_plan` с `quarantine_hash`, журнал `pending-change.json` с
prepare/commit, байт-в-байт восстановление config/lock, `quarantine_after`
и replay журнала до возврата `open`; stale plan и неполный инвентарь
отвергаются.

Проверки: `cargo nextest run -p fastform-store --test corrupt --test gc`.

Коммиты: `b2ed18a`, `9752ceb`.
