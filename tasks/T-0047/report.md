# T-0047 — отчёт

Задача 9 плана M4.

Итог: `UiTokens.swift` байт-идентичен генератору; RTL-валидатор отвергает seeded invalid fixtures; `mise run ios-test` заблокирован окружением (нет iOS simulator runtime), Swift-тесты гонялись на host SwiftPM в одноразовом пакете.

Проверки: `cargo run -q -p xtask -- codegen --check`, `mise run ios-build --sdk simulator`, host-SwiftPM прогон 11 тестов (по сообщению коммита).

Коммиты: `f8d31e2`.

Доказательства и ограничения зафиксированы честно: отдельный независимый ревью-лог в
репозитории отсутствует; машинные гейты и хост-прогоны указаны в `review.md`.
