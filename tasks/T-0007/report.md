# T-0007 — отчёт

Отдельного `task-5-report.md` нет; источник — коммиты и `progress.md`.

Итог: `fastform-core::Document` с `DocView`, атомарный `apply`, инверсия
before-значений для `Modify`/`Remove`/`Move`/`Ext`, `apply_inverse`,
`undo`/`redo` (только локальные `User`/`Plugin`), `from_decoded`/
`to_decoded` без второго DTO, `bounds`/`object_count`/`children`.
Заморожены: `lamport = 1 + max(deps.lamport)`, frontier, пустой набор как
no-op, `AlreadyApplied`, `Remove` с живыми детьми → `Conflict`, `Add` поверх
надгробия только для undo/redo, actor по origin, отсутствие `HashMap`.

Проверки: `cargo test -p fastform-core` — `apply_inverse` + `bridge`
зелёные; `cargo run -q -p xtask -- verify --only imports` — ok;
`cargo nextest run --workspace --locked` — зелёный.

Коммиты: `d0706d0`, `f79edd9`.
