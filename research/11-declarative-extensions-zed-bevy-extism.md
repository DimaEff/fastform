# 11. Декларативные расширения: Zed, Bevy, Extism

> Дата проверки всех источников: **2026-11-15**. Метод: `curl` по raw.githubusercontent.com,
> api.github.com, docs.rs; `WebFetch` по зед- и экстизм-докам. WebSearch не использовался
> (в этой сессии он возвращает выдуманные ответы). Каждое утверждение помечено:
> **[Ф]** — факт с первоисточником, **[В]** — вывод, **[?]** — не проверено, **[П]** — по памяти.
> Ссылки вида `[Z3]`, `[B2]`, `[E5]` раскрываются в таблице источников в конце файла.
>
> Задача этого документа — не обзор, а **извлечение механизмов**. Три системы выбраны потому,
> что каждая решает ровно одну из проблем FastForm и решает её иначе, чем мы:
>
> | Система | Что у неё украсть | Чего у неё нет |
> |---|---|---|
> | **Zed** | разделение «декларативное / WASM» и версионирование API по WIT-мирам | UI-расширений, изоляции сети |
> | **Bevy** | пресеты как упорядоченные группы плагинов с `disable/set/add_before` | изоляции, версий, выгрузки |
> | **Extism** | манифест прав, исполняемый хостом, и офсетный ABI с реальными лимитами | типов, токенов, store |
>
> Связанные документы: `research/01` §3.10 (Bevy), `research/02` §4.2 (офсетный ABI) и §9.3 (Zed),
> `research/06` §2.5 (`CapToken`), `design/41` §2 (манифест), §8.2 (`CapToken`), §9.1 (`api_level`),
> §10 (MVP). Ниже эти места не пересказываются, а дополняются проверенным кодом и точными API.

---

## 1. Zed

Zed — самый близкий к FastForm по постановке случай: редактор с расширениями, написанными
сообществом, где «большинству расширений не нужен Rust» [Ф, Z1]. Это буквально тот же вопрос,
что стоит перед FastForm: сколько можно отдать декларации и где начинается код.

### 1.1. Что расширение может и что не может

Официальная формулировка: расширение — это **Git-репозиторий с манифестом `extension.toml`**,
которое «can provide languages, themes, debuggers, snippets, and MCP servers» [Ф, Z1]. Zed сам
раскладывает расширение по категориям на странице Extensions на основании того, что оно
предоставляет [Ф, Z1].

Фактический перечень точек расширения берётся не из прозы, а из структуры манифеста
`ExtensionManifest` [Ф, Z5]:

| Поле манифеста | Что даёт | Код нужен? |
|---|---|---|
| `themes: Vec<RelPathBuf>` | цветовые темы (JSON) | нет |
| `icon_themes: Vec<RelPathBuf>` | иконочные темы (JSON) | нет |
| `languages: Vec<RelPathBuf>` | описание языка (`config.toml` в подкаталоге) | нет |
| `grammars: BTreeMap<name, GrammarManifestEntry>` | tree-sitter-грамматика из git-репозитория | нет (собирается хостом) |
| `snippets: Option<ExtensionSnippets>` | сниппеты (JSON или список JSON) | нет |
| `language_servers: BTreeMap<name, …>` | LSP: команда запуска | **да** |
| `debug_adapters`, `debug_locators` | DAP: команда запуска + JSON-схема конфигурации | **да** |
| `context_servers` | MCP-сервер: команда запуска | **да** |
| `language_model_providers` | провайдер LLM (имя + SVG-иконка) | **да** [?] |
| `slash_commands` | слэш-команды | **да**, но **deprecated** |
| `capabilities` | права на exec / download / npm | — |

Дословно про необходимость Rust: «most extensions will work properly without any Rust code
present», и «only language server, context server and debugger extensions require … the presence
of custom Rust in order to function properly» [Ф, Z1]. То есть Zed провёл границу не по
«сложности», а по **направлению вызова**: декларация описывает данные, которые читает хост;
WASM нужен там, где расширение должно *решить*, что запускать, — выбрать бинарник под платформу,
скачать его, собрать аргументы.

**Чего в манифесте нет.** Нет полей `commands`, `keybindings`, `menus`, `panels`, `views`,
`webviews`. Это не «пока не описано в доках», это отсутствует в структуре, которую парсит хост
[Ф, Z5]. Расширение не может добавить ни команду, ни панель, ни пункт меню — только данные
трёх видов (тема, сниппет, грамматика) и «запускалку» внешнего процесса.

### 1.2. Манифест `extension.toml`: поля и версия

Минимальный манифест из README [Ф, Z6]:

```toml
id = "my-extension"
name = "My Extension"
description = "..."
version = "0.0.1"
schema_version = 1
authors = ["Your Name <you@example.com>"]
repository = "https://github.com/your/extension-repository"
```

`schema_version` — версия **формата манифеста**, не версия API расширения. В коде это
`SchemaVersion(pub i32)`, и загрузчик умеет читать «старый» `extension.json` (v0) и
конвертировать его в актуальную структуру [Ф, Z5]. То есть Zed держит два независимых
номерка: формат манифеста и версия кода (о ней — §1.4).

Важная деталь для FastForm: у `ExtensionManifest` **нет** `#[serde(deny_unknown_fields)]`
[Ф, Z5]. Неизвестное поле молча игнорируется. Это обратная сторона forward compatibility:
новый Zed прочитает старый манифест, но опечатка в имени поля не будет замечена. В `design/41 §2`
принято противоположное правило («неизвестное поле — ошибка загрузки»), и это осознанный
размен: у FastForm манифест — часть подписанного артефакта, а не редактируемый пользователем
файл.

Примеры вложенных записей [Ф, Z5, Z7, Z8]:

```toml
# грамматика: репозиторий + точный rev
[grammars.gleam]
repository = "https://github.com/gleam-lang/tree-sitter-gleam"
rev = "58b7cac8fc14c92b0677c542610d8738c373fa81"   # alias: commit

# язык: отдельный config.toml в подкаталоге
[languages.my-language]        # в манифесте — только путь, поля ниже — в config.toml языка
# name = "My Language"
# grammar = "my-language"
# path_suffixes = ["myl"]
# line_comments = ["# "]

# LSP
[language_servers.my-language-server]
name = "My Language LSP"
languages = ["My Language"]
opt_in_languages = ["My Language"]      # не стартовать без явного включения

[language-servers.my-language-server.language_ids]
"JavaScript" = "javascript"
"TSX" = "typescriptreact"

# DAP: схема конфигурации обязательна, путь по умолчанию —
# debug_adapter_schemas/$DEBUG_ADAPTER_NAME_ID.json
[debug_adapters.my-debug-adapter]
schema_path = "relative/path/to/schema.json"

# MCP
[context_servers.my-context-server]
```

Обратите внимание на `opt_in_languages` — механизм «не запускать по умолчанию» для языков,
где сервер может конфликтовать с другим. Аналог `optional_dependencies` в `design/41 §2`, но
для *поведения по умолчанию*, а не для зависимостей. Для FastForm это пригодится для плагинов
импорта: «умею PDF, но не открываю PDF-файл без явного действия».

### 1.3. Декларативные артефакты: темы и сниппеты

**Темы.** JSON-файлы в каталоге `themes/`, схема — `https://zed.dev/schema/themes/v0.2.0.json`
(доступна, 35 233 байта, проверено 2026-11-15) [Ф, Z9]. Структура: объект Theme Family
(`name`, `author`, `themes[]`), внутри темы — `name`, `appearance` (`light|dark`), `style`
(`background`, `foreground`, `accent`, `border.*`, `text.*`, `element.background`,
`editor.background`, `editor.gutter`, `editor.line_number`), `syntax` и ANSI-цвета терминала
[Ф, Z9]. Никакого Rust: тема — это данные, которые хост читает и применяет.

Заметьте: **схема темы версионирована отдельно** (`v0.2.0`), хотя `schema_version` манифеста — `1`.
Это второй, более частый счётчик. У FastForm та же потребность возникнет для панелей:
`design/41 §6.6` уже фиксирует `"schema": "fastform.panel/1"` — строку версии внутри самого
JSON. Правильно: версия схемы данных не должна совпадать с версией манифеста и `api_level`.

**Сниппеты.** Ключ `snippets` — путь или список путей, относительных `extension.toml`;
файлы JSON, сопоставляются языку по имени файла в нижнем регистре, `snippets.json` — для всех
буферов [Ф, Z10]:

```toml
snippets = ["./snippets/rust.json", "./snippets/typescript.json"]
```

**Грамматики.** Это единственный «декларативный» артефакт, который на самом деле компилируется:
Zed собирает tree-sitter-грамматику в WASM и для этого требует wasi-sdk (может скачать сам или
взять из `WASI_SDK_PATH`) [Ф, Z1]. То есть «декларативность» здесь означает «пользователь не
пишет код», а не «хост ничего не собирает». Стоимость сборки ложится на установку, а не на
автора. Для FastForm это плохой пример: у нас нет tree-sitter и нет нужды компилировать
чужие исходники при установке — наш декларативный слой должен быть **данными без сборки**
(см. §5, пункт 1).

### 1.4. WASM: цель, версия API и что реально происходит на границе

**Цель компиляции — `wasm32-wasip2`**, не `wasip1`: «Zed uses the `wasm32-wasip2` Rust target
to compile extensions» [Ф, Z1]. Крейт — `zed_extension_api`, `crate-type = ["cdylib"]`,
регистрация через `zed::register_extension!(MyExtension)` [Ф, Z6].

**Как передаётся версия API.** В манифесте поля версии API нет. Вместо этого в сам WASM
зашивается custom section `zed:api-version` размером ровно 6 байт — три `u16` big-endian
(мажор, минор, патч) [Ф, Z11]:

```rust
// crates/extension_host/src/wasm_host.rs, функция parse_wasm_extension_version
if let wasmparser::Payload::CustomSection(s) = part? && s.name() == "zed:api-version" {
    version = parse_wasm_extension_version_custom_section(s.data());
}
// data.len() == 6  =>  Version::new(u16::from_be_bytes([d[0],d[1]]), ...)
version.with_context(|| format!("extension {extension_id} has no zed:api-version section"))
```

Секция читается **до** инстанцирования и выбирает WIT-мир: в репозитории лежат каталоги
`wit/since_v0.0.1 … since_v0.8.0` (10 версий), и хост имплементирует каждый мир отдельно
(`crates/extension_host/src/wasm_host/wit/since_v0_8_0.rs` и т. д.) [Ф, Z12]. Это важнее, чем
кажется: версия API — свойство **бинарника**, а не строки в манифесте, поэтому её нельзя
«поправить» в манифесте, не пересобрав код. FastForm хранит `api_level` в `plugin.toml`
(`design/41 §2`, §9.1) — там это тоже проверяется хостом, но связь «заявленная версия ↔
реально слинкованный интерфейс» держится на честности автора. Zed решил это физически.

**Совместимость по версиям.** README даёт таблицу «Zed ↔ `zed_extension_api`» [Ф, Z6]:

| Zed | `zed_extension_api` |
|---|---|
| `0.192.x` | `0.0.1` – `0.6.0` |
| `0.186.x` | `0.0.1` – `0.5.0` |
| `0.184.x` | `0.0.1` – `0.4.0` |
| `0.178.x` | `0.0.1` – `0.3.0` |
| `0.162.x` | `0.0.1` – `0.2.0` |
| `0.149.x` | `0.0.1` – `0.1.0` |

Правило простое: «Extensions created using newer versions of the Zed extension API won't be
compatible with older versions of Zed» [Ф, Z6]. То есть поддержка **только вперёд**, без
матрицы N-1 — ровно как `design/41 §9.2` («Хост принимает только `api_level == host_api`»).
Таблица, впрочем, отстаёт: в репозитории `Cargo.toml` уже `version = "0.8.0"` и стоит
`publish = false` с комментарием «Change back to `true` when we're ready to publish v0.8.0»,
а на docs.rs опубликована `0.7.0` [Ф, Z13]. Это иллюстрация цены ручной таблицы совместимости:
её надо обновлять в каждом релизе, и она врёт, если забыть.

**Что даёт граница.** Хост — wasmtime с component model, `epoch_interruption(true)`
[Ф, Z11]:

```rust
config.wasm_component_model(true);
config.enable_incremental_compilation(cache_store())?;   // кэш 32 МБ, ~512 КБ на расширение
config.epoch_interruption(true);
// отдельная задача каждые 100 мс: engine.increment_epoch()
store.set_epoch_deadline(1);
store.epoch_deadline_async_yield_and_update(1);          // на дедлайне — yield, не trap
```

Обратите внимание на `epoch_deadline_async_yield_and_update`: это **не** жёсткий таймаут.
Расширение, которое не блокирует поток, может жить сколько угодно, периодически отдавая
управление; жёсткого wall-clock лимита на вызов нет. Комментарий в коде объясняет выбор:
«Async support introduces the issue that extension execution happens during `Future::poll`,
which could block an async thread» [Ф, Z11]. Для FastForm это прямой контрпример: в
`design/41 §2` есть `wall_ms_per_op` и `frame_budget_us`, и их надо реализовывать именно
trap'ом по epoch (как в Extism, §3.2), а не yield'ом.

**Что граница не даёт.** WASI-контекст собирается вручную [Ф, Z11]:

```rust
let mut ctx = WasiCtxBuilder::new();
ctx.inherit_stdio()
   .env("PWD", &path)
   .env("RUST_BACKTRACE", "full");
ctx.preopened_dir(&path, ".", FsPerms::ReadWrite)?;
ctx.preopened_dir(&path, &path, FsPerms::ReadWrite)?;
```

Следствия, проверяемые по коду:

- файловая система — **только** рабочий каталог расширения (`work/<id>/`), ReadWrite;
- сеть не наследуется: `inherit_network()` не вызывается, сокетов у гостя нет;
- переменные окружения хоста не видны; docs прямо предупреждают, что `std::env::var`
  «will also not yield the expected results», и что платформа определяется через
  `current_platform` и `Worktree` [Ф, Z1];
- `stdin/stdout/stderr` наследуются — расширение пишет в терминал Zed;
- лимита памяти в трёх файлах хоста (`extension_host.rs`, `wasm_host.rs`,
  `wit/since_v0_8_0.rs`) **не найдено**: нет `StoreLimits`, `limiter`, `memory_limit`
  [Ф, Z11 — проверка grep по коммитам 654efae4, 0ad2e6b9; ? — не исключено, что лимит
  ставится в другом месте].

**Что торчит наружу.** Список host-функций, доступных расширению (docs.rs 0.7.0) [Ф, Z14]:
`current_platform`, `download_file`, `github_release_by_tag_name`, `latest_github_release`,
`make_file_executable`, `node_binary_path`, `npm_install_package`,
`npm_package_installed_version`, `npm_package_latest_version`, `resolve_tcp_template`,
`set_language_server_installation_status`, `KeyValueStore`, `Worktree`, `process`, `http_client`,
`lsp`, `settings`. То есть у расширения есть **сеть** (`http_client`), **запуск процессов**
(`process`) и **установка npm-пакетов** — но каждое, кроме HTTP, проходит через проверку
возможностей (§1.5).

### 1.5. Модель возможностей: два ключа, три права

Zed — редкий пример, где права объявлены **и** в манифесте, **и** в пользовательском
настроении, и проверяются в момент вызова host-функции. Перечисление (код) [Ф, Z15]:

```rust
pub enum ExtensionCapability {
    #[serde(rename = "process:exec")] ProcessExec(ProcessExecCapability),
    DownloadFile(DownloadFileCapability),
    #[serde(rename = "npm:install")] NpmInstallPackage(NpmInstallPackageCapability),
}
```

Синтаксис в `extension.toml` [Ф, Z16]:

```toml
capabilities = [
  { kind = "process:exec", command = "gem", args = ["**"] },
  { kind = "download_file", host = "github.com", path = ["zed-industries", "zed", "**"] },
  { kind = "npm:install", package = "typescript" },
]
```

Правила сопоставления — не «глоб на строку», а по сегментам [Ф, Z17, Z18]:

- `process:exec`: `command` — точное имя или `"*"`; в `args` `"*"` — ровно один любой аргумент,
  `"**"` — «и все остальные» (только последним); лишние аргументы → отказ. Тесты в коде
  фиксируют: `git` + `["*"]` не разрешает `git status -s`, а `cargo` + `["test","**"]`
  разрешает `cargo test --all --no-fail-fast`, но не `cargo build`.
- `download_file`: `host` — точное имя или `"*"`, `path` — сегменты, `"*"`/`"**"` как выше.

Второй ключ — пользовательский [Ф, Z16]: настройка `granted_extension_capabilities`, например
`{"granted_extension_capabilities": []}` запрещает всё; «Restricting or removing a capability
will cause an error to be returned» при вызове API «without sufficient capabilities». Проверка
в коде — `CapabilityGranter::grant_exec`, который сначала требует, чтобы право было **в
манифесте**, потом — чтобы оно было **выдано пользователем** [Ф, Z19]:

```rust
self.manifest.allow_exec(desired_command, desired_args)?;
let is_allowed = self.granted_capabilities.iter().any(|c| match c { … });
if !is_allowed { bail!("capability for process:exec … is not granted by the extension host") }
```

**Дыра, которую важно не унаследовать.** HTTP-клиент проверки не имеет. В
`impl http_client::Host for WasmState` вызов идёт прямо в `self.host.http_client.send(request)`
без `grant_*` [Ф, Z20]:

```rust
impl http_client::Host for WasmState {
    async fn fetch(&mut self, request: http_client::HttpRequest)
        -> wasmtime::Result<Result<http_client::HttpResponse, String>> {
        let mut response = self.host.http_client.send(request).await?;   // никакой проверки
        …
    }
}
```

То есть расширение Zed по умолчанию может сделать GET/POST на любой хост, хотя не может
запустить процесс без явного гранта. Это ровно тот класс асимметрии, который
`research/06` §3 называет «сеть — одна capability, но каналов много»: разрешение на файл
выдано, а на сеть — забыто, потому что «это же просто HTTP-клиент». В `design/41 §8.1` у
FastForm `network = []` и egress-прокси; этот пример — аргумент за то, чтобы **каждый**
host-интерфейс проходил через `CapToken`, а не только те, что кажутся опасными.

Ещё одно отличие: у Zed нет ни токенов, ни `generation`, ни сужения. Грант — это запись в
`Vec<ExtensionCapability>` на всё время жизни хоста; отзыв — только через настройку и,
по-видимому, перезапуск хоста [?]. `CapToken` из `design/41 §8.2` с `slot + generation`
даёт отзыв без перезапуска, и это то, чего у Zed нет.

### 1.6. Предел: кастомизация UI

Короткий ответ: **не поддерживается и не запланирована**. Доказательства:

1. В структуре манифеста нет ни одного поля про UI, кроме `themes`/`icon_themes` [Ф, Z5].
2. Единственный релевантный issue — `zed-industries/zed#21208` «Webview via Extensions»:
   создан **2024-11-26**, на 2026-11-13 имеет 39 комментариев, статус **open**, метка
   `area:extensions/infrastructure` [Ф, Z21].
3. На официальном roadmap он находится в разделе «Build Zed with Us → Triage» с пометкой
   «Open; not yet planned, in progress, or shipped» [Ф, Z22].

То есть за два года запрос на webview не перешёл даже в «Planned». Для FastForm это
сильный аргумент в пользу решения из `design/41 §6.6`: панель — **декларативный JSON**, а не
iframe и не произвольный UI-код. Zed с миллионами пользователей живёт без UI-расширений и не
торопится; FastForm тем более не должен начинать с webview.

Побочный вывод: если FastForm когда-нибудь добавит «скриптовый UI», это будет отдельный тир
(в `design/41 §6.6` — `sandboxed-iframe` для T1/T3, вне MVP), и цена — не только песочница,
но и целый слой событий/лейаута, которого у нас нет.

### 1.7. Установка, публикация и доверие к цепочке

- Расширение — Git-репозиторий; устанавливается из Extension Gallery; каталоги —
  `~/Library/Application Support/Zed/extensions` (macOS), `$XDG_DATA_HOME/zed/extensions`
  (Linux), `%LOCALAPPDATA%\Zed\extensions` (Windows), внутри — `installed/` (исходники
  расширения) и `work/` (то, что расширение создало, «such as downloaded language servers»)
  [Ф, Z23].
- Публикация проходит **ручное ревью**. Правила [Ф, Z24]: «Do not bundle a language server
  with the extension» (то же для DAP и MCP — скачивать или находить в окружении); theme-only
  расширение «Only provide themes and nothing else»; ID обязан намекать на роль
  (`-lsp`, `-debugger`, `-theme`, `-mcp-server`); «Do not read or modify anything outside the
  environment Zed designates for your extension»; «Do not misuse the extension API to work
  around its current limitations». Нарушения ведут к задержке или отказу.
- Часть типов расширений **уже закрыта**: «Agent server and slash command extensions have been
  deprecated and submissions will no longer be accepted»; MCP-расширения «slated for
  deprecation in favor of the MCP registry» [Ф, Z24, Z8].

**Урок про цепочку доверия.** WASM-песочница защищает хост от кода расширения, но не от
того, что расширение попросит хост запустить. Языковой сервер, DAP и MCP-сервер — это
**нативные процессы**, которые расширение скачивает (с GitHub Releases или npm) и запускает
[Ф, Z7, Z8]. Право `process:exec` и `download_file` стоят на этом пути, но если пользователь
выдал `command = "*"`, песочница перестаёт что-либо значить. Для FastForm это ровно тот
довод, по которому в `research/06` §3 и `design/41 §8.4` нативный сторонний тир запрещён:
одно разрешение на запуск процесса обнуляет всю модель.

---

## 2. Bevy

Bevy интересен не ECS (его FastForm не копирует), а **механикой сборки приложения из
упорядоченных групп плагинов**. Это ответ на вопрос «как собрать пресеты минимальный/полный/
для чтения, не изобретая реестр».

### 2.1. Трейт `Plugin`

Точная сигнатура на 0.20.1 [Ф, B1]:

```rust
pub trait Plugin: Downcast + Any + Send + Sync {
    // Required
    fn build(&self, app: &mut App);

    // Provided
    fn ready(&self, _app: &App) -> bool { … }      // "Has the plugin finished its setup?"
    fn finish(&self, _app: &mut App) { … }          // после того, как все плагины ready
    fn cleanup(&self, _app: &mut App) { … }         // после build/finish, до первого запуска schedule
    fn name(&self) -> &str { … }                    // по умолчанию — имя типа
    fn is_unique(&self) -> bool { … }               // по умолчанию true
}
```

Четыре фазы — редкость: большинство систем знают только `init`. Комментарии в коде задают
порядок «build → (ожидание `ready`) → finish → cleanup → первый кадр» [Ф, B1]. У FastForm
аналог — `design/41 §5.1`: `discover → resolve → validate → materialize → activate → ready`;
фаза `ready` там есть, а `cleanup`/`finish` растворены в `deactivate`/`shutdown`. Полезное
различие: у Bevy `build` **не может вернуть ошибку** — он либо паникует, либо ничего. Это
прямое следствие того, что плагин доверенный (см. §2.4).

Отдельная деталь: `Plugin` реализован и для замыканий `fn(&mut App)`, то есть плагином может
быть голая функция [Ф, B2]. Никакого реестра, никаких имён, никакой сериализации: плагин —
это «сделай что-то с `App`».

Уникальность: «By default, a plugin can only be added once to an `App`»; «Plugins are
considered duplicate if they have the same `name()`»; если нужно несколько экземпляров —
переопределить `is_unique() -> false` [Ф, B1]. То есть идентичность — **объявленная строка**,
а не тип, и это же имя используется для отладки. Для FastForm это подтверждает выбор
`id` (reverse-DNS) как единственного стабильного идентификатора (`design/41 §2`), но у Bevy
имя не версионируется и не проверяется на коллизии между крейтами.

### 2.2. Группы и пресеты: `PluginGroup`, `DefaultPlugins`, `MinimalPlugins`

`PluginGroup` — «a PluginGroup containing core engine features» [Ф, B3]. `add_plugins` умеет
принимать и плагины, и группы, и кортежи: «add_plugins can add any number of plugins (or plugin
groups like DefaultPlugins) by passing in a tuple of them» [Ф, B3].

Фактический состав пресетов на 0.20.1 [Ф, B4, B5]:

| Пресет | Состав |
|---|---|
| `MinimalPlugins` | `TaskPoolPlugin`, `FrameCountPlugin`, `TimePlugin`, `ScheduleRunnerPlugin` (+ `CiTestingPlugin` с фичей `bevy_ci_testing`) |
| `DefaultPlugins` | «all the default plugins»: `PanicHandlerPlugin`, `TaskPoolPlugin`, `TimePlugin`, `TransformPlugin` + десятки feature-gated: `LogPlugin`, `WindowPlugin`, `RenderPlugin`, `AudioPlugin`, `PbrPlugin`, `UiPlugin`, … |

Ключевое: `DefaultPlugins` «obeys Cargo feature flags» — состав пресета задаётся не только
кодом, но и фичами сборки [Ф, B5]. Для FastForm это важный, но **нежелательный** пример:
состав пресета, зависящий от флагов компиляции, невозможно проверить в рантайме и невозможно
откатить. Наши пресеты должны быть данными (§5, пункт 6).

### 2.3. Как пресет переопределяется: точный API

`PluginGroupBuilder` (0.20.1) [Ф, B6]:

```rust
PluginGroupBuilder::start::<DefaultPlugins>()          // новый билдер
  .add(plugin)                                          // в конец; если уже есть — переносит в конец
  .add_group(group)                                     // то же для группы
  .add_before::<Target>(plugin)                         // паникует, если Target нет
  .add_after::<Target>(plugin)
  .set(plugin)                                          // заменяет по типу; ПАНИКУЕТ, если такого нет
  .try_set(plugin)   -> Result<Self, (Self, T)>         // не паникует: возвращает плагин назад
  .disable::<T>()                                       // выключает, СОХРАНЯЯ позицию
  .enable::<T>()                                        // включает обратно
  .contains::<T>() / .enabled::<T>()                    // проверки
  .finish(&mut app)                                     // собирает в объявленном порядке
```

Семантика, которую стоит скопировать дословно:

- `disable` «prevents it from being added to the App with the rest of the PluginGroup», но
  «The disabled Plugin keeps its place in the PluginGroup so it can still be used for ordering
  with add_before or add_after, or it can be re-enabled» [Ф, B6]. То есть выключение не ломает
  порядок — важное свойство для пресета «для чтения», где половина плагинов выключена, но
  позиции сохранены.
- `set` «Panics if the Plugin does not exist»; `try_set` возвращает `(builder, plugin)` вместо
  паники [Ф, B6]. Два режима на выбор: fail-fast для кода приложения и «мягко» для
  пользовательской конфигурации.
- `add`/`add_before`/`add_after` при повторной вставке **переносят** плагин, а
  `try_add*` — отказывают [Ф, B6]. Разница между «перезапиши» и «не смей дублировать»
  выражена в именах методов, а не в флаге.
- `App::add_plugins` «Panics if one of the plugins had already been added to the application»
  [Ф, B7]. Дубликат — это паника, а не тихий no-op.

Документация `App` прямо описывает сценарий: «To customize the plugins in the group (reorder,
disable a plugin, add a new plugin before / after another plugin), call `build()` on the group,
which will convert it to a `PluginGroupBuilder`» [Ф, B7].

Для FastForm это готовый словарь операций над пресетом. В `design/41 §3.1` конфиг сейчас
плоский (`[[plugin]] enabled = true/false`); не хватает трёх вещей, которые у Bevy уже есть:
(1) позиция выключенного плагина сохраняется, (2) `set` заменяет реализацию, а не добавляет
вторую, (3) ошибка «такого плагина в пресете нет» — явная и немедленная.

### 2.4. Изоляции нет — и это осознанно

- Плагин — обычный Rust-код в том же процессе; `build(&self, app: &mut App)` получает
  **изменяемую ссылку на глобальное состояние**. Плагин может удалить чужие ресурсы,
  перезаписать компоненты, зарегистрировать систему с чужим именем.
- Выгрузки нет: в списке методов `App` есть `add_plugins`, `get_added_plugins`,
  `is_plugin_added`, `plugins_state`, но **нет** `remove_plugin`/`unload` [Ф, B7].
- Паника. `PanicHandlerPlugin` «Adds sensible panic handlers to Apps»: на Wasm — `console_error_panic_hook`,
  «Other platforms are currently not setup» [Ф, B8]. То есть на нативе он ничего не ловит.
  Ошибки, возвращаемые системами, с 0.16 идут в `GLOBAL_ERROR_HANDLER`, который «defaults to
  panicking» [Ф, B9]. Паника в плагине — это паника процесса (Rust unwind можно перехватить
  только на границе потока, и Bevy этого не делает для плагинов).
- Порядок систем между плагинами не гарантирован: см. §2.5.

Вывод для FastForm очевиден и уже зафиксирован в `research/01` §3.10 («идеально для builtin»):
модель Bevy годится для **T0**, где доверие по определению, и не годится для сторонних.
Ценность не в изоляции, а в **дисциплине сборки**: явные фазы, явные пресеты, паника на
дубликате, невозможность выгрузить то, что уже влезло в `App`.

### 2.5. Детерминизм: цитата, которая закрывает вопрос

Bevy 0.20 (2026-10-08) в разделе «Schedule Randomization» [Ф, B10]:

> «Before a schedule runs … it first computes the system run order based on their ordering
> constraints … if system A and system B both mutate component C, and there's no ordering
> between A and B, the schedule needs to pick one to run first. So far, the rule has been that
> this is non-deterministic. In practice though, schedules pick the order of these conflicting
> systems "deterministically, but arbitrarily".»

То есть по умолчанию конфликтующие системы **не** упорядочены, и порядок не является
контрактом. Дополнительно [Ф, B11]:

- `ScheduleBuildSettings::ambiguity_detection: LogLevel` — по умолчанию **`Ignore`**, то есть
  конфликты даже не логируются;
- `shuffle_seed: Option<u64>` — только с фичей `debug`, рандомизирует порядок «while still
  satisfying ordering constraints», для property-тестов; docs советуют при этом
  `SingleThreadedExecutor`;
- 0.20 добавил `chain_weak()`, `before_weak()`, `after_weak()` — «looser alternative» к
  строгому `.chain()` [Ф, B10].

Плюс параллельный исполнитель: «Systems that don't conflict are left unordered and may run in
any order, including in parallel» [Ф, B10].

Для FastForm это прямой аргумент за то, что `design/41 §7.4` («детерминизм — проверяемое
требование») нельзя реализовать «как в ECS». У нас другой подход: документ и `ChangeSet`
детерминированы, а плагин получает вход/выход через сериализуемые данные; порядок плагинов —
топологический по зависимостям, при равенстве — по `id` (`design/41 §5.2`, шаг 6). Bevy
показывает, чем это отличается: там детерминизм приносят в жертву параллелизму и гибкости
порядка, и это нормально для игры, но не для документа, который должен выглядеть одинаково
на iPad и в web.

### 2.6. Статус версии: 1.0 нет

Проверено на 2026-11-15 [Ф, B12, B13, B14]:

| Источник | Значение |
|---|---|
| crates.io `bevy` | `max_stable_version = 0.20.1`, опубликован **2026-10-28** |
| GitHub releases | `v0.20.1` (2026-10-28), `v0.20.0` (2026-10-08), `v0.19.0` (2026-06-19), `v0.18.0` (2026-01-13) |
| bevy.org/news | 0.20 — «Posted on October 8, 2026»; упоминаний 1.0 нет |
| README | «Bevy is still in the early stages of development. Important features are missing… A new version of Bevy containing breaking changes to the API is released approximately once every 3 months» |
| Milestones на GitHub | milestone «1.0» отсутствует среди 20 последних |

Каденция — 3 месяца, ломающие изменения в каждом миноре. Для FastForm это не «плохо» и не
«хорошо», а факт: паттерн «пресеты из плагинов» устойчив, а вот тащить ECS и его
`Schedule`/`SystemSet` нельзя — они меняются каждые три месяца. Мы берём **словарь операций**
(`disable`/`set`/`add_before`/`finish`), а не реализацию.

---

## 3. Extism

Extism — «plug-in system for everyone»: 15 SDK для хоста, 10 PDK для плагина, всё общение —
байты. Он интересен FastForm двумя вещами: **манифестом прав, который пишет хост, а не
плагин**, и **офсетным ABI**, доведённым до продакшена. Версия на 2026-11-15 — `1.41.0`
(2026-10-09), ядро на wasmtime [Ф, E1].

### 3.1. Манифест плагина

Структура `extism_manifest::Manifest` (тег `v1.41.0`) [Ф, E2]:

```rust
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub wasm: Vec<Wasm>,                             // main последним или name = "main"
    pub memory: MemoryOptions,                       // max_pages, max_http_response_bytes, max_var_bytes
    pub config: BTreeMap<String, String>,            // доступно плагину через extism_config_get
    pub allowed_hosts: Option<Vec<String>>,          // "if this is empty then no hosts may be accessed"
    pub allowed_paths: Option<BTreeMap<String, PathBuf>>, // host path -> guest path (WASI)
    pub timeout_ms: Option<u64>,                     // "The plugin timeout in milliseconds"
}
```

Три вещи, которые стоит заметить.

1. **`deny_unknown_fields`** — в отличие от Zed, неизвестное поле здесь ошибка разбора
   [Ф, E2]. Это ближе к `design/41 §2` («неизвестное поле — ошибка загрузки»).
2. **`memory.max_pages` — вложенное поле**, а не `memory_max_pages`. Один page = 64 KiB,
   «16 pages would require 1MiB» [Ф, E3]. В задании поле названо `memory_max_pages` — такого
   поля нет (см. «Поправки»).
3. **`wasm` — массив источников**: `path`, `data` (сырые/Base64 байты), `url`; у каждого
   опциональные `name`, `hash` (SHA-256 hex), `headers`, `method` [Ф, E3]. Хеш «optional, but
   recommended» — и это важное отличие от FastForm, где `component_hash` обязателен и
   сверяется при каждой загрузке (`design/41 §2`, §4.2).

`allowed_paths` — это **монтирование**, а не список разрешённых путей:
`"." : "/tmp"` «would mount the current directory as `/tmp` inside the module» [Ф, E2].
В коде есть недокументированная деталь: если ключ начинается с `ro:`, монтирование
read-only [Ф, E4]:

```rust
let readonly = host_path.starts_with("ro:");
let perms = if readonly { FsPerms::ReadOnly } else { FsPerms::ReadWrite };
ctx.preopened_dir(host_path, guest_path, perms)?;
```

Мелочь, но именно такие мелочи решают, можно ли дать плагину «только читать документ» без
второго манифеста.

### 3.2. Как лимиты проверяются на самом деле

Это самая полезная часть Extism: лимиты не декоративные, у каждого есть механизм.

**Таймаут — на вызов, а не на жизнь.** Перед каждым `call` запускается таймер, который
инкрементит epoch; в сторе стоит `epoch_deadline_trap()` [Ф, E5]:

```rust
self.timer_tx.send(TimerAction::Start { id, engine, duration: manifest.timeout_ms.map(Duration::from_millis) });
self.store.epoch_deadline_trap();
self.store.set_epoch_deadline(1);
let mut res = func.call(self.store_mut(), &[], results.as_mut_slice());
```

По истечении — trap, ошибка `"timeout"`; после вызова `epoch_deadline_callback(Continue(1))`.
То есть `timeout_ms` — **жёсткий wall-clock на один вызов**, а не бюджет на сессию. В
`design/41 §2` у FastForm есть и `frame_budget_us` (soft, 1000 мкс), и `wall_ms_per_op` (5000 мс),
и `cpu_ms_per_sec`; Extism реализует ровно средний из них.

**Память — через `ResourceLimiter`.** `MemoryLimiter { bytes_left, max_bytes }`, где
`max_bytes = max_pages * 65536`; на каждом `memory_growing` вычитается прирост, при
превышении — `Err("oom")` [Ф, E6]:

```rust
fn memory_growing(&mut self, current: usize, desired: usize, _maximum: Option<usize>) -> Result<bool> {
    let d = desired - current;
    if d > self.bytes_left { return Err(wasmtime::Error::msg("oom")); }
    self.bytes_left -= d; Ok(true)
}
```

Так как память WASM не умеет сжиматься, суммарный прирост = пик, поэтому это честный
**лимит на пик памяти инстанса**, а не «бюджет аллокаций». `reset()` вызывается при создании
нового `Store` (в том числе после `_start`) [Ф, E6]. В FastForm аналог — `memory_mb = 64`
в `[limits]`; реализация должна быть такой же, через `ResourceLimiter`, а не через
периодический опрос.

**Топливо — опционально.** `with_fuel_limit(fuel)` включает `config.consume_fuel(true)` и
ограничивает каждый вызов; `with_initialization_fuel_limit` — отдельно инициализацию, причём
«an initialization fuel limit requires a call fuel limit» [Ф, E7]. По умолчанию топливо
выключено [Ф, E7 — `if builder.options.fuel.is_some() { config.consume_fuel(true) }`].

**Сеть — через allowlist с глобами.** `http_request` парсит URL и матчит хост через
`glob::Pattern` [Ф, E8]:

```rust
let host_matches = if let Some(allowed_hosts) = allowed_hosts {
    allowed_hosts.iter().any(|pat| glob::Pattern::new(pat).map(|p| p.matches(host_str)).unwrap_or(pat == host_str))
} else { false };
if !host_matches { return Err(Error::msg(format!("HTTP request to {} is not allowed", req.url))); }
```

Тут два вывода. Во-первых, `None` (поле не задано) в коде `v1.41.0` **запрещает** сеть, хотя
страница документации утверждает обратное («if `null` then all hosts are allowed») [Ф, E3 vs E8]
— см. «Поправки». Во-вторых, HTTP-таймаут берётся из остатка времени вызова:
«Set HTTP timeout to respect the manifest timeout» — `data.time_remaining()` [Ф, E8]. Это
хорошая деталь: сетевой вызов не может «съесть» больше, чем осталось от `timeout_ms`.

### 3.3. Офсетный ABI: что это на самом деле

`research/02` §4.2 уже фиксирует принцип: «The host function accepts an offset in memory and
returns an offset in memory» [Ф, E9]. Extism доводит его до конкретной реализации, и детали
важнее принципа.

**Что такое «офсет».** Это не просто указатель. Плагин обязан экспортировать (через PDK)
набор функций в модуле `extism:host/env`: `alloc`, `free`, `length`, `length_unsafe`,
`input_set`, `output_offset`, `output_length`, `error_get`, `error_set`, `reset`, `memory`
[Ф, E10 — grep по именам в `runtime/src/`]. Хост, получив `i64`-офсет, **вызывает функцию
гостя `length(offs)`**, чтобы узнать размер [Ф, E11]:

```rust
let f = linker.get(&mut *store, EXTISM_ENV_MODULE, "length")?;
f.into_func().unwrap().call(&mut *store, &[Val::I64(offs as i64)], output)?;
let len = output[0].unwrap_i64() as u64;
```

То есть **каждое** значение на границе — это минимум два перехода host→guest (length, потом
чтение памяти) плюс доступ к линейной памяти по сырому указателю
(`mem.data_ptr(&*store).add(handle.offset())`) [Ф, E11]. Никакой типизации: `call` принимает
`T: ToBytes` и возвращает `U: FromBytes`, то есть на уровне ядра — «байты туда, байты обратно».

**Что это даёт.**

- Хост может быть написан на любом языке: нужен только `memory` и соглашение об офсетах;
  отсюда 15 SDK (Rust, JS, Go, Python, Java, .NET, Ruby, PHP, Elixir, Haskell, OCaml, Perl,
  Zig, C, C++) и 10 PDK [Ф, E1].
- Один вызов на операцию, без `realloc` на каждый аргумент, как в canonical ABI
  (`research/02` §4.2).
- Простота отладки: видно байты.

**Что это ломает.**

- **Нет контракта.** Имена функций — строки; версия интерфейса не передаётся; хост не знает,
  что plugin экспортирует, пока не вызовет. Опечатка в имени — ошибка в рантайме.
- **PDK обязателен.** Голый `wasm32-unknown-unknown` без кернела Extism не заработает: нужны
  `alloc`/`length`/`memory`. Это не «любой WASM», а «WASM, собранный под Extism».
- **Нет ресурсов/handle'ов.** Нельзя передать «открытый документ» — только байты; каждое
  обращение к документу — копия.
- **Нет версионирования схемы.** `hash` в манифесте — хеш файла, а не контракта; two plugins
  с одинаковым `hash` не гарантируют одинаковый интерфейс.
- **Non-reentrancy.** `Plugin::call` берёт `&mut self` и `try_lock`; повторный вход даёт
  `"cannot make reentrant calls into plugin"`, а паника в host-функции отравляет лок
  (`"instance lock was poisoned; previous thread panicked while calling into wasm"`) [Ф, E12].
  Для конкурентности нужен пул инстансов.

Для FastForm это аргумент за `wit_hash` и типизированный контракт (`design/41 §2`, §9.3):
офсетный ABI дешевле в реализации, но стоимость сопровождения платится каждым плагином.

### 3.4. Где Extism используют и чего он не умеет

**Где.** Публичного списка клиентов нет — на главной странице только Dylibso (компания-
разработчик) и SDK-репозитории [Ф, E13]. README формулирует основной сценарий: «One of the
primary use cases for Extism is building extensible software & plugins. You want to be able to
execute arbitrary, untrusted code from your users?» [Ф, E1]. Известный продукт на Extism —
XTP Platform (Dylibso), для которого сделан генератор биндингов XTP Bindgen [Ф, E1]. То есть
типичное применение — SaaS-плагины и LLM-инструменты (функции, которые вызывает модель), а не
редактор с горячим путём. **[?]** — конкретные имена заказчиков не подтверждены.

**Ограничения, проверенные по коду/докам.**

| Ограничение | Подтверждение |
|---|---|
| Только core WASM, не Component Model | `wasmtime::Module`, `config.wasm_component_model` не включается [Ф, E7] |
| Нет типизированных интерфейсов/WIT | `call<T: ToBytes, U: FromBytes>` [Ф, E12] |
| Таймаут — только на вызов | таймер стартует в `call` [Ф, E5] |
| Нет отзыва прав/токенов | манифест — статическая структура [Ф, E2] |
| Хеш артефакта опционален | `hash: Option<String>`, «optional, but recommended» [Ф, E3] |
| Нет подписи артефакта | в `Manifest` нет поля подписи [Ф, E2] |
| Нет store/поколений/откат | нет соответствующих типов [Ф, E2] |
| Нет памяти между инстансами, кроме `vars` | `max_var_bytes`, по умолчанию 1 MiB [Ф, E2] |

Последняя строка важна: `vars` — это не документ и не состояние плагина, а маленькое
key-value-хранилище (по умолчанию 1 МиБ), сбрасываемое вместе с инстансом [?]. Для FastForm
это подтверждает решение `research/02` §8.2: состояние кисти живёт в документе, а не в
плагине.

### 3.5. Extism против `CapToken` из `design/41 §8.2`

`CapToken { slot: u32, generation: u32 }` — неподделываемый индекс в таблице хоста, сужаемый
и отзываемый [Ф, D1]. Сравнение:

| Свойство | Extism | FastForm (`design/41 §8.2`) |
|---|---|---|
| Кто объявляет права | **хост** (манифест пишет интегратор) | автор плагина в `plugin.toml`, проверяется хостом по тиру |
| Можно ли подделать | нельзя: прав нет в артефакте | нельзя: `CapToken` — индекс, не значение |
| Проверка | в точке вызова host-функции | на каждой границе, включая `ChangeSet` |
| Сужение (derive) | нет | да: производный токен только уменьшает права |
| Отзыв | нет (только cancel вызова) | да: `generation++` при закрытии документа/отключении |
| Гранулярность | на плагин/инстанс | на документ, слой, выделение, пару плагинов |
| Сеть | allowlist хостов (глоб) | egress-прокси, DNS не резолвится плагином, `network = []` |
| ФС | WASI-preopen (`ro:` — read-only) | `none / data-dir / scoped`, квота `storage_mb` |
| Таймаут | wall-clock на вызов | soft `frame_budget_us` + hard kill 16 мс + `wall_ms_per_op` |
| Память | `max_pages` через `ResourceLimiter` | `memory_mb`, верхняя граница профиля |
| Аудит | нет | `egress_bytes`, смета, лог отказов (§8.4) |

**Что Extism делает лучше.**

1. **Права живут вне артефакта.** Плагин физически не может «попросить больше»: манифест
   составляет тот, кто встраивает. У FastForm `plugin.toml` — часть подписанного артефакта, и
   заявка автора проверяется по тиру; это сложнее и требует матрицы `§8.3`.
2. **Одна и та же модель для 13 языков хоста.** У FastForm хост один (Rust), и это преимущество
   не нужно.
3. **Проверка лимитов — в том же месте, где вызов.** `memory_growing` и epoch-trap невозможно
   забыть «на одной из границ»: они в рантайме, а не в коде контракта.
4. **`ro:`-монтирование** — простая и полезная деталь, которой у нас нет.

**Что Extism делает хуже.**

1. **Нет отзыва и сужения.** Нельзя выдать плагину токен «только на этот слой этого
   документа» и отобрать его при закрытии документа. `CapToken` с `generation` — сильнее.
2. **Нет тиров и подписи.** Extism не различает «свой» и «сторонний» код: любой плагин
   получает ровно то, что написано в манифесте. У FastForm T0/T1/T2/T3 и minisign — это
   уровни доверия, которых у Extism нет.
3. **Нет store и отката.** Extism не отвечает на вопрос «что если новая версия плагина
   испортила документ»; FastForm отвечает поколениями, trial-маркером и safe mode
   (`design/41 §4`).
4. **Нет контракта.** `wit_hash` и `api_level` дают проверяемую совместимость; в Extism
   совместимость — это «надеемся, что имена не поменялись».

Итог: Extism — лучший источник **механики лимитов** (epoch-trap на вызов, `ResourceLimiter`,
`ro:`-пути, HTTP-таймаут из остатка) и **худший** источник модели прав для FastForm. Брать
надо реализацию, а не архитектуру.

---

## 4. Сводная таблица

| Вопрос | Zed | Bevy | Extism | FastForm (сейчас) |
|---|---|---|---|---|
| Единица расширения | Git-репо + `extension.toml` | тип/функция в крейте | `.wasm` + JSON-манифест | артефакт + `plugin.toml` |
| Декларативная часть | темы, сниппеты, грамматики, метаданные языков | нет | нет (только `config`) | панели JSON, пресеты (план) |
| Код | WASM `wasm32-wasip2` | нативный Rust | core WASM (любой PDK) | T0 нативный, T1–T3 WASM |
| Версия API | custom section `zed:api-version` + WIT-миры | нет (semver крейта) | нет | `api_level` в манифесте + `wit_hash` |
| Права | 3 capability, манифест + грант пользователя | нет | манифест хоста | `CapToken`, тиры T0–T3, deny-by-default |
| Отзыв прав | нет | нет | нет | да (`generation`) |
| Сеть | `http_client` **без** проверки | нет модели | allowlist-глоб, `None` → deny | egress-прокси, `network = []` |
| Лимит времени | epoch-yield каждые 100 мс, без жёсткого cap | нет | wall-clock `timeout_ms` на вызов | soft + hard kill 16 мс |
| Лимит памяти | не найден | нет | `max_pages` + `ResourceLimiter` | `memory_mb` (план) |
| Изоляция | WASI-preopen рабочего каталога | нет | WASI-preopen + лимиты | WASM + процесс на desktop |
| Выгрузка | да (расширение можно отключить) | нет | да (инстанс) | да (`deactivate`) |
| UI-расширения | нет (issue #21208 open) | нет | нет | декларативные панели (§6.6) |
| Версия продукта | 0.19x (таблица до 0.192) | 0.20.1 (2026-10-28) | 1.41.0 (2026-10-09) | — |

---

## 5. Что взять в FastForm

Восемь пунктов, каждый — с адресом, куда именно.

### 5.1. Декларативный пакет как отдельный класс артефакта

**Что взять.** У Zed большинство типов расширений не требуют кода: темы, иконочные темы,
сниппеты, грамматики, метаданные языков; WASM нужен только LSP, DAP и MCP [Ф, Z1, Z5].
Это подтверждает, что «плагин» и «пакет данных» — разные вещи,
и вторая не должна проходить через WASM-рантайм, лимиты и `CapToken`.

**Куда.** `design/41 §2` — добавить `[entry] kind = "declarative"` и `declarative.kind =
"brush-pack" | "theme" | "panel-preset" | "export-preset"`; новый `§6.7 «Декларативные пакеты»`
с правилами: нет кода → нет `api_level` → нет `memory_mb`, но есть `schema` и `tree_hash`.
**План MVP:** недели 9–10 (там же, где панели и lockfile).

**Почему не копировать Zed буквально.** Их «декларативная грамматика» всё равно собирается
из исходников при установке (wasi-sdk) [Ф, Z1]. Наш декларативный слой обязан быть **данными
без сборки** — иначе на iPad появится «установка плагина = компиляция».

### 5.2. Два независимых счётчика версий: формат и код

**Что взять.** Zed держит `schema_version` (формат манифеста, сейчас 1) отдельно от
`zed:api-version` (версия API кода, 6 байт в custom section) и отдельно от версии схемы темы
(`v0.2.0`) [Ф, Z5, Z11, Z9]. Три версии — три скорости изменения.

**Куда.** `design/41 §2` — оставить `schema = 1` и `api_level = 1`, но добавить в `[entry]`
поле `api_section = "fastform:api-level"` и правило: хост читает custom section **до**
инстанцирования и сверяет с манифестом; расхождение — отказ загрузки, а не предупреждение.
`design/41 §9.1` — дополнить строкой «версия API зашита в артефакт, а не только заявлена».
**План MVP:** недели 7–8 (T0-трейты и генерация из манифеста).

**Что это даёт.** Ошибка «плагин заявил `api_level = 1`, а слинкован с `api_level = 2`»
становится невозможной физически, а не по договорённости. Стоимость — одна секция в
сборщике и один парсер (в Zed это ~40 строк на `wasmparser` [Ф, Z11]).

### 5.3. Права — двумя ключами: манифест + пользовательский грант

**Что взять.** У Zed право должно быть (1) в манифесте и (2) в `granted_extension_capabilities`
пользователя; проверка — в `CapabilityGranter` перед каждым вызовом [Ф, Z16, Z19]. Это дешёвая
защита от «тихого расширения прав при обновлении»: новая версия плагина с новым правом не
заработает, пока пользователь не подтвердит.

**Куда.** `design/41 §8.2` — `CapToken` остаётся, но добавляется слой `GrantTable`:
`(plugin_id, cap_kind) -> granted_by_user: bool`. `§8.3` — матрица тиров дополняется
колонкой «требует явного гранта» для `network`, `clipboard.read`, `ai.invoke`.
`research/06` §2.5 — ссылка на Zed как на прецедент двухключевой модели.

**Чего не брать.** У Zed грант — глобальный и на всё время жизни хоста; отзыва нет [?].
У нас `generation` в `CapToken` уже даёт отзыв — не надо разменивать его на простоту Zed.

### 5.4. Ни один host-интерфейс не обходится без проверки — включая HTTP

**Что взять (anti-pattern).** В Zed `process:exec`, `download_file`, `npm:install` проверяются,
а `http_client::fetch` — нет [Ф, Z20]. Это ровно та ошибка, которую `research/06` §3
описывает как «сеть — одна capability, но каналов много».

**Куда.** `research/06` §3 — добавить пункт «инвентаризация host-функций: каждая проходит
через `CapToken`, тест перечисляет все `extern`-функции и падает, если для новой нет проверки».
`design/41 §8.1` — в таблицу capability добавить строку «HTTP-клиент хоста» с пометкой
«только через egress-прокси, прямого `fetch` нет».
**План MVP:** недели 9–10, вместе с capabilities.

### 5.5. Пресет как упорядоченный список с `disable/set/add_before`

**Что взять.** Словарь `PluginGroupBuilder`: `set` (паника, если элемента нет), `try_set`
(возврат элемента), `disable` (позиция сохраняется), `add_before/after`, `finish`
[Ф, B6]. Плюс `App::add_plugins` паникует на дубликате [Ф, B7].

**Куда.** `design/41 §3.1` — новый раздел `presets.toml`:

```toml
[preset.minimal]
plugins = ["core.brush", "core.eraser", "core.selection"]

[preset.full]
extends = "minimal"
add      = ["core.export.pdf", "core.ai.inpaint"]
disable  = ["core.export.pdf"]        # позиция сохраняется, плагин можно вернуть
set      = { "core.brush" = { variant = "pro" } }
```

Правила: `set` на отсутствующем id — ошибка загрузки (не тихий no-op); `disable` сохраняет
позицию; `extends` — один уровень, без циклов (как `§5.2`, шаг 4). **План MVP:** три пресета
`minimal/full/read-only`, недели 5–6 (store и safe mode) — потому что пресет участвует в
`config_hash`.

### 5.6. Лимиты — с явной семантикой «на вызов» / «на инстанс»

**Что взять.** Extism: `timeout_ms` — wall-clock **на вызов** через epoch-trap; `memory.max_pages` —
**на инстанс** через `ResourceLimiter`; HTTP-таймаут — из остатка времени вызова; fuel —
опционален [Ф, E5, E6, E8, E7]. Три разных лимита — три разных механизма, и это правильно.

**Куда.** `design/41 §2 [limits]` — к каждому полю добавить область действия:
`frame_budget_us` — на кадр (soft), `wall_ms_per_op` — на вызов (hard), `memory_mb` — на
инстанс (hard), `cpu_ms_per_sec` — на секунду (soft). `research/07 §11.2` — таблица бюджетов
дополняется колонкой «механизм» (epoch-trap / `ResourceLimiter` / счётчик).
**План MVP:** недели 3–4 (документ и `ChangeSet` с golden-тестами) — потому что лимиты
входят в контракт, даже если рантайм появится позже.

### 5.7. Обязательный хеш и запрет «опциональной» целостности

**Что взять (anti-pattern).** У Extism `hash` опционален, подписи нет [Ф, E3, E2]. У FastForm
`component_hash` уже обязателен и сверяется при каждой загрузке (`design/41 §2`, §4.2).
Это надо зафиксировать как «никогда» — в том же списке, где `analysis/10 §7` фиксирует отказ
от semver-диапазонов.

**Куда.** `design/41 §4.2` — строка «`hash` не бывает `Option`»; `§2` — тест
«манифест без `component_hash` не загружается». **План MVP:** недели 5–6.

### 5.8. UI — только декларативный, webview не в MVP

**Что взять (подтверждение).** Zed два года живёт без UI-расширений; issue #21208 открыт с
2024-11-26 и находится в Triage, а не в плане [Ф, Z21, Z22]. Значит, «панель как JSON-схема» —
не компромисс, а норма для зрелого продукта.

**Куда.** `design/41 §6.6` — оставить как есть, добавить ссылку на Zed как на подтверждение;
`§10` — строку «Скриптовый UI — только если declarative не хватит» дополнить условием
возврата: «после того как 3+ панели упрутся в схему, а не раньше». **План MVP:** недели 9–10.

---

## 6. Поправки

Утверждения из задания, которые первоисточники не подтверждают или уточняют.

1. **«Extism: `memory_max_pages`».** Такого поля нет. В манифесте —
   `memory.max_pages` (вложенный объект `MemoryOptions`), плюс `max_http_response_bytes` и
   `max_var_bytes` [Ф, E2, E3]. В задании перечисление выглядит как плоский список полей;
   на самом деле `memory` — объект.

2. **«Extism: `allowed_hosts` … проверяются»** — да, но семантика `None` в документации и в
   коде расходится. Страница `extism.org/docs/concepts/manifest` утверждает: «if left empty
   then no hosts are allowed and if `null` then all hosts are allowed» [Ф, E3]. Код тега
   `v1.41.0` при `allowed_hosts = None` даёт `host_matches = false`, то есть **запрещает**
   сеть [Ф, E8]. Проверено и в `main`, и в теге. Что верно для конкретного SDK (JS/Python)
   — **[?]**, не проверял.

3. **«Bevy: вышла ли 1.0 на дату проверки».** Не вышла. Последняя стабильная — `0.20.1`
   (2026-10-28); 0.20 — 2026-10-08; milestone «1.0» на GitHub отсутствует; README предупреждает
   о ломающих изменениях раз в ~3 месяца [Ф, B12, B14].

4. **«Zed: `wasm32-wasip1? wasm32-wasip2?`».** `wasm32-wasip2`, дословно «Zed uses the
   `wasm32-wasip2` Rust target to compile extensions» [Ф, Z1]. `research/02` §9.3 это уже
   фиксировал; здесь подтверждено первоисточником.

5. **«Zed: версия API» в `extension.toml`.** В манифесте есть только `schema_version`
   (версия формата, сейчас `1`). Версия API кода — custom section `zed:api-version` (6 байт,
   три `u16` BE) внутри `.wasm`; при её отсутствии загрузка падает [Ф, Z11]. Поля
   `api_version`/`api_level` в манифесте нет [Ф, Z5].

6. **«Zed: кастомизация UI — планируется или нет».** Не планируется: issue #21208 «Webview via
   Extensions» открыт с 2024-11-26 (39 комментариев, последнее обновление 2026-11-13), на
   roadmap — в разделе Triage с пометкой «not yet planned, in progress, or shipped»
   [Ф, Z21, Z22].

7. **«Zed: почему большинству Rust-код не нужен».** Подтверждено дословно: «most extensions
   will work properly without any Rust code present»; код нужен только для LSP, context
   server и debugger [Ф, Z1]. Причина по коду: декларативные типы читает хост, а WASM нужен
   там, где надо *выбрать и запустить* внешний процесс.

8. **«Extism: модель host functions по офсетам — что даёт для ABI и что ломает».** Уточнение:
   это не «офсеты-указатели», а **handle'ы**, длина которых запрашивается у гостя вызовом
   `length(offs)`, а память доступна только потому, что гость экспортирует её под именем
   `extism:host/env::memory` [Ф, E10, E11]. То есть на каждое значение — минимум два перехода
   через границу и обязательный PDK-кернел.

9. **«Bevy: как пресеты собираются и переопределяются».** Точный API шире, чем «disable/set/add»:
   есть `try_set`/`try_add*` (не паникуют, возвращают плагин), `enable`, `contains`, `enabled`,
   `add_before/after`, `finish`; `disable` сохраняет позицию; `set` паникует при отсутствии
   [Ф, B6]. В `research/01` §3.10 стояла пометка «требует проверки сигнатуры `disable`» — здесь
   она закрыта.

10. **«Zed: что расширение может и что не может».** Помимо ожидаемого, в манифесте есть
    `language_model_providers` (провайдер LLM: имя + SVG) [Ф, Z5] — этой точки расширения в
    задании не было, а для FastForm она релевантна (AI-плагины, `design/41 §6.4`).

---

## 7. Открытые вопросы

1. **Подписывает ли Zed расширения?** Ни в docs «publishing/prerequisites», ни в
   «developing-extensions» подписи нет; есть только GitHub-реестр и ручное ревью [Ф, Z24, Z1].
   Проверить, есть ли подпись в реестре расширений, не удалось — **[?]**.
2. **Как обновляются установленные расширения?** Docs упоминают только
   `auto_install_extensions`; механизм автообновления не описан **[?]** [Ф, Z23].
3. **Есть ли у Zed лимит памяти на расширение?** В трёх файлах хоста следов нет
   [Ф, Z11]; возможно, лимит ставится в другом месте **[?]**.
4. **Кто реально использует Extism в проде?** Публичного списка нет; подтверждён только XTP
   Platform (Dylibso) [Ф, E1]. **[?]**
5. **Точная текущая версия Zed на 2026-11-15.** Таблица совместимости в README заканчивается
   `0.192.x` [Ф, Z6]; это может быть не последняя версия **[?]**.
6. **`allowed_hosts = None` в JS/Python SDK.** Проверено только ядро на Rust (тег `v1.41.0`)
   [Ф, E8]; SDK могут нормализовать `null` иначе **[?]**.
7. **`vars` Extism: переживают ли они пересоздание инстанса?** В коде `vars` лежат в
   `CurrentPlugin`, который создаётся вместе со `Store`; похоже, что нет, но это не проверено
   отдельным тестом **[?]** [Ф, E6].
8. **Zed: проверяется ли `process:exec` на пути запуска LSP/DAP/MCP?** Проверка есть для
   `process::run_command` [Ф, Z20], но запуск языкового сервера идёт через отдельный путь
   (`language_server_command`/`get_dap_binary`/`context_server_command`), и я не нашёл в
   `extension_host.rs` вызова `grant_exec` для него **[?]**.

---

## 8. Источники

Все URL проверены 2026-11-15.

### Zed

| ID | URL | Что взято |
|---|---|---|
| Z1 | https://zed.dev/docs/extensions/developing-extensions | wasm32-wasip2, «most extensions … without any Rust», структура extension.toml, wasi-sdk |
| Z5 | https://github.com/zed-industries/zed/blob/main/crates/extension/src/extension_manifest.rs (коммит 92e8e2b8a066, 2026-10-20) | структура `ExtensionManifest`, все поля, отсутствие `deny_unknown_fields` |
| Z6 | https://github.com/zed-industries/zed/blob/main/crates/extension_api/README.md | минимальный манифест, `register_extension!`, таблица совместимости Zed ↔ API |
| Z7 | https://zed.dev/docs/extensions/languages | `[grammars.*]`, `config.toml` языка, `[language_servers.*]`, `language_ids` |
| Z8 | https://zed.dev/docs/extensions/mcp-extensions | `[context_servers.*]`, `context_server_command`, депрекация в пользу MCP registry |
| Z9 | https://zed.dev/docs/extensions/themes + https://zed.dev/schema/themes/v0.2.0.json (HTTP 200, 35 233 B) | формат Theme Family, схема v0.2.0 |
| Z10 | https://zed.dev/docs/extensions/snippets | `snippets = [...]`, JSON, сопоставление по имени языка |
| Z11 | https://github.com/zed-industries/zed/blob/main/crates/extension_host/src/wasm_host.rs (коммит 654efae441bc, 2026-11-05) | `zed:api-version` (6 байт BE), wasmtime + component model, epoch 100 мс, WASI-контекст, отсутствие `StoreLimits` |
| Z12 | https://github.com/zed-industries/zed/tree/main/crates/extension_api/wit (каталоги `since_v0.0.1` … `since_v0.8.0`) | версионирование через WIT-миры |
| Z13 | https://github.com/zed-industries/zed/blob/main/crates/extension_api/Cargo.toml (коммит aec7395e30fe) + https://docs.rs/zed_extension_api/latest/ | 0.8.0 в репо с `publish = false`, 0.7.0 на docs.rs |
| Z14 | https://docs.rs/zed_extension_api/latest/zed_extension_api/ | публичный API: модули, функции, `KeyValueStore`, `Worktree` |
| Z15 | https://github.com/zed-industries/zed/blob/main/crates/extension/src/capabilities.rs | `enum ExtensionCapability` |
| Z16 | https://zed.dev/docs/extensions/capabilities | синтаксис capability, `granted_extension_capabilities`, поведение при отказе |
| Z17 | https://github.com/zed-industries/zed/blob/main/crates/extension/src/capabilities/process_exec_capability.rs (коммит 4fd48c02acb4, 2026-11-13) | правила `*`/`**` и тесты |
| Z18 | https://github.com/zed-industries/zed/blob/main/crates/extension/src/capabilities/download_file_capability.rs | host/path-сегменты, `*`/`**` |
| Z19 | https://github.com/zed-industries/zed/blob/main/crates/extension_host/src/capability_granter.rs | два ключа проверки, тексты ошибок |
| Z20 | https://github.com/zed-industries/zed/blob/main/crates/extension_host/src/wasm_host/wit/since_v0_8_0.rs (коммит 0ad2e6b976a7, 2026-11-06) | `process::Host::run_command` с `grant_exec`; `http_client::Host::fetch` без проверки |
| Z21 | https://github.com/zed-industries/zed/issues/21208 | «Webview via Extensions», open, 2024-11-26 → 2026-11-13, 39 комментариев |
| Z22 | https://zed.dev/roadmap | #21208 в Triage, «not yet planned» |
| Z23 | https://zed.dev/docs/extensions/installing-extensions | каталоги установки, `installed/` и `work/` |
| Z24 | https://zed.dev/docs/extensions/publishing/prerequisites | запрет бандлить LSP/DAP/MCP, роли в ID, депрекации, ручное ревью |

### Bevy

| ID | URL | Что взято |
|---|---|---|
| B1 | https://docs.rs/bevy/latest/bevy/app/trait.Plugin.html (0.20.1) | сигнатуры `build/ready/finish/cleanup/name/is_unique`, уникальность по `name()` |
| B2 | https://docs.rs/bevy/latest/bevy/app/trait.Plugin.html#impl-Plugin-for-T | `Plugin` для `fn(&mut App)` |
| B3 | https://bevy.org/learn/quick-start/getting-started/plugins/ | `PluginGroup`, `DefaultPlugins`, `add_plugins` с кортежами |
| B4 | https://docs.rs/bevy/latest/bevy/struct.MinimalPlugins.html | состав `MinimalPlugins` |
| B5 | https://docs.rs/bevy/latest/bevy/struct.DefaultPlugins.html | состав `DefaultPlugins`, зависимость от Cargo-фич, `set` |
| B6 | https://docs.rs/bevy/latest/bevy/app/struct.PluginGroupBuilder.html | `add/add_group/add_before/add_after/set/try_set/disable/enable/contains/enabled/finish`, паники и сохранение позиции |
| B7 | https://docs.rs/bevy/latest/bevy/app/struct.App.html | `add_plugins` паникует на дубликате; `build()` для кастомизации; нет `remove_plugin` |
| B8 | https://docs.rs/bevy/latest/bevy/app/struct.PanicHandlerPlugin.html | паника логируется только на Wasm |
| B9 | https://bevy.org/news/bevy-0-16/ | системы возвращают `Result`, `GLOBAL_ERROR_HANDLER` по умолчанию паникует |
| B10 | https://bevy.org/news/bevy-0-20/ | цитата про non-deterministic порядок; `chain_weak/before_weak/after_weak`; дата 2026-10-08 |
| B11 | https://docs.rs/bevy/latest/bevy/ecs/schedule/struct.ScheduleBuildSettings.html | `ambiguity_detection` = `Ignore` по умолчанию, `shuffle_seed` только в `debug` |
| B12 | https://crates.io/api/v1/crates/bevy | `0.20.1`, 2026-10-28 |
| B13 | https://api.github.com/repos/bevyengine/bevy/releases | `v0.20.1`, `v0.20.0`, `v0.19.0`, `v0.18.0` + даты |
| B14 | https://raw.githubusercontent.com/bevyengine/bevy/main/README.md | «still in the early stages», ломающие изменения раз в ~3 месяца |

### Extism

| ID | URL | Что взято |
|---|---|---|
| E1 | https://github.com/extism/extism (README) + https://crates.io/api/v1/crates/extism | 1.41.0 (2026-10-09), 13 SDK, 11 PDK, XTP, «arbitrary, untrusted code» |
| E2 | https://github.com/extism/extism/blob/v1.41.0/manifest/src/lib.rs | `Manifest`, `MemoryOptions`, `deny_unknown_fields`, поля и doc-комментарии |
| E3 | https://extism.org/docs/concepts/manifest | источники wasm (`path`/`data`/`url`, `hash`), `memory.max_pages`, `allowed_hosts`, `allowed_paths` |
| E4 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/current_plugin.rs | `ro:`-префикс, `WasiCtxBuilder` + `preopened_dir`, `MemoryLimiter` |
| E5 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/plugin.rs | таймер на вызов, `epoch_deadline_trap`, `set_epoch_deadline(1)`, ошибка `"timeout"` |
| E6 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/current_plugin.rs | `MemoryLimiter::memory_growing`, `max_pages * 65536`, `reset()` при новом `Store` |
| E7 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/plugin_builder.rs + docs.rs/extism/latest/extism/struct.PluginBuilder.html | `with_fuel_limit`, `with_initialization_fuel_limit`, `consume_fuel`, `with_wasi` |
| E8 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/pdk.rs | `http_request`: `glob::Pattern`, `None` → deny, `time_remaining()` |
| E9 | https://extism.org/docs/concepts/host-functions | «accepts an offset in memory and returns an offset in memory» |
| E10 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/current_plugin.rs + runtime/src/pdk.rs | имена кернел-функций `alloc/free/length/input_set/output_*/error_*/reset/memory` |
| E11 | https://github.com/extism/extism/blob/v1.41.0/runtime/src/current_plugin.rs | `memory_length` вызывает гостевую `length(offs)`; доступ через `data_ptr` |
| E12 | https://docs.rs/extism/latest/extism/struct.Plugin.html + runtime/src/plugin.rs | `call(&mut self)`, `try_lock`, «cannot make reentrant calls», отравленный лок |
| E13 | https://extism.org/ | позиционирование, Dylibso, отсутствие публичного списка клиентов |

### Внутренние документы FastForm

| ID | Файл | Что использовано |
|---|---|---|
| D1 | `design/41-recommended-api-contract.md` §2, §4.2, §5.1, §6.6, §8.2, §8.3, §9.1, §10 | манифест, хеши, фазы, панель, `CapToken`, матрица тиров, `api_level`, MVP |
| D2 | `research/02-rust-plugin-runtimes-and-abi.md` §4.2, §9.3 | офсетный ABI, Zed/wasip2 |
| D3 | `research/06-plugin-security-and-isolation.md` §2.5, §3 | capability-модель, каналы сети |
| D4 | `research/07-performance-model-and-budgets.md` §11.2, §12.1 | бюджеты кадра, 400 мс на первый кадр |
| D5 | `research/01-plugin-architectures-and-precedents.md` §3.10 | Bevy: прежняя формулировка, пометка «требует проверки» |
