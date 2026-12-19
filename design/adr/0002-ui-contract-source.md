# ADR-0002: UI-контракт — схема как источник истины (расширение C9)

Статус: **accepted, 2026-12-19.** Расширяет C9 (`design/43 §2.2`) на
`contracts/ui/**` и фиксирует schema-2 bump манифеста для
`[host_requirements]` (C4, D6/P10).

## Контекст

C9 говорил, что JSON-схемы `plugin.toml`/`config.toml`/`fastform.lock`
генерируются из Rust-типов и проверяются `xtask codegen --check`. Для UI
M4 `design/48 §1.2/§3.3/§4.2` требует обратного направления:
`contracts/ui/ui-node.schema.json` — единственный источник истины для
закрытого словаря `UiNode`/`SlotContent`/`Leaf`/`StyleRef`, а Swift-типы
(задача 9) пишутся под схему. Без ADR возможны два диалекта (`UiNode` в
Swift и `PanelNode` в схеме) и ручной дрейф `UiTokens.swift`.

Параллельно `design/48 §4.9` вводит `[host_requirements]` в `plugin.toml`:
закрытые host features (`pencil`, `metal`, `surface:embedded`), точное
равенство `api_level`, `filesystem` как permission, `arch` как ограничение
артефакта. Это schema 2 строгого манифеста (`design/45 §9`) с влиянием на
C4/codegen/lock/config_hash.

## Решение

1. **Schema → Swift.** `contracts/ui/ui-node.schema.json` и
   `contracts/ui/panel.schema.json` — source of truth. `UiNode`/`SlotContent`/
   `Leaf`/`LeafFields`/`StyleRef` в Swift (Task 9) конформят схеме; каждый
   `contracts/ui/fixtures/*.json` валидируется схемой и кодеком Swift.
   Направление «Swift-тип первичен, схема генерируется» отклонено: словарь
   закрыт, а кодогенерация Swift-моделей из JSON Schema добавила бы второй
   генератор и потеряла бы associated-type форму.
2. **Генерируется только `UiTokens.swift`.** `contracts/ui/tokens.json` —
   данные; `xtask codegen` рендерит `UiTokens.swift` детерминированно
   (сортировка ключей, UTF-8, trailing newline). `codegen --check` сравнивает
   байты: правка `UiTokens.swift` руками валит гейт.
3. **`PanelNode` — нормализованный subset.** Таблица нормализации и общие
   фикстуры — `contracts/ui/panel-normalization.json`; `column`→`stack`,
   `color-picker`→`color-swatch`, `canvas-preview` использует токен
   `preview.size`, `height` запрещён. Лимиты копии: ≤ 32 КиБ, ≤ 200 узлов,
   глубина ≤ 8 — проверяются валидатором, а не prose.
4. **`(SlotId, SlotContent)` матрица — валидатор.** `pluginPanel` только под
   `plugin-panel.*`; `canvas-surface` только `canvas.surface`; `poster`/
   `image-thumb` — `inspector.properties`/`empty-state.recent`;
   `canvas-preview` — `plugin-panel.tool-options`. Schema проверяет закрытые
   enum и отсутствие неизвестных полей (pixels/height/closures), Rust-валидатор
   (`fastform-compose::ui`) — матрицу и бюджеты.
5. **Schema 2 манифеста.** `contracts/schema/v2/plugin.schema.json` генерируется
   из `ManifestV2` (schemars), `contracts/schema/capabilities.schema.json` — из
   `CapabilityRequirements`. `contracts/schema/v1/` остаётся для исторических
   фикстур. `host_requirements.features` — закрытый enum, `uniqueItems`,
   `maxItems: 16`; дубликаты/неизвестные — ошибка на parse/validate. `api_level`
   — `u32` и точное равенство `host_api`; range-синтаксис не парсится.
   `filesystem` живёт только в `[permissions].filesystem`; `arch` — только в
   artifact metadata (`ArtifactMetadata.arch`), не в capabilities. Никаких
   device-model строк в схемах/манифестах.
6. **Влияние на lock/config_hash.** Разрешённая конфигурация (`ResolvedPlugin`)
   и `fastform.lock` (`Package`) получают необязательное `host_requirements`,
   опускаемое при пустом значении, поэтому исторические фикстуры и fixed-вектор
   `config_hash` не меняются. Непустой `[host_requirements]` входит в
   `config_hash` (canonical CBOR) и в канонический lock; смена требований
   меняет lock и требует перегенерации (иначе `--locked`/`reproducible_eq`
   видит расхождение).
7. **Гейты.** `xtask codegen --check` проверяет: сгенерированные схемы v1/v2/
   capabilities, `contracts/ui/*` (парсинг, компиляция схем, фикстуры,
   нормализация), байты `UiTokens.swift` и заголовок cbindgen. `mise run
   ffi-smoke` компилирует C-smoke с `cc -std=c11 -Wall -Werror` и проверяет
   `ff_api_version() == 2`.

## Последствия

- Любое изменение UI-словаря начинается со схемы/`tokens.json` и фикстур;
  правка сгенерированного файла валит L1.
- Swift-типы задачи 9 не генерируются, но обязаны пройти conformance по
  всем `contracts/ui/fixtures/*.json`; это дешевле, чем поддерживать
  генератор associated-value enum.
- `contracts/schema/v1/` не переписывается под schema 2; v2 — аддитивный
  файл. Потребители выбирают схему по `schema` в манифесте.
- Защищённые пути (`xtask/**`, `mise.toml`, `contracts/**`) меняются в
  одном коммите Task 0 с пере-пином policy digest и маркерами гейтов.

## Отклонённые альтернативы

- **Генерировать Swift `UiNode` из JSON Schema.** Теряет closed enum
  associated values и требует второго генератора; отклонено.
- **`requires`/`[capabilities]` для host features.** Смешивает manifest
  capabilities и требования к хосту, дублирует `filesystem`; отклонено
  (`design/48 §4.9`).
- **Range `api_level`/`host_api >= N`.** Недетерминированная матрица
  совместимости; отклонено (`design/41 §9.2`).
- **Per-device manifests.** Device-model строки ломают capability-фильтрацию
  и один artifact на tier/arch; отклонено (D6).

## Ссылки

- `design/48-ui-m4.md` §1.2, §2.15, §3.2–3.3, §3.9, §4.2, §4.9.
- `design/49-edit-abi.md` §1, §9.
- `design/43 §2.2` (C9), `design/45 §9–10`, `design/41 §9.2`.
- `plan/59-m4-ui.md` Task 0.
