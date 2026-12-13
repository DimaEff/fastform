# T-0020 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-0-report.md`.

Итог: `fastform-store` добавлен в `NEW_CRATES`, seeded-тест доказывает, что
greenfield-путь работает только для нового крейта; `store-tests`,
`store-kill9`, `store-boot-verify` появились в `mise.toml`;
`fastform-conformance` получил dev-dependencies; `GREENFIELD_BASE` не сдвинут.
`policy_digest` пере-пинен, коммит несёт `gate-change`.

Проверки: `cargo test -p xtask --test test_manifest`,
`verify --only test_manifest`, `mise tasks`.

Коммит: `6bca2d7`.
