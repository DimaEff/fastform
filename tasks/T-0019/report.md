# T-0019 — отчёт

Пакет M2 собран из коммитов `5a1a4fb … bdd8cab` (M2) и `765aced` (iOS) на
HEAD `7c05507`; подпись M1 — `5f852b7`.

## Артефакты

- `plan/milestones/M2.md` — 8 задач, машинная приёмка с числами, раздел
  «Не сделано», принятые переносы, пустые поля подписи.
- `tasks/T-0012.md … T-0019.md` и каталоги доказательств `T-0012…T-0019/`.
- `tasks/index.md` — пересобран `xtask tasks index`.
- `.superpowers/sdd/57-m2-document-brush/report.md` — итог, числа, блокеры,
  диапазон коммитов.

## Гейты пакета

Прогон на чистом worktree от `7c05507` (в общем дереве шла правка
`xtask/src/checks/imports.rs` другого агента, позже вошедшая в `7c05507`):

- `mise run verify` (L1) — exit 0, 15/15.
- `mise run verify-l2` — exit 0, 27/27.
- `cargo nextest run --workspace --locked` — 642 passed, 4 skipped.
- `cargo run -q -p xtask -- codegen --check` — ok.
- `cargo run -q -p xtask -- agents check` — ok.
- `cargo run -q -p xtask -- tasks check` — ok.

## Что не сделано

- Golden `.ffgeom` не подписаны; committed-матрица не запускалась.
- iPad-демо: сборка и установка есть, запуск заблокирован Trust-шагом;
  штрих визуально не проверен; `push.csv` с устройства нет.
- Симулятор отсутствует: XCTest/XCUITest не запускались.
- Advisory-бенчмарки кадра и R-tree не реализованы.
