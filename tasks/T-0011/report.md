# T-0011 — отчёт

Источник: `.superpowers/sdd/56-m1-contract/task-9-report.md`.

Итог: `ErrorCode::ALL` (15 кодов 0–14), `ErrorCode::key()` без wildcard,
`Cap` (12 прав, `#[repr(i32)]`), `CapToken { slot, generation }` 8 Б,
`GrantTable` (deny-by-default, выдача только по гранту, проверка слота и
поколения, сужение `narrow`, отзыв `revoke_all`), `check_cap`.

Проверки: `cargo test -p fastform-api` — 121 тест, `error_and_cap` — 15;
`cargo nextest run --workspace` — 466 passed;
`RUSTDOCFLAGS="-D warnings" cargo doc` — clean; L1 15/15 и L2 27/27 —
зелёные.

Коммиты: `f2887f6`, `123629f`.
