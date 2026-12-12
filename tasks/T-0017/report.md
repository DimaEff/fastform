# T-0017 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-6-report.md` (полный
отчёт); ниже — сводка для пакета M2.

## Что сделано

- `crates/fastform-conformance/src/bench.rs` — `BenchConfig`, `Clock`,
  `PushSample`, `Percentiles`, `stream` (SplitMix64, режимы 120/240/480 Гц),
  `run`, `to_csv`, `percentiles` (nearest-rank), `verdict`, baseline-хелперы.
- `tests/push_bench.rs` — `#[ignore]`-замер через `Pencil` (пишет
  `reports/bench/push_<target>_<mode>.csv`) и `#[ignore]`-сравнение с
  baseline (advisory; fail-closed без baseline).
- `bench/baseline.toml` — порог 800 000 нс, N = 10 000, `note = "proxy"`.
- `mise.toml` — `bench-push`, `bench-compare`, `bench-baseline`; release-профиль.

## Числа

| Режим | N | p99 | Порог | Вердикт |
|---|---|---|---|---|
| 120 Гц | 10 000 | 9 041 нс | 800 000 нс | ok |
| 240 Гц | 10 000 | 19 417 нс | 800 000 нс | ok |
| 480 Гц | 10 000 | 34 625 нс | 800 000 нс | ok |

CSV: три файла по 10 001 строке с контрактным заголовком в
`reports/bench/`. `bench-compare` — exit 0, `equal`/`advisory`.

## Отклонения

- `xtask bench` не добавлялся по указанию координатора: оркестрация — задачи
  mise; baseline пишется `BENCH_WRITE_BASELINE=1` (`mise run bench-baseline`).
- `Instant` — в тесте, не в библиотеке: `fastform-conformance` остаётся
  `#![no_std]` и проверяется сборкой под `thumbv7em-none-eabihf`; библиотека
  принимает `&dyn Clock`.
- Имя файла — `push_<target>_<mode>.csv`; режимы 120/240/480.
- Замер на устройстве (`push.csv`, `os_signpost`) — человек, не сделано.

Коммит: `bdd8cab` (`feat(m2): бенчмарк push и CSV`).
