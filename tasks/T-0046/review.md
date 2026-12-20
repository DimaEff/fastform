# T-0046 — ревью

Статус: `done` по зелёной машинной приёмке и committed доказательствам.
Независимый ревью-вердикт в репозитории не сохранён и не выдумывается.

Машинные проверки: `cargo test --locked -p fastform-ffi --test ffi_conformance`, `cargo test --locked -p fastform-conformance --test m4_abi`, `cargo run -q -p xtask -- verify --only ast_grep`.

Коммиты: `b494305`.
