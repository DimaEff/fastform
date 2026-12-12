# T-0012 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-1-brief.md`; отдельного
`task-1-report.md` нет, итог восстановлен по коммиту `0faf99a` и коду.

## Что сделано

- `crates/fastform-render/src/mesh.rs` — `Mesh`, `MeshBuilder`
  (`with_capacity`, `clear`, `append_geometry`, `mesh`), `MeshFull`; при
  переполнении уже записанный префикс сохраняется.
- `src/scene.rs` — `Frame`, `DrawBatch`, `PipelineKind`, `MeshSource`, `build`;
  обход от `ROOT` depth-first в порядке `children`, `visible` — бинарный
  поиск, слияние соседних одинаковых `pipeline`/`texture`, `z` — индекс
  первого объекта.
- `src/cache.rs` — `MeshKey`, `StyleKey`, `CacheEntry`, `MeshCache` с
  бюджетом и LRU-вытеснением в `BTreeMap`; инвалидация сравнением ключа.
- `crates/fastform-api/src/brush.rs` — host-доступ
  `GeometryBuf::new/clear/vertices/indices`; `tests/geometry_buf.rs`.
- `xtask/src/checks/forbidden_api.rs` — `fastform-render` и `fastform-core` в
  `GEOMETRY_CRATES`.

## Тесты

21 integration-тест: `mesh` — 6, `frame` — 7, `cache` — 6, `geometry_buf` — 2.
Покрыты: побайтовая идентичность кадра, слияние батчей в порядке дерева,
`FrameFull`/`MeshFull` без роста, AABB, LRU, инвалидация по
`transform`/`style`/`extra`, пустой документ.

Проверки задачи: `cargo nextest run -p fastform-render` — зелёный;
`verify --only forbidden_api`, `verify --only cfg` — ok. Полный L2 на вершине
ветки — 27/27 (см. `plan/milestones/M2.md`).

## Отклонения

- `GeometryBuf` добавлен в `api`, а не в `render`: он входит в трейт кисти
  (`design/46 §8.1`).
- Кэш не знает про кисти: наполняется замыканием хоста.
