# T-0027 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-6-report.md`.

Итог: двухфазная активация `поколение → trial → swap current`, recovery
указателя, cache miss с пересборкой `store/` из артефакта, применение
quarantine, `SafeMode` для неисправимых состояний, `FirstRun` и
`TrialExpired`.

Проверки: `cargo nextest run -p fastform-store --test boot --test corrupt`.

Коммиты: `ca386f3`, `3d6543d`, `141a5cb`.
