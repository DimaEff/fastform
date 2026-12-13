# T-0036 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-15-report.md`.

Итог: producer `reports/store/tests_*.csv`, 11 landing-гейтов
`xtask/tests/store_gates.rs`, все store-тесты в test-manifest,
`crash-harness` не default; `verify`, `verify-l2`, `test`, `ci`, `store-tests`
зелёные; `bcbd98c` дописал crash-harness и boot verify в manifest.

Проверки: `test-manifest check` (85 записей), `cargo test -p xtask --test store_gates`.

Коммиты: `8fc8411` (`gate-change`), `bcbd98c`.
