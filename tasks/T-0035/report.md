# T-0035 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-14-report.md`.

Итог: 30 failpoint-точек, crash-бинарь с 9 операциями, SIGKILL-матрица
30 × 100 с per-point инвариантами, CSV kill9 (3100 строк, 0 расхождений
outcome/expected, прогон 861.32 с) и boot verify (N=100, p50/p95/p99
1079/1703/1920 µs при бюджете 400000 µs).

Проверки: `mise run store-kill9`, `mise run store-boot-verify`.

Коммиты: `b84b17c`, `a16eae7`, `41b169d`.
