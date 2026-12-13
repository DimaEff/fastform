# T-0023 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-2-report.md`.

Итог: `SafeRelPath` — один парсер §9.3; каноническое дерево и `tree_hash`
исключают ровно файл подписи; извлечение tar.zst с лимитами §2.3 отвергает
traversal, symlink/hardlink, PAX, bomb, setuid/FIFO/socket и case/NFC-NFD
коллизии; общий corpus фикстур закоммичен.

Проверки: `cargo nextest run -p fastform-store --test path --test corrupt`,
L1/L2; коммит с `gate-change`.

Коммиты: `dff04bd`, `51f835c`.
