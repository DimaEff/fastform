# T-0025 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-4-report.md`.

Итог: durable `write_temp → sync_file → rename → sync_dir`, шестизначные
указатели, flock на всё время `open`, `open_for_report` без мутаций, очистка
`.tmp-*`/staging/trash; короткая запись не заменяет цель; отсутствие
dir-fsync — warning `store.dir_fsync`.

Проверки: `cargo nextest run -p fastform-store --test locking --test fresh_root`,
двухпроцессный flock.

Коммиты: `1e9895d`, `b72a160`.
