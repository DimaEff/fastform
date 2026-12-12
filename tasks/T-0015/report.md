# T-0015 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-4-brief.md`; отдельного
`task-4-report.md` нет, итог восстановлен по коммиту `25908ab` и коду.

## Что сделано

- `crates/fastform-ffi/src/stroke.rs` — `FfStroke` с предвыделенными
  сэмплами и `GeometryBuf`; `begin/push/flush/geometry/last_push_ns/finish/
  abort/free`; `Instant` вокруг `push`; `finish` собирает `StrokeCommit` →
  `Document::build_stroke_change` → canonical CBOR, кэширует набор и при
  нехватке буфера возвращает `BufferFull`, ничего не записав.
- `src/scene.rs` — `ff_scene_build`/`ff_scene_invalidate`, `FfGeometryView`,
  `MeshCache` за адаптером, перестройка по `generation`/viewport.
- `src/query.rs` — `ff_doc_new`, `ff_doc_query`, маппинг `ApplyError` →
  `FfStatus` 1:1.
- `contracts/ffi/fastform.h` — сгенерирован cbindgen и закоммичен;
  C-smoke расширен документом, штрихом, сценой и undo.

## Тесты

`ffi_stroke` — 5, `ffi_scene` — 4, inline `stroke.rs` — 7, `scene.rs` — 3,
`query.rs` — 4, `ffi_smoke` — 7. Ключевые: штрих доходит до документа и
undo/redo его убирает/возвращает; `BufferFull` не пишет и не меняет
`generation`; повторный `finish` отдаёт те же байты; паника → `Poisoned`;
NaN → `InvalidArgument` без отравления; `ff_scene_build` кэширует вид и
инвалидируется.

## Отклонения

- Счётчики `FfVertex`/`FfSample`/`FfObjId` — это `api`-типы с префиксом
  `Ff`, а не дубли; layout проверяется `_Static_assert` и `size_of`-тестами.
- Bridging header Swift обходит коллизию enumerator `Protocol` через
  `#define Protocol FfErrorCodeProtocol`; настоящий фикс — отдельный
  контрактный коммит (см. `plan/milestones/M2.md`, «Не сделано»).
