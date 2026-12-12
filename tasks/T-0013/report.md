# T-0013 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-2-report.md` (полный
отчёт задачи 2); ниже — сводка для пакета M2.

Итог: `fastform-core` получил `BoundsIndex` (детерминированная STR-перестройка,
листья/узлы по 16, мировые AABB через `Mat2x3` от `ROOT`, ленивый `rebuild` по
`revision`), `History` (группы жестов, лимит 256, undo/redo одним суммарным
`ChangeSet`), `Document::{alloc_id,next_pos_after,build_stroke_change,query,
query_into,debug_check}`, оверлей `Txn` в `apply`, каскадное удаление хоста
post-order и инверсию из before-значений.

Тесты: `cargo nextest run -p fastform-core` — 40/40 passed, включая 1000
случайных apply/undo/redo против эталонной модели, `query == линейный скан`
(256 property-кейсов), атомарность падающего набора, лимит истории, повторный
`(actor, seq)` как no-op, `origin = Plugin(brush.id)` в
`build_stroke_change`. На момент коммита `cargo nextest run --workspace` —
570/570.

Отклонения (подробно в исходном отчёте): `Remove` родителя с живыми детьми —
`Conflict`; `Add` поверх надгробия разрешён только `Undo`/`Redo`; undo `Add`
оставляет надгробие; `AlreadyApplied` сохранён из M1; `InvariantError` живёт в
`core`; dirty-маркер — `u64::MAX`; мировой AABB — `world(parent) ∘ bounds`.

Коммит: `81ed5ce` (`feat(m2): R-tree и история документа`).
