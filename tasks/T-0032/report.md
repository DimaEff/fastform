# T-0032 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-11-report.md`.

Итог: GC с keep-set и достижимостью, fail-closed на corrupt
`gc.json`/`identities.json`/`meta`/`quarantine`, tombstone и удаление через
staging/trash; last_good, его деревья и данные плагинов не трогаются.

Проверки: `cargo nextest run -p fastform-store --test gc`.

Коммиты: `653cb16`, `861725b`, `103b829`.
