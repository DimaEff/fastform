# 09. DeepSeek Harness: безопасность, дистрибуция, версионирование и уроки отказов

> Код задачи: **DSH-B**. Документ для FastForm. Отвечает на девять вопросов задания:
> модель безопасности, доверие к плагинам, дистрибуция и версии, четыре postmortem'а,
> defensive patterns, состояние экосистемы, пережитые отказы, что взять/избежать,
> что «100% plugins» доказывает и что нет.

| Параметр | Значение |
|---|---|
| Объект | DeepSeek Harness (DSH), `deepseek-ai/deepseek-harness` — https://github.com/deepseek-ai/deepseek-harness |
| Локальный клон | `/tmp/dsh`, ветка `master` |
| Commit | `39163dd30f703a79079e2d2446545cff3c453738` (2026-11-13, merge `release-dsh-0.2.2-rc.3-to-master`) |
| Версия | `0.2.2-rc.3` (39-й релиз, все — prerelease) |
| Лицензия | MIT (`/tmp/dsh/LICENSE`) |
| Метод | только чтение локального клона + `curl` к `api.github.com` |
| WebSearch | **не использовался** (в сессии возвращает выдуманные ответы) |
| Дата отчёта | 2026-11-15 |

Соглашение об обозначениях: **Факт** — то, что написано в коде/документе DSH, с путём и,
где возможно, номером строки. **Вывод** — интерпретация для FastForm, не утверждение о DSH.
Ссылки на GitHub Discussion помечены как *утверждение репортёра*: это внешние данные,
я их не верифицировал по коду, если не сказано обратное.

---

## 0. TL;DR — десять тезисов

1. **Песочница DSH ограничивает только файловые эффекты подпроцессов.** Режимы
   `read-only`/`workspace-write`/`danger-full-access`, принуждение `full|partial`,
   fail-closed `SANDBOX_UNAVAILABLE` (`packages/sandbox/sandbox/README.md`). Сеть, процессы,
   syscall'ы, устройства и креды не ограничиваются — это записано в Known limitations
   (`packages/sandbox/sandbox/README.md:166-170`).
2. **Изоляция «same-world»: ни контейнера, ни VM, ни seccomp.** bwrap-профиль —
   `--ro-bind / / --dev /dev --unshare-pid --proc /proc --die-with-parent`, **без**
   `--unshare-net` (`packages/sandbox/sandbox-local/src/profiles.ts:17`). Landlock — тот же
   allow-list только на запись; Seatbelt — `(allow default)(deny file-write*)` (`:39-47`).
3. **`packages/guard/` — гигиена цикла, а не защита.** Группа называется «loop-hygiene guard
   family»: `repeat-tool-reminder` (эвристическое напоминание, «not a logged invariant»,
   `packages/guard/repeat-tool-reminder/README.md:87`) и `timeout-policy` (таймауты вызовов,
   `packages/guard/timeout-policy/README.md`). Ни один README группы не заявляет о защите
   (искал `security` в `packages/guard/**/README.md` — совпадений нет). Имя вводит в
   заблуждение — для FastForm это антипаттерн имён.
4. **Approval-канал fail-closed по исходу, но не по личности.** `ApprovalOutcome` закрыт:
   `allowed-once|rejected|cancelled|unavailable`; политика `ask|never`
   (`docs/subsystems/approval.md`). Но браузерный канал доверяет loopback, а не identity:
   «These checks defend DNS rebinding and cross-site requests, **not identity**»
   (`packages/client/connection/README.md:49`).
5. **Сторонний плагин — это код в хосте с полными правами.** «installed Host code executes
   in-process outside the workspace sandbox» (`packages/boot/plugin-manager/README.md:31`).
   Подписей, allowlist, карантина и ревью нет; `dsh plugin` — это форвардер в pnpm
   (`docs/cli-help.md`).
6. **Конфиг исполняется.** `!!js`-выражения интерполируются загрузчиком
   (`docs/cordis-primer.md:39`) и реально поставляются бандлами
   (`packages/experimental/liveshare/cordis.patch.yml:7-10`), то есть патч бандла — это
   arbitrary code execution на boot. Это не баг, это дизайн.
7. **Версионирование — это pnpm, а не поколения.** Профиль = `package.json` +
   `cordis.patch.yml` + `pnpm-lock.yaml` + `compatibility.json`; установка идёт с
   `saveExact` (`packages/boot/plugin-manager/src/index.ts:874,1047`). Атомарной активации,
   поколений, отката и safe mode в смысле NixOS **нет** (не нашёл; см. приложение).
8. **Восстановление после поломки — набор частных механизмов:** skip необязательного бандла
   с `skippedBundles` (`packages/boot/app-boot/README.md:52`), остановка на required-entry
   (`:45`), `sanitizeProfile` для Desktop (`:73`), `dsh rescue --from-default-profile`
   (`docs/cli-help.md`). Единого «safe mode» нет.
9. **Четыре postmortem'а DSH — про атрибуцию и ложную валидацию, а не про фичи:** namespace
   теряется при `export default apply` (0001), `!!js` в `disabled` тихо выключает весь
   filesystem-стек (0002), GUI-агент валидирует не тот артефакт (0003), парсер stderr
   приписывает сбой не тому слою (0004). Каждый класс переносится на FastForm напрямую.
10. **Главный урок для FastForm:** DSH доказывает, что «всё есть плагин» работает как
    архитектура композиции на доверенном коде и как продукт для разработчиков. Он **не**
    доказывает, что это работает как модель безопасности для стороннего кода, и не
    доказывает, что состав плагинов можно откатывать — у DSH этого просто нет.

---

## 1. Модель безопасности: что реально изолирует

### 1.1 Карта границ

```mermaid
graph TD
  H["Host-процесс Node (dsh)<br/>полные права пользователя"]
  P["Плагин (npm/git) — в процессе хоста"]
  G["guard: repeat-tool-reminder, timeout-policy<br/>гигиена цикла, без заявки на защиту"]
  S["ctx.sandbox — шов песочницы"]
  B["Дочерний процесс bash/tool<br/>bwrap / Landlock / Seatbelt / Win ACL"]
  A["ctx.approval — approval-канал<br/>ask|never, fail-closed"]
  W["dsh web — loopback HTTP<br/>loopback-доверие, не identity"]
  H --> P
  H --> G
  H --> S
  S -->|"file effects only"| B
  H --> A
  A --> W
  W -.->|"ответ приходит по сети"| A
  P -.->|"в процессе: обходит S и A"| H
```

**Факт.** Плагин исполняется в том же процессе и с теми же правами, что и хост
(`packages/boot/plugin-manager/README.md:31`). Шов `ctx.sandbox` применяется к подпроцессам,
которые запускают инструменты, а не к плагинам.

**Вывод.** Для FastForm это означает: «изоляция плагина» и «изоляция инструмента» — разные
механизмы с разной ценой. DSH строит второй и не строит первый.

### 1.2 Бэкенды песочницы

| Платформа | Механизм | Кто вызывает | Что ограничено | Что нет |
|---|---|---|---|---|
| Linux | `bwrap` (первый в цепочке) | `packages/sandbox/sandbox-local` | запись: `--ro-bind / /`, `--tmpfs /tmp`, `--bind root root` (`profiles.ts:17-21`) | сеть (`--unshare-net` отсутствует), процессы (кроме PID-namespace), syscall'ы, креды |
| Linux (fallback) | Landlock | `@deepseek-ai/node-addon-system/landlock-run` | allow-list `readWrite: ['/dev/null','/tmp',roots]`, `readOnly: ['/']` (`profiles.ts:29-34`) | то же; на старом ABI — **partial** enforcement |
| macOS | Seatbelt `sandbox-exec` | `profiles.ts:39-47` | `(deny file-write*)` + `(allow file-write* (subpath …))` | всё остальное: `(allow default)` |
| Windows | restricted token + Low IL | `packages/sandbox/sandbox-windows-acl` | запись в дерево, `FILE_DELETE_CHILD` deny | чтение, сеть; известные обходы через hard links (`packages/sandbox/sandbox-windows-acl/README.md`) |

**Факт.** `danger-full-access` не «ослабляет» профиль, а **минует** принуждение:
`SandboxPolicy` вообще не может нести этот режим — тип `ConfinedSandboxMode` его исключает
(`packages/sandbox/sandbox/src/index.ts:35-41`).

**Факт.** `sandbox-local` явно пишет, что `runnerCommand` — это *утверждение оператора* о
среде, а не проверяемый факт (`packages/sandbox/sandbox-local/README.md`). То есть при
неверной конфигурации «песочница есть» — это вера.

**Вывод.** Для FastForm таблица «что ограничено» должна быть частью манифеста платформы, а не
README: пользователь должен видеть *в UI*, что сеть не ограничена, иначе он будет считать
иначе. DSH держит это в Markdown — и получает баг-репорты вида «sandbox не песочница».

### 1.3 Честность формулировок: SAFETY.md

| Строка | Текст (сокр.) | Что это закрывает | Чего не хватает |
|---|---|---|---|
| `SAFETY.md:7` | «experimental developer-preview software… has not undergone a security audit and must not be treated as secure or production-ready» | снимает ожидание «продукт безопасен» | нет threat model: от кого защищаемся |
| `SAFETY.md:13` | «Sandboxing, approval prompts… can reduce risk, but they do not guarantee isolation or prevent damage. Even correctly enforced restrictions cannot protect resources that the project is allowed to access» | снимает ожидание «sandbox = изоляция»; отдельно признаёт, что корректно применённое ограничение не защищает разрешённые ресурсы | не сказано, **какие именно** эффекты не покрыты (это только в sandbox README:166-170) |
| `SAFETY.md:19` | «Run the project with the least privileges and access required» | переносит ответственность на оператора | нет модели доверия к сторонним плагинам |

**Факт.** `SECURITY.md` в корне нет (проверял `ls -a /tmp/dsh`), `has_issues=false` в API —
баг-репорты идут в Discussions. Политики раскрытия уязвимостей я не нашёл (искал:
`/tmp/dsh/SECURITY.md`, `SAFETY.md`, `CONTRIBUTING.md`).

**Вывод.** Честность DSH — на уровне «мы предупредили». Этого достаточно для инструмента
разработчика и недостаточно для продукта, который открывает пользовательские документы.
FastForm нужен не дисклеймер, а инвариант: «плагин без capability не получает доступ, и это
проверяется, а не обещается».

### 1.4 Что такое `guard`

**Факт.** `packages/guard/` — «loop-hygiene guard family» из двух плагинов:
`repeat-tool-reminder` (напоминание агенту, что он повторяет вызов; прямо назван
«heuristic nudge, not a logged invariant», `packages/guard/repeat-tool-reminder/README.md:87`)
и `timeout-policy` (таймаут вызова, `packages/guard/timeout-policy/README.md`). Оба входят в
базовый бандл `dsh`. Слов `security`/`safety` в README группы нет (проверял grep'ом по
`packages/guard/**/README.md`).

**Вывод.** Название «guard» в FastForm использовать нельзя: читатель кода решит, что это
защита. Это цена «всё есть плагин» — неймспейс занят поведением, а не свойством.

### 1.5 Approval: закрытый исход, открытый канал

**Факт.** `ApprovalOutcome` — закрытое множество `allowed-once | rejected | cancelled |
unavailable`; `ApprovalPolicy = 'ask' | 'never'`; каждое решение пишется парой событий
`approval/asked` / `approval/decided` (`docs/subsystems/approval.md`). «Спросить» — это
отдельный шов `ctx.approval`, а не флаг инструмента.

**Факт.** Эскалация устроена как строго расширяющаяся лестница и проверяется **при
исполнении**, а не в схеме инструмента:
`'read-only' → ['workspace-write','danger-full-access']`, `'workspace-write' →
['danger-full-access']` (`packages/sandbox/sandbox/src/escalation.ts:65-77`). Запрос на
эскалацию — структурный колбэк `EscalationAsk`.

**Факт.** Браузерный канал: проверки loopback и `trustedHosts` возвращают 403/401, но
«defend DNS rebinding and cross-site requests, **not identity**»
(`packages/client/connection/README.md:49`); `dsh web --host 0.0.0.0` не поддерживается.

**Утверждение репортёра.** Discussion #250 (2026-08-13, обновлён 2026-08-13): модель внутри
sandbox может сама одобрить себе `danger-full-access` через loopback-канал web-approval.
Заголовок: «BUG: sandbox 内模型可通过 Web approval 回环通道自批准 `danger-full-access`».

**Вывод.** Структурно это правдоподобно и не требует «бага»: если единственный признак
«человек одобрил» — HTTP-запрос по loopback, то любая сущность с доступом к loopback
(включая подпроцесс с сетью) может его отправить. Для FastForm: **approval обязан
привязываться к каналу, недоступному плагину** — нативное окно/системный диалог, отдельный
процесс-арбитр, одноразовый nonce, выданный вне плагина. Это ровно то место, где «всё есть
плагин» должно остановиться.

### 1.6 Права плагина по умолчанию

| Вопрос | Ответ DSH | Цитата |
|---|---|---|
| Работает ли плагин в процессе хоста? | да | `packages/boot/plugin-manager/README.md:31` |
| Подчиняется ли он `ctx.sandbox`? | нет, он вне workspace-песочницы | там же |
| Есть ли у него доступ к сети? | да, без ограничений | `packages/sandbox/sandbox/README.md:166-170` |
| Может ли он писать конфиг? | да, и на boot — до любых рантайм-guard'ов | #587 (утверждение), плюс `!!js` в `docs/cordis-primer.md:39` |
| Требуется ли подпись? | нет | не нашёл ни в `plugin-manager`, ни в `plugin-market` |
| Есть ли карантин/allowlist? | нет | не нашёл; единственный гейт — `allowBuilds` для install-скриптов (`pnpm-workspace.yaml`) |

**Факт.** Единственный барьер на пути исполнения кода при установке — политика build-скриптов:
`allowBuilds` deny-by-default, отклонённые сборки попадают в `pendingBuilds` и требуют
одобрения, запись идёт в `pnpm-workspace.yaml` и **намеренно не восстанавливается** при
откате (`packages/boot/plugin-manager/README.md`). Это гейт против `postinstall`, а не против
кода самого плагина.

**Вывод.** `allowBuilds` — хороший образец узкого, объяснимого гейта («код, который
исполняется *до* того, как мы вообще загрузили плагин»). FastForm стоит скопировать саму
идею: отдельный, явно перечисляемый класс «эффектов на этапе установки», а не общий «доверять
пакету».

### 1.7 Изоляция в `fs-sandbox`: честная граница

**Факт.** `fs-sandbox` заново канонизирует путь непосредственно перед записью, чтобы поймать
подменённого предка-симлинка, и принимает остаточный resolve-to-syscall TOCTOU:
«The residual resolve-to-syscall TOCTOU… is accepted for this threat model»
(`packages/fs/fs-sandbox/README.md:81`). README называет слой «**A policy fence, not a kernel
boundary**» (`:125`).

**Утверждение репортёра.** Discussion #159 (2026-08-13, 6 комментариев) заявляет обход
`workspace-write` через post-check pathname race; Discussion #149 — что `workspace-write`
разрешает рекурсивно удалить весь workspace без подтверждения.

**Вывод.** Второе — не баг, а следствие дизайна: в словаре есть только «запись внутри
workspace», «удалить workspace» — это запись внутри workspace. FastForm нужен отдельный
класс деструктивных операций (удаление документа, очистка холста), который нельзя выразить
через файловый режим: это операция уровня документа, а не уровня ФС.

---

## 2. Доверие: сторонние плагины

### 2.1 Цепочка установки

```mermaid
sequenceDiagram
  participant U as Пользователь
  participant CLI as dsh plugin add
  participant PNPM as pnpm (в каталоге профиля)
  participant REG as registry / git
  participant BOOT as boot (app-boot)
  U->>CLI: dsh plugin add pkg
  CLI->>PNPM: add pkg --save-exact
  PNPM->>REG: resolve + download + integrity (pnpm-lock)
  PNPM->>PNPM: allowBuilds? иначе pendingBuilds
  PNPM-->>CLI: package.json + pnpm-lock.yaml изменены
  CLI-->>U: restart-required (без HMR)
  U->>BOOT: следующий запуск
  BOOT->>BOOT: манифест, патчи, совместимость
  BOOT->>BOOT: import() плагина → код в процессе хоста
```

**Факт.** `dsh plugin [options] [args...]` — «manage a profile's plugins by forwarding the
remaining arguments to pnpm in the profile directory» (`docs/cli-help.md`). Подкоманды —
это подкоманды pnpm (`add`, `remove`, `why`), а не собственный менеджер.

**Факт.** Установка по имени или диапазону фиксируется точной версией: план возвращает
`saveExact: true` (`packages/boot/plugin-manager/src/index.ts:874`), argv получает
`--save-exact` (`:1047`); для уже точной спецификации — `saveExact: false` (`:826`).
Точная фиксация — только для registry-целей; dev-цель остаётся обычной `link:`-зависимостью
(`packages/boot/plugin-manager/README.md:54`).

**Факт (полномочия установки).** Это самая слабая часть цепочки:
- `install_bundle` принимает `approvedBuilds`, то есть инструмент может выдать разрешение на
  build-скрипты «за пользователя»; README прямо пишет: «The service validates pending names;
  **it does not verify conversation approval**» (`packages/boot/plugin-manager/README.md:72`).
- Одобрение сохраняется ключом в профиле и «permits commands with the host user's
  permissions»; устаревшие одобрения не удаляются (`:72`, `:170`).
- Упавшая установка восстанавливает `package.json` и `pnpm-lock.yaml` и **намеренно не**
  `pnpm-workspace.yaml` (`:72`); для git/tarball-спеки совместимость проверяется **после**
  установки, и «already permitted build-script effects may remain» (`:77`).
- CLI наследует authentication variables и terminal descriptors, сервисные операции — нет
  (`:130`).

**Вывод.** Единственный гейт исполнения кода на этапе установки открывается инструментом,
который сам заявляет, что не проверяет факт согласия. Для FastForm разрешение на
install-эффект должно быть отдельным артефактом (запись в `generation.toml`, подписанная
пользователем), а не параметром вызова инструмента.

**Факт.** `plugin-market` умеет ставить `name@version` и git-спеки вида
`git+<url>#<commit>&path:<subdir>`; индексы настраиваются пользователем и **неподписаны**:
«index content… is the index's claim» (`packages/boot/plugin-market/README.md`).

**Факт.** В `pnpm-workspace.yaml` есть `minimumReleaseAgeExclude` (`:57`) — список пакетов,
выведенных из «карантина свежести» pnpm, — но **сам** `minimumReleaseAge` в репозитории не
задан (искал по `*.yaml`, `*.json`, `.npmrc`: только список исключений). Код ссылается на
эффект этого параметра: «pnpm's `minimumReleaseAge` can make it older than the newest
release» (`packages/boot/plugin-manager/src/types.ts:187`). То есть карантин зависит от
внешней конфигурации pnpm, а не от репозитория.

### 2.2 Чего нет

| Механизм | Наличие | Где искал |
|---|---|---|
| Подпись пакета/манифеста | нет | `plugin-manager/src`, `plugin-market/src`, `packages/bundle/` |
| Публичный ключ издателя, доверенные ключи | нет | там же |
| Ревью перед публикацией | нет; внешние PR не принимаются, публикация через topic `dsh-plugin` | `CONTRIBUTING.md` |
| Allowlist источников | нет; git-URL произвольный | `packages/boot/plugin-market/README.md` |
| Карантин после установки | нет | `packages/boot/plugin-manager/README.md` |
| Права, объявляемые плагином в манифесте | нет | `docs/defensive-patterns/package-surface.md`, `packages/bundle/` |
| Проверка целостности после установки (tamper) | нет | `plugin-manager` Known limitations |

**Факт.** Сами проверки совместимости (`engines.dsh`, `peerDependencies`) ограничивают себя
явно: «These checks are not a sandbox against malicious package code»
(`packages/boot/app-boot/README.md:54`).

**Утверждение репортёра.** #587 (2026-11-06): сторонние плагины получают полный доступ к
записи конфигурационного дерева на boot, **до** любого рантайм-guard'а; `dsh plugin add` —
«literally `pnpm add <pkg>`» без проверки подписи, allowlist источников, вета имени пакета и
подтверждения диффа патча/конфига.

**Утверждение репортёра.** #454 (2026-10-20), независимый «defensive security audit»:
у DSH две оси доверия — «Axis A (model/agent behavior) is production-grade… Axis B (plugin
code) currently has no security design». Перечислены `PWNED-BY-LIVE-JS`, исполнение
вредоносного бандла в хосте при установке, отсутствие проверок после установки, `dsh plugin
remove`, не убирающий сохранённый `!!js`-бэкдор, hot reload за ~15 с, неаутентифицированный
loopback RPC, читающий содержимое сессий.

**Факт, подтверждающий часть #587.** `!!js` интерполируется загрузчиком в `config` и
`disabled` (`docs/cordis-primer.md:39`); бандлы поставляют такие выражения в своих патчах
(`packages/experimental/liveshare/cordis.patch.yml:7-10`,
`packages/experimental/cua-bundle/cordis.patch.yml:6,11`). Значит патч бандла — исполняемый
код на этапе композиции.

**Вывод.** Модель доверия DSH — «плагин = доверенный код», как у VS Code-расширений без
sandbox, но без store-ревью. Для FastForm это неприемлемо по трём причинам: (а) iOS-песочница
всё равно даст плагину доступ к документам пользователя, (б) App Store требует объяснимой
модели доверия, (в) у малой команды нет ресурса на ручное ревью — значит нужен манифест
capability + подпись + карантин, то есть `research/06`.

### 2.3 Сравнение моделей доверия (для калибровки)

| Система | Код плагина | Подпись | Ревью | Права в манифесте | Песочница |
|---|---|---|---|---|---|
| DSH | в процессе хоста | нет | нет | нет | только для подпроцессов инструментов |
| VS Code | в процессе extension host | подпись маркетплейса | выборочное | частично (proposed API) | нет |
| Figma | iframe-плагин | нет | да (публикация) | нет | да (браузерная) |
| Браузерные расширения | service worker | да (store) | да | да (`permissions`) | частично |
| FastForm (цель) | WASM/dylib в хосте | да (minisign) | автоматическая + карантин | да | WASM + iOS sandbox |

**Вывод.** Единственная строка, где DSH совпадает с FastForm, — «нет». Это и есть главный
результат по разделу 2: DSH не даёт модели доверия, которую можно скопировать; он даёт
список того, что придётся построить самому.

---

## 3. Дистрибуция, версии и откат

### 3.1 Профиль как единица состояния

**Факт.** Профиль живёт в `$DSH_HOME/profiles/<name>/` и состоит из `package.json`
(`dsh.profile.bundles` — упорядоченный список) и `cordis.patch.yml`; бандл объявляет патч как
`"dsh": { "bundle": { "patch": "./cordis.patch.yml" } }` — один файл или упорядоченный список
(`packages/boot/app-boot/src/profile.ts:1-18`). Композиция: патчи бандлов в порядке
`dsh.profile.bundles` поверх пустого списка → патч профиля → слои лаунчера (`--patch` и
патчи из флагов) (`там же:12-18`). Домашний патч (`$DSH_HOME`) существует отдельно и
`sanitizeProfile` его не трогает (`packages/boot/app-boot/README.md:62,73`).

**Факт.** `compatibility.json` профиля хранит точные исключения `package@version` →
список версий рантайма DSH; исключение не наследуется ни при апгрейде плагина, ни при
апгрейде DSH (`packages/boot/app-boot/README.md:58`). Выдаётся оно инструментом с обязательным
аргументом `acceptRisk: true`, описанным так: «true only after warning the user about possible
crashes and data loss and receiving explicit permission for this exact plugin/runtime pair.
General installation permission is not enough» (`packages/boot/plugin-manager/src/tools.ts:95`).

**Вывод.** Механизм хорош (точное, непереносимое исключение), но согласие снова
**самоаттестуется моделью**: `acceptRisk` — это boolean в вызове инструмента, а не факт,
зафиксированный человеком. Ровно та же слабость, что у `approvedBuilds` (§2.1).

**Вывод.** Это функциональный аналог `configuration.nix` по декларативности, но не по
свойствам: нет вычисленного «поколения», нет неизменяемого артефакта, который можно
активировать целиком.

### 3.2 Что происходит при поломке

| Сценарий | Поведение | Источник |
|---|---|---|
| Необязательный бандл не резолвится / манифест / патч битый | бандл пропускается, попадает в `skippedBundles`, загрузка продолжается | `packages/boot/app-boot/README.md:52` |
| Required-entry (`installFailLoud`) не поднялся | старт останавливается с ошибкой | `:45` |
| Плагин не прошёл admission/compatibility | ошибка, если нет исключения с `acceptRisk` | `:56` |
| Платформа не в `dsh.bundle.platforms` | бандл не применяется | `:60` |
| Ошибка при HMR-рекомпозиции | «Later configuration HMR does not repeat the required-startup audit and does not roll back the whole update» | `:100` |
| Отклонение схемы у существующей записи | «is not a transactional rollback of sibling changes» | `:117` |
| Фатальный сбой Desktop | `sanitizeProfile` переименовывает `cordis.patch.yml` в `.bak-<timestamp>` и восстанавливает список бандлов | `:73` |
| Пользователь хочет «как было» | `dsh rescue --from-default-profile web` — заменить профиль свежей копией шаблона | `docs/cli-help.md` |
| Обновление бандла упало | `updateBundle` с `restore` возвращает манифест и lockfile | `packages/boot/plugin-manager/README.md` |

**Вывод.** Все механизмы — точечные. Ни один не отвечает на вопрос «какое состояние было
рабочим и как к нему вернуться целиком». `sanitizeProfile` — это «сбросить конфиг», а не
«откатить поколение»: пользовательские данные профиля при этом теряются.

### 3.3 Запись состояния: атомарность есть, durability нет

**Факт.** Есть пакет `@deepseek-ai/dsh-atomic-write`: запись во временный sibling с `wx`,
`rename` поверх цели, `withFileLock` через `<file>.lock`, перехват «мёртвого» лока
(`packages/util/atomic-write/src/index.ts:1-9`). Config-editor пишет `cordis.yml` именно так
(`packages/boot/config-editor/src/index.ts:140`).

**Факт.** Там же: «Crash durability (fsync) is out of scope»
(`packages/util/atomic-write/src/index.ts:7-9`).

**Факт.** Не все записи профиля атомарны: `packages/boot/app-boot/src/profile.ts:211,570`
используют обычный `writeFileSync` для `package.json` профиля.

**Утверждение репортёра.** #441 (2026-11-02): `cordis.yml` профиля перезаписывается
неатомарно на каждом boot (`O_TRUNC` по тому же inode), из-за чего параллельные запуски
периодически падают. Репортёр отдельно отмечает, что Issues в репозитории отключены.

**Вывод.** Здесь важно не «кто прав», а класс: **атомарная замена файла — необходимое, но
недостаточное условие воспроизводимости**. FastForm нужен слой выше: активация поколения как
одна операция над каталогом + маркер `last-good`, а не серия атомарных записей отдельных
файлов. Без `fsync` и без группового коммита «атомарность» на уровне файла даёт
консистентный файл, но не консистентное состояние.

### 3.4 Сравнение с NixOS и с `design/41` §4

| Свойство | DSH профиль | NixOS generation | FastForm `design/41` §4 |
|---|---|---|---|
| Единица состояния | каталог профиля + lockfile | symlink на profile | неизменяемое дерево в store + `generation.toml` |
| Идентичность | semver-версии пакетов | хэши store path | artifact hash + tree hash |
| Активация | записи файлов + перезапуск | атомарная подмена symlink | 11 шагов, `boot.json` trial-маркер |
| Откат | вручную (`restore`, `rescue`) | `--rollback` на предыдущий generation | переключение на `last-good` |
| Проверка «работает» | нет | нет (пользователь сам проверяет) | trial boot + crash matrix |
| Safe mode | нет (частные механизмы §3.2) | нет | есть, триггеры по crash loop |
| Подпись артефакта | нет | narinfo-подписи у substituter'ов | minisign до распаковки |
| GC | нет | `nix-collect-garbage` | GC с сохранением `last-good` |
| Что при half-applied | возможен (см. `:117`) | невозможен | невозможно по построению |
| Стоимость | низкая | высокая | средняя (цель — «проще NixOS») |

**Факт (DSH).** Ни «generation», ни «rollback», ни «safe mode», ни «atomic activation» в
репозитории нет — я искал в `packages/boot/*` и `docs/cli-help.md`.

**Вывод.** `design/41` §4 (строки 231–370) закрывает ровно те пять свойств, которых у DSH
нет. Это подтверждает выбор FastForm и даёт аргумент для дискуссии «зачем нам сложность
поколений»: DSH прожил три месяца на prerelease-каденции **без** них, но ценой того, что
каждая поломка чинится вручную и каждый откат — это потеря состояния профиля.

### 3.5 Каденция и совместимость

**Факт.** 39 релизов с 2026-08-17 по 2026-11-13 (~88 дней) — примерно раз в 2,3 дня; все
записи в API имеют `prerelease=true`. `AGENTS.md:5`: «Public APIs are pre-stable; update every
consumer». В `docs/` — 14 версий upgrade-guide и 161 гайд (по каталогу `docs/`), 106 записей
об изменении persistence-формата (`docs/persistence-catalog.md`).

**Факт.** Политика данных: «An alpha, beta, or release-candidate product publication
establishes released Session-format obligations. GitHub's prerelease flag does not make
persisted user data disposable» (`docs/session-format-status.md`).

**Вывод.** Это зрелая позиция для prerelease: формат данных объявляется обязательством
раньше, чем API. FastForm стоит взять формулировку целиком — она снимает главный страх
пользователя «это же бета, данные можно терять».

**Вывод.** Обратная сторона: 39 релизов за 88 дней при `pre-stable` API означает, что
сторонний плагин живёт в режиме постоянной поломки. Это прямо бьёт по идее «маркетплейс
сторонних плагинов»: экосистема не успевает stabilиться. Для FastForm — контракт плагина
должен версионироваться отдельно от продукта (см. `design/41`).

---

## 4. Postmortem'ы: четыре разбора

`docs/postmortem/README.md` задаёт формат: postmortem ≠ Agent Note; критерии — subtle,
systemic, costly; каждый начинается с Executive summary. Ниже — по каждому: что сломалось,
корневая причина, почему тесты не поймали, исправление, guardrails, класс ошибки, перенос
на FastForm.

### 4.1 PM-0001 — `export default apply` теряет `inject`

**Файл:** `docs/postmortem/0001-acp-default-export-drops-inject.md`.

**Что сломалось.** Плагин ACP экспортировал `apply` как default. Загрузчик разворачивает
модуль через `exports.default ?? exports` — и получает саму функцию. Вместе с namespace
исчезают `name`, `inject` и `Config`. `apply` запускается без инъекции сервисов и падает на
`cannot get property "agents" without inject`. Второй, независимый баг того же разбора: код
читал `ctx.sessionPersistence` через «traceable shadow», а обход fiber идёт только вверх по
предкам — сервис не находился. Правильно — `ctx.get('sessionPersistence')`.

**Корневая причина.** Два разных механизма разрешения (unwrap модуля и поиск сервиса)
молча деградировали до «почти работает»: падение происходило на уровне потребителя, а не
на уровне контракта. Ошибка **атрибуции**: сообщение указывало на отсутствующий сервис, а не
на неправильную форму экспорта.

**Почему не поймали.** Покрытие было построчным, а не поведенческим: тесты импортировали
модуль напрямую, минуя реальную точку входа загрузчика. Формулировка из документа: coverage
≠ behavior coverage.

**Исправление и guardrails.** e2e `session/new` без ключа поверх реального stdio; фиксация
`TSX_TSCONFIG_PATH`; правило в `docs/testing.md` — «test the real entry path».

**Класс ошибки.** Контракт точки входа нарушен, но система не отличила «не тот экспорт» от
«нет сервиса». Тихий отказ на границе модуля.

**Перенос на FastForm.** Манифест плагина обязан быть **данными**, а не экспортом модуля:
тогда «неверная форма» — это ошибка валидации до загрузки, а не падение в `apply`. Целевое:
`design/41` (манифест + capability), `research/06` (тиры доверия не должны зависеть от того,
что вернул модуль). Тест «реальный путь загрузки» — обязательный элемент для каждого типа
плагина, иначе получим ровно этот баг в Rust-обёртке.

### 4.2 PM-0002 — `disabled: !!js …` выключил весь filesystem-стек

**Файл:** `docs/postmortem/0002-js-expression-disabled-filesystem-tools.md`.

**Что сломалось.** В конфиге стояло `disabled: !!js …`. Интерполяция `!!js` работает только
в `entry.options.config`; поле `Entry.disabled` остаётся литеральным. Объект-выражение
оказался truthy → весь filesystem-стек выключился **во всех режимах**, включая
`workspace-write`.

**Почему не поймали.** Snapshot-тест принимал `UNKNOWN_TOOL` как ожидаемый результат: тест
фиксировал «инструмента нет» как норму и тем самым легализовал регрессию.

**Исправление и guardrails.** Явный overlay `fs.cordis.yml`; `verify-cordis-config` отклоняет
expression-узлы в метаданных entry; snapshot больше не считает `UNKNOWN_TOOL` допустимым.

**Класс ошибки.** Ошибка «конфиг — это код»: два похожих поля с разной семантикой
интерполяции, ошибка в одном тихо меняет поведение всей подсистемы. И тест, который
закрепляет неправильное поведение как ожидаемое.

**Перенос на FastForm.** Кандидат в FM-13 «Конфиг, превратившийся в язык программирования»
(`analysis/11-failure-modes-anti-patterns.md:205`). Прямые выводы:
1. В `generation.toml` **не должно быть** исполняемых выражений — только данные; условная
   логика платформы — отдельные поля (`platforms`, `requires`), а не `disabled: <expr>`.
2. Валидатор обязан отклонять «выражение там, где ожидается литерал» на этапе сборки
   поколения, а не в рантайме.
3. Тесты не имеют права принимать «компонент отсутствует» как ожидаемый результат; для
   каждого компонента — тест на присутствие.

### 4.3 PM-0003 — агент правил GUI и валидировал не тот артефакт

**Файл:** `docs/postmortem/0003-web-agent-gui-feedback-loop.md`.

**Что сломалось.** Агент правил исходники GUI, собрал, получил HTTP 200 от голого Vite-сервера
и решил, что всё хорошо. Фактически страница была белой: в HTML отсутствовал
`window.__DSH_BOOT__` — boot-манифест, без которого приложение не стартует. Затем агент
поднял **второй** `dsh web` на порту 3334 и проверил его, тогда как страница пользователя на
3081 уже была обновлена. Проверка «замена работает» ничего не говорила о «странице
пользователя».

**Корневая причина.** Смешение трёх разных фактов: сервер слушает ≠ сборка корректна ≠
приложение загрузилось. Плюс проверка замещающего сервиса вместо существующего.

**Почему не поймали.** Не было ни одного теста «реальный путь»: сборка проверялась
HTTP-кодом, а не наличием boot-манифеста.

**Исправление и guardrails.** Секция промпта `app:web-surface` и переменная `$DSH_WEB_URL`;
standalone Vite serve отклоняется; инструментируется `Server.listen()`; слоистые тесты
реального пути.

**Класс ошибки.** Ложноположительная валидация: критерий готовности не связан с тем, что
видит пользователь. Кандидат в FM-20 «У меня работает»
(`analysis/11-failure-modes-anti-patterns.md:291`).

**Перенос на FastForm.** Для плагинного продукта это критично: «плагин загрузился» ≠ «холст
работает». Нужны маркеры готовности того же класса, что `window.__DSH_BOOT__`: версия
документа, число загруженных плагинов, checksum состояния, — и проверка именно работающего
экземпляра, а не свежезапущенного. В `design/41` это trial boot: маркер `boot.json`
подтверждает, что **активированное** поколение дошло до рабочего состояния, а не что процесс
не упал.

### 4.4 PM-0004 — Landlock partial notice принят за отказ песочницы

**Файл:** `docs/postmortem/0004-landlock-partial-notice-misclassified-child-failures.md`.

**Что сломалось.** Классификатор сбоев имел `runnerFailureSignatures: ['landlock-run: ']` и
правило «любой ненулевой exit code = отказ раннера». В результате:
- безобидное информационное сообщение о partial enforcement (Landlock на старом ABI)
  превращалось в `SANDBOX_UNAVAILABLE`;
- `rg` с exit code 1 (совпадений нет — нормальный результат) тоже превращался в отказ
  песочницы.

Хуже: fs-search шёл через bash-обёртку, которая маскировала ошибку как `SEARCH_FAILED`, то
есть атрибуция сбоя уезжала ещё на слой дальше.

**Корневая причина.** Признак сбоя был **одним** (подстрока в stderr + ненулевой код), а
различных причин — много. Плюс stderr дочернего процесса находится «в одной полосе» с
данными: писатель не аутентифицирован, и любой потомок может сымитировать диагностику
раннера.

**Исправление и guardrails.** `RunnerFailureRule` с разрешёнными exit code'ами и точными
исключениями для информационных строк; `dsh-sandbox-local` отображает Landlock в exit 125 с
отдельной, не-notice строкой; `tool-fs-search` переведён на `ctx.subprocess`;
`partial-landlock.spec.ts`; snapshot собирается из композиции, а не из одного слоя.

**Класс ошибки.** Ошибка атрибуции: «сбой, который выглядит как X, приписан X». Кандидаты в
FM-17 «Тихий отказ стороннего кода» (`analysis/11-failure-modes-anti-patterns.md:254`) и
FM-33 «Дрейф контракта: документация ≠ код» (`:439`).

**Перенос на FastForm.** Это самый ценный из четырёх разборов для плагинной архитектуры,
потому что FastForm будет классифицировать отказы плагинов постоянно. Правила:
1. Диагноз ставится по **конъюнкции независимых свидетельств** (код выхода + структурный
   маркер + отсутствие/наличие эффекта), а не по одной строке.
2. Текст, который пишет плагин, **не является** доказательством его состояния; доказательство
   — out-of-band канал (отдельный fd/структурированный event), который плагин не контролирует.
3. Коды выхода должны быть разделены по смыслу и задокументированы; «ненулевой = сломалось»
   запрещено как приём.
4. В FastForm это ложится в `analysis/11` (FM-17/FM-33) и в crash matrix `design/41` §4:
   crash loop определяется по повторяемости **и** по тому, что trial boot не подтвердил
   работоспособность, а не по одному сообщению.

### 4.5 Что общего у четырёх разборов

```mermaid
graph LR
  A["PM-0001: не тот экспорт"] --> E["Ложная атрибуция:<br/>симптом указывает не на причину"]
  B["PM-0002: !!js в disabled"] --> E
  C["PM-0003: не тот артефакт"] --> F["Ложная валидация:<br/>критерий не связан с результатом"]
  D["PM-0004: stderr как приговор"] --> E
  E --> G["Вывод для FastForm:<br/>диагноз = конъюнкция свидетельств,<br/>текст плагина — не свидетельство"]
  F --> G
```

**Факт.** Ни один из четырёх разборов не про «фича не работает»; все четыре — про то, как
система **неверно объяснила** сбой. Это соответствует критериям `docs/postmortem/README.md`
(subtle/systemic/costly).

**Вывод.** Для FastForm это аргумент вкладываться не в количество тестов, а в
**наблюдаемость границ**: каждая граница (загрузка плагина, активация поколения, вызов
host-функции) должна сама сообщать, на каком шаге она отказала, структурным кодом.

---

## 5. Defensive patterns: что записано и что из этого про плагины

**Факт.** `docs/defensive-patterns/README.md` объявляет пять привычек и таблицу
«артефакт → страница»; страницы: `general.md`, `package-surface.md`, `remote-and-api.md`,
`client-components.md`, `conversation-and-session.md`.

| Паттерн | Где | Про плагинную архитектуру? | Ценность для FastForm |
|---|---|---|---|
| Публичный контракт описывается с обеих сторон | `general.md` | да | контракт плагина = данные + проверка на обеих сторонах |
| Ортогональные исходы (не смешивать «нет» и «ошибка») | `general.md` | да | ровно PM-0004; нужно в API плагина |
| Асинхронность ≠ синхронное состояние | `general.md` | частично | события загрузки плагина |
| Тайминг ≠ корректность | `general.md` | да | запрет «подождали 200 мс и проверили» в активации |
| Опциональный вход описывает **оба** поведения | `general.md` | да | плагин без capability обязан явно деградировать |
| «One value states one fact» | `general.md` | да | `skippedBundles`, `acceptRisk` — по одному факту на поле |
| Никаких новых active/current синглтонов | `general.md` | да | глобальный «текущий плагин» = скрытая связность |
| Общее состояние — один владелец | `general.md` | да | store документа |
| Бизнес-возможность владеет собой | `general.md` | да | «всё плагин» без god-object |
| Миграции сохраняют поведение | `general.md` | да | FM-19, версионирование документа |
| Dispose до покоя | `general.md` | да | выгрузка плагина без утечек |
| Изолировать исключения из колбэков | `general.md` | да | падение плагина не должно убивать хост (ср. #260) |
| Не давать недоверенному выводу окружение и предсказуемые пути | `general.md` | да | scrub `*KEY*/*SECRET*/*TOKEN*/*PASSWORD*`, режимы `0700`, `wx`, `0600` |
| Unlink link-shaped путей | `general.md` | да | симлинк-атаки на store |
| Точка входа экспортирует ровно четыре поля Loader'а | `package-surface.md` | **да, ядро** | аналог: манифест — данные, а не экспорт |
| Стандартный набор `exports` | `package-surface.md` | да | упаковка плагина |
| Скан зависимостей `verify-package-dependencies.ts` | `package-surface.md` | да | запрет «плагин тянет хост-пакеты» |
| Хук `resolve` запрещён | `package-surface.md` | да | подмена резолва = перехват загрузки |
| Нет module-scope await (`verify-no-top-level-await.ts`) | `package-surface.md` | да | предсказуемый порядок инициализации |
| `@Remote`: типы из inference, JSON на проводе, аддитивные имена | `remote-and-api.md` | частично | API между хостом и UI |
| Caller identity из `ctx.invocation.peer.principal`, `remoteAccess.allows` | `remote-and-api.md` | да | авторизация вызова, а не UI |
| Песочница как «policy fence», а не kernel boundary | `packages/fs/fs-sandbox/README.md:125` | да | честная формулировка гарантий |

**Факт.** Часть страниц (`client-components.md`, `conversation-and-session.md`) я прочитал не
полностью — они про UI и сессии, а не про плагины; в таблицу выше они не включены.

**Вывод.** Полезное здесь — не список, а **жанр**: DSH фиксирует инварианты как проверяемые
правила («скрипт отклоняет», «snapshot не принимает»), а не как пожелания. Для FastForm это
означает: каждый defensive pattern должен иметь исполнителя — clippy-линт, тест, валидатор
`generation.toml`, gate в CI. Иначе через три месяца останется только заголовок.

---

## 6. Состояние экосистемы на дату клона

Все числа ниже — из `api.github.com` на 2026-11-15, если не указано иное.

| Метрика | Значение |
|---|---|
| Stars | 281 139 |
| Forks | 34 722 |
| Watchers | 1 168 |
| Issues | `has_issues=false`; баг-репорты — в Discussions |
| Discussions | включены |
| Contributors (API, без анонимов) | 52 |
| Релизы | 39, все `prerelease=true`, первый 2026-08-17, последний 2026-11-13 |
| Размер репозитория (API) | 389 740 KB (~380 MB) |
| Клон на диске | ~1.1 GB, `.git` 51 MB (shallow) |
| Манифестов `package.json` (packages/apps/vendor, без node_modules) | 412 |
| Каталогов-областей в `packages/` | 53 (плюс 6 в `apps/`) |
| Коммиты | 27 219 |
| Topics | `ai-agents`, `cordis`, `dsh`, `dsh-plugin` |

**Факт.** Создан 2026-08-13, последний push 2026-11-13: три месяца от создания до текущего
релиза.

**Факт (аномалия данных).** У всех обсуждений, которые я выгрузил, `created_at` =
`2026-08-13` (дата создания репозитория) — история «засеяна» задним числом. Поэтому
хронология по `created_at` невозможна; я сортировал по `updated_at`.

**Факт.** Каталог `docs/` — 14 версий upgrade-guide и 161 гайд; `docs/persistence-catalog.md`
+ `docs/experimental-persistence-catalog.md` содержат 106 записей об изменении формата
сохранения.

### 6.1 Сторонние проекты (звёзды, не использование)

| Проект | Stars | Что это |
|---|---|---|
| `awesome-dsh-plugin` | 24 686 | список плагинов |
| `dsh-market` | 12 428 | сторонний маркетплейс |
| `anywhere-labs/dsh-desktop` | 36 025 | сторонний десктоп-клиент |

Звёзды — метрика внимания, не установок; числа приведены как факт API, без интерпретации
размера экосистемы.

**Факт (ограничение метода).** Поиск `topic:dsh-plugin` даёт 31 259 репозиториев, но верхние
по звёздам результаты к DSH не относятся — topic «загрязнён». Использовать эту цифру как
размер экосистемы нельзя; я её не использую.

### 6.2 Темы обсуждений

| # | Заголовок (сокр.) | Дата | О чём |
|---|---|---|---|
| 587 | `[security]` сторонние плагины получают запись конфига на boot, `dsh plugin add` без подписи | 2026-11-06 | supply chain |
| 454 | сторонний defensive security audit: две оси доверия | 2026-10-20 | доверие к коду плагинов |
| 441 | `cordis.yml` перезаписывается неатомарно на каждом boot | 2026-11-02 | атомарность состояния |
| 250 | модель в sandbox сама одобряет себе `danger-full-access` через web-approval | 2026-08-13 | approval |
| 159 | обход `workspace-write` через pathname race | 2026-08-13 | песочница |
| 149 | `workspace-write` позволяет удалить весь workspace без подтверждения | 2026-08-13 | песочница |
| 130 | не обходить ограничение non-loopback у `dsh web` до готовности auth | 2026-08-13 | auth |
| 131 | неограниченное размножение субагентов (56) валит web-сервер | 2026-08-13 | устойчивость |
| 260 | ошибка spill I/O убивает весь процесс Harness | 2026-08-13 | fault containment |
| 333 | дубли `seq` в логе сессии после прерывания → `resume` не работает | 2026-08-13 | durability |
| 223 | цикл reverse peer deps, строгий резолвер не ставит пакет | 2026-08-13 | упаковка |
| 204 | после глобальной установки loader не резолвит ~88 плагинов | 2026-08-13 | дистрибуция |
| 55 | после `pnpm add -g` не находится `cordis-plugin-timer` | 2026-08-13 | дистрибуция |
| 62 | «проект ощущается захламлённым», skill не грузится по требованию, sandbox непонятен, кэш плохой | 2026-08-13 | сложность/перф |

**Вывод.** Распределение тем показательно: половина — про **границы и атрибуцию** (кто
виноват, что именно упало), а не про фичи. Это ровно то, что FastForm унаследует, если
построит плагинную архитектуру без наблюдаемости.

**Вывод (важный).** #260 и #131 — про то, что один сбой (spill I/O, субагент) валит **весь**
процесс. Для FastForm с iOS-песочницей это неприемлемо: падение хоста = потеря несохранённого
холста. Изоляция плагина нужна не только от злоумышленника, но и от собственной ошибки.

---

## 7. Отказы, которые DSH пережил или признаёт

| Отказ | Что говорит DSH | Класс | Куда в FastForm (`analysis/11`) |
|---|---|---|---|
| Developer preview с ломающими изменениями | `SAFETY.md:7`; `AGENTS.md:5` «Public APIs are pre-stable; update every consumer» | API churn | FM-01 (`:45`) |
| Отсутствие аудита безопасности | `SAFETY.md:7` | незрелость | FM-11 (`:181`), FM-24 (`:338`) |
| «Sandbox не гарантирует изоляцию» | `SAFETY.md:13`; `sandbox/README.md:166-170` | capability gap | FM-02 (`:58`), FM-10 (`:166`) |
| Плагины в процессе хоста | `plugin-manager/README.md:31` | нет границы доверия | FM-10 (`:166`), FM-11 (`:181`) |
| `!!js` в конфиге | `cordis-primer.md:39` | конфиг = код | FM-13 (`:205`) |
| Дрейф API и дока ≠ код | PM-0001/0002; `docs/api-gateway.md` (генерация typert) | контракт | FM-33 (`:439`) |
| Размер монорепо | 412 манифестов, 53 области, ~1.1 GB клон | сложность | FM-03 (`:71`), FM-26 (`:360`) |
| Сложность профиля | `app-boot/README.md:205-210`: перенос пакета требует сначала удаления; пользовательский патч заменяет весь совпавший конфиг | композиция | FM-03 (`:71`), FM-13 (`:205`) |
| Hot reload с потерей состояния | `app-boot/README.md:100` | HMR | FM-05 (`:98`) |
| Установка ломается на зависимостях | #223, #204, #55 | dependency hell | FM-04 (`:86`) |
| Ошибка одного компонента убивает процесс | #260, #131 | fault containment | FM-17 (`:254`) |
| Запись состояния не durability-safe | `atomic-write/src/index.ts:7-9` | частичная активация | FM-08 (`:140`) |
| Откат как ручная операция | §3.2 | откат | FM-09 (`:153`), FM-34 (`:451`) |
| Нет safe mode | не нашёл | восстановление | FM-34 (`:451`) |
| Нет модели прав плагина | §2.2 | привилегии | FM-23 (`:327`), FM-10 (`:166`) |

**Факт.** Ни FM-12 (оверинжиниринг воспроизводимости), ни FM-28 (side-channel exfiltration)
я не могу привязать к DSH: у него нет ни поколений, ни попытки изолировать каналы. Это не
«DSH плохо» — это «DSH не ставил такой задачи».

**Вывод.** Таблица показывает асимметрию: DSH силён там, где FastForm рискует больше всего
(композиция, API, наблюдаемость), и пуст там, где FastForm обязан быть сильным
(доверие, откат, safe mode). Значит копировать надо не «как у DSH», а «то, чего у DSH нет».

---

## 8. Что взять и что избежать: 13 пунктов и три коротких правила

Формат: пункт → обоснование → целевой файл FastForm.

### Взять

1. **Шов песочницы с явным `full|partial` и fail-closed.** `SANDBOX_UNAVAILABLE` вместо
   «попробуем без песочницы» (`packages/sandbox/sandbox/README.md`).
   → `design/41`, `research/06`.
2. **Лестница эскалации, проверяемая при исполнении, а не в схеме.** Инструмент не может
   «объявить себя» с более широкими правами (`sandbox/src/escalation.ts:65-77`).
   → `research/06` (capability-модель).
3. **Approval как отдельный шов с закрытым множеством исходов и аудит-парой событий.**
   `allowed-once|rejected|cancelled|unavailable`, `approval/asked`+`approval/decided`
   (`docs/subsystems/approval.md`). → `research/06`, `design/41`.
4. **`saveExact` + lockfile как дефолт установки.** Точная фиксация версии при установке по
   имени/диапазону (`plugin-manager/src/index.ts:874,1047`). → `research/04`. Отдельно:
   «карантин свежести» (`minimumReleaseAge`) DSH оставляет внешней настройке pnpm —
   в репозитории только `minimumReleaseAgeExclude` (`pnpm-workspace.yaml:57`); для FastForm
   это должно быть **своим** полем `generation.toml`, а не наследуемым окружением.
5. **Deny-by-default для install-скриптов (`allowBuilds` + `pendingBuilds`).** Узкий,
   объяснимый гейт ровно для кода, исполняемого до загрузки пакета
   (`packages/boot/plugin-manager/README.md:72`). Брать идею **и** её отрицательный пример:
   DSH разрешает выдать это одобрение из инструмента (`approvedBuilds`) и не проверяет факт
   согласия пользователя — в FastForm одобрение обязано быть артефактом, а не аргументом
   вызова. → `research/06`.
6. **`acceptRisk` как явное, записываемое решение пользователя о несовместимости**
   (`compatibility.json`, `app-boot/README.md:56`). → `design/41`, `research/04`.
7. **`sanitizeProfile`-идея: восстановление из шаблона как последняя линия.**
   Переименование битого конфига в `.bak-<timestamp>` + возврат списка бандлов
   (`app-boot/README.md:73`). → `design/41` (safe mode).
8. **«Released data obligations»: формат данных объявляется обязательством раньше API.**
   (`docs/session-format-status.md`). → `research/04`, `research/05`.
9. **Атомарная замена файла + `wx`-лок + отказ следовать симлинку**
   (`packages/util/atomic-write/src/index.ts:1-9`). → `research/04` (реализация store).
10. **Defensive patterns как проверяемые правила, а не пожелания** (`package-surface.md`:
    скрипты `verify-package-dependencies.ts`, `verify-no-top-level-await.ts`).
    → `research/06`, `analysis/11`.
11. **Postmortem-жанр с обязательным Executive summary и критерием systemic**
    (`docs/postmortem/README.md`) — и требование к каждому разбору указывать guardrail.
    → `analysis/11`.

### Избежать

12. **`!!js`/исполняемые выражения в конфиге.** Два поля с разной семантикой интерполяции
    дали PM-0002; бандлы поставляют исполняемый код в патчах
    (`docs/cordis-primer.md:39`, `packages/experimental/liveshare/cordis.patch.yml:7-10`).
    В FastForm `generation.toml` — только данные. → `research/04`, `analysis/11` (FM-13).
13. **Имена, обещающие больше, чем даёт механизм:** «guard» для гигиены цикла
    (`packages/guard/README.md`), «sandbox», который сам себя называет «policy fence, not a
    kernel boundary» (`packages/fs/fs-sandbox/README.md:125`). Ложные ожидания возвращаются
    баг-репортами (#149, #159). → `research/06`.

Дополнительно (короткие, без развёртывания): не строить единый процесс без fault containment
(#260, #131) — `design/41`; не считать loopback аутентификацией
(`packages/client/connection/README.md:49`, #250) — `research/06`; не оставлять откат ручной
операцией — `design/41` §4.

---

## 9. Что DSH доказывает и что не доказывает про «100% плагинов»

### 9.1 Доказывает (переносится на FastForm)

| Утверждение | Доказательство в DSH | Переносимость |
|---|---|---|
| Композиция из ~400 пакетов возможна, если есть строгий контракт точки входа | `package-surface.md` (ровно четыре поля или класс-сервис), 412 манифестов | высокая: контракт формулируется как данные, не как экспорт |
| Слоистые патчи (бандл → профиль → дом → CLI) масштабируются на десятки бандлов | `docs/architecture.md`; `app-boot/README.md` | высокая: FastForm нужен тот же layering для платформенных различий |
| Плагин можно выгружать/перезагружать в рантайме, но с честным `restart-required` | `plugin-manager/README.md` (HMR vs `restart-required`) | средняя: в Rust/WASM перезагрузка дороже, честный флаг важнее |
| Провал необязательного компонента можно пережить, если у него есть флаг обязательности | `app-boot/README.md:45,52` | высокая: это и есть основа safe mode |
| Экосистема возникает быстро, если публикация бесплатна и есть topic-конвенция | 3 сторонних проекта с десятками тысяч звёзд, `CONTRIBUTING.md` | низкая для iOS: там публикация не бесплатна |
| Плагинная архитектура переживает 39 prerelease-релизов за 3 месяца | API + `AGENTS.md:5` | средняя: ценой постоянных ломающих изменений |

### 9.2 Не доказывает

| Утверждение, которое нельзя переносить | Почему DSH его не проверяет | Что это значит для FastForm |
|---|---|---|
| «Плагины можно безопасно пускать сторонних» | плагин = код в хосте, подписей и карантина нет (`plugin-manager/README.md:31`) | нужен манифест capability + подпись + карантин (`research/06`) |
| «Песочница защищает документы» | ограничены только файловые эффекты подпроцессов (`sandbox/README.md:166-170`) | в iOS документы доступны процессу целиком → нужна модель прав на уровне API, а не ФС |
| «Откат плагина — решённая задача» | поколений и атомарной активации нет (§3.4) | `design/41` §4 строит это с нуля |
| «Safe mode достижим малыми силами» | его нет; есть частные механизмы (§3.2) | это отдельная подсистема, её нельзя «добавить потом» |
| «Модель прав плагина можно вывести из манифеста» | манифест не содержит прав (§2.2) | права — часть контракта с первого дня |
| «Node-модель изоляции (vm) — граница безопасности» | сам README говорит обратное: `packages/extensions/README.md` — «not a security boundary… treat a dynamic package like bash access»; `cordis-host-runner/src/sandbox.ts:1-9` — «is not containment» | в Rust нельзя повторять ошибку «vm = песочница» |

**Вывод.** Разница принципиальная: DSH — **Node-приложение с доверенными плагинами**, где
изоляция нужна от *модели*, а не от *кода*. FastForm — **iOS-приложение с недоверенными
плагинами**, где изоляция нужна от кода, а ОС уже даёт внешний периметр. Свойства, которые
переносятся: композиция, слои, флаги обязательности, наблюдаемость границ. Свойства, которые
не переносятся: всё, что касается доверия, отката и safe mode.

**Вывод (риск).** Если FastForm скопирует форму («всё есть плагин, включая ядро») без
содержания (контракт-данные, capability, поколения), получится DSH без его преимуществ и с
его недостатками: 400 пакетов, конфиг-код, ручной откат. Это и есть главный аргумент
`design/41`.

---

## Приложение A. Что не нашёл (и где искал)

| Искал | Где | Результат |
|---|---|---|
| Подпись плагинов/пакетов, доверенные ключи | `packages/boot/plugin-manager/src`, `packages/boot/plugin-market/src`, `packages/bundle/` | не нашёл |
| Allowlist источников установки | там же + `docs/cli-help.md` | не нашёл; git-URL произвольный |
| Карантин после установки | `packages/boot/plugin-manager/README.md` | не нашёл |
| Модель прав в манифесте плагина | `docs/defensive-patterns/package-surface.md`, `packages/bundle/` | не нашёл; манифест описывает точку входа и `dsh.bundle.patch`, не права |
| Поколения/атомарная активация/rollback/safe mode | `packages/boot/*`, `docs/cli-help.md`, `docs/architecture.md` | не нашёл |
| `SECURITY.md`, политика раскрытия уязвимостей | корень репозитория, `SAFETY.md`, `CONTRIBUTING.md` | не нашёл |
| Ограничение сети в песочнице | `packages/sandbox/sandbox-local/src/profiles.ts:17` | не нашёл; `--unshare-net` отсутствует, Seatbelt `(allow default)` |
| seccomp / container / VM | `packages/sandbox/**` | не нашёл |
| Данные об установках плагинов (не звёзды) | api.github.com | не нашёл; API таких чисел не даёт |
| Хронология обсуждений по `created_at` | api.github.com discussions | недостоверна: все `created_at` = 2026-08-13 |

## Приложение B. Ограничения метода

1. `WebSearch` не использовался; все внешние факты — `curl` к `api.github.com` от 2026-11-15.
   API отдал rate limit на последних запросах, поэтому часть чисел (39 релизов, 52
   контрибьютора) — из одного успешного прохода и не перепроверена вторым.
2. Клон shallow: история (`git log`, `git tag`) недоступна, поэтому утверждения об эволюции
   кода (например, «раньше `cordis.yml` писался неатомарно», #441) я не могу подтвердить или
   опровергнуть по истории — только по текущему состоянию файлов.
3. Обсуждения — это заявления пользователей, а не подтверждённые баги. Я отделял их явно;
   там, где текущий код противоречит заявлению, это указано (#441 против
   `config-editor/src/index.ts:140`).
4. `docs/defensive-patterns/client-components.md` и `conversation-and-session.md` прочитаны не
   полностью — они вне темы плагинной архитектуры.
