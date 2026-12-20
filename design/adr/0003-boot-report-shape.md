# ADR-0003: Форма JSON `BootReport` — `fastform.boot-report/1` (P7a gate)

Статус: **accepted, 2026-12-20.** Фиксирует P7a gate по альтернативе (B)
`plan/59-m4-ui.md`: форму read-only отчёта `ff_boot_report` и pinned-фикстуру
`contracts/fixtures/boot_report_v1.json`. `plan/milestones/M3.md` остаётся
`status: review` (не signed); этот ADR не подписывает M3, а фиксирует форму,
которую M3-код уже отдаёт через `fastform_store::BootReport`
(`design/47 §5.4`, `crates/fastform-store/src/boot.rs`).

## Контекст

`design/48 §1.7` (v2.6a) требует от `ff_store_open`/`ff_boot_report` C ABI
read-only JSON схемы `fastform.boot-report/1` с полями `schema`, `outcome`
(`normal|safe_mode|recovery`), `reason`, `failed[]`, `pending[]`, `skipped[]`,
`warnings[]`, `actions[]`, `diagnostics_path?`, `generation?`, `current?`,
`last_good?`, лимитами ≤ 64 КиБ, массивы ≤ 256, строки ≤ 4 КиБ и truncation
flag. `design/49 §7` повторяет тот же словарь. Ни форма элементов массивов,
ни значения `outcome`/`reason`, ни имя truncation flag там не зафиксированы,
а `fastform_store::BootReport` имеет другую (вложенную) форму: `activation`,
`recovered`, `quarantined`, `skipped`, `warnings`, `last_failure`,
`available_actions`, `rollback` (`design/47 §5.4`).

Поэтому Task 7 не может начинаться до фиксации отображения `BootReport →
fastform.boot-report/1`. M3 пакет не подписан (`status: review`), выбран
разрешённый планом путь (B): ADR + закоммиченная pinned-фикстура до
реализации.

## Решение

### 1. Верхнеуровневый JSON

Компактный UTF-8 JSON (без пробелов/переводов строк; без завершающего NUL
или `\n`), ключи в порядке:

```json
{
  "schema": "fastform.boot-report/1",
  "outcome": "normal | safe_mode | recovery",
  "reason": "<stable token>",
  "failed": [],
  "pending": [],
  "skipped": [],
  "warnings": [],
  "actions": [],
  "truncated": false,
  "diagnostics_path": "<optional string>",
  "generation": 0,
  "current": 0,
  "last_good": 0
}
```

- `schema` — константа `"fastform.boot-report/1"`; `ff_boot_report_schema()`
  возвращает целочисленную версию схемы `1`.
- `outcome`:
  - `"safe_mode"` — если `BootReport.activation` = `Activation::SafeMode(_)`;
  - иначе `"recovery"`, если `recovered` непуст, или `rollback` = `Some(_)`,
    или `quarantined` непуст, или `activation` = `Activation::Retry { .. }`;
  - иначе `"normal"` (`FirstRun`, `Normal`, `Trial`).
- `reason`:
  - `safe_mode` — `snake_case`-токен `SafeModeReason` (`explicit`,
    `crash_loop`, `corrupt_boot_marker`, `corrupt_config`, `config_invalid`,
    `lock_missing`, `artifact_unavailable`, `no_usable_generation`,
    `corrupt_journal`, `corrupt_quarantine`, `quarantine_conflict`,
    `version_too_new`);
  - `recovery` — первый по порядку: `snake_case`-токен `RecoveryKind` из
    первого элемента `recovered`, иначе `"rollback"` при `rollback = Some`,
    иначе `"quarantined"` при непустом `quarantined`, иначе `"retry"`;
  - `normal` — `"ok"`.
- `generation?` — `report.generation` (номер поколения, `Some` → поле
  присутствует); `last_good?` — `report.last_good`; `current?` —
  `store.current()` (указатель `current`, read-only).
- `diagnostics_path?` — **не** выводится `ff_boot_report`: read-only store
  диагностику не экспортирует и путей не раскрывает. Поле зарезервировано
  для host-производного относительного имени уже экспортированного файла
  (без абсолютных путей и секретов); в fixture отсутствует.
- `truncated` — всегда присутствующий boolean (truncation flag). `true`, если
  хотя бы одна строка или массив обрезаны по правилам §3.

### 2. Элементы массивов

Все элементы выводятся из полей `fastform_store::BootReport`; порядок
элементов сохраняется (детерминизм store), дубли не переупорядочиваются.

- `failed[]` — последствия отказов:
  1. `report.last_failure` (если есть) → один элемент;
  2. затем каждый `report.quarantined` → элемент с
     `code = "quarantined.<snake_case QuarantineReason>"`.

  Форма элемента (`id`, `version`, `code`, `detail`, `attempts` обязательны;
  `generation`, `at` опциональны и опускаются при `None`/пустом значении):

  ```json
  {"id":"com.example.x","version":"1.3.0","code":"store.activation.health",
   "detail":"health check failed","attempts":2,"generation":7,
   "at":"2026-09-21T00:00:00Z"}
  ```

  - `id`/`version` — из `FailureRecord.plugin` или `QuarantineEntry`
    (`id=""`, `version=""`, если отказ не атрибутирован плагину);
  - `version` — `major.minor.patch`;
  - для `last_failure`: `code`/`detail` из записи, `attempts` = `attempts`,
    `generation` = `generation`, `at` = RFC 3339 строка `at`;
  - для `quarantined`: `code` как выше, `detail = ""`, `attempts = failures`,
    `generation`/`at` отсутствуют (в `QuarantineEntry` их нет).
- `pending[]` — элементы `{ "id": string, "awaiting_capability": string }`
  (`design/41 §5.4`, `StartupReport`). В store-read-only отчёте всегда `[]`:
  ожидание capability — host-состояние активации, которого в durable store
  нет; поле и форма зарезервированы для объединения с host-отчётом.
- `skipped[]` — `report.skipped`, затем `SafeMode.disabled` из активации
  `Activation::SafeMode` без повторов по паре `(id, version)` (элемент из
  `skipped` приоритетен). Форма:

  ```json
  {"id":"com.example.x","version":"1.3.0","reason":"quarantined"}
  ```

  `reason` — `snake_case`-токен `SkipReason` или `DisabledReason`
  (`unavailable`, `quarantined`, `dependency_disabled`, `declarative`,
  `not_in_bundle`, `not_bundled`, `config_invalid`, `no_artifact`).
- `warnings[]` — `report.warnings`: `{ "code": string, "detail": string }`.
- `actions[]` — `report.available_actions` в существующей serde-форме store:
  `{ "action": "disable_third_party"|"rollback_last_good"|
  "export_diagnostics", "available": bool, "unavailable_reason": string|null }`.
  Наличие `actions[]` в JSON не означает кнопок в UI: D5(a) экран recovery
  действий не рисует.

`recovered[]` и `rollback` не имеют отдельных полей в `design/48 §1.7`; их
наличие отражено в `outcome`/`reason`, а полный `BootReport` и
`render_report` остаются доступны host/CLI.

### 3. Лимиты и truncation

- Строки (все значения-строки и элементы массивов): ≤ 4096 байт UTF-8
  (декодированное значение) после обрезки по границе UTF-8 символа; обрезка
  любой строки ставит `truncated = true` и никогда не рвёт многобайтовый
  символ.
- Массивы `failed`, `pending`, `skipped`, `warnings`, `actions`: каждый
  ≤ 256 элементов; лишние элементы отбрасываются с хвоста, `truncated = true`.
- Итоговый JSON ≤ 65536 байт (64 КиБ). После лимитов §3.1, если сериализация
  больше 64 КиБ, из самого длинного непустого массива (при равенстве — раньше
  в порядке `failed`, `pending`, `skipped`, `warnings`, `actions`)
  отбрасывается хвостовой элемент с `truncated = true`, и так до вписывания;
  если массивов не осталось, опускается `diagnostics_path?`. Закрытые поля
  (схема, `outcome`, `reason` ≤ 4 КиБ, числа) в 64 КиБ помещаются всегда.

### 4. Read-only политика и ABI

- `ff_store_open(root_utf8, out)`: `root_utf8` — NUL-терминированная строка
  ≤ 4096 байт включая NUL, валидный непустой UTF-8; иначе `InvalidArgument`,
  `*out = null`. Открытие — только `Store::open_for_report(root,
  ProfileName::new("default"))`: без эксклюзивной блокировки, без записи, без
  активации поколения. `ff_store_close(null)` — no-op.
- `ff_boot_report(store, buf, cap, written)`: читает `store.read_report()` и
  `store.current()`, рендерит JSON выше. `*written` — требуемый размер
  (включая на `BufferFull`); при `buf=null` или `cap < required` пишется
  `BufferFull`, ни один байт `buf` не меняется. `written=null` или
  `store=null` → `InvalidArgument`. Ошибки store отображаются через
  `StoreError::error_code()` (`design/47 §1.4`). Паника/чужой поток →
  `Poisoned`, хендл помечается poisoned; последующие вызовы → `Poisoned`.

### 5. Pinned fixture

`contracts/fixtures/boot_report_v1.json` — компактный JSON ровно в форме §1
для детерминированного минимального safe-mode store (маркер `crash_loop` с
trial target 7, `current=7`, `last_good=6`, запись `last_failure` и одна
запись `quarantine.json`). Фикстура сверяется байт-в-байт с выводом
`ff_boot_report` на этом состоянии и проходит структурную валидацию полей,
лимитов и enum'ов. До подписания M3 recovery-экран (Task 19) использует
pinned-фикстуру, а не живой store (`plan/59-m4-ui.md` P7a gate).

## Последствия

- Форма JSON зафиксирована до реализации Task 7; изменения формы — новый
  ADR и новая версия схемы (`fastform.boot-report/2`), а не правка этой.
- Store остаётся строго read-only для FFI; никаких `ff_store_action` в M4
  нет (P7b вне плана, D5(a)).
- `plan/milestones/M3.md` не меняется и остаётся `status: review`; M3 не
  объявляется signed.

## Отклонённые альтернативы

- **Сериализовать `fastform_store::BootReport` как есть.** Противоречит
  `design/48 §1.7`: другие имена/поля (`activation`, `recovered`,
  `quarantined`), нет `schema`/`outcome`/`current`, нет лимитов и
  truncation flag.
- **Ввести отдельные поля `recovered[]`/`quarantined[]`/`rollback?`.**
  Выходит за закрытый список полей `design/48 §1.7`; форма фиксируется
  ADR в пределах списка.
- **Ждать `plan/milestones/M3.md status: accepted`.** M3 остаётся
  `status: review`; план разрешает альтернативу (B) — ADR + pinned фикстура.

## Ссылки

- `design/48-ui-m4.md` §1.7, §2.7, §9 D5.
- `design/49-edit-abi.md` §7, §9.
- `design/47-store-generations.md` §1.4, §5.4.
- `design/41-recommended-api-contract.md` §5.4.
- `plan/59-m4-ui.md` P7a gate, Task 7, Task 19.
