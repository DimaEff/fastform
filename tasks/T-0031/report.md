# T-0031 — отчёт

Источник: `.superpowers/sdd/58-m3-store/task-10-report.md`.

Итог: журналируемый `quarantine`, exact-version `release`, disable всех
non-bundled; любой возвращённый `activation` проходит `eff(g,Q_after)`;
corrupt quarantine обрабатывается fail-closed на полном инвентаре.

Проверки: `cargo nextest run -p fastform-store --test corrupt --test report`.

Коммиты: `f270bcc`, `70bab03`, `a036b46`.
