# T-0010 — отчёт

Источник: `.superpowers/sdd/56-m1-contract/task-8-report.md`.

Итог: `fastform-ffi` (`staticlib`/`cdylib`/`rlib`), 11 функций
`design/45 §10`, непрозрачный `FfDoc`, `catch_unwind` на каждой границе,
паника → `Poisoned`, `BufferFull` без частичной записи, проверка потока;
`cbindgen 0.29.4` → `contracts/ffi/fastform.h`; `codegen --check` сравнивает
заголовок побайтово; C-smoke `clang -std=c11 -Wall -Werror`.

Проверки: `cargo test -p fastform-ffi` — 2 unit + 7 integration;
`cargo test -p xtask --test codegen` — 8 passed;
`cargo nextest run --workspace --locked` — 487 passed;
`mise run ci` — зелёный; L1 15/15 — зелёный.

Коммит: `5f852b7`.
