# DeepSeek Harness: архитектура «всё есть плагин»

> **Объект анализа.** Локальный клон `/tmp/dsh`, ветка `master`, коммит `39163dd`,
> версия `0.2.2-rc.3`, лицензия MIT. Чтение только на чтение, ничего не изменялось.
> Источник: https://github.com/deepseek-ai/deepseek-harness (проверено: HTTP 200 на 2026-11-15).
> **Метод.** Все утверждения о DSH проверены по файлам клона; ссылки даны в виде
> `путь:строка`. Внешние источники не использовались (WebSearch в сессии не работает).
> Там, где знания о NixOS/Cargo выходят за пределы клона, это помечено явно.
>
> **Конвенция.** `Факт` — то, что буквально написано или сделано в репозитории.
> `Вывод` — интерпретация, в том числе применимость к FastForm. Выводы не являются
> свидетельствами о DSH.

---

## 0. Резюме в двенадцати строках

1. Cordis — это не «плагинная система», а **репозиторий сервисов + модель обратимых
   эффектов**. Плагин — единица владения эффектами, а не единица кода.
2. Всё продуктовое в DSH действительно смонтировано плагинами: адаптер модели, реестр
   инструментов, журнал сессий, агентный цикл (`docs/architecture.md:9`).
3. «Ядро» существует, но оно маленькое и вынесено в **boot-слой**: `apps/cli` +
   `packages/boot/app-boot` + вендоренный Cordis/Loader/Include.
4. Композиция задаётся **слоями патчей YAML**, а не кодом: пустой корень → бандлы →
   патч профиля → патч `$DSH_HOME` → `--patch`.
5. Патч адресуется по `id` строки и **заменяет `config` целиком**, без deep merge
   (`packages/bundle/base/cordis.patch.yml:6`, `packages/boot/app-boot/README.md:210`).
6. Порядок строк в патче **не задаёт порядок загрузки**: активация определяется
   доступностью сервисов (`packages/bundle/base/cordis.patch.yml:12`).
7. Жизненный цикл — это fiber с шестью состояниями и обратным разворачиванием
   эффектов (`vendor/cordis/src/fiber.ts:170-184`, `docs/cordis-api/fiber.md:14-18`).
8. HMR перезагружает модуль, но **не восстанавливает предыдущую версию** при провале
   (`packages/boot/hmr/README.md`); провал оставляет плагин неактивным.
9. Изоляции плагинов нет: все Host-плагины живут в одном Node-процессе. Песочница —
   это обёртка argv для дочерних процессов, а не граница для плагинов.
10. Монорепо — pnpm-workspace с синхронной версией и генерацией каталогов; заявленных
    «59 пакетов» в клоне нет (измерено: 53 группы, 382 workspace-пакета, 391
    `package.json` под `packages/`).
11. Для FastForm переносимы **модель эффектов, реестр сервисов, слоистые патчи и
    scope**; не переносимы динамическая загрузка произвольного кода, Node-резолвер и
    subprocess-песочница.
12. Главный урок: «всё есть плагин» достигается не отсутствием ядра, а **маленьким
    привилегированным загрузчиком и очень дисциплинированным контрактом владения**.

---

## 1. Cordis: модель

### 1.1. Где живёт фреймворк

Cordis вендорен в репозиторий и публикуется как `@deepseek-ai/cordis`:

- `vendor/README.md` — манифест вендоренных пакетов и журнал локальных модификаций
  V1–V28 (правки fiber lifecycle, include-патчей, volatile config, moduleNamespace).
- `vendor/cordis/src/` — `context.ts`, `fiber.ts`, `registry.ts`, `reflect.ts`,
  `service.ts`, `events.ts`.
- `docs/cordis-primer.md`, `docs/cordis-api/{context,service,registry,fiber,events}.md`
  — пользовательская документация ровно этой версии.

**Факт.** Версия фреймворка — `4.0.0-rc.12`; она не «примерно Cordis», а зафиксированный
форк с собственной историей правок (`vendor/README.md`).

**Вывод.** Фреймворк — часть продукта, а не внешняя зависимость. Это меняет цену
вопроса «что нельзя заменить плагином»: заменить нельзя ещё и потому, что фреймворк
принадлежит владельцу продукта и патчится вместе с ним.

### 1.2. Context = репозиторий сервисов

`Context` — единственный объект, через который доступно всё: сервисы, события,
жизненный цикл (`docs/cordis-api/context.md:6`).

| Примитив | Смысл | Точная семантика (факт) |
|---|---|---|
| `ctx.provide(name, value)` | объявить сервис в текущем scope | бросает, если имя уже предоставлено в этом scope или объявлено accessor'ом (`vendor/cordis/src/reflect.ts`, `docs/cordis-api/context.md`) |
| `ctx.set(name, value)` | заменить значение | только fiber, предоставивший сервис, может его менять; установка непредоставленного имени бросает (`vendor/cordis/src/reflect.ts`) |
| `ctx.get(name)` | получить сервис | учитывает scope и intercept |
| `ctx.accessor(name)` | ленивый геттер | участвует в проверке дубликатов `provide` |
| `ctx.mixin(name, obj)` | примешать поля к сервису | механизм расширения без наследования |
| `ctx.isolate(name, label?)` | отдельный realm сервиса | **никогда не откатывается к родительскому** значению (`docs/cordis-api/context.md`) |
| `ctx.intercept(name, config)` | подменить конфиг сервиса для поддерева | используется Loader-строками `intercept` |
| `ctx.extend(...)` | дочерний контекст | база для fiber-контекста |
| `ctx.plugin(plugin, config?)` | смонтировать плагин | возвращает `Fiber & PromiseLike<Fiber>` (`docs/cordis-api/registry.md`) |
| `ctx.inject(deps, callback)` | зависимый плагин | перезапускается при изменении требуемого сервиса (`docs/cordis-api/registry.md`) |
| `ctx.effect(fn, label?)` | обратимое действие | disposers выполняются в обратном порядке; повторный вызов disposer'а — no-op; `INACTIVE_EFFECT` на disposed fiber (`docs/cordis-api/fiber.md:14-18`) |
| `ctx.on/once(event, fn, opts?)` | подписка | возвращает disposer; `prepend`, `global` (`vendor/cordis/src/events.ts:140-156`) |
| `ctx.emit/waterfall/parallel/serial/bail` | пять режимов доставки | таблица режимов — `docs/cordis-primer.md` |

Ключевое отличие от «просто DI»: **`provide/set` — это не регистрация в мапе, а эффект
fiber'а**. Провайдер исчезает вместе с fiber'ом, а его потребители обязаны быть
перезагружаемыми.

### 1.3. Плагин: три формы и один контракт

```ts
// 1) функция
export const name = 'tool-todo'
export const inject = ['tools', 'sessionProjections']
export const Config = z.object({ allowParallelInProgress: z.boolean().required() })
export async function apply(ctx: Context, config: Config) { /* ... */ }

// 2) класс-сервис
export class ToolsService extends Service {
  static inject = ['systemPrompt']
  static Config = z.object({ /* ... */ })
  constructor(ctx: Context) { super(ctx, 'tools') }
}

// 3) объект
export default { name, inject, Config, apply }
```

Источники: `packages/todo/tool-todo/src/index.ts`, `packages/core/tools/src/index.ts:99-118`,
`docs/cordis-api/registry.md` (`Plugin.Base`: `name`, `Config`, `inject`, `provide`, `intercept`).

**Факт.** Каждый вызов `ctx.plugin()` создаёт отдельный fiber; `Plugin.Runtime.fibers`
— это `DisposableList<Fiber>` (`vendor/cordis/src/registry.ts`).

**Факт (важное отрицание).** Примитива `reusable` в этой версии Cordis **нет**. Проверено
`git grep -n "reusable" -- vendor packages docs`: 526 вхождений, все — прозаический текст
и посторонние идентификаторы; ни одного API-определения. Общий экземпляр плагина между
двумя точками монтирования достигается не `reusable`, а `ctx.isolate` / отдельным
провайдером сервиса.

**Вывод.** «Один плагин — один fiber» — это сильнее, чем «reusable»: нет скрытого
разделяемого состояния, но и нет дешёвого способа переиспользовать один экземпляр.
Переиспользование всегда идёт через сервис.

### 1.4. Разрешение зависимостей и порядок загрузки

**Факт.** Fiber стартует в `PENDING` и ждёт, пока все имена из `inject` станут
доступны; затем `LOADING` → `ACTIVE`. Если требуемый сервис меняется, зависимый плагин
перезапускается (`docs/cordis-api/registry.md`, `vendor/cordis/src/fiber.ts:170-184`).

**Факт.** Порядок строк в patch-файле не является порядком загрузки:
«Row order carries no load semantics (activation is service-availability driven)»
(`packages/bundle/base/cordis.patch.yml:12`).

```mermaid
stateDiagram-v2
    [*] --> PENDING: ctx.plugin()
    PENDING --> LOADING: все inject-сервисы доступны
    LOADING --> ACTIVE: apply()/constructor() завершился
    LOADING --> FAILED: throw в конфиге или apply()
    ACTIVE --> UNLOADING: dispose() / restart() / update()
    FAILED --> UNLOADING: dispose()
    UNLOADING --> DISPOSED: эффекты развёрнуты
    PENDING --> UNLOADING: dispose() до активации
    ACTIVE --> LOADING: требуемый сервис изменился
```

**Вывод.** Это топологическая сортировка, вычисляемая во время выполнения, а не
декларативный граф. Плюс: нельзя получить цикл загрузки — можно получить вечный
`PENDING`. Минус: ошибка «забыл inject» выглядит как «плагин молчит», а не как ошибка
конфигурации. DSH компенсирует это аудитом запуска (см. §2.4).

### 1.5. Выгрузка и область действия

- `fiber.dispose()` разворачивает эффекты в обратном порядке и снимает сервисы.
- `fiber.restart()` пересоздаёт эффекты без смены конфига.
- `fiber.update(config, noSave?)` валидирует новый конфиг через `internal/config`
  waterfall и перезапускает fiber (`vendor/cordis/src/fiber.ts:691-700, 828`).
- `getEffects()` возвращает список эффектов с метками — это диагностический API,
  а метки (`'tools.register()'`, `'llm.registerAdapter()'`) пишутся руками.

**Два разных «scope».** Важно не смешать:

| Механизм | Где | Что делает |
|---|---|---|
| `ctx.isolate(name)` | Cordis | отдельный экземпляр сервиса для поддерева; не наследуется |
| `dsh-scope` (`scopeOf`, `scopeChainOf`, `ScopedLayers`) | `packages/core/scope/src/` | продуктовый слой регистраций: глобальные + переопределения на агента, shadowing, restrictions |

`dsh-scope` — это **не** API Cordis, а библиотека поверх него. `ToolsService` держит
`ScopedLayers` и вычисляет видимое множество инструментов на агента
(`packages/core/tools/src/index.ts:106-109, 199-227`).

**Вывод для FastForm.** Два уровня — «экземпляр сервиса» (изоляция) и «слой
регистраций» (видимость) — ортогональны и оба нужны. Если смешать их в один тип
scope, получится либо утечка инструментов между агентами, либо невозможность
подменить провайдера.

---

## 2. Парадокс загрузчика: что не является плагином

### 2.1. Точный список непривилегированного

| Компонент | Где | Почему не плагин |
|---|---|---|
| CLI-лаунчер | `apps/cli/src/bin.ts:26-77` | статически импортирует `@deepseek-ai/dsh-app-boot`; сам разбирает argv и вызывает `boot()` |
| Boot-библиотека | `packages/boot/app-boot/src/index.ts` | создаёт корневой `Context`, монтирует Loader и root Include, считает runtime resolution, применяет патчи, делает preflight совместимости |
| Cordis runtime | `vendor/cordis/src/` | предоставляет сам `Context`, `Fiber`, `Service`, события |
| Loader builtin | `vendor/loader/` | читает entry-строки и вызывает `ctx.plugin()` |
| Include builtin | `vendor/include/` | `applyEntryPatches()`, journal, `flush()`, `refresh()` |
| Group builtin | `packages/boot/app-boot/src/index.ts:752-799` | регистрируется до импорта профиля, id `'include'` закреплён |
| Node ESM/CJS resolver patch | `packages/boot/app-boot/README.md:71` | «installs the runtime resolution through Node's ESM and CommonJS resolvers without creating fallback links» |
| Compatibility preflight | `packages/boot/app-boot/README.md:56`, `compatibility.json` | `engines.dsh`, peer-диапазоны, точные исключения версий |
| CLI arg grammar / профили | `apps/cli/src/profile-boot.ts` | `composeProfile`, `runProfile`, `PROFILE_ROOT_CONFIG = []` |
| Electron Desktop Host | `apps/` (Desktop-профиль) | владеет окном и жизненным циклом процесса |
| Python SDK runtime wheel | `packages/boot/app-boot/README.md:12` | отдельный носитель того же boot-слоя |

### 2.2. Последовательность boot

Факт из `packages/boot/app-boot/src/index.ts:1214-1281` (сокращено):

```ts
const ctx = new Context()
ctx.baseUrl = pathToFileURL(dirname(absoluteConfigPath)).href + '/'
ctx.provide('dshHomePath', dshHomePath)
ctx.provide('dshPath', dshPath)
await ctx.plugin(Loader)
await prepare?.(ctx)
stage = 'plugin tree failed to load'
await mountRootInclude(ctx, absoluteConfigPath, patches, bareModuleBaseUrl, binName)
await ctx.get('loader')?.await()
await auditStartupEntries(ctx, binName)
```

`mountRootInclude` (там же, 752–799) регистрирует builtin'ы `include` и `group`,
пинит id `'include'`, вызывает `prepareProfilePatches` **до** импорта профиля и только
потом монтирует корневой Include.

**Вывод.** Точная формулировка «нет привилегированного ядра, которое можно патчить»
верна только в одном смысле: **нет продуктовой функции, вшитой в бинарь**. Любая
возможность продукта — плагин. Но есть **привилегированный загрузчик**, который нельзя
заменить плагином, потому что он создаёт контекст, в котором плагины существуют.

### 2.3. Насколько это «маленькое ядро»

**Факт.** Граница проведена по владению процессом, а не по объёму кода:

- `apps/cli` не содержит продуктовой логики — только разбор argv и диспетчеризация
  (`apps/cli/src/bin.ts:26-77`).
- `app-boot` — библиотека, а не приложение; её экспорты описаны как «один этап boot на
  экспорт» (`packages/boot/app-boot/README.md:156`).
- Даже HMR и Plugin Manager — плагины (`packages/boot/hmr/`, `packages/boot/plugin-manager/`),
  то есть **управление профилем само смонтировано из профиля**.

**Вывод.** Это самая сильная часть конструкции: менеджер плагинов — плагин. Он может
отключить сам себя, и это не ломает загрузчик.

### 2.4. Чем загрузчик компенсирует отсутствие ядра

| Механизм | Файл | Что даёт |
|---|---|---|
| fail-loud | `packages/boot/app-boot/README.md:45` | один `util.inspect`-диагностик на unhandled rejection, затем `exit 1` |
| startup audit | `packages/boot/app-boot/src/index.ts:1214-1281`, README:100 | после `loader.await()` проверяет обязательные entry и «зависшие» сервисы |
| required entries | README:45 | `agent-loop`, `tool-executor-native`, `tool-executor-ptc`, `webserver`, `web-runtime`, `modules`, `connection`, `headless-runner`, `acp`, `sdk-jsonrpc-server` |
| `StartupError` | README:100 | агрегирует все упавшие плагины и pending-сервисы, сохраняет стеки и causes |
| `--dump-config` | README:77 | печатает итоговую композицию с комментариями-источниками |
| `--dump-config-schema` | README:56 | импортирует каждый модуль ради схемы; «run it only against a profile whose plugins you already trust» |
| `skippedBundles` | README:52 | пропущенный бандл не меняет выбор, но репортится один раз за старт |

**Вывод.** Привилегированное ядро заменено привилегированной **диагностикой**. Это
обходится дешевле, чем жёсткая валидация графа, но требует, чтобы каждая ошибка была
громкой. В FastForm это прямая инструкция: если нет статической проверки композиции,
нужен аудит запуска с обязательными элементами и явным списком «почему не поднялось».

---

## 3. Как всё стало плагином

Таблица «подсистема → пакет → ctx-ключ → конкретный механизм». Один пример на строку,
как требуется.

| Подсистема | Пакет | `ctx` | Конкретный механизм (файл) |
|---|---|---|---|
| Адаптер модели | `packages/llm/llm` | `ctx.llm` | `LlmRuntime.registerAdapter()` — эффект, который добавляет маршруты провайдеров и удаляет их при выгрузке (`src/index.ts:408-445`) |
| Реестр инструментов | `packages/core/tools` | `ctx.tools` | `ToolsService.register()` → `layers.effect(... layer.tools.insert(name, ...))` (`src/index.ts:128-153`) |
| Журнал сессий | `packages/core/session` | `ctx.sessions` | `SessionStore extends Service`, `super(ctx, 'sessions')`, события с `@mode` (`src/index.ts`) |
| Агентный цикл | `packages/core/agent-loop` | `ctx.agentLoop` | `AgentLoop extends Service implements AgentFactory`, `static inject = [...]` (`src/index.ts`) |
| Системный промпт | `packages/core/system-prompt` | `ctx.systemPrompt` | секции с `name/order/text` + waterfall `system-prompt/assemble` (`src/index.ts`) |
| Персистентность | `packages/session/session-persistence` | `ctx.sessionPersistence` | абстрактный seam `create/open/stat/list/export` (`src/index.ts`) |
| Песочница | `packages/sandbox/sandbox` | `ctx.sandbox` | `abstract class SandboxProvider extends Service`, `confine(argv, policy, signal?)` (`src/index.ts`) |
| Подтверждения | `docs/subsystems/approval.md` | `ctx.approval` | закрытый набор `ApprovalOutcome` (fail-closed), waterfall `approval/request` |
| HMR | `packages/boot/hmr` | — | плагин, который сам себя перезагружает (`README.md`) |
| Менеджер плагинов | `packages/boot/plugin-manager` | — | плагин, который правит профиль и `disabled` в патчах (`README.md`) |
| Композиция профиля | `packages/bundle/*/cordis.patch.yml` | — | YAML-слои, а не код |

### 3.1. Что именно делает эти вещи заменяемыми

**Факт.** Заменяемость обеспечивает не «плагинность» сама по себе, а **seam из трёх
ролей**: Service Definition (интерфейс), Service Provider (реализация), Consumer
(обычно модель-ориентированный инструмент). «A package may combine roles, but one role
alone is not a seam» (`docs/architecture.md:138`).

**Факт.** `docs/architecture.md:140` приводит пример: файловая система и subprocess
делят один execution world, поэтому перенаправление их на удалённую песочницу
переносит Bash, PTY и LSP без форков провайдеров.

**Вывод.** «Всё есть плагин» — это следствие, а не причина. Причина — что у каждой
подсистемы есть **один объявленный интерфейс и ровно один владелец состояния**.
Плагин — это способ владения, а не способ расширения.

### 3.2. Где проходит шов, а где — нет

| Слой | Пример | Заменяется? |
|---|---|---|
| Продуктовая возможность | `ctx.tools`, `ctx.llm`, `ctx.fs` | да, провайдером или событием |
| Хранилище | `ctx.sessionPersistence`, `ctx.sessions` | да (seam) / частично (core) |
| Драйвер | `ctx.agentLoop` | да, интерфейс `AgentFactory` |
| Композиция | `cordis.patch.yml` | да, YAML |
| Загрузка модулей | Loader / ESM resolver | **нет** |
| Создание контекста | `new Context()` в `boot()` | **нет** |

**Вывод.** Практическая граница «плагинности» — там, где заканчивается `Context`.
Всё, что происходит до `new Context()`, — платформа.

---

## 4. Профили, бандлы, патчи

### 4.1. Слои и порядок

```mermaid
flowchart TD
    A["пустой корень профиля<br/>PROFILE_ROOT_CONFIG = []"] --> B["бандл 1: dsh.bundle.patch"]
    B --> B2["бандл 2 ... N<br/>в порядке dsh.profile.bundles"]
    B2 --> C["профиль: $DSH_HOME/profiles/&lt;name&gt;/cordis.patch.yml"]
    C --> D["$DSH_HOME/cordis.patch.yml"]
    D --> E["--patch из argv"]
    E --> F["итоговая entry-таблица → Loader"]
```

Источники: `apps/cli/src/profile-boot.ts` (`composeProfile`, `PROFILE_ROOT_CONFIG = []`),
`packages/boot/app-boot/README.md:52,65`, `packages/util/official-bundles/src/bundles.ts`
(`PROFILE_TEMPLATES`: acp/web/headless/sdk/sdk-minimal).

**Факт.** Пользовательский патч применяется после всех бандлов: сначала профильный,
затем home-level, который «therefore outranks it» (`README.md:65`). Затем `--patch`.

**Факт.** Пустой или состоящий только из комментариев файл патча **валит boot**;
отключить слой можно значением `[]` (`README.md:65`).

### 4.2. Диалект патча

Точная спецификация — `packages/preset/agent-preset/skills/dsh-doc/references/composition-reference.md`.
Кратко:

| Операция | Синтаксис | Семантика |
|---|---|---|
| Замена по id | строка с `id`, совпадающим с существующей | **весь `config` заменяется**, не merges (`README.md:210`, `base/cordis.patch.yml:6`) |
| Вставка | `insert: [ ... ]` | новые строки; вложенные группы/`cordis:include` тоже поддерживаются |
| Утверждение имени | `name` в патче-строке | truthy `name` — это assert, а не замена; несовпадение = ошибка |
| Промах | патч по несуществующему id | warning в stderr, строка пропускается |
| Группа | `group: true` + `cordis:group` | контейнер без собственного плагина |
| Include | `cordis:include` | вложенный файл композиции |
| Выражения | `!!js` | вычисляются после inject, на этапе подготовки строк |
| Изоляция | `isolate` | `true` или метка realm'а; провайдер и потребители изолируются вместе (`composition-reference.md:18`) |

**Факт.** Загрузка патча конвертирует абсолютные пути и `./`/`../` внутри `insert` в
file URL; `name`-assertions и `config` остаются литеральными (`README.md:69`).

### 4.3. Про `preset`

**Факт.** `preset` — **не** ключ entry-строки Loader. Это отдельная подсистема
(`packages/preset/agent-preset`, `packages/preset/agent-preset-registry`) для детских
плагинов агента; её списки используют тот же patch-диалект, а `prepareProfileEntries`
применяет те же правила допуска, что и для профиля (`packages/boot/app-boot/README.md:56`).

**Вывод.** Один диалект на два разных объекта (профиль и агент) — это сильная идея:
и композиция приложения, и композиция агента описываются одинаково. FastForm стоит
скопировать именно это, а не конкретную схему `preset`.

### 4.4. Просмотр композиции

- `--dump-config` — печатает скомпонованный entry-список с `!!js` **дословно**,
  сгруппированный комментариями-источниками; патчи, не попавшие ни в одну строку,
  репортятся с меткой слоя (`README.md:77`).
- `--dump-config-schema` — импортирует каждый модуль, чтобы прочитать схему; «collection
  is not a sandbox» (`README.md:56`).

**Факт.** `renderConfigDump` не обещает байтовой стабильности между версиями пакетов
(`README.md:222`).

**Вывод.** Дамп — это диагностика, а не сериализационный контракт. Если FastForm
захочет использовать дамп как API (например, для UI настроек), нужно сначала объявить
его стабильным — DSH этого не делает.

### 4.5. Сравнение с NixOS-модулями и Cargo-фичами

> Ниже — внешние знания, **не** проверяемые в клоне. Они даны как аналогии, а не как
> свидетельства о DSH.

| Свойство | DSH patch-слои | NixOS modules | Cargo features |
|---|---|---|---|
| Единица композиции | строка entry (`id`, `name`, `config`) | опция модуля | фича пакета |
| Слияние | **замена `config` целиком** | `mkMerge`/`mkIf`, глубокое слияние | аддитивное включение |
| Адресация | по `id` строки | по пути опции | по имени фичи |
| Конфликты | last layer wins, без ошибки | `mkDefault`/`mkForce`, приоритеты | union, `dep:`-граф |
| Условия | `!!js` в YAML | язык Nix | `cfg(feature)` в коде |
| Порядок | не задаёт загрузку | не задаёт порядок | не задаёт порядок |
| Обратимость | эффекты fiber'а | пересборка системы | пересборка |

**Вывод.** DSH ближе к NixOS по духу (декларативная композиция, слои, приоритет
позднего слоя) и **дальше** от Cargo (там фичи аддитивны, а здесь замена дискретна).
Главное отличие от NixOS: у DSH нет типизированной схемы опций на уровне патча —
валидация происходит при загрузке плагина, а не при композиции. Это осознанный
компромисс: композиция не требует загрузки кода, но и не проверяется статически.

---

## 5. Жизненный цикл и HMR

### 5.1. Что перезагружается

**Факт.** HMR-плагин (`packages/boot/hmr/README.md`):

- сериализует перезагрузки в одну очередь;
- следит за модулями и за манифестом профиля;
- вытесняет модуль из кеша и заменяет его;
- при неудачном импорте или старте **плагин остаётся неактивным, предыдущая версия
  не восстанавливается**;
- различает `restartReason`: `no-hmr`, `package-moved`, `module-comparison`;
- различает pending-модули: `host-module`, `unmanaged-plugin`, `module-comparison`.

**Факт.** HMR смотрит на манифест профиля и оба пользовательских патч-файла, перечитывает
упорядоченные слои бандлов и применяет политику reload-провала (`app-boot/README.md:67`).

**Факт.** Поздний HMR **не повторяет** аудит обязательных entry и **не откатывает**
всё обновление (`app-boot/README.md:100`).

### 5.2. Что теряется

| Состояние | Переживает reload? | Почему |
|---|---|---|
| Эффекты плагина (регистрации) | нет | разворачиваются и создаются заново из конфига |
| Module-scope переменные | нет | модуль вытесняется из кеша |
| Журнал сессии | да | event-sourced лог на диске (`ctx.sessionPersistence`) |
| Живые агенты | нет | in-memory registry `ctx.agents` |
| Конфигурация | да | патчи на диске, journal в Include |
| Prompt-секции | нет | перерегистрируются при старте плагина |

**Вывод.** HMR в DSH — это «перезапуск плагина без перезапуска процесса», а не
«горячая замена состояния». Для FastForm это важное ограничение: на iOS нативного HMR
нет вообще, а конфигурационный — возможен и полезен (см. §9).

### 5.3. Поведение при падении плагина

**Факт.** Политика различает три случая (`app-boot/README.md:45,100`):

1. Включённый плагин упал → помеченный warning, остальные продолжают работать.
2. Обязательная entry не активировалась → `boot()` реджектится `StartupError` после
   disposal, процесс выходит с кодом 1.
3. Обязательная entry отсутствует или отключена → на старт не влияет.

**Факт.** `installFailLoud` пишет один диагностик и выходит с кодом 1, ожидая release-hook
под фиксированным таймаутом; управление не возвращается в упавшую операцию, «because
only the throw site knows which state is intact» (`README.md:45`).

**Вывод.** Это зрелая политика: различие «упал необязательный» / «не поднялся
обязательный» — то, чего обычно не хватает. FastForm нужен эквивалент списка
обязательных возможностей (модель, хранилище, UI-мост) и явное правило: что делает
приложение, если обязательная возможность не поднялась.

---

## 6. Изоляция

### 6.1. Один процесс

**Факт.** `boot()` создаёт один `new Context()` и монтирует в него весь дерево
(`packages/boot/app-boot/src/index.ts:1214-1281`). Все Host-плагины — обычные модули в
том же Node-процессе, с общим `process`, общим heap и общим event loop.

**Факт.** Песочница — это **обёртка argv для дочерних процессов**, а не граница для
плагинов: `SandboxProvider.confine(argv, policy, signal?)`, режимы
`read-only` / `workspace-write` / `danger-full-access`, enforcement `full` / `partial`
(`packages/sandbox/sandbox/src/index.ts`). В `docs/subsystems/sandbox.md` прямо сказано,
что сеть и видимость процессов вне словаря песочницы.

**Факт.** Экспериментальный `packages/experimental/webworker-runtime/README.md` кладёт
**всё дерево плагинов в один Web Worker**, реализует `node:child_process` поверх
Worker'ов и держит пустой кеш модулей, поэтому HMR там ничего не заменяет.

### 6.2. Где реальная граница

| Граница | Есть? | Смысл |
|---|---|---|
| Процесс | нет (для плагинов) | все Host-плагины в одном Node |
| Поток | нет | обычный event loop |
| Worker | только экспериментально, и на всё дерево | не per-plugin |
| Subprocess | да, для инструментов | argv-конфайнмент bwrap/Landlock/Seatbelt/ACL |
| Права файловой системы | да, через `ctx.fs` + sandbox policy | продуктовый слой |
| Доверие к плагину | **полное** | плагин — это код с правами процесса |

### 6.3. Следствия для доверия

**Факт.** `--dump-config-schema` импортирует каждый скомпонованный модуль, чтобы
прочитать схему, и документация предупреждает: запускать только для профиля, чьим
плагинам доверяешь (`app-boot/README.md:56`).

**Факт.** `approval` — это политика (`ask` / `never`) с закрытым fail-closed набором
исходов и аудитом `approval/asked` / `approval/decided` (`docs/subsystems/approval.md`),
а не механизм изоляции.

**Вывод.** Модель безопасности DSH — «доверенный код, ограниченные действия». Плагин
может всё, что может процесс; ограничиваются только порождаемые процессы и доступ к
файлам. Для FastForm с непроверяемыми сторонними расширениями эта модель не подходит
и не должна копироваться как есть.

---

## 7. Монорепо

### 7.1. Измерение (а не цитата)

| Метрика | Значение | Как измерено |
|---|---|---|
| Групп в `packages/` | **53** | `ls packages \| wc -l` |
| Workspace-пакетов `packages/*/*/package.json` | **382** | `find packages -mindepth 2 -maxdepth 2 -name package.json \| wc -l` |
| Всего `package.json` под `packages/` | **391** | `find packages -name package.json \| wc -l` |
| Версия | `0.2.2-rc.3` | корневой `package.json`, синхронно у всех |

**Факт.** Заявленных «59 пакетов» в клоне нет. Число 59 не соответствует ни одной из
трёх метрик; ближе всего 53 группы. Это расхождение важно: оно показывает, что
«количество пакетов» — плохая метрика для такой структуры.

### 7.2. Контракты и версионирование

- `scripts/check-workspace-constraints.ts` — инварианты workspace: равенство версии
  корню, зеркалирование peer/dev-зависимостей, правила `exports`/`files`.
- `packages/util/package-manifest/src/types.ts` — `DshManifest` (`manifestVersion`,
  `bundle`, `profile`, `client`), `DshBundleManifest`, `DshEnginesManifest`.
- `packages/bundle/*/package.json` — `"dsh": { "bundle": { "patch": "./cordis.patch.yml" } }`.
- Каждый пакет объявляет контракт в `src/contracts.ts` (например,
  `packages/core/tools/src/contracts.ts`: `ToolDefinition`, `RUN_CODE_NAME`).

### 7.3. Генерация каталогов

| Артефакт | Генератор | Проверка свежести |
|---|---|---|
| `docs/config-catalog.md` | `scripts/gen-config-catalog.ts` | `doc-sync` |
| `docs/dependency-catalog.json` | `scripts/gen-dependency-catalog.ts` | `doc-sync` |
| `docs/module-graph.md` | генератор графа | `doc-sync` |
| `docs/graph-atlas.md` | генератор графа | `doc-sync` |
| `references/packages.md` | `scripts/gen-plugin-packages.ts` | `doc-sync` |

**Факт.** `docs/config-catalog.md` перечисляет для каждого пакета `inject`, `refs`,
`source` и сверяет schemastery-схему с объявленным типом.

**Вывод.** Каталог конфигов, сгенерированный из кода и проверяемый на свежесть, —
дешёвая замена «реестру плагинов». FastForm может генерировать такой же каталог из
Rust-макросов/инвентаря и ловить расхождение в CI.

---

## 8. Эскизы кода

Ниже — сокращённые фрагменты реальных файлов. Многоточия означают пропуск, не
изменение смысла.

### 8.1. Контракт плагина-потребителя

`packages/todo/tool-todo/src/index.ts`

```ts
export const name = 'tool-todo'
export const inject = ['tools', 'sessionProjections']
export const Config: z<Config> = z.object({
  allowParallelInProgress: z.boolean().required(),
})

export async function apply(ctx: Context, config: Config): Promise<void> {
  ctx.tools.register(defineTool({ /* name, description, parameters, output, execute */ }))
}
```

**Что показывает:** плагин — это `name` + `inject` + `Config` + `apply`. Никакого
базового класса, никакой регистрации в манифесте. Зависимости объявлены именами
сервисов, а не импортами.

### 8.2. Сервис + эффект регистрации

`packages/core/tools/src/index.ts:99-153`

```ts
export class ToolsService extends Service {
  static inject = ['systemPrompt']
  static Config = z.object({ /* ... */ })

  constructor(ctx: Context) {
    super(ctx, 'tools')
    ctx.systemPrompt.tools(({ scope, toolSet }) => { /* ... */ })
  }

  register(definition: ToolDefinition, options: ToolRegistrationOptions = {}): () => void {
    const name = definition.name
    // ... валидация output, timeoutMs, зарезервированного run_code
    return this.layers.effect(
      this.ctx,
      layer => layer.tools.insert(name, { definition, when: options.when }),
      { label: 'tools.register()' },
    )
  }
}
```

**Что показывает:** `super(ctx, 'tools')` — это `provide`. Возврат из `register` — не
«удалить из списка», а **эффект**, привязанный к fiber'у вызывающего. Если вызывающий
плагин выгрузился, инструмент исчезает сам.

### 8.3. Эффект с генератором disposer'ов

`packages/core/tools/src/index.ts:325-350` (сокращено)

```ts
setExecutor(executor: ToolExecutor): () => void {
  const record: Registration = { executor }
  return this.ctx.effect(function* (this: ToolsService) {
    for (const section of executor.sections ?? []) {
      yield this.ctx.systemPrompt.section({ /* ... */ })
    }
    if (scope === undefined) this.root = record
    else this.scoped.set(scope, record)
    yield () => { record.executor = undefined }
  }.bind(this), 'tools.setExecutor()')
}
```

**Что показывает:** генераторный эффект — это стек: каждый `yield` кладёт disposer,
разворачивание идёт в обратном порядке. Это ровно та конструкция, которую хочется
иметь в Rust (`Vec<Box<dyn FnOnce()>>`, разворачиваемый при выгрузке).

### 8.4. Эффект с проверкой предусловия

`packages/llm/llm/src/index.ts:408-445` (сокращено)

```ts
registerAdapter(providers: string[], adapter: LlmAdapter): AdapterRegistrationHandle {
  const owned = new Set<string>()
  let released = false
  const dispose = this.ctx.effect(function* (this: LlmRuntime) {
    if (providers.length === 0) throw new LlmError(/* ... */, 'INVALID_ADAPTER')
    this.commitRoutes(owned, this.prepareRoutes(providers, adapter, owned))
    yield () => {
      released = true
      for (const p of owned) this.adapters.delete(p)
      owned.clear()
      this.emitAdaptersUpdated()
    }
  }.bind(this), 'llm.registerAdapter()')
  // ...
}
```

**Что показывает:** ошибка **внутри** эффекта — легальный способ отклонить регистрацию:
эффект уже частично применён, но fiber получит `FAILED` и развернёт всё. Это важная
семантика: «регистрация» может упасть и не оставить мусора.

### 8.5. Событие как точка расширения (waterfall)

`packages/core/system-prompt/src/index.ts` (структура, сокращено)

```ts
declare module '@deepseek-ai/cordis' {
  interface Events {
    'system-prompt/assemble'(this: Context, ctx: AssembleContext, next: () => PromptAssembly): PromptAssembly
    'system-prompt/change'(): void
  }
}

export interface PromptSection {
  name: string
  order: number
  text: string | ((ctx: AssembleContext) => string)
  interpolate?: boolean
  complete?: boolean
}
```

**Что показывает:** `waterfall` — это middleware: каждый слушатель получает `next()` и
может либо вернуть свой результат (короткое замыкание), либо продолжить. Порядок
секций задаётся `order`, а не порядком регистрации.

### 8.6. Seam как абстрактный сервис

`packages/session/session-persistence/src/index.ts` (структура, сокращено)

```ts
export abstract class SessionPersistence extends Service {
  abstract create(/* ... */): Promise<SessionHandle>
  abstract open(/* ... */): Promise<SessionHandle>
  abstract stat(/* ... */): Promise<SessionStat>
  abstract list(/* ... */): Promise<SessionSummary[]>
  abstract export(/* ... */): Promise<void>
}
```

**Что показывает:** Service Definition — это абстрактный класс, а не interface.
Наследование от `Service` даёт `provide` в конструкторе и участвует в жизненном цикле.
Реализаций может быть несколько (JSONL, SQLite), выбор — через конфигурацию.

### 8.7. Строка патча

`packages/bundle/base/cordis.patch.yml:1-20` (сокращено)

```yaml
# A patch replaces the targeted row's whole `config` rather than merging into it.
# Row order carries no load semantics (activation is service-availability driven).
- id: hmr
  name: '@deepseek-ai/dsh-hmr'
  config:
    root: []
  disabled: !!js "!ctx.get('profileContext')"
```

**Что показывает:** `disabled` — это `!!js`-выражение, вычисляемое в контексте
композиции. Один и тот же бандл ведёт себя по-разному в зависимости от профиля, без
форка файла.

### 8.8. Boot-последовательность

`packages/boot/app-boot/src/index.ts:1214-1281` (сокращено, см. §2.2)

```ts
const ctx = new Context()
ctx.provide('dshHomePath', dshHomePath)
ctx.provide('dshPath', dshPath)
await ctx.plugin(Loader)
await prepare?.(ctx)
await mountRootInclude(ctx, absoluteConfigPath, patches, bareModuleBaseUrl, binName)
await ctx.get('loader')?.await()
await auditStartupEntries(ctx, binName)
```

**Что показывает:** весь привилегированный код — это семь строк. Всё остальное —
плагины, которые эти строки монтируют.

---

## 9. Что FastForm может украсть

Классификация: **A** — переносится в Rust-ядро почти без изменений; **B** — требует
адаптации; **C** — не переносится из-за iOS/WASM/латентности. Для каждого пункта —
что именно копировать.

### A. Переносится почти без изменений

1. **Обратимые эффекты как единственный способ регистрации.**
   `ctx.effect(fn) -> disposer`, разворачивание в обратном порядке, идемпотентность,
   `INACTIVE_EFFECT` на мёртвом владельце. В Rust: `EffectStack` с `Vec<Box<dyn FnOnce>>`,
   разворачиваемый при `Drop`/`shutdown`. Ничего платформенного.

2. **Реестр сервисов с типизированными ключами и единственным владельцем.**
   `provide` бросает на дубликат в scope; `set` доступен только провайдеру. В Rust:
   `ServiceRegistry` с `TypeId`-ключами и проверкой владельца при записи.

3. **Слоистые патчи с адресацией по id и заменой целиком.**
   Замена `config` без deep merge — это резко упрощает реализацию и делает поведение
   предсказуемым. Для FastForm: конфиг — это `Vec<Entry>` с `id`, а патч — `Vec<Override>`;
   «последний слой побеждает» и «промах = предупреждение».

4. **Scope как два ортогональных уровня.**
   `isolate` (экземпляр сервиса) + `ScopedLayers` (видимость регистраций). В Rust:
   `Realm` для инстансов и `Overlay<T>` для видимости. Это ровно то, что нужно для
   «один агент — один набор инструментов».

5. **Fail-loud + аудит запуска + список обязательных возможностей.**
   Три исхода: необязательный упал — warning; обязательный не поднялся — аварийный
   выход; обязательный отключён — не влияет. Для мобильного приложения это критично:
   лучше не запуститься, чем запуститься без модели.

6. **Дамп конфигурации как диагностика первого класса.**
   `--dump-config` с комментариями-источниками. В FastForm: экран «почему у меня такие
   настройки» с указанием слоя, который победил.

7. **Seam из трёх ролей.**
   Definition / Provider / Consumer. Правило: если у возможности нет всех трёх — это
   не seam, а хардкод. Проверяется на этапе дизайна, не кода.

8. **Пять режимов событий, включая waterfall.**
   `emit`, `waterfall`, `parallel`, `serial`, `bail` покрывают почти все случаи
   расширения. В Rust: `enum Dispatch { Emit, Waterfall, Parallel, Serial, Bail }`.

### B. Требует адаптации

9. **Плагин как единица загрузки.**
   В DSH плагин — динамически импортируемый модуль. На iOS динамическая загрузка кода
   запрещена (App Store Review Guidelines 2.5.2). Адаптация: плагины компилируются в
   бинарь, а «плагинность» сохраняется как **статическая таблица регистраций**, где
   каждая запись имеет `id`, `enabled` и `config`. Композиция остаётся декларативной,
   загрузка — статической.

10. **HMR.**
    Нативного HMR на iOS нет. Адаптация: горячая перезагрузка **конфигурации** (патчи,
    флаги, промпты) без перезапуска; перезагрузка кода — только при обновлении
    приложения. Это всё ещё даёт 80% пользы: промпты и настройки инструментов меняются
    чаще кода.

11. **Агентные пресеты.**
    Идея «список детских плагинов агента в том же patch-диалекте» переносится, но
    требует, чтобы каждая возможность была готова к «не быть смонтированной». Это
    дисциплина, а не технология.

12. **Генерация каталога конфигов.**
    `docs/config-catalog.md` генерируется из кода и проверяется в CI. В Rust: инвентарь
    `inject`/`Config` из макросов, генерируемый JSON/Markdown, проверка на дрейф.

### C. Не переносится

13. **Произвольный код плагина в том же процессе.**
    Модель доверия DSH («плагин может всё») несовместима с iOS и с непроверяемыми
    расширениями. FastForm нужна граница: либо статическая компиляция, либо WASM с
    явными capability-хэндлами.

14. **Патчинг Node ESM/CJS-резолвера.**
    `runtime resolution` через `require`/`import`-хуки — Node-специфика. В Rust/WASM
    аналог — явный `ModuleRegistry` с версиями, но это другая механика.

15. **`pnpm`-профили и установка пакетов в рантайме.**
    `dsh plugin add` ставит пакеты в профиль. На iOS установка кода в рантайме
    невозможна.

16. **Subprocess-песочница (bwrap/Landlock/Seatbelt/ACL).**
    Мобильная ОС не даёт таких примитивов. Песочница FastForm — это права файловой
    системы и, возможно, отдельный процесс для тяжёлых инструментов, но не bwrap.

---

## 10. Чем DSH не является доказательством

### 10.1. Различия контекста

| Параметр | DSH | FastForm |
|---|---|---|
| Доверие к плагинам | полное | ограниченное / сторонние расширения |
| Язык | TypeScript | Rust-ядро + тонкие оболочки |
| Runtime | Node, один процесс | iOS/WASM, ограниченная память |
| Бюджет латентности | не заявлен | ≤16–20 мс на кадр |
| Распространение | CLI/desktop | App Store |
| Команда | большая, монорепо 382 пакета | маленькая |
| Изоляция | нет (кроме subprocess) | обязательна |

### 10.2. Выводы, которые нельзя переносить

1. **«Всё есть плагин» не означает «нет ядра».** В DSH ядро есть: `new Context()`,
   Loader, Include, resolver, compatibility preflight. Нельзя цитировать DSH как
   доказательство, что привилегированный слой не нужен.

2. **Нельзя переносить модель доверия.** DSH прямо предупреждает запускать
   `--dump-config-schema` только на доверенных плагинах. Это не свойство, которое
   можно «улучшить», это осознанная граница.

3. **Нельзя переносить TypeScript-эргономику.** `declare module` для типизации
   `ctx.tools`, структурная типизация конфигов, `!!js`-выражения — всё это исчезает
   в Rust. Понадобятся явные трейты, реестры и, вероятно, кодогенерация.

4. **Нельзя переносить one-process assumption.** `AgentLoop`, `SessionStore`,
   `ToolsService` держат состояние в памяти процесса. На iOS процесс убивается ОС;
   состояние должно быть либо на диске, либо восстановимо.

5. **Нельзя ссылаться на NixOS/Cargo как на часть DSH.** Это аналогии из внешнего
   мира; в клоне их нет, и они не подтверждают ни одного решения DSH.

6. **Нельзя переносить цифры.** «59 пакетов» не подтверждается (53/382/391).
   Бенчмарков производительности, памяти и времени старта в клоне **не нашёл**
   (искал в `docs/`, `packages/*/README.md`, `apps/cli/reference/`).

7. **Нельзя делать вывод о зрелости экосистемы.** Out-of-tree бандлы существуют
   (`dsh plugin --profile <name> add <package>`), но публичного маркетплейса и модели
   доверия к сторонним плагинам в клоне нет.

8. **Нельзя копировать «HMR» как есть.** DSH HMR не восстанавливает предыдущую версию
   при провале и не откатывает обновление. Это приемлемо для CLI, но не для
   приложения, где пользователь не может «перезапустить профиль».

---

## Приложение A. Что не нашлось

| Вопрос | Результат | Где искал |
|---|---|---|
| Примитив `reusable` в Cordis | **нет** | `git grep -n "reusable" -- vendor packages docs` — 526 вхождений, все прозаические |
| Ключ `preset` в entry-строке Loader | **нет**; есть подсистема `packages/preset/*` | `composition-reference.md`, `docs/cordis-api/registry.md`, `vendor/loader/README.md` |
| Бенчмарки старта/памяти/латентности | **нет** | `docs/`, `packages/*/README.md`, `apps/cli/reference/` |
| 59 пакетов | **нет**; измерено 53/382/391 | `ls packages`, `find packages -name package.json` |
| Изоляция плагинов на уровне процесса | **нет** | `docs/subsystems/sandbox.md`, `packages/sandbox/sandbox/src/index.ts` |
| Публичный реестр плагинов | **нет** | `docs/architecture.md`, `packages/boot/plugin-manager/README.md` |

## Приложение B. Карта ключевых файлов

**Boot / композиция:** `apps/cli/src/bin.ts`, `apps/cli/src/profile-boot.ts`,
`packages/boot/app-boot/src/index.ts` (`boot()`, `mountRootInclude`),
`packages/boot/app-boot/README.md` (слои, аудит, дампы, ограничения),
`packages/boot/hmr/README.md`, `packages/boot/plugin-manager/README.md`,
`packages/bundle/{base,web-app,sdk-minimal}/cordis.patch.yml`,
`packages/preset/agent-preset/skills/dsh-doc/references/composition-reference.md`.

**Ядро продукта:** `packages/core/tools/src/{index,contracts}.ts`,
`packages/core/agent-loop/src/index.ts`, `packages/core/agent/src/index.ts`,
`packages/core/session/src/index.ts`, `packages/core/system-prompt/src/index.ts`,
`packages/core/scope/src/index.ts`, `packages/llm/llm/src/index.ts`,
`packages/session/session-persistence/src/index.ts`,
`packages/sandbox/sandbox/src/index.ts`.

**Фреймворк:** `vendor/cordis/src/{fiber,reflect,registry,events}.ts`,
`vendor/loader/README.md`, `vendor/include/README.md`, `docs/cordis-api/*.md`.

**Документация и генерация:** `docs/architecture.md`, `docs/capability-seams.md`,
`docs/tool-execution-pipeline.md`, `docs/subsystems/{approval,sandbox}.md`,
`docs/config-catalog.md`, `scripts/check-workspace-constraints.ts`.
