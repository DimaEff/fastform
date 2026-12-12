# T-0016 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-5-report.md` (полный
отчёт); ниже — сводка и фактический статус пакета.

## Что сделано

- `crates/fastform-conformance/src/geometry.rs` — `GeometryFixture`,
  `encode_fixture`/`decode_fixture` (`.ffgeom` v1: `FFGEOM 00 01`, LE-целые,
  `Sample` 32 Б, `Vertex` 24 Б, digest), `geometry_digest`
  (BLAKE3 по домену `fastform/geometry/v1`, явная сериализация полей),
  `replay`, `first_difference`.
- `tests/golden_geometry.rs` — round trip, первое расхождение, `-0.0`,
  битый magic/truncation/digest, детерминизм и батч-инвариантность replay,
  `#[ignore]`-писатель и `#[ignore]`-матрица committed-фикстур.
- `tests/z_order.rs` — D3: порядок детей/батчей от `OrderKey`, не от порядка
  вставки или `ObjId`.
- `xtask/src/golden_cross.rs` — парсер строк
  `GEOMETRY target=… fixture=… digest=…`, отказ при расхождении/пропуске.
- `rust-toolchain.toml` — `x86_64-apple-darwin`; `.cargo/config.toml` —
  wasmtime-runner с preopen каталога фикстур и `--env FASTFORM_TARGET`.

## Проверки

- `cargo nextest run -p fastform-conformance` — 14 passed, 2 skipped.
- `cargo test -p xtask --test golden_cross` — 9 passed.
- 7 временных фикстур (`pressure_ramp`, `taper_both`, `sharp_turn`,
  `degenerate`, `width_clamp`, `long_stroke`, `fma_canary`) прогнаны
  `golden-cross`: все дайджесты совпали на aarch64/x86_64/wasm32.
- Без фикстур `golden-cross` падает fail-closed.

## Статус: review, не done

Временная копия фикстур удалена; `golden/inputs/geometry/` содержит только
`.gitkeep`, `golden/manifest.blake3` не покрывает `.ffgeom`. Подписи человеком
нет, поэтому committed-матрица не запускалась и зелёным гейтом не считается.
Следующий шаг — `GOLDEN_BLESS=human xtask golden bless` и `mise run
golden-cross` (Task 8, человеческий шаг).

Коммиты: `04f3c84` (golden-геометрия и кросс-таргет), `21835af` (x86_64 в
doctor и policy re-pin).
