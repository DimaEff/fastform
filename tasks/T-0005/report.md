# T-0005 — отчёт

Источник: `.superpowers/sdd/56-m1-contract/task-3-report.md`.

Итог: `DocumentHeader`, `ActorRecord`, `ObjStamp`, `Tombstone`,
`ObjectRecord`, пять вариантов `Payload` с `unknown` на каждом открытом
уровне, `ChangeSet` v1 (`schema/doc/tx/lamport/base/start_op/origin/gesture/
pre/ops/unknown`), `Origin`, `Precondition`, `Op`, `Patch`/`FieldPatch`/
`PayloadPatch`, `DocView`, `ResourceView`, brush-трейты и `ErrorCode` 0–14.
`ChangeSet::validate` проверяет лимиты 4096 ops / 16 patches / 1 MiB
samples / 4 KiB opaque, `schema`/`seq`, sentinel-id и удаление с живым
ребёнком.

Исправления ревью: `994c7a2` (`GroupPayload { unknown }`), `e8a241c`
(лимит `ext` на `Add`, `parent = NONE`, Plugin-origin).

Проверки: `cargo test -p fastform-api` — 23 unit + 19 integration + 4 size
после фиксов; `cargo nextest run --workspace --locked` — 336/341 passed;
L1 14/14 и L2 26/26 — зелёные на момент коммита.

Коммиты: `4db8811`, `994c7a2`, `e8a241c`.
