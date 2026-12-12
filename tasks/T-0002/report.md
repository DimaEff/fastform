# T-0002 — отчёт

Источник: `.superpowers/sdd/56-m1-contract/task-0-report.md`.

Итог: `red_status = "commit" | "not-applicable"` и обязательный `reason`;
`mark-contract`; `generate` не ставит исключение сам; `record` отказывает.
База greenfield — M0-head `5281b19`; ветка (a) — пустые `fastform-api`/
`fastform-math`, ветка (b) — только `fastform-core`/`fastform-compose`/
`fastform-ffi`; `tooling:` — только `xtask/tests/**` и
`crates/fastform-conformance/tests/**`. `test-diff-guard` защищает
исключённые записи.

Проверки: `cargo test -p xtask` — зелёный; `cargo nextest run --workspace
--locked` — 266 passed на момент коммитов; `mise run verify` и
`mise run verify-l2` — зелёные; `test-manifest check --staged` — ok.

Коммиты: `86e87a3`, `9eaf2b0`, `a478559`.
