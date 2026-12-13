# T-0026 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-5-report.md`.

Итог: `install_artifact` проверяет подпись до распаковки, trust store с TOFU,
`BundleInventory` как host trust anchor, provenance tier из источника,
descriptor tree T0 без кода; `tree_hash` не зависит от байтов подписи.

Проверки: `cargo nextest run -p fastform-store --test signature --test corrupt`.

Коммиты: `ec8efe5`, `e855ea4`.
