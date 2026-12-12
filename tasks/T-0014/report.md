# T-0014 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-3-brief.md`; отдельного
`task-3-report.md` нет, итог восстановлен по коммитам `6106c43`, `acdd976`,
`decea3b`, `6f55934`, `a310edf` и коду.

## Что сделано

- `plugins/brush-pencil` — `Pencil`/`PencilStroke` с `id =
  com.fastform.brush.pencil`, `info()` (Pencil, пустая иконка, JSON-схема
  параметров), `cost_hint` (250 нс/сэмпл, 480/вызов, restyle не cheap,
  без аллокаций); слои `contract`/`domain` (`params`, `filter`, `taper`,
  `tess`, `stroke`, `tests`).
- Алгоритм `design/46 §3.3`: сглаживание скоростно-зависимой alpha,
  передискретизация с `carry`, лента и шапки без `sin/cos`, входная/выходная
  фаски, `-0.0 → +0.0`, накопление длины `f64`.
- `crates/fastform-compose` — зависимость на плагин и
  `brush_engine(id) -> Option<&'static dyn BrushEngine>`; прямого ребра
  `ffi → plugins` нет.
- `clippy.toml` — запрет `f32/f64::mul_add` и `sqrt`;
  `xtask/src/checks/forbidden_api.rs` — сканирование `plugins/*/src` и
  seeded-тест `forbidden_api_plugins.rs`.
- `Cargo.toml` — `plugins/*` в `members`, убраны из `exclude`.

## Тесты

27 тестов: `contract.rs` — 17, `batch_invariance.rs` — 2, `no_alloc.rs` — 2,
`domain/tests.rs` — 6. Покрыты: батч-инвариантность для разбиений 1/7/32/480,
нулевые аллокации в `push`, валидация параметров, `finish` без flush →
`Internal(1)`, NaN/убывающее время → `BadParams`, лимиты сэмплов/точек,
`BufferFull`, штрих-точка, clamp ширины, `restyle` → `Unsupported`.

## Отклонения

- `a310edf`: `BrushError::Internal(1)` — tuple-вариант замороженного
  `design/45 §6`, а не struct; `cap_segments` ограничен `[2, 8]`.
- `decea3b`: test-diff-guard расширен на `plugins`, иначе правки тестов
  плагина не защищались.
