# T-0006 — ревью

Источник: `.superpowers/sdd/56-m1-contract/task-4-review.txt`.

Вердикт по `8b19242`: CHANGES REQUIRED — 0 Critical, 5 Important, 5 Minor.
Important 1 (decoder принимал неканонический CBOR) закрыт `a767e8c`;
Important 2 (порядок `produced_by`/`requires` не выводился из байтов) и
Important 3 (нет независимых golden-векторов) закрыты `ce0667a`;
Important 4/5 (patch-тест и empty-ops/варианты payload) покрыты в
`ce0667a`/`a767e8c`. Minor M1/M3/M4/M5 зафиксированы в отчёте M1;
`canonical.rs` не создан — логика в `encode.rs`/`decode.rs`.
