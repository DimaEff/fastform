# T-0004 — отчёт

Источник: `.superpowers/sdd/56-m1-contract/task-2-report.md`.

Итог: `ObjId` (16 Б, приватные поля, `ROOT`/`NONE`, counter ≥ 2),
`ActorId` (≠ 0), `DocumentId([u8;16])`, `TxId`, `PluginId`/`PrefixVersion`/
`PluginRef`/`InterfaceName`/`InterfaceRef`/`MediaType`, `OrderKey`
(`between`/`append_after`/`parse`, base-62, ≤ 64), `Color`, `Sample` 32/8,
`Vertex` 24/4, `StrokeStyle`, `Sampling` (`#[repr(u8)]`).

Исправления ревью: `b50ad85` (префиксный случай `between`), `d6e68dd`
(proptest + строгий `MediaType`), `151778a` (unit post-red, R33).

Проверки: `cargo test -p fastform-api` — 27 unit + 17 task-3 integration +
4 size; `cargo nextest run --workspace --locked` — 342 passed;
`verify --only imports`/`--only no_std` — ok; L1/L2 — зелёные.

Коммиты: `b5e32a2`, `b50ad85`, `d6e68dd`, `151778a`.
