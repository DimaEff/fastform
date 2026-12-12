# FastForm — карта для агентов

Это карта, а не конституция. Правила живут в исполняемых гейтах и в
[design/44](design/44-ai-development-standard.md); файл показывает, где что
лежит и как проверить работу.

## Одна команда

`mise run verify` — L1: секунды, без компиляции, перед каждым коммитом.
Перед пушем — `mise run verify-l2`. Полный тестовый прогон — `mise run test`.

Хук вызывает тот же `xtask`. `mise run xtask-build` собирает бинарь, который
хук запускает; `xtask hooks install` копирует его и включает `.githooks`.

## Границы

- Импорты плагинных слоёв — только по
  [design/44 §3](design/44-ai-development-standard.md); проверка
  `xtask verify --only imports`.
- `fastform-api` и `fastform-math` — `no_std`; `fastform-math` без `alloc`.
- `unsafe` запрещён везде, кроме `fastform-ffi`.
- Платформенный `cfg` разрешён только в `fastform-ffi`, `fastform-wasm`,
  `fastform-store` и приложениях.
- Тесты живут в `xtask/tests` и в inline-модулях; корневого tests/ нет.

## Генерируемые файлы

- `tasks/index.md` — `xtask tasks index`; руками не правится,
  `xtask codegen --check` ловит расхождение.
- `golden/manifest.blake3` — `xtask golden compare`; bless делает только человек.
- `Cargo.lock` — коммитится; сборки идут с `--locked`.
- Бинарь для хуков собирается в target/ командой `mise run xtask-build` и не
  коммитится.

## Когда гейт упал

1. Прочитать правило и файл из вывода проверки.
2. Запустить только упавшую проверку: `xtask verify --only <name>`.
3. Исправить причину. Не ослаблять тест, не добавлять allow и не обходить гейт.

## Если не получается

- Остановиться и спросить человека: «остановись и спроси» — легальный исход.
- Не менять `design/44-ai-development-standard.md` и гейты ради зелёного.
- Отклонение оформляется в report.md с причиной и подтверждается ревьюером.

## Доказательство

- Приёмка — команда из frontmatter задачи, например `tasks/T-0001.md`.
- Красная фаза: `xtask red-check`.
- Тесты не ослабляются: `xtask test-diff-guard`.
- Отчёт и ревью лежат рядом с задачей; формат описан в `tasks/README.md`.
- `mise run verify:selftest` доказывает, что каждая проверка ловит засеянную
  ошибку.
