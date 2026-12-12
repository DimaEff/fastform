# T-0008 — отчёт

Отдельного `task-6-report.md` нет. Источники: коммиты и
`task-6-review.txt`.

Итог: `Manifest`, `Config`, `ResolvedConfig`, `Lock` с
`deny_unknown_fields`; `capabilities.embedded`, `capabilities.document
.resources`, `activation.on_media_type`; три JSON Schema 2020-12 с
`additionalProperties: false`, `$id`/`$comment`, точный `schemars =1.2.3`;
позитивные и негативные TOML-примеры; `config_hash =
BLAKE3(canonical_cbor(ResolvedConfig))`; канонический порядок lock;
`document.cddl`/`changeset.cddl`; `xtask codegen --check` для схем,
CDDL-реестра и C-заголовка.

Исправления ревью: `f3673bf` (canonical-CBOR `config_hash`, канонический
lock, правила манифеста, integer-max), `2e3927a` (CDDL-оракулы),
`2ed624a` (allowlist build-скриптов `jsonschema`).

Проверки: `cargo test -p fastform-compose` — 10 passed; `cargo test -p
xtask --test codegen` — 4 passed; `codegen --check` — ok; L1/L2 — зелёные.

Коммиты: `dd2252f`, `f3673bf`, `2e3927a`, `2ed624a`.
