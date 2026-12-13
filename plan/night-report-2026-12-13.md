# Ночной прогон 2026-12-13: M0, M1, M2

Ветка `worktree-m0-standards`, worktree
`.claude/worktrees/m0-standards`, `main` не тронут. Всё ниже — из
закоммиченных артефактов и фактических прогонов.

## Что готово

### M0 — контур разработки

- Контур собран: 15 L1 / 12 L2 проверок, seeded-тесты, `xtask tasks`,
  `agents`, `codegen`, hooks, CI, policy digest, golden, mutants, manifest,
  red-check, test-diff-guard.
- Финальный review: 5 Important закрыты (`64da218`…`ff4e010`), workflows
  перенесён в L1, strict post-red для integration-тестов.
- V2: последний полный вердикт — **ACCEPT** на `91f4d32`; финальный
  re-audit после `ff4e010` запрошен (отчёт `verdict.md`).
- Пакет: `plan/milestones/M0.md`, `tasks/T-0001.md`, отчёты в
  `.superpowers/sdd/55-m0-implementation/`.

### M1 — контракт API v0

- Реализованы и закоммичены: `fastform-math`, `fastform-api`
  (типы/документ/`ChangeSet`/CBOR/контейнер/`CapToken`), `fastform-core`
  (apply/инверсия/history), `fastform-compose` (манифест/конфиг/lock/схемы),
  WIT-контракты, `fastform-ffi` (C ABI/заголовок/C-smoke).
- Фиксы финального review: Modify revalidation, лимиты payload/ChangeSet,
  Ext namespace, import-edge allowlist (`53974b7`, `1c41df7`, `738dae5`,
  `8c7c2c5`, `7c05507`, `22abbed`).
- Scoped re-review: **Approved**, 0 Important open; 4 Minor записаны
  (`N2`, `N5`, `N6`, `N7`).
- Числа на текущем head: 642 теста (4 skipped), L1 15/15, L2 27/27,
  `mise run ci` зелёный.
- Пакет: `plan/milestones/M1.md`, `design/45-api-v0-shapes.md`,
  `plan/56-m1-contract.md`, задачи `T-0002…T-0011`.

Необратимые решения на подпись: **C1** (Sample 32/Vertex 24/ObjId 128),
**C2** (C ABI), **C5** (canonical CBOR/FFRM), **C6** (`ChangeSet` v1),
**C7** (`CapToken`). Полные формулировки — `design/45 §13` и
`plan/milestones/M1.md`.

### M2 — документ и карандаш

- В ветке: core R-tree/history (`81ed5ce`), render-меши/кадр (`0faf99a`),
  кисть pencil (`6106c43`, `a310edf`), T0-путь FFI (`25908ab`),
  golden-геометрия `.ffgeom` + матрица (`04f3c84`), bench (`bdd8cab`),
  iOS-оболочка (`765aced`), пакет приёмки (`e741bcf`).
- Числа: bench `push` p99 **34 625 ns** @480 Hz при пороге 800 000 ns
  (N = 10 000, proxy); golden: 7/7 временных дайджестов совпали на
  aarch64/x86_64/wasm32; **645 тестов** (4 skipped), L1 15/15, L2 27/27.
- Финальный review M2: 3 Important закрыты `9e140bc` (world-transform
  запекается в вершины; `design/46 §5.2` = фактический `.ffgeom`;
  `MAX_CHANGESET_BYTES`/`counter` проверяются в apply). Scoped re-review:
  **Approved**; Minors перенесены в `plan/milestones/M2.md`.
- Пакет: `plan/milestones/M2.md`, `design/46-m2-core-render-brush.md`,
  `plan/57-m2-document-brush.md`, задачи `T-0012…T-0019`.

## Что не сделано / блокеры

1. **iPad-демо — проверено.** После Trust приложение запускается, штрих
   пальцем/Pencil рисуется, счётчик дошёл до 18, Undo/Redo/Clear работают;
   скриншот `device/stroke.png`. Два дефекта пайплайна исправлены в
   `89b2f3f` (`uchar4Normalized` → `float4`; drawable из
   `CAMetalDisplayLink`). Задержка субъективно заметна; e2e-числа с
   устройства (signposts/push.csv) — M3, не заявляются как сделанные.
2. **Golden-фикстуры:** `.ffgeom` не подписаны человеком; writer создаёт
   их в `target/geometry-fixtures`, `golden-cross` без файлов падает
   закрыто. Нужен human bless (`GOLDEN_BLESS=human`).
3. **V2 по M0:** финальный re-audit после strict-guard фикса ожидается;
   предыдущий полный вердикт — ACCEPT.
4. **M2 final review:** выполняется; при находках будет фикс-раунд.

## Что нужно от человека утром

1. Демо уже проверено; при желании повторить штрих и посмотреть субъективную
   задержку.
2. Подписать (или отклонить) C1/C2/C5/C6/C7 в `plan/milestones/M1.md`.
3. Подписать `.ffgeom` (`GOLDEN_BLESS=human`) или отложить.
4. Решить, продолжать ли M3 (store/поколения/safe mode, e2e-замер) или M4 (UI).
