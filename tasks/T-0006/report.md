# T-0006 — отчёт

Отдельного `task-4-report.md` нет. Источники: коммиты, `task-4-review.txt`
и `task-4-brief.md`.

Итог: канонический CBOR логического документа
`{header, objects, tombstones, resources, ?unknown}`, все пять payload и
`ChangeSet`; `encode_document`/`decode_document`, `encode_change_set`/
`decode_change_set`, `encode_container`/`decode_container`,
`document_digest`; FFRM v1: 16-байтовый заголовок, 56-байтовый chunk header,
один document-чанк первым, ресурсы по `ResourceId`, BLAKE3-проверка,
padding до 8, запрет trailing bytes.

Исправления ревью: `a767e8c` (строгий decoder: порядок/уникальность ключей,
кратчайшие float, порядок массивов), `ce0667a` (фикстуры `document.cbor`,
`document.fastform`, `change_set.cbor`; текстовый порядок
`produced_by`/`requires`).

Проверки: `cargo test -p fastform-api` — 21 cbor + 14 container на момент
закрытия; `cargo nextest run --workspace --locked` — зелёный; L1/L2 —
зелёные.

Коммиты: `8b19242`, `a767e8c`, `ce0667a`.
