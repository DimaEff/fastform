# T-0035 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-14-report.md`.

Итог: 30 failpoint-точек, crash-бинарь с 9 операциями и read-only
`--report`, SIGKILL-матрица 30 точек по 100 итераций (`31N` строк CSV) с
per-point инвариантами, CSV kill9 (3100 строк, 0 расхождений outcome/expected,
прогон 861.32 с) и boot verify (N=100, p50/p95/p99 1079/1703/1920 µs при
бюджете 400000 µs). V2-фикс `ea3d8a8` добавил `--report`
(`open_for_report`/`read_report`, тест `crash_binary_report_renders_durable_safe_mode`);
`9dee328` сделал классификацию fail-closed (corrupt quarantine/journal — не
`Normal`; тесты `report_matches_boot_for_corrupt_*`,
`report_never_activates_a_broken_generation`,
`report_falls_back_to_last_good_not_the_broken_current`). Store-тесты после
фикса — 429 (lib 130), CSV `1736c1e`.

Проверки: `mise run store-kill9`, `mise run store-boot-verify`.

Коммиты: `b84b17c`, `a16eae7`, `41b169d`.
