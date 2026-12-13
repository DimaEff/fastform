# T-0034 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-13-report.md`.

Итог: host adapter на общем corpus, `--frozen` падает до boot, boot не
пишет lock, не-`full` preset отвергается хостом; compose и store используют
одни фикстуры.

Проверки: `cargo nextest run -p fastform-compose --test host_pipeline`,
`--test host_adapter` store.

Коммиты: `9d0f513`, `6cb597f`.
