# 41. Рекомендованный контракт плагинов FastForm

Статус: контракт, готовый к началу реализации. Синтез `design/40 §5`: A — фундамент и горячий
путь, WIT из B — только схема, WASM-тир из B/C — тёплый и холодный путь, store/capability/UI
из C. Всё здесь — решение, а не вариант; там, где решение обратимо, это сказано явно (§11).

Соглашения: идентификаторы, типы, ключи TOML и имена файлов — английские, пояснения — русские.
Время в микросекундах, если не указано иное.

## 0. Инварианты контракта

| # | Инвариант | Проверка |
|---|---|---|
| I1 | Плагин никогда не вызывается на точку — только батч `&[Sample]` | линт контракта, `research/07 §11.1 п.6` |
| I2 | Плагин не владеет историей: `ChangeSet` → инверсию считает ядро | в `ChangeSet` нет undo-полей |
| I3 | Плагин не генерирует `ObjId` и не читает часы | `ObjId` выдаёт хост; `now()` в API отсутствует |
| I4 | Плагин не аллоцирует в горячем цикле | кастомный аллокатор в тестах, gate = 0 |
| I5 | Capability проверяются на каждой границе, не только при загрузке | `check()` в каждом host-импорте |
| I6 | Любой плагин может упасть, зависнуть или вернуть мусор — хост продолжает | fuzz + crash-тесты |
| I7 | Документ с одной платформы читается на другой без потери данных | golden-документы в CI |
| I8 | Откат кода не откатывает данные; это сказано пользователю дословно | тест на строку UI |
| I9 | Store — кеш; источники истины — generation manifest и boot marker | «удали store → состояние восстановимо» |
| I10 | Ни одно действие пользователя не снимает песочницу | линт конфига: нет поля, включающего нативный код |
| I11 | Плагин не видит другие плагины, если это не объявлено | capability `interop.other_plugin` |
| I12 | Все ошибки — типизированные коды, не строки | линт: строки в error-позициях запрещены |
| I13 | **Конфигурация — данные, не язык.** В `config.toml`, `plugin.toml`, `generation.toml`, `boot.json` нет выражений, условий, интерполяции; условия платформы — поля `platforms`/`requires` | валидатор отклоняет `expression`; тест «конфиг с выражением не собирается» |
| I14 | **Регистрация — эффект.** Хост-мутация возвращает `Disposer`; эффекты разворачиваются в обратном порядке при `deactivate`; после возврата эффектов нет; повторный `dispose` — no-op | N регистраций → `deactivate` → 0 записей |
| I15 | **Один владелец состояния.** Один экземпляр на `(plugin_id, document_id)`, если нет `interop.shared`; глобальных `current`/`active` нет | линт на `static mut`/`OnceLock`; тест «два документа — два инстанса» |
| I16 | **Плагин не доказательство своего состояния.** Диагноз — по конъюнкции независимых сигналов (trap, дедлайн, отозванный `CapToken`, отсутствие эффекта) | fault-injection: плагин пишет «ok» и падает → `Trap`, не `Ok` |
| I17 | **Плоскость управления не плагин.** Safe mode, откат, отключение, экспорт диагностики работают, даже если ни один плагин не активировался | drill «все плагины падают → safe mode открывается и откатывает» |
| I18 | **UI принадлежит ядру.** Плагин не получает DOM-узел, CSS-селектор, `z-index`, размер или позицию; UI плагина — данные в зонах фиксированного словаря | артефакт без `.css`/`.html`; в API нет `ui.dom`; панель без `zone` не загружается |
| I19 | **Отказ ограничен объектом.** Ошибка рендера или парсинга одного объекта → placeholder этого объекта; документ открыт, остальной холст жив, экспорт без потерь | fault-injection: битый объект → остальные видны, файл открывается |

I13–I17 добавлены после разбора DeepSeek Harness (`analysis/13 §5.1`): каждая — урок конкретного
отказа DSH, а не общее место. Основание — `research/08 §1.4` (молчащий `inject`), `research/09 §4.2`
(исполняемый конфиг выключил подсистему), `research/08 §1.5` (два scope), `research/09 §4.4`
(ложная атрибуция отказа), `research/08 §2.3` (manager и recovery как плагины).

I18–I19 добавлены после второй волны (`research/10 §13–14`, `analysis/14 §5`). I18 — вывод из
tldraw (UI плагина — React-дерево в общем DOM) и Atom (пакеты получали Less и `priority`);
I19 — из tldraw, где неизвестный тип роняет загрузку снапшота целиком (`onValidationFailure`
rethrows), и из Rnote, где неизвестный вариант enum'а делает файл нечитаемым (`research/13 §4.2`).

## 1. Термины

| Термин | Значение |
|---|---|
| **T0 Core** | Статически слинкованный Rust в бандле. Горячий путь. Не устанавливается и не отключается по одному |
| **T1 Verified** | WASM-компонент после ревью. Широкие права; на desktop опционально в процессе-помощнике |
| **T2 Community** | Подписанный WASM-компонент, автопроверка. Узкие права |
| **T3 Local** | WASM из локального файла. Только dev, полный доступ к scratch-документу |
| **Артефакт** | `plugin.tar.zst`: манифест, `plugin.wasm`, `wit/`, `assets/`, подпись |
| **Поколение** | Иммутабельный снимок «набор плагинов + настройки + ссылки на артефакты» |
| **Tree hash** | BLAKE3 канонического несжатого дерева; **artifact hash** — BLAKE3 сжатого файла |
| **CapToken** | `{ slot: u32, generation: u32 }` — неподделываемый отзываемый дескриптор права |

## 2. Манифест плагина

`plugin.toml` внутри артефакта, единственный источник истины. Все поля обязательны, если не
помечены `optional`. Неизвестное поле — ошибка загрузки, а не предупреждение: молча
проигнорированное поле — это тихо отключённая защита.

```toml
schema = 1                                           # версия формата манифеста

[plugin]
id          = "com.example.brush.pencil-texture"     # reverse-DNS, [a-z0-9.-], ≤ 96
name        = "Pencil Texture"                       # ≤ 48
version     = "1.3.0"                                # semver, без диапазонов
api_level   = 1                                      # целое, см. §9
min_host    = "0.4.0"
license     = "MIT"                                  # SPDX
authors     = ["Jane Doe <jane@example.com>"]
description = "Текстурированная кисть с имитацией бумаги."   # ≤ 280
homepage    = "https://example.com/pencil-texture"   # optional
tier        = "community"                            # core | verified | community | local

[entry]
kind           = "wasm-component"    # wasm-component | static-rust | declarative
path           = "plugin.wasm"       # для static-rust и declarative пусто
component_hash = "blake3:9f2c...e1"  # хеш файла plugin.wasm; для declarative — хеш дерева данных
wit_hash       = "blake3:7a10...4c"  # хеш дерева wit/ — идентичность КОНТРАКТА
api_section    = "fastform:api-level" # custom section внутри .wasm; см. правило ниже

[interfaces]
provides = ["fastform:brush@1"]
requires = ["fastform:doc-read@1", "fastform:doc-write@1"]

[services]                           # поверхность межплагинного вызова, §8.1
provides = ["com.example.texture/apply@1.0"]
requires = [{ id = "com.example.vector/geom@1", optional = false }]

[activation]                         # декларативно; до срабатывания код не исполняется
on_tool           = ["brush"]
on_selection_kind = []
on_uri            = ["file:*.svg"]

[capabilities]                       # проверяется на каждой границе
document.read       = "selection"    # none | selection | page | all
document.write      = "own-layer"    # none | own-layer | scene
document.history    = false          # всегда false в MVP; поле есть, чтобы явно запретить
storage.own         = true
ui.panel            = "declarative"  # none | declarative | sandboxed-iframe (только web)
ai.invoke           = false
interop.other_plugin = []

[permissions]                        # что плагин может во внешнем мире
network    = []                      # allowlist доменов; [] = нет сети. Булева значения НЕТ
filesystem = "data-dir"              # none | data-dir | scoped
clipboard  = "none"                  # none | write | read

[limits]
memory_mb       = 64                 # на инстанс (hard, ResourceLimiter)
frame_budget_us = 1000               # на кадр (soft); hard kill на 16 000
cpu_ms_per_sec  = 50                 # на секунду (soft, счётчик хоста)
wall_ms_per_op  = 5000               # на вызов (hard, epoch-trap); HTTP-таймаут — из остатка
storage_mb      = 16                 # на `data/<id>/` (quota)

[dependencies]                       # точные версии, не диапазоны
"com.example.util.geometry" = "1.2.0"

[optional_dependencies]
"com.example.ai.inpaint" = "2.0.1"

[assets]                             # optional
icons  = "assets/icon.png"           # 128×128 PNG
params = "assets/params.json"        # JSON-схема параметров

[build]                              # optional, для воспроизводимости
reproducible = true
toolchain    = "rustc 1.83.0"

[signature]
scheme     = "minisign"
public_key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3"
file       = "plugin.minisig"
```

| Поле | Правило |
|---|---|
| `id` | Неизменяем навсегда. Смена id = новый плагин, данные старого осиротеют |
| `version` | Строго возрастает; понижение в рамках поколения запрещено |
| `api_level` | Плагин работает только на хосте с `host_api == api_level` (§9.2) |
| `tier` | Заявляется автором, проверяется хостом по источнику: `channel:stable` → не выше `verified`, `local:` → `local` |
| `component_hash` | Сверяется при каждой загрузке, не только при установке |
| `wit_hash` | Два плагина с одинаковым `wit_hash` гарантированно говорят на одном контракте |
| `api_section` | Версия API зашита в артефакт custom section, а не только заявлена в манифесте. Хост читает её **до** инстанцирования и сверяет с `api_level`; расхождение — отказ загрузки, а не предупреждение (`research/11 §5.2`) |
| `activation` | Список декларативных триггеров. До срабатывания хост не вызывает ничего, кроме `info`/`cost_hint`; триггер — значение из enum, не выражение (I13) |
| `services.provides/requires` | Поверхность вызова: имя сервиса, версия, схема методов из `wit/`. Право `interop.other_plugin` без этой поверхности — неполное разрешение (§8.1) |
| `kind = "declarative"` | Пакет данных (тема, пресет панели, экспорт-профиль): без кода, без `api_level`, без `memory_mb`, но со схемой и `tree_hash` (§6.7) |
| `limits` | Верхние границы; хост может урезать, не может повысить сверх профиля. Область действия у каждого поля своя: на вызов, на инстанс, на кадр (§2) |

**Чего в манифесте нет и не будет:** `trusted = true`, `sandbox = false`, `allow_native`,
`kind = "dylib"`, `permissions = ["all"]`, `api_version = ">=1.0"`. Это не недоработка, а
решение: каждое такое поле позволяет одному плагину снять границу для всех `[design/40 §5.4]`.

## 3. Конфиг приложения и lockfile

### 3.1 Конфиг (`config.toml`) — то, что редактирует человек

```toml
config_version = 1
host_api       = 1

[profile]
name   = "default"
preset = "full"                                  # full | minimal | read-only | имя из [preset.*]; пусто = full

[sources]
channel = "https://plugins.fastform.app/index/v1"   # подписанный индекс
# local:./plugins/x и file:./x.tar.zst разрешены только вне iOS

[[plugin]]
id      = "com.fastform.brush.pencil"
source  = "builtin"
version = "0.4.0"
enabled = true

[[plugin]]
id      = "com.example.brush.pencil-texture"
source  = "channel:stable"
version = "1.3.0"
enabled = true

  [plugin.settings]        # схема — из assets/params.json
  hardness = 0.7
  grain    = "medium"

[[plugin]]
id      = "com.example.ai.inpaint"
source  = "local:./plugins/inpaint"
enabled = false            # выключен, но остаётся в lock, данные сохраняются

[safety]
max_activations_per_hour = 5
auto_rollback_on_crash   = true
network_default          = "deny"

# Пресеты: именованные наборы, из которых собирается профиль.
# Словарь операций взят у Bevy PluginGroupBuilder (research/11 §5.5).
[preset.minimal]
plugins = ["com.fastform.brush.pencil", "com.fastform.eraser", "com.fastform.selection"]

[preset.read-only]
extends = "minimal"                              # один уровень, без циклов
disable = ["com.fastform.eraser"]                # позиция сохраняется, плагин можно вернуть
set     = { "com.fastform.brush.pencil" = "com.fastform.viewer.brush" }  # замена по позиции
```

| Правило | Формулировка |
|---|---|
| Пресет | Пресет — данные, а не код; входит в `config_hash` целиком, поэтому определяет, что именно откатывается поколением |
| Встроенные пресеты | `full`, `minimal`, `read-only` определены хостом и не редактируются; `[preset.*]` добавляет пользовательские и может `extends` встроенный. Пустой `preset` = `full` |
| Почему не отдельный файл | `research/11 §5.5` предлагал `presets.toml`. Отклонено: пресет обязан попадать в `config_hash` и подчиняться тем же слоям, что и остальной конфиг, — второй файл дал бы вторую систему хеширования и второй порядок переопределений. Форма блока сохранена, файл — нет |
| `extends` | Ровно один уровень; цикл и отсутствующий родитель — ошибка загрузки, не предупреждение |
| `disable` | Плагин не активируется, но **сохраняет позицию** в списке: `add_before/after` и порядок инициализации продолжают работать |
| `set` | Заменяет плагин в его позиции другим id/версией. Цель отсутствует — **ошибка загрузки** (в отличие от «тихого no-op»); `try_set`-режим — только для пользовательских оверлеев |
| `enabled = false` | Плагин остаётся в lock и store; `data/` не удаляется; код не активируется |
| Источники | `builtin:` (бандл), `channel:` (индекс), `local:`/`file:` (только вне iOS), `https:` (явный `--allow-url`) |
| iOS | Разрешён только `builtin:` `[Ф, research/04 §12]`. Другой источник — ошибка загрузки с понятным текстом, не тихое игнорирование |
| Слои | `layers = ["builtin", "platform:ipados", "profile:default", "user"]` — порядок задан списком, а не именем файла. Слой адресуется по `plugin.id`; патч заменяет `[plugin.settings]` **целиком**, без deep merge; патч на отсутствующий id — предупреждение с указанием слоя; конфликт версий одного id — ошибка, а не «последний победил»; `[]` отключает слой; `fastform explain <plugin\|setting>` печатает победивший слой и переопределённые |
| Неизвестное поле | Ошибка. Опечатка в `enabled` не должна тихо включать плагин |
| Удаление из конфига | Деактивация, данные живут 30 дней, затем GC. `--purge` удаляет сразу |
| Порядок | Слои слева направо, затем `[[plugin]]` основного файла; детерминированно, без зависимости от порядка в файле |

### 3.2 Lockfile (`fastform.lock`) — то, что фиксирует сборку

```toml
lock_version = 1
generated_by = "fastform 0.4.0"
config_hash  = "blake3:2d9a...77"
host_api     = 1

[[channel]]
url             = "https://plugins.fastform.app/index/v1"
index_hash      = "blake3:aa31...02"
index_signature = "minisig:RWS..."

[[package]]
id            = "com.example.brush.pencil-texture"
version       = "1.3.0"
api_level     = 1
tier          = "community"
source        = "channel:stable"
artifact_hash = "blake3:9f2c...e1"    # хеш сжатого plugin.tar.zst
tree_hash     = "blake3:7a10...4c"    # хеш канонического дерева
size_bytes    = 412_336
interfaces    = ["fastform:brush@1"]
capabilities  = ["document.read=selection", "document.write=own-layer", "storage.own"]
dependencies  = ["com.example.util.geometry@1.2.0"]
signature     = "minisig:RWT..."
yanked        = false

[[package]]
id            = "com.example.util.geometry"
version       = "1.2.0"
api_level     = 1
tier          = "verified"
source        = "channel:stable"
artifact_hash = "blake3:1c0d...8b"
tree_hash     = "blake3:44e1...9a"
size_bytes    = 88_120
interfaces    = ["fastform:geometry@1"]
capabilities  = []
dependencies  = []
signature     = "minisig:RWU..."
yanked        = false
```

| Правило | Обоснование |
|---|---|
| Lock полностью определяет набор; `--frozen` падает при расхождении с конфигом | Воспроизводимость `[Ф, research/04 §6.2]` |
| В lock попадают и выключенные плагины | Иначе `enabled=false` меняет дерево зависимостей непредсказуемо |
| `artifact_hash` и `tree_hash` — разные идентичности | Артефакт пересобирается другим компрессором; подпись покрывает `tree_hash` |
| Подпись покрывает `plugin.toml` + `tree_hash`, **не** `artifact_hash` | Иначе пересборка ломает подпись `[Ф, research/04 §7]` |
| `yanked = true` | Остаётся в существующих lock, не выбирается при обновлении |
| Один артефакт на плагин для всех платформ | Per-platform матрица C отвергнута (`40 §5.4`): она нужна только T0, а T0 не в store |

### 3.3 Документ и overlay: два ортогональных scope

Плагин может быть выключен, откачен или отсутствовать на этой платформе — документ при этом
обязан открываться. Это не то же самое, что тир или capability, и смешивать их нельзя.

```text
document.header {
  produced_by = ["com.example.brush@1.3.0"],
  data_schema = 3,
  requires    = ["fastform:brush@1"]
}
```

| Scope | Что изолирует | Где живёт |
|---|---|---|
| **Realm** | экземпляр: один `(plugin_id, document_id)` — один инстанс (I15) | хост, время жизни плагина |
| **Overlay** | видимость: какие регистрации видны в этом документе | заголовок документа + профиль |

Если плагин отсутствует: его объекты читаются как **opaque**, документ открывается read-only,
баннер «создан X 1.3.0», данные не удаляются, экспорт работает. При возврате плагина объекты
снова редактируемы — при совместимом `data_schema`.

DSH разделяет `ctx.isolate` (инстанс) и `dsh-scope` (видимость) — `research/08 §1.5`. FastForm
нужен тот же разрез по более сильной причине: документ переживает плагин, а профиль — нет.

## 4. Store, поколения, активация, откат

### 4.1 Раскладка

```
$APP_DATA/
  store/
    artifacts/blake3/<artifact_hash>/     # распакованный payload (кеш)
    trees/blake3/<tree_hash>/             # каноническое дерево (источник сверки)
  profiles/default/
    config.toml  lock.toml                # копии на момент генерации
    generation.toml                       # полный манифест текущего поколения (§4.3)
    generations/000001, 000002, ...       # каталоги-симлинки на манифесты, НЕ на код
    current -> generations/000002         # атомарный своп этого указателя
    last-good -> generations/000001
  data/<plugin_id>/                       # namespace плагина, переживает откаты кода
  state/boot.json  quarantine.json  health.log
```

Ключевое отличие от A: **поколение не содержит кода**, только манифест, а манифест ссылается
на `tree_hash`. Артефакт, использованный в 10 поколениях, хранится один раз — это и делает
откат дешёвым на десктопе, и (в части включённого набора) на iOS.

### 4.2 Артефакт и два хеша

| Шаг | Действие |
|---|---|
| 1 | `artifact_hash = BLAKE3(plugin.tar.zst)` — адресация и дедупликация |
| 2 | Распаковка в `trees/blake3/<tree_hash>/`, `tree_hash = BLAKE3(каноническое дерево)` |
| 3 | Канон: отсортированные пути, права `0644`/`0755`, mtime = 0, uid/gid = 0 |
| 4 | Подпись: `minisign_verify(plugin.toml || tree_hash)` — **до** распаковки в исполняемое место |
| 5 | Сверка `component_hash` с фактическим файлом |

**`component_hash` не бывает `Option`.** Это зафиксировано как «никогда», а не «по умолчанию»:
у Extism хеш в манифесте опционален, подписи нет вовсе (`research/11 §5.7`), и этого достаточно,
чтобы «целостность» стала пожеланием. Тест: манифест без `component_hash` не загружается; тест
с неверным хешем — отказ до распаковки в исполняемое место.

### 4.3 Манифест поколения (`generation.toml`)

```toml
gen         = 2
parent_gen  = 1
created_at  = "2026-11-14T10:31:02Z"   # время хоста; плагинам недоступно
host_api    = 1
config_hash = "blake3:2d9a...77"
lock_hash   = "blake3:bb02...19"
reason      = "user:enable-pencil-texture"

[[plugin]]
id            = "com.example.brush.pencil-texture"
version       = "1.3.0"
tier          = "community"
enabled       = true
artifact_hash = "blake3:9f2c...e1"
tree_hash     = "blake3:7a10...4c"
interfaces    = ["fastform:brush@1"]
capabilities  = ["document.read=selection", "document.write=own-layer", "storage.own"]
settings_hash = "blake3:6e11...30"
```

Манифест поколения — источник истины. Store пересобирается из манифеста + `lock.toml` +
кеша/сети.

### 4.4 Алгоритм активации (11 шагов)

```
 1. Прочитать config.toml и lock.toml; сверить config_hash.
 2. Разрешить зависимости; собрать целевой набор (id, version, tree_hash).
 3. Найти артефакты в store или загрузить; проверить подпись и хеши.
 4. Записать state/boot.json:
      { "trial": { "target_gen": 3, "attempt": 1, "started_at": "..." }, "last_good": 2 }
    ← ЭТО ДО СВОПА. Умри процесс сейчас — следующий старт увидит trial.
 5. Записать generations/000003/generation.toml атомарно (temp + rename).
 6. Атомарно переключить current -> 000003
      POSIX: rename(2) симлинка; Web: IDB-транзакция; iOS: запись указателя в файл
 7. Загрузить плагины (§5). Ошибка загрузки = шаг 10.
 8. Health check: scratch-документ, вызов каждого activate, один отрисованный кадр.
 9. Успех: attempt = 0, last_good = 3, trial удалён.
10. Ошибка и attempt < 2 → attempt += 1, перезапуск с тем же target.
11. attempt >= 2 → safe mode (§4.7), quarantine подозрительных плагинов.
```

Шаг 4 — самый важный: «упал после свопа, но до записи маркера» — состояние, из которого нет
выхода без внешнего вмешательства.

**Durability (добавлено после разбора DSH, `research/09 §3.3`).** Атомарная замена файла и
надёжное состояние — разные вещи: `rename` без `fsync` даёт консистентный файл и потерянное
состояние после сбоя питания. Поэтому:

```
5a. fsync(fd(generation.toml)); fsync(dir(generations/000003))
6a. после переключения current — fsync(dir родителя)
```

Правило: `config.toml` **никогда** не перезаписывается на boot — только действием пользователя.
Boot пишет лишь `boot.json`, `generation.toml` и указатель. Если платформа не даёт `fsync`
каталога (web/IDB, iOS-песочница), это должно быть записано в матрице гарантий, а не подразумеваться.

### 4.5 Матрица крашей

| Момент падения | Состояние на диске | Поведение при следующем старте |
|---|---|---|
| До шага 4 | старый current, trial нет | обычный старт |
| После 4, до 6 | trial(3), current=2 | видит trial, пробует 3 (attempt=2) |
| После 6, до 8 | trial(3), current=3 | пробует 3; повторное падение → safe mode |
| После 8, до 9 | trial(3), current=3, health прошёл | пробует 3, вероятно успешно |
| После 9 | last_good=3, trial нет | обычный старт |
| `current` битый | симлинк в никуда | fallback на `last-good` + предупреждение в UI |
| `generation.toml` битый | нет манифеста | fallback на `last-good`; поколение помечено битым |
| `boot.json` битый | нет счётчика | считаем attempt=2 → safe mode (безопасный выбор) |
| Store повреждён, манифесты целы | артефактов нет | пересборка store по манифестам |
| Trap внутри плагина | хост жив | инстанс уничтожен, плагин → quarantine, поколение не меняется |
| Падение при откате | два валидных поколения | откат идемпотентен, повтор допустим |

### 4.6 Откат: код и данные — разные вещи

| Операция | Что делает | Чего не делает |
|---|---|---|
| `fastform rollback` | `current` → предыдущее поколение | не трогает `data/` |
| `fastform rollback --to 5` | `current` → поколение 5 | не трогает `data/` |
| `fastform rollback --restore-data 5` | восстанавливает snapshot данных, снятый **перед** миграцией в поколении 5 | недоступно, если snapshot не снимался |

**Формулировка в UI (обязательная, дословно):**

> «Код плагинов откатится к состоянию от <дата>. Данные, созданные после этого, останутся —
> но плагины старых версий могут их не понять. Резервная копия данных от <дата> будет
> восстановлена, только если вы выберете «восстановить данные».»

Snapshot снимается **только** перед миграцией схемы данных: постоянные snapshot — удвоение
диска без выгоды.

### 4.7 Safe mode

| Триггер | Механизм |
|---|---|
| Явный | `--safe-mode`, пункт меню, `?safe=1` в web |
| Жест | Удержание угла экрана 2 с при старте (touch-платформы) |
| Автоматический | `attempt >= 2` в `boot.json` |
| Recovery UI | Если не стартует вообще — отдельный экран восстановления |

В safe mode активны только `tier = "core"`; `enabled` не читается. Пользователь видит список
отключённого и кнопку «включить по одному».

### 4.8 Сборка мусора

| Что | Правило |
|---|---|
| Поколения | Хранить `current`, `last-good`, 5 последних, все `pinned = true` |
| Артефакты | Удалять недостижимые ни из одного хранимого поколения и старше 7 дней |
| Данные плагина | Удалять через 30 дней после удаления из конфига, если нет `--purge` |
| Кеш | LRU, лимит 2 ГБ |
| Логи | Ротация, 5 МБ × 3 |

GC никогда не удаляет `last-good`, даже если тот недостижим. Единственное исключение из
правила достижимости, и оно существует ровно для случая «сломали всё».

## 5. Жизненный цикл и разрешение зависимостей

### 5.1 Фазы

| Фаза | Что происходит | Бюджет | При ошибке |
|---|---|---|---|
| `discover` | чтение манифестов, сверка хешей | 1 мс/плагин | плагин исключается, лог |
| `resolve` | граф зависимостей, топосортировка | 5 мс всего | поколение не активируется |
| `validate` | подписи, capabilities, лимиты | 2 мс/плагин | плагин исключается |
| `materialize` | инстанцирование (WASM: компиляция/AOT-загрузка) | 50 мс/плагин | лениво при первом использовании |
| `activate` | `Plugin::activate(&mut HostCtx)` | 50 мс/плагин | плагин → quarantine |
| `ready` | плагин доступен | — | — |
| `work` | вызовы по кадру/событию | ≤ 1 мс/кадр soft | hard kill на 16 мс |
| `deactivate` | `Plugin::deactivate()` | 20 мс/плагин | принудительно, лог |
| `shutdown` | финализация | 50 мс всего | принудительно |

`activate` не имеет права делать I/O: всё с диска готовится в `materialize`. Плагин, читающий
50 МБ в `activate`, не укладывается в контракт и активируется лениво, а не ускоряется.

### 5.2 Разрешение зависимостей

```
1. Взять все [[plugin]] с enabled=true.
2. Версия точная (не диапазон); если не указана — из lock.
3. Граф id -> [dependencies]; в MVP только обязательные.
4. Цикл → ошибка "dependency-cycle: a -> b -> a", не разрешать.
5. Два требования к одному id → ошибка "version-conflict: x@1.2 (from a), x@1.4 (from b)".
   НЕ выбирать автоматически: выбор версии — решение человека.
6. Топосортировка; при равенстве — по id (детерминизм).
7. optional_dependencies: если плагин есть и версия совпала — интерфейс доступен, иначе None.
8. api_level каждого != host_api → ошибка "api-mismatch" с указанием обоих.
```

Отказ от semver-диапазонов — осознанный: диапазоны дают «у меня работает, у тебя нет», а
ресурса на разбор таких расхождений нет. Зафиксировано как «никогда» в `analysis/10 §7`.

### 5.3 Порядок инициализации хоста

```
 1. config.toml → при ошибке safe mode (не падать).
 2. boot.json → есть trial и attempt >= 1 → §4.4 шаг 4.
 3. lock.toml, сверка config_hash → resolve.
 4. materialize T0: T0 в бандле, «материализация» = регистрация статических фабрик.
 5. materialize T1/T2: лениво; при старте только валидация.
 6. activate: T0 синхронно (кисть нужна сразу), T1/T2 лениво.
 7. ready → первый кадр. Health check — асинхронно, не блокирует кадр.
```

T0 синхронен, потому что без кисти приложение бесполезно; T1/T2 ленивы, потому что
30 × 50 мс = 1.5 с против бюджета старта ≤ 400 мс `research/07 §12.1`.

### 5.4 Отчёт о старте и три исхода

Хост ведёт аудит запуска (`research/08 §2.4`: DSH без статической проверки компенсирует её
привилегированной диагностикой — это единственный способ не получить молчащий плагин).

```text
StartupReport {
  required: ["document.store", "input.adapter", "renderer", "t0.brush", "config.parser"],
  failed:   [{ id, fault }],
  pending:  [{ id, awaiting_capability }],   // «ждёт document.read», а не тишина
  skipped:  [{ id, reason, layer }],
}
```

Три исхода, и они не смешиваются:

| Ситуация | Поведение |
|---|---|
| Необязательный плагин упал | warning + quarantine; приложение стартует; пользователь видит строку в «Состоянии» |
| Обязательный плагин не поднялся | recovery UI, **не пустой холст**: «FastForm не может открыть документы, потому что не запустился X» |
| Плагин пропущен политикой/совместимостью | `skipped` с причиной и слоем; приложение стартует; это не ошибка, но и не тишина |

`pending` — громкий: DSH скрывает отсутствующий `inject` за вечным `PENDING` (`research/08 §1.4`);
FastForm обязан показать «плагин X ждёт capability `document.read`», иначе диагноз невозможен.
`Required`-список — часть конфигурации, а не кода: на iOS нет `exit(1)`, поэтому «обязательное не
поднялось» — это экран, а не код возврата.

### 5.5 Эффекты и выгрузка

```rust
pub trait Disposer { fn dispose(self); }
pub struct EffectStack { /* ... */ }
impl EffectStack {
    pub fn push(&mut self, label: &'static str, d: Box<dyn FnOnce()>);
    pub fn unwind(self); // обратный порядок, каждый disposer — не более раза
}
```

Семантика (`research/08 §1.2–1.3`, `design/41` I14):

1. `activate` может регистрировать; каждая регистрация возвращает `Disposer`.
2. `deactivate` сначала перестаёт принимать вызовы, затем разворачивает эффекты в обратном порядке,
   затем возвращает управление; после возврата хост-вызовов нет.
3. Паника в одном `disposer` ловится (`catch_unwind`), остальные всё равно выполняются.
4. Регистрация без эффекта — ошибка контракта: «панель, которая не снимается», переживает
   выгрузку и ломает следующий старт.
5. Повторный `dispose` — no-op, не двойное снятие.

Порядок обратный, потому что регистрации часто зависят друг от друга (панель ссылается на
команду, команда — на capability). Прямой порядок оставил бы висячие ссылки — именно это DSH
называет «reversible effects» (`docs/cordis-primer.md:43`).

## 6. Контракты плагина

Rust-трейт — канонический вид (T0 и источник для генерации). WIT-схема — источник генерации
типов и проверки идентичности контракта. CBOR — представление на границе T1/T2.

### 6.1 Кисть

```rust
#[repr(C)] #[derive(Clone, Copy)]
pub struct Sample {
    pub x: f32, pub y: f32,
    pub pressure: f32, pub tilt_x: f32, pub tilt_y: f32,
    pub _reserved: f32,   // ОБЯЗАН быть 0.0; резерв под высоту/азимут
    pub t_micros: u64,    // время хоста, монотонное
}                          // size = 32, align = 8

#[repr(C)]
pub struct Vertex {
    pub pos: [f32; 2], pub width: f32, pub alpha: f32,
    pub uv: [f32; 2], pub color: u32,   // RGBA8
}                          // size = 24 (alpha убран: opacity живёт в A канала Color)

pub trait BrushEngine: Send + Sync + 'static {
    fn id(&self) -> BrushId;
    fn info(&self) -> BrushInfo;                   // name, icon, params_schema
    fn cost_hint(&self) -> CostHint;
    fn create(&self, params: &BrushParams, seed: u64) -> Result<Box<dyn BrushStroke>, BrushError>;
}

pub trait BrushStroke: Send {
    /// 0..N раз. out уже содержит предыдущую геометрию штриха.
    fn push(&mut self, samples: &[Sample], out: &mut GeometryBuf<'_>) -> Result<FrameStats, BrushError>;
    /// Пересчёт всей геометрии (цвет/ширина/текстура). Не hot path.
    fn restyle(&mut self, out: &mut GeometryBuf<'_>) -> Result<(), BrushError> { Err(BrushError::Unsupported) }
    fn finish(self: Box<Self>) -> Result<BrushResult, BrushError>;
    fn abort(&mut self);
}

pub struct CostHint {
    pub ns_per_sample: u32,        // заявка автора; хост сверяет фактом
    pub max_samples_per_call: u32,
    pub restyle_is_cheap: bool,
    pub allocates_in_push: bool,   // true → к hot path не допускается
}

pub struct FrameStats { pub vertices_appended: u32, pub cpu_micros: u32 }
```

`GeometryBuf` — хост-владеемый, плагин только пишет:

```rust
impl<'a> GeometryBuf<'a> {
    pub fn push_vertex(&mut self, v: Vertex) -> Result<(), BufferFull>;
    pub fn push_index(&mut self, i: u32) -> Result<(), BufferFull>;
    pub fn vertices_mut(&mut self) -> &mut [Vertex];   // батч-запись
    pub fn capacity(&self) -> usize;
    pub fn used(&self) -> usize;
}
```

Почему `&mut` в хост-объект, а не `Vec<Vertex>`: `Vec` даёт плагину аллокацию, а I4 её запрещает.
`BufferFull` вместо паники — переполнивший буфер плагин деградирует, а не роняет кадр.

```wit
package fastform:brush@1;

interface brush {
  record sample { x: f32, y: f32, pressure: f32, tilt-x: f32, tilt-y: f32,
                  reserved: f32, t-micros: u64 }
  record cost-hint { ns-per-sample: u32, max-samples-per-call: u32,
                     restyle-is-cheap: bool, allocates-in-push: bool }
  variant brush-error { unsupported, buffer-full(u32), bad-params(string), internal(u32) }

  resource stroke {
    push: func(samples: list<sample>) -> result<frame-stats, brush-error>;
    restyle: func() -> result<_, brush-error>;
    finish: func() -> result<stroke-result, brush-error>;
    abort: func();
  }
  create: func(params: brush-params, seed: u64) -> result<stroke, brush-error>;
  cost-hint: func() -> cost-hint;
}
```

### 6.2 Ластик

Ластик не удаляет и не режет сам — он предлагает `EditPlan`, применяет хост. Это гарантирует
I2 и даёт хосту право отклонить план.

```rust
pub trait Eraser: Send + Sync + 'static {
    fn id(&self) -> EraserId;
    fn hit_test(&self, doc: &DocView<'_>, probe: Probe) -> SmallVec<[Hit; 16]>;  // чистая
    fn plan(&self, hits: &[Hit], mode: EraseMode) -> EditPlan;                   // без &mut Doc
}

#[repr(C)]
pub struct Probe { pub points: [Sample; 8], pub count: u32, pub radius: f32, pub _pad: u32 }

pub enum EraseMode { Delete, Split, Mask { strength: f32 }, Object }

pub enum EraseOp {
    Delete { ids: SmallVec<[ObjId; 32]> },
    Split  { id: ObjId, cuts: SmallVec<[Cut; 16]> },
    Mask   { id: ObjId, ranges: SmallVec<[Range; 16]> },
}

pub struct EditPlan { pub ops: SmallVec<[EraseOp; 8]>, pub confidence: f32 }
```

| Правило | Почему |
|---|---|
| `hit_test` — чистая функция | можно звать на каждое движение и кешировать |
| `plan` не получает `&mut Doc` | иначе ластик стал бы вторым источником правды |
| `ObjId` нельзя создать (I3) | иначе плагин «удалит» несуществующий объект |
| `Mask` вместо «стереть пиксели» | растеризация — в T0; плагин не владеет пикселями |
| `confidence < 0.5` | хост может спросить подтверждение |

### 6.3 Выделение

```rust
pub trait SelectionTool: Send + Sync + 'static {
    fn id(&self) -> ToolId;
    fn begin(&self, ctx: &ToolCtx, at: Sample) -> Result<Box<dyn SelectionSession>, ToolError>;
}

pub trait SelectionSession: Send {
    fn update(&mut self, samples: &[Sample]) -> SelectionPreview;
    fn commit(self: Box<Self>) -> Result<Selection, ToolError>;
    fn cancel(&mut self);
}

pub struct Selection {
    pub objects: SmallVec<[ObjId; 256]>,
    pub bounds: Rect,
    pub handles: SmallVec<[Handle; 8]>,
    pub transform: Mat2x3,
}

pub struct SelectionPreview { pub path: Option<SmallVec<[Sample; 512]>>, pub count: u32, pub valid: bool }
```

`SelectionPreview` отдаётся на кадр, а не на точку: рисование рамки — обязанность T0-рендера,
инструмент сообщает только геометрию. Это снимает с плагина ответственность за
производительность отрисовки.

### 6.4 AI-действия

```rust
pub trait AiAction: Send + Sync + 'static {
    fn id(&self) -> AiActionId;
    fn estimate(&self, req: &AiRequest) -> CostEstimate;   // ДО выполнения, обязательна
    fn invoke(&self, req: AiRequest, ctx: &mut AiCtx<'_>) -> Result<JobId, AiError>;  // сразу
    fn poll(&self, job: JobId) -> JobState;
    fn cancel(&self, job: JobId);
}

pub struct CostEstimate {
    pub input_tokens: u32, pub output_tokens: u32,
    pub micros_usd: u32,      // хост показывает диапазон
    pub egress_bytes: u64,    // 0 = локальная обработка
    pub wall_ms: u32,
    pub confidence: f32,
}

pub enum JobState {
    Pending,
    Running { progress: f32 },
    Done { change_set: ChangeSet },
    Failed { code: AiErrorCode, retryable: bool },
    Cancelled,
}
```

`AiCtx` — единственный путь к документу и сети:

```rust
impl<'a> AiCtx<'a> {
    pub fn read_selection(&mut self, cap: CapToken) -> Result<DocSlice<'_>, Denied>;
    pub fn propose(&mut self, cs: ChangeSet) -> Result<(), Denied>;   // хост валидирует
    pub fn egress(&mut self, cap: CapToken, host: &str) -> Result<&mut dyn Write, Denied>;
    pub fn now_micros(&self) -> u64;
    pub fn report_progress(&mut self, p: f32);
}
```

| Правило | Почему |
|---|---|
| `estimate` вызывается до `invoke` | скрытая стоимость — главная претензия к AI-плагинам |
| `egress_bytes > 0` требует согласия на каждый домен | сеть — allowlist, не булево `[Ф, research/06 §2.5]` |
| `invoke` возвращает `JobId`, не результат | кадр нельзя блокировать на 3 с |
| результат — `ChangeSet` | AI проходит ту же валидацию, что и человек |
| `cancel` обязателен | иначе «отмена» в UI — ложь |

### 6.5 Импорт / экспорт

```rust
pub trait Importer: Send + Sync + 'static {
    fn id(&self) -> CodecId;
    fn extensions(&self) -> &[&str];
    fn probe(&self, head: &[u8]) -> Confidence;     // 0.0 = не моё, 1.0 = точно моё
    fn import(&self, src: &mut dyn ByteSource, sink: &mut dyn ImportSink)
        -> Result<ImportReport, CodecError>;
}

pub trait Exporter: Send + Sync + 'static {
    fn id(&self) -> CodecId;
    fn export(&self, doc: &DocView<'_>, dst: &mut dyn ByteWriter, opts: &ExportOpts)
        -> Result<ExportReport, CodecError>;
}

pub trait ByteSource { fn read(&mut self, buf: &mut [u8]) -> Result<usize, CodecError>;
                       fn size_hint(&self) -> Option<u64>; }

pub trait ImportSink {
    fn add_stroke(&mut self, geom: &[Sample], style: &BrushParams) -> Result<Handle, CodecError>;
    fn add_image(&mut self, data: &[u8], bounds: Rect) -> Result<Handle, CodecError>;
    fn add_text(&mut self, text: &str, bounds: Rect, style: &TextStyle) -> Result<Handle, CodecError>;
    fn set_page(&mut self, size: Size) -> Result<(), CodecError>;
    fn progress(&mut self, p: f32);
}
```

| Правило | Почему |
|---|---|
| Chunked `ByteSource`/`ByteWriter`, не `&[u8]` | 1 ГБ PDF на iPad нельзя прочитать в память |
| `probe` по первым 4 КБ | определение формата не требует полной загрузки |
| Плагин не создаёт `ObjId` (I3) | импорт не может «захватить» id |
| `ImportReport.warnings: Vec<Warning>` с кодами | пользователь должен видеть, что не импортировалось |
| `wall_ms_per_op` применяется и к импорту | иначе один плагин вешает открытие файла |

### 6.6 UI-панель

Панель — открытая JSON-схема, не WIT-enum: enum делает каждый новый виджет major-версией
(`40 §3.2 B-6`), схема — нет.

```json
{ "schema": "fastform.panel/1", "title": "Pencil Texture", "zone": "tool-options", "root": {
    "kind": "column", "children": [
      { "kind": "slider", "id": "hardness", "label": "Hardness",
        "min": 0.0, "max": 1.0, "step": 0.01, "value": 0.7 },
      { "kind": "color-picker", "id": "tint", "label": "Tint", "value": "#3A6EA5" },
      { "kind": "row", "children": [
        { "kind": "button", "id": "reset", "label": "Reset" },
        { "kind": "text", "value": "v1.3.0" } ] },
      { "kind": "canvas-preview", "id": "preview", "height": 96 } ] } }
```

| Правило | Формулировка |
|---|---|
| `zone` | Обязательное поле из закрытого enum: `tool-options`, `inspector`, `contextual`, `status`. Зона — единственный способ сказать «где», и хост сам решает, как её показать |
| Никакого `priority` | Числовых приоритетов нет. Внутри зоны порядок — по `plugin.id`, лишние панели уходят в меню «ещё» по политике хоста (≤ N на зону). У Atom и status-bar число оказалось не арбитражем (`research/10 §14.2`) |
| `enabled_when` | Только enum-предикаты (`selection.nonempty`, `tool == "brush"`), не выражения — это требование I13 |
| Неизвестный `kind` | placeholder-поддерево; панель не падает — это и есть forward compatibility |
| Ошибка панели | placeholder панели; холст и другие панели живы (I19). Атрибуция — в `fastform doctor --attribution` |
| События | `{"panel": "...", "id": "hardness", "kind": "change", "value": 0.42}` → `change`-хук |
| Нет произвольного кода | панель — данные; скриптовый UI — отдельный тир, вне MVP |
| Нет DOM/CSS | плагин не получает узлов, классов, размеров или позиций; всё, что похоже на вёрстку, — данные схемы (I18) |
| Лимиты | ≤ 32 КБ JSON, ≤ 200 узлов, глубина ≤ 8 |
| Обновление | новое дерево целиком; хост диффит и анимирует; патчи не поддерживаются |

Для T1/T3 дополнительно `ui.panel = "sandboxed-iframe"`: отдельный origin, `allow-scripts` без
`allow-same-origin` `[Ф, research/06 §3.6]`. В MVP не реализуется.

**Только web.** На iPadOS iframe-примитива нет (есть WKWebView как отдельный слой, а не как
origin), а `CapToken` не пересекает его границу: внутри — обычный JS с `fetch`, CSP защищает от
побега, но не даёт медиации egress (`analysis/14 §5`, `research/12 §4`). Поэтому на iOS запасной
выход — не HTML, а `canvas-preview` и расширенный словарь декларативной панели. Если строка
`ui.panel = "sandboxed-iframe"` встретится в профиле на iOS — это ошибка конфигурации, а не
деградация до `declarative`.

### 6.7 Декларативные пакеты и команды

**Пакет данных — отдельный класс артефакта.** У Zed большинство типов расширений не содержат кода:
темы, иконочные темы, сниппеты, грамматики, метаданные языков; WASM нужен только LSP, DAP и MCP
(`research/11 §5.1`). Это подтверждает, что «плагин» и «пакет данных» — разные вещи, и вторая не
должна проходить через рантайм, лимиты и `CapToken`.

```toml
[entry]
kind = "declarative"
declarative.kind = "theme"   # theme | icon-theme | panel-preset | export-preset | brush-pack
declarative.schema = "fastform.theme/1"
```

Правила: нет кода → нет `api_level`, `api_level` в манифесте запрещён; нет `memory_mb` и
`wall_ms_per_op`; есть `schema` и `tree_hash`; проверка — только схемой. Установка такого пакета
**не собирает ничего**: Zed собирает декларативные грамматики из исходников при установке, и это
недопустимо на iPad (`research/11 §5.1`).

**Команда — точка входа в UI без панели.** Сейчас сторонний плагин может показать себя только
панелью; команда даёт ему меню, шорткат и параметры, не открывая вёрстку (`analysis/14 §5 Q1`).

```toml
[[commands]]
id          = "com.example.ai.inpaint.run"
label       = "Inpaint selection"          # ≤ 48, переводится
icon        = "sparkle"                    # из закрытого словаря, не путь к файлу
shortcut    = "Mod+Shift+I"                # может быть отклонён хостом как конфликт
parameters  = "assets/inpaint-params.json" # JSON Schema, не выражение
requires    = ["document.read = selection", "ai.invoke"]
```

Правила: команда видна в меню **до** активации плагина (её описание — данные); исполнение —
только после активации и только через хост, который проверяет `requires` и параметры по схеме;
наличие команды не даёт прав — права даёт манифест и грант (§8.2).

### 6.8 Возможности типа объекта

Тип объекта объявляет не только «как меня нарисовать», но и «что со мной можно делать»:
`can_edit`, `can_resize`, `can_bind`, `can_receive_new_children_of_type`. Проверяет **хост**,
до операции, а не плагин внутри себя (`research/10 §14.7`).

```rust
pub struct ObjTypeDesc {
    pub type_id: ObjTypeId,
    pub can_edit: bool,
    pub can_resize: bool,
    pub can_bind: BindKinds,
    pub can_receive: &'static [ObjTypeId],
}
```

Почему в контракте, а не в коде плагина: это дешёвый способ не дать плагину «забыть» про
ограничение и не сломать hit-test или дерево связей. У tldraw такой дескриптор
(`ShapeUtil.canEdit/canResize/canBind`) работает и не требует доверия к коду; у нас он ещё и
участвует в проверке `ChangeSet` до применения.

## 7. Сквозные контракты

### 7.1 `ChangeSet`

```rust
pub struct ChangeSet { pub base_gen: u64, pub ops: SmallVec<[Op; 64]> }

pub enum Op {
    Add     { parent: ObjId, index: u32, object: ObjectRecord },
    Remove  { id: ObjId },
    Modify  { id: ObjId, patch: Patch },      // только объявленные поля
    Reorder { id: ObjId, parent: ObjId, index: u32 },
}
```

| Правило | Почему |
|---|---|
| `base_gen` обязателен | хост отвергает набор, построенный на устаревшем состоянии |
| `Patch` — объявленные поля, не «замени объект» | иначе конкурентная правка затирается целиком |
| Инверсию считает хост | I2: плагин не может «забыть» про undo |
| Набор атомарен: всё или ничего | полуприменённый набор = повреждённый документ |
| ≤ 4096 ops на набор | защита от «я перестроил весь документ» |

### 7.2 Ошибки

```rust
pub enum PluginError {
    Denied { cap: &'static str },
    InvalidArgument { field: &'static str },
    Unsupported,
    LimitExceeded { limit: &'static str, actual: u64 },
    Internal { code: u32 },
    Cancelled,
}
```

Строк в error-позициях нет (I12): их нельзя сравнивать, они не переводятся и утекают в логи
с пользовательскими данными. Человеческий текст собирает хост по коду.

**`PluginFault` — отказ глазами хоста, а не плагина.** `PluginError` возвращает плагин и ему
можно не верить; `PluginFault` фиксирует хост по независимым сигналам:

```rust
pub enum PluginFault {
    Trap { code: u32 },                                  // ловушка WASM / паника
    Deadline { budget_us: u32, actual_us: u32 },         // превышен бюджет (epoch / watchdog)
    Memory { limit_mb: u32, peak_mb: u32 },              // ResourceLimiter
    Denied { cap: &'static str },                        // отозванный/отсутствующий CapToken
    Protocol { expected: &'static str, got: &'static str }, // нарушен конверт
    Host { code: u32 },                                  // ошибка нашей стороны, не плагина
}
```

Правила атрибуции (I16, уроки PM-0003/PM-0004 — `research/09 §4.3–4.5`):

- текст плагина — **данные**, никогда не классификация; «плагин вернул `Internal { code: 7 }`» не
  означает, что сломался плагин;
- диагноз — конъюнкция ≥ 2 независимых сигналов; один сигнал = retry, не quarantine;
- trap-коды задокументированы и различны; правило «ненулевой код = сбой» запрещено;
- health check подтверждает **артефакт** (кадр, хеш документа, число объектов), а не «`activate`
  вернул ok»;
- fault-injection в CI: плагин пишет «ok» и падает → должен получиться `Trap`, не `Ok`.

### 7.3 Время, идентификаторы, случайность, float

| Что | Правило |
|---|---|
| Время | только `ctx.now_micros()`; системные часы плагину недоступны |
| `ObjId` | только от хоста: `u64`, счётчик + `generation` документа в старших битах |
| Случайность | `seed: u64` в `create`/`import`; PRNG — `fastform::rand::Pcg32` |
| Порядок итерации | `BTreeMap`/`Vec`; `HashMap` в геометрии запрещён — линт |
| Float | `fastform::math` (фиксированные `sin`/`cos`/`sqrt`/`pow`); прямой `f32::sin` — ошибка clippy |

### 7.4 Детерминизм — проверяемое требование

| Уровень | Что фиксируется | Проверка |
|---|---|---|
| D1 | байты документа | хеш сериализованного документа |
| D2 | геометрия | побайтовое сравнение `Vec<Vertex>` |
| D3 | z-order и ID | сравнение манифеста объектов |
| D4 | пиксели | SSIM ≥ 0.995 (не побайтово: GPU-различия допустимы) |

Плагин, не проходящий D1–D3 на golden-наборе, не получает `verified` и не допускается к
`document.write`.

## 8. Модель возможностей и модель угроз

### 8.1 Capability — это интерфейс, а не флаг

| Capability | Что даёт | Как ограничена |
|---|---|---|
| `document.read = selection` | чтение выделенных объектов | `DocView` фильтрует по `Selection` пользователя |
| `document.read = page` | вся текущая страница | требует подтверждения (AI/экспорт) |
| `document.write = own-layer` | запись только в свой слой | хост проверяет `layer_owner` на каждом `Op` |
| `storage.own` | `data/<id>/` | квота `storage_mb` |
| `network = ["api.example.com"]` | HTTP только к перечисленным хостам | egress-прокси; DNS плагином не резолвится |
| `ai.invoke` | доступ к `AiCtx` | бюджет `micros_usd` на сессию |
| `ui.panel = declarative` | панель | схема §6.6; зона, а не позиция (I18) |
| `interop.other_plugin = ["x"]` | право вызвать плагин x | только явно объявленные пары |
| `services.requires = ["x/svc@1"]` | **поверхность** вызова: какие сервисы и методы | вызов идёт через хост-брокер, который проверяет имя сервиса, версию, схему входа/выхода и квоту |

Право и поверхность — разные вещи. `interop.other_plugin = ["x"]` без `services.requires`
означает «разрешено поговорить с x», но не говорит, **что именно** можно вызвать. Первый же запрос
на interop иначе проектировался бы на ходу (`analysis/14 §5 Q1`). Для реализации в MVP достаточно
объявления и проверки на сборке поколения; рантайм-брокер — вместе с WASM-тиром.

### 8.2 `CapToken`

```rust
#[repr(C)]
pub struct CapToken { pub slot: u32, pub generation: u32 }

fn check(&self, t: CapToken, need: Cap) -> Result<(), Denied> {
    let e = self.caps.get(t.slot).ok_or(Denied)?;           // неподделываемость
    if e.generation != t.generation { return Err(Denied); } // отзыв
    if !e.grants(need) { return Err(Denied); }
    Ok(())
}
```

Три свойства `[Ф, research/06 §2.5]`: неподделываемый (индекс в таблице хоста, не
сериализуемое значение), сужаемый (производный токен только уменьшает права), отзываемый
(закрытие документа или отключение плагина увеличивает `generation` — старые токены мертвы).

**Второй ключ — пользовательский грант.** Право должно быть и в манифесте, и в таблице грантов;
`CapToken` выдаётся только при наличии обоих. Это защита от «тихого расширения прав при
обновлении»: новая версия с новым правом не заработает, пока человек не подтвердит
(`research/11 §5.3`).

```rust
pub struct GrantTable { /* (plugin_id, cap_kind) -> granted_by_user: bool, granted_at: Generation */ }

fn issue(&self, plugin: &PluginId, caps: &[Cap]) -> Result<CapToken, Denied> {
    for c in caps {
        if !self.grants.is_granted(plugin, c) { return Err(Denied::NoUserGrant(*c)); }
    }
    // ...
}
```

Явного гранта требуют: `network`, `clipboard.read`, `ai.invoke`, `interop.other_plugin`,
`document.read = page|all`. Грант привязан к поколению и к набору прав: расширение набора
аннулирует грант. В отличие от Zed, где грант глобальный и на всё время жизни хоста, у нас
`generation` в `CapToken` уже даёт отзыв — его и используем.

### 8.3 Матрица «тир × право»

| Право | T0 | T1 | T2 | T3 |
|---|---|---|---|---|
| `document.read = all` | да | да | нет (только selection) | да (scratch) |
| `document.write = scene` | да | да | нет (только own-layer) | да (scratch) |
| `document.history` | да (ядро) | нет | нет | нет |
| `network` | через хост | allowlist | выкл по умолчанию | localhost |
| `clipboard.read` | да | по жесту | нет | по жесту |
| `filesystem` | да | data-dir/scoped | data-dir | да |
| `ai.invoke` | да | да (бюджет) | нет | да |
| `ui.panel` | нативный | declarative; iframe — только web | declarative | declarative; iframe — только web |
| hot path (per-sample) | да | нет | нет | нет |

Строка «hot path» жёсткая: даже T1 не получает per-sample вызов в MVP. 0.5 мс на все плагины
в кадре `research/07 §11.2` — это бюджет одного T0-плагина, а не категории.

Матрица отвечает на вопрос «что разрешено тиром», но не на вопрос «что разрешил человек».
Это две оси: тир сужает максимум, грант (§8.2) открывает конкретное право внутри максимума.
T2 с `network` в манифесте и без гранта сети не получает; T1 с грантом получает только
allowlist, а не всю сеть.

### 8.4 Модель угроз

| Актив | Противник | Точка входа | Угроза | Мера |
|---|---|---|---|---|
| Документ | вредоносный плагин | `ChangeSet` | порча, уничтожение | валидация на хосте, `base_gen`, атомарность, инверсия у ядра |
| Содержимое | AI-плагин с сетью | `egress` | exfiltration | allowlist, `egress_bytes` в смете, согласие на домен |
| Хост-процесс | вредоносный WASM | инстанс | побег из песочницы | WASM + `ResourceLimiter`; процесс на desktop для T1 |
| Доступность | любой плагин | горячий цикл | DoS | epoch-дедлайн 8–16 мс, circuit breaker, quarantine |
| Целостность сборки | поставщик | артефакт | подмена | подпись над `tree_hash`, сверка `component_hash` при загрузке |
| Конфиденциальность | плагин | `clipboard`, `fs` | чтение чужого | deny-by-default, токены на каждой границе |
| Пользователь | prompt injection из документа | AI-плагин | исполнение инструкций из контента | документ передаётся как данные, не как инструкции; результат — `ChangeSet` с валидацией |
| Доверие | скомпрометированный автор | обновление | тихое расширение прав | расширение capabilities = major-версия + повторное подтверждение |

### 8.5 Чего модель угроз не покрывает

Побочные каналы (Spectre-класс) внутри WASM `[Ф, research/06 §2.3]`; компрометация самого
движка (пиннинг версии и SLA на обновление — процессная мера); атаки через T0-код (T0
доверенный по определению, защита — code review и fuzzing).

## 9. Версионирование и совместимость

### 9.1 `api_level`

| Изменение | `api_level` | Совместимость |
|---|---|---|
| Поле в конец `repr(C)`-структуры, помеченной `#[non_exhaustive]` | не меняется | старые плагины работают |
| Новый метод трейта с default-реализацией | не меняется | старые плагины работают |
| Новый опциональный интерфейс | не меняется | `requires` не меняется |
| Удалён метод, изменён порядок полей | **+1** | старые плагины отвергаются, не шиммятся |
| Изменена семантика при той же сигнатуре | **+1** | компилятор не поймает — только ревью и тест |
| Новый вариант в error-enum | **+1** | иначе старый плагин не пересоберётся |

### 9.2 Политика совместимости

| Вопрос | Ответ |
|---|---|
| Поддерживаем N-1 `api_level`? | **Нет.** Хост принимает только `api_level == host_api`: у нас нет ресурса на матрицу совместимости |
| Что видит пользователь при несовместимости? | «Плагин X требует FastForm 0.5, у вас 0.4» + «не активировать» |
| Можно откатить хост, оставив плагины? | Да, если плагины совместимы со старым `api_level`; иначе откат вместе с поколением |
| Как мигрируют данные плагина? | Плагин объявляет `migrate(from: u32)`; хост снимает snapshot **до** вызова (§4.6) |
| Кто мигрирует документ? | Ядро, не плагин. Плагин мигрирует только своё `data/` |

### 9.3 WIT как схема, а не ABI

`wit/` в артефакте — декларация контракта, участвующая в `wit_hash`. В MVP не используется
как ABI: компонент не вызывается через canonical ABI на горячем пути. Используется для
(а) генерации Rust/Swift/TS типов, (б) проверки, что два плагина говорят об одном контракте,
(в) будущего перехода на компонентный ABI без переписывания источника. Решение обратимо
(§11): если WASM-тир станет hot-path, WIT уже на месте, и переход — смена кодогенератора.

### 9.4 Исключение совместимости — артефакт, а не флаг

Иногда пользователю нужен плагин, собранный под другой `api_level`. Разрешить это одним
boolean'ом (`trusted = true`, `acceptRisk = true`) нельзя: флаг живёт вечно, наследуется при
обновлении и снимает границу для всех. Вместо флага — точное исключение, записанное в поколение:

```toml
[[exception]]
plugin     = "com.example.brush@1.3.0"
host_api   = 1
reason     = "user:local-test"
created_at = "2026-11-15T10:00:00Z"
expires    = "2026-12-15"
signature  = "minisig:..."
```

| Правило | Почему |
|---|---|
| Точная пара `plugin@version × host_api` | Не «плагин X доверенный», а «эта сборка под этот хост» |
| Не наследуется при обновлении плагина или хоста | Новый код = новое решение |
| Записывается в `generation.toml` | Видно, что именно было разрешено и когда |
| Создаётся действием пользователя, не аргументом инструмента | DSH принимает `acceptRisk`/`approvedBuilds` из вызова модели и прямо пишет, что согласие не проверяет (`research/09 §2.1`) |
| Истекает | Временное исключение не становится конфигурацией |

Берём у DSH точность исключения (`app-boot/README.md:56`), отвергаем самоаттестацию согласия.

### 9.5 Объект, чей провайдер недоступен

Отдельное состояние документа — `Unavailable`. Оно наступает, когда тип объекта известен по
`type_id`, но плагин-провайдер не установлен, отключён или не прошёл проверку версии.

| Правило | Формулировка |
|---|---|
| Документ открывается | Отсутствие провайдера не прерывает загрузку: остальные объекты видны и редактируемы |
| Объект сохраняется | Payload не переписывается и не выбрасывается; повторное сохранение байт-в-байт по содержимому объекта |
| Отображение | Placeholder с `type_id`, `producer` (плагин@версия) и причиной; по клику — «установить плагин» |
| Экспорт | Объект экспортируется как opaque `ext`-блок; в PDF/PNG — placeholder с предупреждением |
| Read-only баннер | Документ помечается «открыт без N провайдеров»; правка не блокируется, но объект не редактируется |
| Проверка | golden-документ с объектом без провайдера открывается, сохраняется, сравнивается с эталоном |

Почему это правило, а не «обработка ошибки»: tldraw при неизвестном типе роняет загрузку
снапшота целиком (`onValidationFailure` rethrows), а Rnote делает файл нечитаемым при неизвестном
варианте enum'а (`research/10 §7`; `research/13 §4.2`). Потеря контента необратима, поэтому
`Unavailable` — состояние модели (I19), а не сообщение об ошибке.

## 10. MVP, отложенное и порядок работ

| В MVP | Отложено (условие возврата) |
|---|---|
| T0 (бандл) + декларативный слой | **WASM-рантайм (исполнение T2/T3) — M1**, после гейта W3 и сигнала Q1. В MVP входят только контрактные заготовки: CBOR-конверт, `ChangeSet`, `CapToken`, `wit/`-схема |
| Полный store: артефакты, деревья, поколения, trial, safe mode, GC | T1 Verified — после ≥3 сторонних авторов и модерации |
| Полный config/lock, `--frozen` | WASM на горячем пути — после успеха W3 (`40 §8`) |
| Пресеты в `config.toml` (`[preset.*]`, `extends`/`disable`/`set`) | Команды и сервисы как **исполняемые** расширения — объявления в манифесте входят в MVP, реализация после первого стороннего плагина |
| Кисть, ластик, выделение, импорт/экспорт, declarative-панель | Индекс плагинов и установка из сети на iOS — после ответа Apple по 4.7 |
| AI-контракт при `network = deny` по умолчанию | Сетевые AI-плагины — после модели согласия на egress |
| Capabilities, deny-by-default | Коллаборация — отдельный документ; `ChangeSet` к ней готов |
| D1–D3 gate в CI, D4 рекомендательно | Скриптовый UI — только если declarative не хватит |
| iPadOS + macOS; web позже | Android/Windows/Linux — после стабилизации контракта |
|  | Nix-подобный язык конфигурации — никогда |

**Почему WASM-рантайм вынесен из MVP.** `FINAL.md §8.1` уже говорил «явно не делаем в MVP …
WASM-тир для сторонних», а эта таблица включала T2/T3 — противоречие внутри рекомендации.
Разбор DSH его обострил: DSH доказывает композицию **без** динамической загрузки
(`research/08 §10`), а необратим здесь контракт, а не рантайм (`§11`). Поэтому MVP строит
контракт и store, а исполнение WASM включается после W3 и Q1. Это не откат от гибрида.

Порядок: недели 1–2 — W1/W2/W3 (задержка и границы); 3–4 — документ и `ChangeSet` с golden-
тестами; 4–5 — пресеты (`[preset.*]`, `extends`/`disable`/`set`, `preset` в `config_hash`);
5–6 — store и safe mode (W5); 7–8 — T0-трейты и генерация из манифеста (W7); 9–10 — панели,
capabilities, lockfile, контрактные заготовки для WASM (CBOR-конверт, `wit/`).

Исполнение WASM (T2/T3) — **после** гейтов, а не в этом окне: сначала доказывается, что кадр
укладывается в бюджет `[Ф, research/07 §12.3]` и что store переживает сбои (W5), потом
включается рантайм. Импорт изображений как первый WASM-плагин — первое, на чём рантайм
проверяется.

Соответствие планам: **первые шесть недель** этого порядка — MVP из `FINAL.md §8.1`; недели 7–12 —
этап 2 (`FINAL.md §8.2`). Если W3 провален на второй неделе, порядок сокращается, а не сдвигается:
store и контракт всё равно нужны.

**Что должно существовать до первого стороннего плагина.** Четыре объявления из волны 2 стоят
дороже позже, чем сейчас, потому что их форма попадает в манифесты всех плагинов одновременно
(`research/11 §5`; `analysis/14 §5`):

| Объявление | Где в контракте | Что ломается, если добавить позже |
|---|---|---|
| `[preset.*]` в `config.toml` | §3.1 | Apple-style «наборы инструментов» становятся пользовательскими сборками, которые нельзя откатить поколением; `config_hash` не учитывает пресет — «одинаковый конфиг» даёт разные поколения |
| `[services] provides/requires` | §2 | Межплагинные вызовы начинают идти через флаги `enable` и порядок загрузки; версия сервиса не фиксируется, совместимость ловится в рантайме |
| `[activation]` | §2 | Каждый плагин грузится на старте и платит за память и проверку манифеста; «дешёвое приложение» получается только отключением плагинов вручную |
| `[[commands]]` в декларативном пакете | §6.7 | Команды попадают в код панелей и в текст UI, локализация и горячие клавиши дублируются по плагинам |

Первые три — правки манифеста (обратимы, но требуют переиздания манифестов). Четвёртое —
форма данных пакета; его дешевле объявить, пока декларативных пакетов ноль.

## 11. Что обратимо, а что нет

| Решение | Обратимо | Цена отмены |
|---|---|---|
| `Sample` = 32 Б, `repr(C)` | **нет** | в документе и ABI; смена = миграция всех документов |
| `push(&[Sample], &mut GeometryBuf)` | **нет** | переписывание всех кистей |
| `ChangeSet` + инверсия в ядре | **нет** | определяет undo, коллаборацию, миграции |
| Store: `artifact_hash` + `tree_hash` | **нет** | адресация; миграция store болезненна, но возможна |
| Отсутствие нативного тира | **нет** | добавить дешевле, чем убрать |
| `api_level` целым, без диапазонов | **нет** | политика, на которой стоят все плагины |
| `Unavailable` как состояние объекта (I19) | **нет** | состояние попадает в модель и в экспорт; отказ от него = снова терять объекты, а потерянный контент не восстановить |
| Наличие WASM-тира | да | удаляется; контракт через CBOR/`ChangeSet` не меняется |
| WIT как схема, а не ABI | да | смена кодогенератора |
| Декларативная панель (JSON) | да | панели не в документе |
| Словарь зон UI (I18) | да, но дорого | смена словаря = правка всех панелей; сам запрет на DOM/CSS снимать нельзя |
| `[preset.*]` в `config.toml` | да | пресеты — данные конфига; отмена = переиздание профилей, не документов |
| `[services] provides/requires` | да | правка манифестов; версионирование сервисов можно ввести и позже, но совместимость уже будет ловиться в рантайме |
| `[activation]` | да | триггеры — поля манифеста; отсутствие триггера = плагин грузится всегда |
| `api_section` в `.wasm` | да | custom section добавляется к артефакту; до этого версия API живёт только в манифесте |
| Тиры T2/T3 как политика | да | — |
| Per-platform артефакты | да (не вводим) | — |

Правило: всё, что попадает в документ или в ABI, необратимо и требует вдвое больше ревью.

## 12. Что видит пользователь, когда что-то сломалось

```
Поколение 7 не запустилось (2 попытки).
Включён безопасный режим. Отключено: com.example.brush.pencil-texture 1.3.0.
[Откатиться на поколение 6]  [Попробовать снова]  [Включить по одному]
```

Поколение 6 = 1.2.0 того же плагина. Данные в `data/com.example.brush.pencil-texture/`
остались от 1.3.0: та добавила поле с default-значением, не изменив существующие, поэтому
1.2.0 читает настройки без миграции. При несовместимом формате плагин получил бы
`MigrateDowngrade`, а пользователь — выбор «восстановить данные от <дата>» (§4.6).

Строки, которые обязаны существовать (добавлены после разбора DSH, `analysis/13 §5.1`):

```
Поколение 7 · 12 плагинов · 3 тира
Пропущено: com.example.ai 0.3.1 — api-mismatch (нужен api_level 2, у хоста 1)
Почему так: слой user переопределил profile:default        ← вывод fastform explain
Требуется перезапуск: плагин X не умеет горячую активацию
Плагин X входит в сборку приложения, а не установлен
Код плагинов откатился; данные — нет
```

**Плоскость управления (I17).** В safe mode всегда доступны три действия, и ни одно не зависит
от плагинов: «Отключить все сторонние», «Откатиться на last-good», «Экспорт диагностики».
Если recovery живёт в плагине, сломанный набор ломает и восстановление — именно это позволяет
себе DSH, где `plugin-manager` и HMR сами являются плагинами (`research/08 §2.3`). Для
потребительского приложения на iOS это недопустимо.

## 13. Открытые вопросы, которые контракт не решает

| Вопрос | Почему открыт | Когда решать |
|---|---|---|
| Стоимость wasm-интерпретатора на Apple silicon | нет публичных чисел | W3, первые 2 недели |
| Проходит ли 4.7.2 для хост-импортов к PencilKit | нужен ответ Apple | до публичного индекса |
| Нужен ли процесс-помощник на desktop для T1 | зависит от профиля угроз | после первого стороннего плагина |
| Формат snapshot данных (полный/инкрементальный) | зависит от размера `data/` | после плагина с >1 МБ данных |
| Стоимость ревью стороннего WASM одним разработчиком | неизвестна | после первых 5 заявок |

Контракт оставляет их открытыми: неверное решение здесь стоит дороже отсутствующего.
