# R4. Поставка, версионирование, воспроизводимость и откат

> Модель «store + generations + rollback» в духе NixOS, но проще. Для FastForm.
> Каждое существенное утверждение — со ссылкой на первоисточник или пометкой «вывод из анализа».

## 0. Главное

1. **Nix даёт воспроизводимость тремя механизмами:** явные inputs + иммутабельный store; input-addressed путь (хеш входов, не содержимого); sandbox с очищенным окружением. Это работает только при чистом сборщике: impurity — «main threat to the validity of the Nix approach» ([тезис Долстры, §7.1.3](https://edolstra.github.io/pubs/phd-thesis.pdf)).
2. **Атомарность Nix — это атомарная подмена symlink, а не транзакционная активация.** Профиль указывает на generation; `rename(2)` меняет ссылку атомарно ([profiles](https://nix.dev/manual/nix/stable/package-management/profiles)). Активация NixOS — последовательный shell-скрипт без undo ([activation-script.nix](https://raw.githubusercontent.com/NixOS/nixpkgs/master/nixos/modules/system/activation/activation-script.nix)).
3. **Откат — O(1) переключение указателя на старую immutable generation**, а не отмена побочных эффектов ([тезис, §1.5](https://edolstra.github.io/pubs/phd-thesis.pdf)).
4. **Generation — GC root.** Пока generation жива, её store-объекты живы; удаление старых generation — единственный способ освободить место ([GC roots](https://nix.dev/manual/nix/stable/package-management/garbage-collector-roots), [delete-generations](https://nix.dev/manual/nix/stable/command-ref/nix-env/delete-generations)).
5. **Flakes = lock + чистота.** `flake.lock` пинит `rev`, `narHash`, `lastModified`; pure mode изолирует вычисление, но «Even in pure mode, reproducibility is not actually guaranteed» ([nix.dev/flakes](https://nix.dev/concepts/flakes)).
6. **Module system — самая спорная часть NixOS.** Приоритеты: обычное `100`, `mkDefault = 1000`, `mkForce = 50`, `mkBefore = 500`, `mkAfter = 1500` ([lib/modules.nix](https://raw.githubusercontent.com/NixOS/nixpkgs/master/lib/modules.nix)). Конфиг становится ленивой Тьюринг-полной программой.
7. **Для редактора 80% пользы дают 20% механизмов:** CAS-store, lock, generations, атомарный указатель, safe mode, GC. Не нужны derivations, сборка на устройстве, module system с приоритетами.
8. **Манифест выражает намерение (диапазоны), lock — результат (точные версии + хеши).** Так у Cargo, pnpm, Bazel, Guix, Chrome, Firefox, Flatpak.
9. **Версия хост-API ≠ версия плагина.** VS Code — `engines.vscode`, Obsidian — `minAppVersion`, Figma — целый `api`, Firefox — `strict_min_version`. Для хост-API лучше монотонный `api_level` + capabilities; semver-диапазоны — только для зависимостей плагинов.
10. **Конфликт «A требует API 2, B — API 1»** решается одним экземпляром с обратной совместимостью, side-by-side версиями, adapter'ом или отказом с миграцией. Для FastForm: major-версии API живут параллельно через адаптеры.
11. **Манифест:** `id`, `version`, `api_level`, `min_host`, `platforms`, `entry`, `capabilities`, `permissions`, `dependencies`, `assets`, `hashes`, `signature`.
12. **Подпись покрывает канонический манифест + `tree_hash`**, а не сжатый файл; иначе перепаковка ломает подпись. `artifact_hash` — для целостности загрузки.
13. **Данные плагина — отдельно от кода.** Namespace, `schema_version`, snapshot перед миграцией, keep-data при uninstall. Откат generation по умолчанию **не** откатывает данные.
14. **Safe mode + trial activation + health probe + auto-rollback** — минимум для сторонних плагинов. Дешевле, чем «кирпич» после обновления.
15. **iOS — отдельная модель.** Guideline 2.5.2 запрещает скачивать/исполнять код, меняющий функциональность; 4.7 разрешает лишь ограниченные категории. Полный plugin store с исполняемым кодом на iOS невозможен без риска rejection: там «плагины» = встроенный код + конфигурация/ассеты.

## 1. Nix/NixOS: механики

### 1.1 Store и адресация

Store path = `/nix/store/<20-byte-digest-in-Nix32>-<name>`; digest — 20 байт, 32 символа ([store-path](https://nix.dev/manual/nix/stable/store/store-path)). Store-объект иммутабелен: «Once created, they do not change nor can any store object they reference be changed»; store содержит объект только вместе со всем его замыканием ([store-object](https://nix.dev/manual/nix/stable/store/store-object)). Копировать между store'ами нельзя без пересборки: «Nix can only guarantee referential integrity if store paths do not cross store boundaries».

| Тип | Что хешируется | Путь известен | Пример |
|---|---|---|---|
| Input-addressed | входы derivation (включая `.drv`) | до сборки | обычный пакет nixpkgs |
| Fixed-output | хеш выхода (`outputHash`) | до сборки | `fetchurl`, `fetchgit` |
| Content-addressed | содержимое выхода | после сборки | experimental `ca-derivations` |

Input-addressed означает: одинаковые входы → одинаковый путь; недетерминированный сборщик может дать разное содержимое по одному пути, и модель считает это незначимым ([тезис, §5.7](https://edolstra.github.io/pubs/phd-thesis.pdf)). `ca-derivations` — experimental, цель «prevent rebuilds», если изменение derivation не меняет выход ([experimental-features](https://nix.dev/manual/nix/stable/development/experimental-features)). Fixed-output — единственное место, где разрешены `impureEnvVars` и сеть: «impurities such as these are okay since (the hash of) the output is known in advance» ([advanced-attributes](https://nix.dev/manual/nix/stable/language/advanced-attributes)).

### 1.2 Derivations

Derivation — «a specification for running an executable on precisely defined input to produce one or more store objects»; поля: имя, inputs, outputs, `system`, builder, args, env; все входы перечислены явно — «all inputs be explicitly collected in the inputs field» ([derivation](https://nix.dev/manual/nix/stable/store/derivation)). `.drv` — store-объект с сериализованной derivation; путь стабилен благодаря каноническому ATerm.

### 1.3 Generation, профиль, атомарность

Профиль — «directory trees of symlinks to activated packages», сам пакет в store:

```
~/.nix-profile -> /nix/var/nix/profiles/default
               -> default-43-link
               -> /nix/store/...-user-env
```

«Each `nix-env` operation creates a new user environment … and a new generation link. The profile symlink is then repointed. **This last step is atomic on Unix**» ([profiles](https://nix.dev/manual/nix/stable/package-management/profiles)).

NixOS:

```
/nix/var/nix/profiles/system-268-link -> /nix/store/...-nixos-system-host-...
/nix/var/nix/profiles/system         -> system-268-link
/run/current-system                  -> /nix/store/... (running)
/run/booted-system                   -> /nix/store/... (booted)
```

Список: `ls -l /nix/var/nix/profiles/system-*-link`; откат: `nixos-rebuild switch --rollback` или `/nix/var/nix/profiles/system-N-link/bin/switch-to-configuration switch` ([rollback.section.md](https://raw.githubusercontent.com/NixOS/nixpkgs/master/nixos/doc/manual/administration/rollback.section.md)).

**Ключевое различие:** атомарна только ссылка. Активация — последовательный shell-скрипт: фрагменты упорядочены по `deps`, при ошибке ставится `_status=1`, но **undo нет**; финальный `ln -sfn /run/current-system` — последний шаг без транзакционной границы; документация требует идемпотентности и скорости ([activation-script.nix](https://raw.githubusercontent.com/NixOS/nixpkgs/master/nixos/modules/system/activation/activation-script.nix)). Отсюда модель FastForm: immutable artifact + атомарный указатель + идемпотентная активация + health check + откат указателя.

### 1.4 GC roots и generations

GC roots — «all store paths to which there are symlinks in `prefix/nix/var/nix/gcroots`»; подкаталоги рекурсивны; ссылка защищает путь и всё замыкание ([GC roots](https://nix.dev/manual/nix/stable/package-management/garbage-collector-roots)). В тезисе: «the generations are roots of the garbage collector» ([§2](https://edolstra.github.io/pubs/phd-thesis.pdf)).

`nix-env --delete-generations`: `3 4 8` — конкретные; `old` — все кроме текущей (включая более новые после rollback); `+N` — последние N; `Nd` — старше N дней, оставив одну старую. «Periodically deleting old generations is important to make garbage collection effective» ([delete-generations](https://nix.dev/manual/nix/stable/command-ref/nix-env/delete-generations)).

### 1.5 Flakes и flake.lock

Flake — `flake.nix` с `inputs`/`outputs`, experimental ([experimental-features](https://nix.dev/manual/nix/stable/development/experimental-features)). `flake.lock` создаётся при первом вызове, пинит транзитивные входы; `follows` переиспользует зависимость (Home Manager → nixpkgs). Pure mode изолирует от хоста и незакоммиченных файлов ([nix.dev/flakes](https://nix.dev/concepts/flakes)).

Реальный узел:

```json
{
  "nodes": {
    "nixpkgs": {
      "locked": {
        "lastModified": 1794386569,
        "narHash": "sha256-W60urNAgQVS8bhNWH0bQsYoiagds8m38oTDUjEOM9FE=",
        "rev": "d4f25a3e562008648d45bcf2d70bcc7422cad84e",
        "type": "tarball",
        "url": "https://releases.nixos.org/.../nixexprs.tar.zst"
      },
      "original": {
        "type": "tarball",
        "url": "https://channels.nixos.org/nixos-unstable/nixexprs.tar.zst"
      }
    }
  },
  "root": "root",
  "version": 7
}
```

([flake.lock](https://raw.githubusercontent.com/NixOS/nix/master/flake.lock))

Уроки: `original` — что просили, `locked` — что получили; `narHash` — хеш нормализованного дерева, не tar; pure mode не гарантирует репро; flakes критиковали за «trying to solve too many problems at once and at the wrong abstraction layer», проблемы versioning/composability и экспериментальный статус без принятого RFC ([nix.dev/flakes](https://nix.dev/concepts/flakes)).

### 1.6 Module system: mkIf, mkMerge, приоритеты

Точные значения из `lib/modules.nix`:

```nix
defaultOverridePriority = 100;
mkOverride = priority: content: { _type = "override"; inherit priority content; };
mkDefault = mkOverride 1000;
mkForce   = mkOverride 50;
mkOrder   = priority: content: { _type = "order"; inherit priority content; };
mkBefore  = mkOrder 500;
mkAfter   = mkOrder 1500;
```

([lib/modules.nix](https://raw.githubusercontent.com/NixOS/nixpkgs/master/lib/modules.nix))

`mkIf cond def` добавляет definition только при истине; `mkMerge [ ... ]` объединяет наборы; тип опции определяет слияние (`listOf` конкатенирует, `str` запрещает несколько definitions, `attrsOf` сливает атрибуты). При равном приоритете и немассивном типе — ошибка «The option ... has conflicting definition values»; `mkForce` (50) побеждает обычное (100) и `mkDefault` (1000) ([deep-dive](https://nix.dev/tutorials/module-system/deep-dive)).

Почему спорно: конфиг — ленивый Тьюринг-полный язык; «кто переопределил» не видно локально; приоритеты — глобальная невидимая шина; «низкое число = сильнее» неинтуитивно; документация `_module.args` «incomplete and out of date» ([deep-dive](https://nix.dev/tutorials/module-system/deep-dive)).

**Вывод:** не тащить приоритеты и `mkForce`. Слои — явные (`default < profile < user < workspace < override`), конфликт — ошибка, а не «кто сильнее по числу».

### 1.7 nixos-rebuild: test / switch / boot

- `switch` — собрать, сделать дефолтом, применить live;
- `test` — применить live, **не** делать дефолтом; «if it breaks the system, you can just reboot to get back to a working configuration»;
- `boot` — сделать дефолтом, но применить после reboot;
- `build` — только собрать ([NixOS manual](https://nixos.org/manual/nixos/stable/#sec-changing-config)).

| NixOS | FastForm | Смысл |
|---|---|---|
| `build` | `fastform build` | материализовать generation |
| `test` | `fastform try` | активировать до перезапуска |
| `switch` | `fastform switch` | активировать и сделать текущей |
| `boot` | `fastform stage` | применить при следующем старте |
| `--rollback` | `fastform rollback` | переключить указатель |

### 1.8 Binary caches

Substituter — «additional store from which Nix can obtain store objects instead of building them» ([глоссарий](https://nix.dev/manual/nix/stable/glossary)). Клиент проверяет кеш, потом собирает; `substituters`/`trusted-public-keys` — в `nix.conf` ([conf-file](https://nix.dev/manual/nix/stable/command-ref/conf-file)); подпись — `nix store sign --key-file ...` ([nix store sign](https://nix.dev/manual/nix/stable/command-ref/new-cli/nix3-store-sign)). Для FastForm: CDN с prebuilt артефактами — оптимизация доставки, не сборка.

### 1.9 Цена воспроизводимости

| Механизм | Что даёт | Цена |
|---|---|---|
| Явные inputs | нет необъявленных зависимостей | дисциплина; сложные скрипты |
| Input-addressed | side-by-side, O(1) rollback | пересборка при любом входе |
| Sandbox + очистка env | защита от impurity | патчи toolchain, ломаются configure |
| Fixed-output | контроль внешних артефактов | обновлять хеши |
| Content-addressed | меньше пересборок | experimental, сложнее |
| Lock | повторяемость | коммит, merge-конфликты |
| Binary cache | скорость | доверие ключам, доступность |
| GC roots | откат + уборка | диск, сложность «что удалять» |

Тезис: Nix не может запретить builder'у вызвать `/usr/bin/gcc`; контрмеры — очистка env, патчи GCC/ld, запрет путей вне store ([§7.1.3](https://edolstra.github.io/pubs/phd-thesis.pdf)). Репро-сборка — режим эксплуатации, не бесплатное свойство.

### 1.10 Где Nix ломается

- Большие замыкания: в примере тезиса 130 МБ исходников и 357 МБ результатов ([§2.6](https://edolstra.github.io/pubs/phd-thesis.pdf)).
- Flakes годами experimental, раскол сообщества (Determinate Systems vs Lix) ([nix.dev/flakes](https://nix.dev/concepts/flakes)).
- Сложность module system и ошибок eval; плохой UX для не-разработчика.
- Иммутабельность гарантирует байты, но не поведение: нужны sandbox, permissions, health.

## 2. Что переносимо, что избыточно

### 2.1 Таблица

| Механизм | Брать? | В FastForm | Почему |
|---|---|---|---|
| Content-addressed store | **Да** | `store/blake3/<hash>/` | дедуп, целостность, side-by-side |
| Lock | **Да** | `fastform.lock` | репро без Nix-языка |
| Generations | **Да** | `profiles/default/generations/N` | атомарный откат |
| Атомарный указатель | **Да** | symlink / rename / IDB tx | защита от half-state |
| GC roots | **Да, упрощённо** | current, last-good, pinned | диск не растёт |
| Safe mode | **Да** | флаг + crash counter | восстановление |
| Binary cache | **Да, CDN** | подписанный index + artifacts | скорость, offline |
| Fixed-output hash | **Да** | hash артефакта | проверка загрузки |
| Derivations | **Нет** | — | плагины — готовые артефакты |
| Сборка на устройстве | **Нет** | — | iOS запрещает, toolchain тяжёлый |
| Nix language | **Нет** | TOML/JSON + схема | конфиг не программа |
| Module system / mkForce | **Нет** | явные слои + ошибка | непонятно пользователю |
| Input-addressed | **Нет** | hash содержимого | не нужны rebuild-пути |
| Полные замыкания | **Частично** | зависимости плагинов | размеры |
| Activation scripts | **Адаптировать** | идемпотентные шаги + health | Nix-активация не транзакционна |
| `test/boot/switch` | **Да** | `try/stage/switch` | три режима UX |
| Profiles | **Да** | один на MVP | несколько позже |

### 2.2 Проблема: конфиг стал языком

Симптомы, которые нельзя тащить: ленивое вычисление и рекурсия («infinite recursion encountered»); глобальные приоритеты (`mkForce` меняет поведение в другом модуле); нетипизированные аттрибуты; слабый IDE/валидатор; смешение конфига и логики. Для FastForm: **конфиг — данные**. Схема + типы + валидатор + миграции схемы. Условность — не `if`, а поля (`enabled`, `platforms`, `profiles`) и preset'ы.

### 2.3 80/20

**20%, дающие 80%:** CAS-store (BLAKE3); lock с точными версиями/хешами/зависимостями; immutable generation + атомарный указатель; `last-good` + safe mode + auto-rollback; keep-last-N GC; подпись артефактов и индекса; один профиль.

**Не делать на MVP:** свой язык конфигурации; сложный resolver (PubGrub позже); несколько версий одного плагина; сборку на устройстве; Nix-derivations/narinfo; multi-user store/daemon.

## 3. Аналоги

### 3.1 Сводная таблица

| Система | Что версионируется | Механизм | Откат | Урок |
|---|---|---|---|---|
| Cargo | crates | `Cargo.toml` + `Cargo.lock` (точные версии, git rev) | `cargo update --precise` | intent/resolution; lock в VCS |
| pnpm | npm-пакеты | `pnpm-lock.yaml`, SRI `integrity`, schema | `--frozen-lockfile` | хеш содержимого |
| VS Code Profiles | settings, extensions | именованные профили, `.code-profile` | переключение | UX «наборов» |
| VS Code ext | плагины | `engines.vscode`, highest version | disable/uninstall | range совместимости |
| Chrome | расширения | `update_url` + XML, version 1–4 ints | disable/remove | pull-обновления |
| Firefox | расширения | подпись AMO, `strict_min/max_version` | disable/remove | подпись как gate |
| Flatpak | apps/runtimes | runtime-платформа, branches, static permissions | ограничен | shared runtime + sandbox |
| Homebrew | formulae | `pin/unpin`, старые удаляются | downgrade вручную | pin ≠ rollback |
| OCI | образы | digest `sha256:...`, size | pull старый digest | контентная адресность |
| Bazel | внешние репо | `MODULE.bazel.lock` | lock в VCS | lock пинит вычисление |
| Guix | пакеты/система | `channels.scm` с commit; time-machine; inferiors | time-machine | канал = commit |
| Home Assistant | apps | image + `config.yaml` (`version`, `slug`, `schema`, `map`) | backup/restore | манифест + контейнер |
| Obsidian | плагины | `manifest.json`, Restricted Mode, manual update | disable/uninstall | safe mode по умолчанию |
| Figma | плагины | `manifest.json` (`id`, `api`, `permissions`, `networkAccess`) | republish/disable | api не автоапгрейдится |
| Android A/B | OTA | два слота, bootable/successful | авто-возврат | trial boot |
| Kubernetes | pod | liveness/readiness/startup probes | restart/remove | health как критерий |
| Node-API | addons | ABI-stable, `NAPI_VERSION` | — | версия API, не хоста |

### 3.2 Cargo и pnpm: lock — результат

Cargo: `Cargo.toml` — «describing your dependencies in a broad sense», `Cargo.lock` — «exact information about your dependencies», включая git SHA; lock имеет высший приоритет; «When in doubt, check `Cargo.lock` into the version control system» ([guide](https://doc.rust-lang.org/cargo/guide/cargo-toml-vs-cargo-lock.html)). Cargo унифицирует semver-совместимые версии; несовместимые дают две копии, но типы из них — разные типы; «The resolver's algorithm does not currently attempt to 'deduplicate' in this situation»; open-ended ranges вроде `>=0.6` не рекомендуются ([resolver](https://doc.rust-lang.org/cargo/reference/resolver.html)).

pnpm: `lockfileVersion` описывает схему; `integrity` — SRI-хеш тарбола; `--frozen-lockfile` падает при расхождении; revisions позволяют registry заменять пакет, сохраняя версию ([pnpm](https://pnpm.io/lockfile)).

**Урок:** lock детерминирован, версионирован по схеме, проверяется в CI; `fastform.lock` — `lock_version`, `config_hash`, точные версии и хеши.

### 3.3 VS Code: профили, engines, bisect

Профиль — «sets of customizations»: settings, extensions, keybindings, snippets, tasks, MCP, UI layout; ассоциируется с папкой/workspace; экспорт `.code-profile` или secret gist ([profiles](https://code.visualstudio.com/docs/configure/profiles)). `engines.vscode` — диапазон: `^1.8.0` = «1.8.0 и далее»; обновление до высшей доступной; только `major.minor.patch`, pre-release флагом ([publishing](https://code.visualstudio.com/api/working-with-extensions/publishing-extension)). `extensionDependencies`/`extensionPack` — зависимости и наборы ([manifest](https://code.visualstudio.com/api/references/extension-manifest)).

Extension Bisect — «Just like git-bisect, but for VS Code extensions»; первый раунд отключает все, затем делит пополам, `O(log N)`; расширения в отдельном процессе, падение не роняет редактор ([bisect](https://code.visualstudio.com/blogs/2021/02/16/extension-bisect)). Settings Sync синхронизирует settings, keybindings, extensions, snippets, UI state и tasks между устройствами через GitHub/Microsoft-аккаунт, с выбором категорий; это удобный UX «набора», но без lock, хешей и атомарного отката ([settings sync](https://code.visualstudio.com/docs/configure/settings-sync)).

**Урок:** нужен не только safe mode, но и автоматический поиск проблемного плагина.

### 3.4 Chrome и Firefox: pull и подпись

Chrome: `update_url` → XML `gupdate` с `appid`, `updatecheck codebase`, `version`; «The new package must be signed with the same private key as the installed copy»; version — 1–4 целых 0–65535, отсутствующие = 0, сравнение слева направо; автообновление, если published version больше ([host on linux](https://developer.chrome.com/docs/extensions/how-to/distribute/host-on-linux), [version](https://developer.chrome.com/docs/extensions/reference/manifest/version)). Permissions вызывают предупреждения; `activeTab` — временный доступ, `tabs` часто не нужен ([permissions](https://developer.chrome.com/docs/extensions/reference/permissions-list)). Web Store: review, deferred publish, 30 дней на публикацию; процентного staged rollout в документации страницы публикации нет ([publish](https://developer.chrome.com/docs/webstore/publish)).

Firefox: «Extensions and themes need to be signed by Mozilla before they can be installed in release and beta versions»; self-distributed (unlisted) тоже подписываются, обновления — на разработчике; `strict_min_version`/`strict_max_version`; `update_url` только https; automated validation + возможный manual review; подпись не «одобрение» поведения ([signing](https://extensionworkshop.com/documentation/publish/signing-and-distribution-overview/), [MDN](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/manifest.json/browser_specific_settings)).

**Урок:** подпись обязательна, но не заменяет runtime-изоляцию и permissions.

### 3.5 Flatpak: runtime и permissions

Runtime — «integrated environment providing basic utilities needed for a Flatpak application to work»; приложение зависит от runtime ([introduction](https://docs.flatpak.org/en/latest/introduction.html)). Sandbox по умолчанию: нет сети и host, только `~/.var/app/$FLATPAK_ID` и runtime-dir, D-Bus фильтруется; permissions статические в `finish-args` (`--filesystem`, `--share=network`, `--device`, `--socket`); portals — предпочтительный путь; обновления дельтами; подпись коммитов GPG рекомендуется ([sandbox](https://docs.flatpak.org/en/latest/sandbox-permissions.html), [builder](https://docs.flatpak.org/en/latest/flatpak-builder.html)).

**Урок:** permissions декларативны и видны до установки; не запрашивать «когда понадобится».

### 3.6 Остальные: коротко

- **Homebrew:** `brew pin/unpin`; `brew upgrade` удаляет старые версии; downgrade/rollback процедуры нет ([FAQ](https://docs.brew.sh/FAQ)). Pin ≠ rollback.
- **OCI:** descriptor `mediaType`/`digest`/`size`; digest — content identifier; проверять байты против digest; MUST SHA-256 ([descriptor](https://github.com/opencontainers/image-spec/blob/main/descriptor.md)).
- **Bazel:** `MODULE.bazel.lock` хранит результат resolution + extension evaluation, хеши registry, yanked-версии; lock специфичен для версии Bazel ([lockfile](https://bazel.build/external/lockfile)). Lock пинит вычисление.
- **Guix:** `guix describe -f channels > channels.scm` сохраняет commit'ы; `guix pull -C` / `time-machine`; inferiors — «technology preview», отдельный Guix-процесс, позволяет смешивать пакеты из разных ревизий ([Replicating](https://guix.gnu.org/manual/en/html_node/Replicating-Guix.html), [Inferiors](https://guix.gnu.org/manual/en/html_node/Inferiors.html)). Канал = pinned commit.
- **Home Assistant:** `config.yaml` (`name`, `version`, `slug`, `arch`, `image`, `options`, `schema`, `ingress`, `privileged`, `map`); `version` = тег образа; `schema` валидирует options и строит форму; неизвестные ключи игнорируются ([configuration](https://contributors.home-assistant.io/apps/reference/configuration/)). Supervisor ставит/обновляет/бэкапит ([apps](https://contributors.home-assistant.io/apps/)).
- **Obsidian:** `manifest.json` (`id`, `version`, `minAppVersion`, `isDesktopOnly`); Restricted Mode по умолчанию; «community plugins don't update automatically»; disable без uninstall; предупреждение о third-party коде ([manifest](https://docs.obsidian.md/Reference/Manifest), [plugins](https://obsidian.md/help/community-plugins)).
- **Figma:** `id` назначается Figma и ключ публикации; `api` не автоапгрейдится; `permissions` (`currentuser`, `activeusers`, `fileusers`, `payments`, `teamlibrary`); `networkAccess` allowlist, `["none"]`/`["*"]`, список виден в Community ([manifest](https://developers.figma.com/docs/plugins/manifest/)).
- **Android A/B:** два слота, `bootable`/`successful`, `boot_control` HAL; при неудаче «the device will reboot back into the old partition and remains usable»; цена — два набора разделов; streaming ~100 KiB метаданных ([A/B](https://source.android.com/docs/core/ota/ab)). Лучший аналог trial generation.
- **Kubernetes probes:** liveness → restart; readiness → убрать из endpoints; startup → отключает остальные до успеха; `failureThreshold` обычно 3 ([probes](https://kubernetes.io/docs/tasks/configure-pod-container/configure-liveness-readiness-startup-probes/)).
- **Node-API:** ABI-stable, `NAPI_VERSION`, хост поддерживает диапазон; выбирать минимальную достаточную версию ([N-API](https://nodejs.org/api/n-api.html)).
- **Android API:** `minSdkVersion`/`targetSdkVersion`; ниже min установка запрещена ([uses-sdk](https://developer.android.com/guide/topics/manifest/uses-sdk-element)).

## 4. Безопасность и отказоустойчивость

### 4.1 Модель отказа

| Отказ | Защита |
|---|---|
| Плагин падает при старте | trial + auto-rollback |
| Плагин зависает | watchdog, timeout, quarantine |
| Портит документ | sandbox, undo, document snapshots |
| Крадёт данные | capabilities, permissions, network allowlist |
| Обновление несовместимо | lock, staged rollout, rollback |
| Повреждённый артефакт | hash + signature |
| Миграция падает | snapshot + restore |
| Диск заполнен | GC, size limits, preflight |

### 4.2 Safe mode

Четыре входа: явный (`--safe-mode`, пункт меню, web `?safe=1`); жест (Shift при старте, двойной тап по логотипу); автоматический (2 неудачных запуска); из recovery UI («Disable last plugin», «Rollback», «Open logs»). В safe mode — только `core.*` из `last-good`, сторонние отключены, сеть запрещена, доступны экспорт документа/диагностики, rollback, disable, repair.

Счётчик крашей — **вне generation**: `state/boot.json`. Иначе откат обнулит счётчик и цикл «краш → откат → краш» будет бесконечным (вывод из анализа; Android A/B решает это атрибутом `successful` вне OTA-пакета).

### 4.3 Trial activation и auto-rollback

```
1. boot.json = { generation: N, status: "trial", attempt: K }
2. current -> N (атомарно)
3. launch generation N
4. init plugins с таймаутами
5. self-test / пустой документ / кадр
6. OK: boot.json = { generation: N, status: "good", attempt: 0 }
7. fail: current -> last-good; attempt++; attempt >= 2 -> safe mode
```

Маркер trial пишется **до** переключения указателя; иначе краш между swap и записью оставит неизвестное состояние.

### 4.4 Staged rollout

Google Play: staged rollout по процентам; проценты недоступны для первого релиза; история halt/resume/serve ([Play](https://support.google.com/googleplay/android-developer/answer/9859348)). Chrome Web Store в документации публикации процентный rollout не описывает — только review, deferred publish и 30-дневное окно ([publish](https://developer.chrome.com/docs/webstore/publish)).

Для FastForm: канал `stable` → 1% → 5% → 25% → 100%, пауза и автостоп по crash rate; выборка по hash `install_id`; откат — канал обратно + новый lock. На MVP достаточно canary-канала.

### 4.5 Подписи и checksums

| Схема | Модель | Плюсы | Минусы | Когда |
|---|---|---|---|---|
| SHA-256/BLAKE3 | целостность | дёшево, везде | не аутентифицирует | всегда, CAS |
| Minisign | Ed25519, offline | простой формат, малый код | нет revocation/expiry | MVP, авторы |
| Sigstore | keyless OIDC + Rekor | нет долгих ключей, прозрачный лог | нужен интернет/доверие | CI, store |
| GPG | web of trust | привычно | UX, ключи | Flatpak-репо |

Minisign: Ed25519; подпись покрывает `signature || trusted_comment`; `untrusted_comment` изменяем, `trusted_comment` — нет; pre-hash Blake2b-512 по умолчанию ([minisign](https://jedisct1.github.io/minisign/)). Sigstore: Fulcio выдаёт короткоживущий сертификат по OIDC, Rekor — append-only лог; проверка включает подпись, identity, цепочку и proof of inclusion; гарантия «comes from its expected source and has not been tampered with», но не «код безопасен» ([sigstore](https://docs.sigstore.dev/about/overview/)).

**Рекомендация:** BLAKE3 для CAS + minisign для артефактов и индекса на MVP; sigstore — опционально в CI. Подпись индекса обязательна, иначе подменят список версий.

### 4.6 Permissions, sandbox, malware

Chrome: permissions → предупреждения; `activeTab` — временный доступ; `tabs` часто не нужен ([permissions](https://developer.chrome.com/docs/extensions/reference/permissions-list)). Flatpak: статические `finish-args`, portals, D-Bus filtering ([sandbox](https://docs.flatpak.org/en/latest/sandbox-permissions.html)). Figma: `networkAccess` allowlist ([manifest](https://developers.figma.com/docs/plugins/manifest/)).

Capability-модель FastForm:

```toml
capabilities = [
  "canvas.brush", "canvas.input.stylus",
  "document.read", "document.write",
  "storage.own", "network:api.example.com", "clipboard.write",
]
```

Правила: проверка при активации generation, а не в рантайме; UI показывает до установки; повышение прав — новая generation + подтверждение; `storage.own` всегда, но только свой namespace; network — allowlist, не «весь интернет».

Malware/review: Chrome/Firefox — review и automated validation ([signing](https://extensionworkshop.com/documentation/publish/signing-and-distribution-overview/)); Obsidian — предупреждение и Restricted Mode ([plugins](https://obsidian.md/help/community-plugins)). Для FastForm на MVP: курируемый индекс + подпись, блок-лист по хешу, «report plugin», сканирование артефактов.

### 4.7 Модель угроз

| Угроза | Мера |
|---|---|
| Подменённый артефакт | hash + signature |
| Вредоносный плагин | review, capabilities, sandbox |
| Кража документа | `document.read` с согласия |
| Плагин ломает старт | trial + rollback + safe mode |
| Обновление ломает документ | lock, staged rollout, document versioning |
| Supply chain автора | 2FA, подпись, scoped tokens |
| Кража signing key | offline key, rotation, transparency log |
| Потеря данных при uninstall | keep data by default, export |

## 5. Разрешение зависимостей

### 5.1 SemVer

`MAJOR` — несовместимые изменения, `MINOR` — совместимые добавления, `PATCH` — исправления; опубликованная версия неизменяема; `0.y.z` нестабилен; pre-release ниже обычной; build metadata игнорируется ([semver.org](https://semver.org/)). SemVer **не** гарантирует поведенческую совместимость, совместимость данных, производительность и честность автора. Для документов нужна отдельная версия формата.

### 5.2 PubGrub / SAT

PubGrub — «high performance version resolution algorithm with good error messages»; «a SAT solver using conflict-driven clause learning»; used by uv, designated replacement for Cargo's solver; другие реализации — Dart, Bundler, Poetry ([pubgrub](https://github.com/pubgrub-rs/pubgrub)). Объясняет конфликт цепочкой зависимостей, не экспоненциален на типичных графах. На MVP не нужен: один уровень зависимостей и точные версии в lock. Если появятся транзитивные — брать готовую реализацию.

### 5.3 Дубликаты, diamond, peer

| Проблема | Пример | Решения | Кто |
|---|---|---|---|
| Diamond | A→C^1, B→C^2 | обновить A/B; две версии C; adapter | Cargo, Guix inferiors |
| Duplicate same major | A→C^1.2, B→C^1.5 | унифицировать на C^1.5 | Cargo, npm |
| Peer dependency | плагин требует host API | `engines`/`peerDependencies` | npm, VS Code |
| Singleton service | один global | один экземпляр + capability | VS Code, Obsidian |
| ABI/type identity | две версии Rust-крейта | нельзя смешивать типы; adapter | Cargo warning |

Cargo: semver-совместимые унифицируются; несовместимые — две копии, но «types … can cause problems»; `cargo tree -d`, `cargo update --precise` ([resolver](https://doc.rust-lang.org/cargo/reference/resolver.html)). npm: `peerDependencies` с npm 7 ставятся по умолчанию, рекомендуются широкие диапазоны; `peerDependenciesMeta.optional`; `overrides` только в корне ([package.json](https://docs.npmjs.com/cli/v10/configuring-npm/package-json)).

### 5.4 «A требует API 2, B — API 1»

| Стратегия | Плюсы | Минусы | Когда |
|---|---|---|---|
| Один экземпляр, backward-compatible | просто | legacy живёт вечно | major редко |
| Side-by-side versions | чисто | дорого, два набора тестов | Cargo/Guix |
| Adapter/facade | один хост, старые работают | адаптер надо поддерживать | рекомендуется |
| Отказ + миграция | минимум кода | ломает пользователей | плагин заброшен |

Для FastForm (совпадает с R1): **хост-API — монотонный `api_level`** (целое), не semver; внутри — только добавления; новый major — `api_epoch` и два адаптера; `capabilities` — для опциональных фич; semver-диапазоны — только для зависимостей между плагинами.

```toml
# plugin A
api_level = 6
requires = [{ id = "core.stroke-engine", range = "^1.2" }]
# plugin B (старый)
api_level = 4
# host api_epoch=2 supports levels 1..6; for B enables adapter_v4
```

### 5.5 Детерминизм разрешения

Сортировка пакетов по `id`; фиксированный порядок источников (lock → local → channel); «highest version» с tie-breaker по `id`; lock пишет результат всегда; `--frozen` в CI — ошибка при расхождении, не пересчёт. Дешёвая страховка от «у меня работает, у тебя нет».

## 6. Манифесты и артефакты

### 6.1 Манифест плагина

```toml
schema = 1

[plugin]
id = "ink.brush.pencil"
name = "Pencil brush"
version = "2.3.1"
api_level = 6
min_host = "0.9.0"
license = "MIT"
authors = ["Studio Example <dev@example.com>"]
entry = "plugin.wasm"
platforms = ["wasm32-wasip2", "aarch64-apple-ios", "x86_64-unknown-linux-gnu"]
description = "Pressure-sensitive pencil with tilt."

capabilities = ["canvas.brush", "canvas.input.stylus", "storage.own"]

[permissions]
network = []                 # allowlist; [] = no network
filesystem = ["$DATA"]       # only own data namespace
clipboard = false

[[dependencies]]
id = "core.stroke-engine"
range = "^1.2"

[[optional_dependencies]]
id = "ai.upscale"
range = "^0.4"

[assets]
brushes = "assets/brushes/"
thumbnails = "assets/thumbs/"

[build]
target = "wasm32-wasip2"
profile = "release"

[signature]
scheme = "minisign"
key_id = "A1B2C3D4E5F60718"
public_key = "RWQ...base64..."
```

| Поле | Зачем | Аналог |
|---|---|---|
| `id` | стабильная идентичность | Obsidian `id`, Figma `id`, Chrome appid |
| `version` | версия артефакта | semver |
| `api_level` | совместимость с хостом | Figma `api`, Node-API `NAPI_VERSION` |
| `min_host` | минимальная версия приложения | Obsidian `minAppVersion` |
| `platforms` | где запускается | Flatpak `arch`, VS Code `--target` |
| `entry` | точка входа | VS Code `main`, Figma `main` |
| `capabilities` | что регистрирует | Figma/Chrome permissions |
| `permissions` | к чему доступ | Flatpak `finish-args` |
| `dependencies` | зависимости от плагинов | VS Code `extensionDependencies` |
| `assets` | ресурсы | Home Assistant files/map |
| `signature` | аутентичность | Chrome/Firefox signing |

### 6.2 Lock-файл

```toml
# fastform.lock — generated; do not edit
lock_version = 1
generated_by = "fastform 0.9.0"
config_hash = "blake3:6f1c0e..."

[[channel]]
id = "stable"
url = "https://plugins.fastform.dev/stable/index.json"
index_hash = "blake3:8a2b..."
index_signature = "minisign:..."

[[package]]
id = "ink.brush.pencil"
version = "2.3.1"
api_level = 6
min_host = "0.9.0"
source = "https://cdn.fastform.dev/plugins/ink.brush.pencil/2.3.1/plugin.tar.zst"
artifact_hash = "blake3:9f2c..."
tree_hash = "blake3:4d71..."
size = 842137
platforms = ["wasm32-wasip2", "aarch64-apple-ios"]
capabilities = ["canvas.brush", "canvas.input.stylus", "storage.own"]
dependencies = [
  { id = "core.stroke-engine", version = "1.2.4", tree_hash = "blake3:..." },
]
signature = { scheme = "minisign", key_id = "A1B2C3D4E5F60718", sig = "..." }
yanked = false

[[package]]
id = "core.stroke-engine"
version = "1.2.4"
api_level = 1
source = "builtin:core"
artifact_hash = "blake3:..."
tree_hash = "blake3:..."
size = 0
platforms = ["*"]
capabilities = ["core.stroke"]
dependencies = []
signature = { scheme = "builtin" }
```

Отличия от `flake.lock`: `source`/`artifact_hash`/`tree_hash` вместо `original`/`locked`; `config_hash` фиксирует настройки; `index_hash` защищает индекс; `yanked` помнит отозванную версию.

### 6.3 Конфиг

```toml
schema = 1
host = ">=0.9.0"

[profile.default]
description = "Daily driver"
extends = []                    # явные слои, без приоритетов

[[plugin]]
id = "ink.brush.pencil"
version = "^2.3"               # диапазон; lock решит точную
source = "channel:stable"
enabled = true

[plugin.config]
size = 3.5
pressure = true
tilt = true

[[plugin]]
id = "tool.eraser"
version = "1.4.2"
source = "channel:stable"
enabled = true

[[plugin]]
id = "ai.background-remove"
version = "0.3.0"
source = "local:./dev/ai-bg"
enabled = false                 # выключен, но остаётся в lock и данных

[settings]
theme = "system"
autosave_sec = 30
```

Правила: `enabled=false` не удаляет плагин из lock/данных; `source` — `channel:`, `local:`, `file:`, `https:`; на iOS только `builtin:`; `extends` — явные слои, конфликт имён — ошибка; неизвестные поля — ошибка (в отличие от HA).

### 6.4 Артефакт

```
plugin.tar.zst
├── plugin.toml
├── plugin.wasm
├── assets/{brushes,thumbs}/
├── LICENSE
├── CHANGELOG.md
└── SHA256SUMS
```

Детерминизм упаковки: отсортированные пути; фиксированный `mtime`/`uid`/`gid`/`mode`; без symlink'ов наружу; без absolute paths; zstd; для iOS/web при необходимости zip (лучше tar.zst + распаковка в WASM/JS). zstd -1 на Silesia: ratio 2.896 против 2.743 у zlib -1, сжатие 510 МБ/с против 105, распаковка 1550 против 390 МБ/с ([zstd](https://github.com/facebook/zstd)).

### 6.5 CAS и два хеша

1. **`artifact_hash`** — BLAKE3 сжатого файла: CAS загрузки, дедуп, range-запросы.
2. **`tree_hash`** — BLAKE3 канонического несжатого tar (сортировка, без mtime/uid): логическая идентичность; пересжали — хеш тот же.

Подпись покрывает `plugin.toml` + `tree_hash`, не `artifact_hash`. `artifact_hash` проверяется при скачивании, `tree_hash` — после распаковки.

```
store/
└── blake3/
    ├── 9f/2c.../                 # artifact_hash
    │   ├── artifact.tar.zst
    │   └── meta.json             # tree_hash, size, source, signature
    └── 4d/71.../                 # tree_hash (распакованное дерево)
        ├── plugin.toml
        ├── plugin.wasm
        └── assets/
```

### 6.6 Размеры и инкрементальные обновления

| Компонент | Типичный размер | Комментарий |
|---|---|---|
| Ядро | 8–20 МБ | Rust + WASM + UI |
| Кисть | 100–800 КБ | WASM + ассеты |
| Инструмент | 200 КБ–2 МБ | логика + иконки |
| AI-плагин | 2–50 МБ | модель/токенайзер отдельно |
| Шрифт/кисти | 1–20 МБ | ассеты |
| Generation manifest | 5–50 КБ | метаданные |

Для плагинов < 2 МБ — полная загрузка; для > 10 МБ — content-defined chunking (64–256 КБ), манифест перечисляет `chunk_hash`, качаются отсутствующие; альтернатива — zstd dictionary. Flatpak использует delta updates и дедупликацию ([introduction](https://docs.flatpak.org/en/latest/introduction.html)).

## 7. Данные плагинов

### 7.1 Namespace

```
data/plugins/ink.brush.pencil/
├── meta.json
├── db.sqlite
├── blobs/<sha256>
└── exports/
```

```json
{
  "plugin_id": "ink.brush.pencil",
  "data_schema": 3,
  "min_reader_schema": 2,
  "last_writer_version": "2.3.1",
  "created_at": "2026-01-10T12:00:00Z",
  "updated_at": "2026-11-14T09:30:00Z"
}
```

Плагин видит только свой namespace; `storage.own` всегда; общие данные — через capabilities; blob'ы по хешу; лимит на плагин (например, 500 МБ) и общий.

### 7.2 Схема и миграции

```toml
[data]
schema = 3
min_reader_schema = 2
migrations = ["m001_init.sql", "m002_add_pressure.sql", "m003_rename.sql"]
```

```
1. meta.data_schema == target -> ничего
2. > target -> downgrade (см. 7.4)
3. snapshot (SQLite backup API / copy)
4. BEGIN IMMEDIATE
5. применить миграции по порядку
6. PRAGMA user_version = target
7. COMMIT; fsync
8. атомарно обновить meta.json
9. удалить snapshot старше 3 последних
```

`PRAGMA user_version` — application-defined integer, SQLite его не интерпретирует; `schema_version` — внутренний счётчик SQLite, для миграций не использовать ([pragma](https://www.sqlite.org/pragma.html)). Online backup API даёт консистентный снапшот: «the destination a bit-wise identical copy of the source database as it was when the copying commenced» ([backup](https://www.sqlite.org/backup.html)); альтернатива — `VACUUM INTO`. Для файлов — manifest с хешами + copy-on-write/hardlink в snapshot.

### 7.3 Удаление

| Режим | Код | Данные | UI |
|---|---|---|---|
| Disable | остаётся | остаются | «Отключить» |
| Uninstall (keep data) | удаляется | остаются, tombstone | «Удалить, сохранить данные» |
| Purge | удаляется | удаляются | «Удалить всё» + подтверждение |

По умолчанию keep data: документ может ссылаться на данные; удаление делает его нечитаемым (вывод из анализа; ср. Obsidian disable без uninstall ([plugins](https://obsidian.md/help/community-plugins))). Tombstone хранит `plugin_id`, `uninstalled_at`, `data_schema`, `size_bytes`; UI показывает размер и кнопку Purge.

### 7.4 Downgrade

Сценарий: generation N+1 обновила плагин до 3.0 и данные до schema 4; откат на N с плагином 2.x, знающим schema 3.

1. **Block + restore snapshot** — если `data_schema > plugin.max_schema`; данные целы, но теряются изменения после миграции.
2. **Read-only/degraded** — плагин открывает данные только на чтение.
3. **Forward-compatible migrations** — 2.x умеет читать schema 4 (expand/contract).
4. **Не откатывать плагин** — generation старая, плагин новый; не настоящий откат.

Рекомендация: snapshot перед каждой миграцией; `min_reader_schema`; при downgrade — restore только с подтверждением («Будут потеряны изменения за 2 дня»); никогда не destructive downgrade без согласия.

### 7.5 Откат generation и данные

**По умолчанию откат generation не откатывает данные.** UI обязан сказать:

> «Поколение 41 восстановлено. Данные плагинов остались на момент последней миграции. Если
> плагин не может открыть данные, восстановить снапшот?»

Опции: checkpoint на каждую generation — дорого; checkpoint только перед миграцией — дёшево и покрывает 90% проблем; документ и данные плагина — разные сущности (документ версионируется отдельно, тема R5).

### 7.6 Экспорт/импорт

```
fastform-export-2026-11-14.zip
├── fastform.toml
├── fastform.lock
├── generations/current/manifest.json
├── data/plugins/...        # опционально
└── README.txt
```

Импорт: проверить lock и подписи; неподдерживаемые платформой плагины — disabled; нет данных — создать пустые; schema новее — предложить обновить приложение или read-only. Это же — перенос на новую машину и баг-репорт.

## 8. Дизайны «store + generations + rollback»

### 8.1 Вариант A: минимальный (MVP)

Для одного разработчика, desktop + web, 10–30 плагинов, без транзитивных зависимостей.

```
~/.fastform/
├── fastform.toml
├── fastform.lock
├── store/blake3/9f/2c.../{artifact.tar.zst,meta.json}
├── profiles/default/
│   ├── generations/000041/
│   │   ├── manifest.json
│   │   └── plugins/ink.brush.pencil -> ../../../../store/blake3/4d/71...
│   ├── generations/000042/
│   ├── current -> generations/000042
│   └── last-good -> generations/000041
├── data/plugins/<id>/
├── state/boot.json
├── cache/downloads/
└── logs/
```

Web (OPFS): `config/`, `store/`, `profiles/default/generations/N/manifest.json`, `profiles/default/current.json`, `data/`, `state/boot.json`. `current.json` пишется через IndexedDB-транзакцию (OPFS `createWritable` не атомарен на всех браузерах).

```rust
fn activate_minimal(cfg: &Config, lock: &Lock, host: &Host) -> Result<GenerationId> {
    let resolved = resolve_flat(cfg, lock, host)?;      // no transitive deps
    let n = next_generation_id()?;
    let tmp = profiles_dir().join(format!(".tmp-{n}"));
    materialize(&resolved, &tmp)?;                      // copy/hardlink from CAS
    validate_manifests(&tmp)?;
    write_manifest(&tmp, &resolved, Status::Trial)?;
    fsync_tree(&tmp)?;
    let final_dir = generations_dir().join(format!("{n:06}"));
    fs::rename(&tmp, &final_dir)?;                      // atomic
    fsync_dir(generations_dir())?;

    write_boot_state(BootState { generation: n, status: Trial, attempt: 0 })?;
    atomic_set_current(n)?;                             // symlink or IDB tx
    launch(host, n)?;

    if health_check(host, Duration::from_secs(5))? {
        write_boot_state(BootState { generation: n, status: Good, attempt: 0 })?;
        atomic_set_last_good(n)?;
        gc_keep_last(5)?;
        Ok(n)
    } else {
        rollback_to_last_good()?;
        Err(Error::ActivationFailed)
    }
}
```

Свойства: materialization атомарна (tmp → rename); pointer swap атомарен; health 5 с, 3 попытки; при краше до `good` startup видит `trial` и откатывает; GC — last 5 + last-good + pinned; зависимостей нет; minisign обязателен для `channel:`, опционален для `local:`.

UX: статус-бар «Gen 42 · 12 plugins»; обновление «Проверка… 2 с» → «Применено» / «Откат: плагин X не запустился»; History с diff (`+ brush 2.3.1`, `- eraser 1.3.0`), Restore/Pin/Delete; safe mode в About и `--safe-mode`. Оценка: 1.5–2.5 тыс. строк Rust на store/lock/generation/GC.

### 8.2 Вариант B: полный (целевой)

Для каталога, сторонних авторов, desktop + web + Android, 100+ плагинов, зависимостей, staged rollout.

Дополнительно: chunked CAS; PubGrub; capability resolver; signed index + pinned publisher keys; несколько профилей; `fastform diff-closures`; startup/readiness/liveness probes + quarantine; data checkpoints; canary/staged rollout; opt-in telemetry по crash rate; `fastform fsck`; export/import; GC с лимитами; API epochs + адаптеры.

```
~/.fastform/
├── config/{fastform.toml,fastform.lock,trusted-keys.toml}
├── store/
│   ├── blake3/<artifact_hash>/{artifact.tar.zst,meta.json}
│   ├── tree/<tree_hash>/{plugin.toml,plugin.wasm,assets/}
│   └── chunks/<chunk_hash>/
├── profiles/
│   ├── default/generations/000042/{manifest.json,plugins/...}
│   ├── default/current -> ...
│   └── default/last-good -> ...
├── data/plugins/<id>/{meta.json,db.sqlite,blobs/}
├── data/snapshots/<id>/<ts>/
├── state/{boot.json,quarantine.json,rollout.json}
├── cache/{downloads,http}/
├── logs/{sessions,crash}/
└── trash/
```

Generation manifest:

```json
{
  "schema": 1, "generation": 42, "profile": "default",
  "created_at": "2026-11-14T09:30:00Z",
  "host": { "version": "0.9.0", "api_level": 6, "api_epoch": 2 },
  "config_hash": "blake3:...", "lock_hash": "blake3:...",
  "packages": [{
    "id": "ink.brush.pencil", "version": "2.3.1",
    "tree_hash": "blake3:...", "api_level": 6, "enabled": true,
    "capabilities": ["canvas.brush","canvas.input.stylus"],
    "config_hash": "blake3:..."
  }],
  "previous": 41, "status": "trial",
  "rollout": { "channel": "stable", "bucket": 17 }
}
```

Алгоритм:

```
1. resolve(config, lock, host): api_level/epoch, PubGrub, capabilities/permissions,
   platforms, подписи индекса и артефактов.
2. build plan: что уже в store (tree_hash), что качать (artifact_hash/chunks).
3. download в cache/downloads/<hash>.part: hash по мере скачивания; mismatch -> удалить.
4. materialize в store/tree/<tree_hash>: tmp -> проверка tree_hash -> rename.
5. materialize generation: manifest.json + plugins/<id> -> store/tree/<hash>; fsync.
6. preflight: загрузить в sandbox, проверить entry/capabilities/версии, self-test 2s/plugin.
7. write boot state trial (до swap).
8. atomic swap current -> N.
9. launch + health: startup (все required), readiness (пустой документ/кадр), liveness (10s).
10. success: good, last-good=N, quarantine clear, GC.
11. failure: current -> last-good, attempt++, safe mode after 2.
```

| Шаг | Атомарность | При краше |
|---|---|---|
| download | `.part` + hash | мусор в cache, GC |
| unpack | tmp + rename | tmp, GC |
| tree store | rename | старый tree цел |
| generation dir | rename | старая generation цела |
| pointer swap | rename symlink / IDB tx | старый или новый |
| boot marker | atomic write | trial/good |
| data migration | SQLite tx + snapshot | snapshot restore |

Размер: 100 плагинов × 0.5 МБ ≈ 50 МБ + ассеты; 5 generations — ~250 КБ манифестов, tree разделяются; data — лимит 500 МБ/плагин; GC keep 5 + last-good + pinned, удалять недостижимое старше 7 дней.

UX: «Обновления» с changelog и permissions diff; «История» timeline + diff + restore + pin; «Здоровье» с последним crash и диагностикой; «Безопасный режим»; «Данные» с размером/purge/export.

### 8.3 Вариант C: «полный Nix» (отвергнут)

Что бы это значило: generation = derivation; сборка плагинов на устройстве/build farm; input-addressed store; module system с приоритетами; binary cache с narinfo; daemon и multi-user store.

Почему нет: плагины — готовые артефакты, а не сборки; iOS запрещает скачивать/исполнять код; Rust ABI нестабилен, динамическая линковка — ловушка (R2); цена Nix (eval, sandbox, purity, module system) не окупается; пользователь не хочет писать Nix. Берём только иммутабельность, CAS, lock, generations, GC roots, подпись и кеш — это вариант B.

### 8.4 Сравнение

| Критерий | A (MVP) | B (полный) | C (Nix-full) |
|---|---|---|---|
| Сложность | низкая | средняя | очень высокая |
| Время до MVP | недели | месяцы | годы |
| Воспроизводимость | lock + hash | + chunks | derivations |
| Зависимости | нет | PubGrub | полный граф |
| Откат | generation | + data snapshots | generation |
| Безопасность | подпись + capabilities | + review/sandbox/rollout | sandbox |
| iOS | config/assets | config/assets | невозможен |
| Диск | минимум | средний | большой |
| Когда | 1 разработчик | продукт с каталогом | не выбирать |

### 8.5 Матрица крашей

| Момент | На диске | При старте |
|---|---|---|
| До скачивания | старый current | normal |
| Во время скачивания | `.part` | удалить, retry |
| После распаковки, до rename | tmp tree | GC |
| После rename tree, до generation | tree без ссылок | GC |
| Во время записи generation | tmp generation | GC |
| После generation, до boot marker | generation без маркера | normal |
| После boot marker, до swap | trial marker | сверить: marker N, current old → сбросить |
| После swap, до health | current N, trial | health/rollback |
| Во время health | current N, trial | health/rollback |
| После good | current N, good | normal |
| Во время миграции | snapshot + tx | restore snapshot |
| Во время GC | частично удалено | manifests — истина, пересчитать |

Инвариант: **generation manifest и boot marker — источники истины; store — кеш, который можно пересобрать.**

## 9. Что это значит для FastForm

### 9.1 MVP

Брать A, но с задельными полями:

1. `fastform.toml` + `fastform.lock`.
2. `store/blake3/<artifact_hash>/` + `store/tree/<tree_hash>/`.
3. Один профиль `default`, generations `000001...`.
4. Атомарный указатель: symlink на desktop, `current.json`/IDB на web/iOS.
5. `last-good` + `boot.json`, auto-rollback после 2 неудачных стартов.
6. Safe mode: флаг/жест + recovery UI.
7. GC: last 5 + last-good + pinned; `fastform gc`.
8. Minisign для channel-плагинов; local — с предупреждением.
9. Данные: namespace, `schema_version`, snapshot перед миграцией, keep data при uninstall.
10. Хост-API: `api_level` + `min_host`; без semver для хоста.
11. Зависимости: только `core.*`; транзитивных нет.
12. `platforms`; на iOS — только `builtin:`.

Чего нет: PubGrub; несколько версий одного плагина; chunked updates; staged rollout; checkpoint на каждую generation; multi-profile; свой язык конфигурации.

### 9.2 Путь расширения

| Этап | Добавить | Триггер |
|---|---|---|
| v0.1 | A | первые 10 плагинов |
| v0.2 | подпись обязательна, индекс, canary | сторонние авторы |
| v0.3 | PubGrub, capability resolver, permissions UI | зависимости плагинов |
| v0.4 | chunked CAS, delta, staged rollout | ассеты > 10 МБ, 100+ плагинов |
| v0.5 | API epochs + адаптеры | первый breaking change API |
| v1.0 | multi-profile, data checkpoints, repair | массовый продукт |

Правило: каждое расширение должно иметь обратный путь; если нет rollback/disable — не готово.

### 9.3 Платформы

| Платформа | Store | Указатель | Плагины | Ограничения |
|---|---|---|---|---|
| macOS | `~/Library/Application Support/FastForm/` | symlink + rename | WASM + native | notarization, sandbox |
| Windows | `%APPDATA%\FastForm\` | `MoveFileEx` + pointer | WASM + native | antivirus, long paths |
| Linux | `~/.local/share/fastform/` | symlink + rename | WASM + native | Flatpak/Snap sandbox |
| Web | OPFS + IndexedDB | IDB transaction | WASM | quota, no symlinks, COOP/COEP |
| iOS/iPadOS | app container | pointer + rename | **только builtin** | 2.5.2, no JIT |
| Android | `filesDir` | rename + pointer | WASM + native | Play policy, scoped storage |

iOS: 2.5.2 — «Apps should be self-contained in their bundles, and may not read or write data outside the designated container area, nor may they download, install, or execute code which introduces or changes features or functionality of the app»; 4.7 разрешает «HTML5 and JavaScript mini apps and mini games, streaming games, chatbots, and plug-ins» при условиях (фильтрация, отчётность, age rating, индекс, запрет расширять native APIs без разрешения) ([guidelines](https://developer.apple.com/app-store/review/guidelines/)). Вывод: на iOS нельзя обещать сторонний store исполняемого кода; можно встроенные плагины, включаемые конфигом, ассеты, declarative content. Generation model там управляет конфигурацией/ассетами, не кодом.

### 9.4 Анти-цели

- Не делать Nix-язык; TOML + схема.
- Не делать `mkForce`; явные слои + ошибка конфликта.
- Не строить плагины на устройстве; только готовые артефакты.
- Не делать dynamic Rust ABI; WASM component / message bus.
- Не обещать plugin store на iOS; только builtin + config/assets.
- Не делать «откат всего» без объяснения данных; код и данные — разные.
- Не auto-update без safe mode; сначала recovery, потом convenience.

### 9.5 Метрики

Время активации generation (< 2 с для 30 плагинов); время отката (< 200 мс); crash-free sessions по generation; доля откатов; размер store/data; время GC; время скачивания/распаковки; число плагинов в quarantine. Без них модель не проверить.

## 10. Открытые вопросы

1. Точная политика iOS по WASM-интерпретатору: 2.5.2/4.7 не дают однозначного ответа; нужна юридическая консультация/App Review pre-submission.
2. Нужны ли транзитивные зависимости плагинов? Возможно, достаточно `core.*` + capabilities.
3. Один store на все профили или store на профиль? Дедуп vs изоляция.
4. Как откатывать данные, если плагин — единственный writer? Контракт read-only или snapshot на каждую generation.
5. Подпись: minisign vs sigstore vs оба. Offline-first → minisign; CI → sigstore.
6. Chunked CAS на MVP? Зависит от размера AI-моделей.
7. Yanked-версии в lock: блокировать обновление, но разрешать работу?
8. Кто владеет миграциями данных — плагин или хост? Плагин знает схему; хост делает snapshot и транзакцию; граница требует спецификации.
9. Как измерять «плагин сломал документ»? Нужны document invariants и проверки после открытия.
10. Нужен ли `fastform try` на web? Нет reboot, но есть reload; trial marker в IDB работает.

## 11. Источники

**Nix/NixOS:** [store-path](https://nix.dev/manual/nix/stable/store/store-path) · [derivation](https://nix.dev/manual/nix/stable/store/derivation) · [store-object](https://nix.dev/manual/nix/stable/store/store-object) · [glossary](https://nix.dev/manual/nix/stable/glossary) · [profiles](https://nix.dev/manual/nix/stable/package-management/profiles) · [nix profile](https://nix.dev/manual/nix/stable/command-ref/new-cli/nix3-profile) · [GC roots](https://nix.dev/manual/nix/stable/package-management/garbage-collector-roots) · [delete-generations](https://nix.dev/manual/nix/stable/command-ref/nix-env/delete-generations) · [nix store gc](https://nix.dev/manual/nix/stable/command-ref/new-cli/nix3-store-gc) · [nix store sign](https://nix.dev/manual/nix/stable/command-ref/new-cli/nix3-store-sign) · [conf-file](https://nix.dev/manual/nix/stable/command-ref/conf-file) · [experimental-features](https://nix.dev/manual/nix/stable/development/experimental-features) · [advanced-attributes](https://nix.dev/manual/nix/stable/language/advanced-attributes) · [flakes](https://nix.dev/concepts/flakes) · [module deep-dive](https://nix.dev/tutorials/module-system/deep-dive) · [lib/modules.nix](https://raw.githubusercontent.com/NixOS/nixpkgs/master/lib/modules.nix) · [NixOS manual](https://nixos.org/manual/nixos/stable/#sec-changing-config) · [rollback.section.md](https://raw.githubusercontent.com/NixOS/nixpkgs/master/nixos/doc/manual/administration/rollback.section.md) · [activation-script.nix](https://raw.githubusercontent.com/NixOS/nixpkgs/master/nixos/modules/system/activation/activation-script.nix) · [flake.lock](https://raw.githubusercontent.com/NixOS/nix/master/flake.lock) · [thesis](https://edolstra.github.io/pubs/phd-thesis.pdf) · [binary cache](https://nix.dev/manual/nix/stable/package-management/binary-cache-substituter).

**Аналоги:** [Cargo guide](https://doc.rust-lang.org/cargo/guide/cargo-toml-vs-cargo-lock.html) · [Cargo resolver](https://doc.rust-lang.org/cargo/reference/resolver.html) · [pnpm](https://pnpm.io/lockfile) · [VS Code profiles](https://code.visualstudio.com/docs/configure/profiles) · [VS Code publishing](https://code.visualstudio.com/api/working-with-extensions/publishing-extension) · [VS Code manifest](https://code.visualstudio.com/api/references/extension-manifest) · [VS Code bisect](https://code.visualstudio.com/blogs/2021/02/16/extension-bisect) · [Chrome update_url](https://developer.chrome.com/docs/extensions/how-to/distribute/host-on-linux) · [Chrome version](https://developer.chrome.com/docs/extensions/reference/manifest/version) · [Chrome permissions](https://developer.chrome.com/docs/extensions/reference/permissions-list) · [Chrome publish](https://developer.chrome.com/docs/webstore/publish) · [Firefox signing](https://extensionworkshop.com/documentation/publish/signing-and-distribution-overview/) · [MDN browser_specific_settings](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/manifest.json/browser_specific_settings) · [Flatpak intro](https://docs.flatpak.org/en/latest/introduction.html) · [Flatpak sandbox](https://docs.flatpak.org/en/latest/sandbox-permissions.html) · [flatpak-builder](https://docs.flatpak.org/en/latest/flatpak-builder.html) · [Homebrew FAQ](https://docs.brew.sh/FAQ) · [OCI descriptor](https://github.com/opencontainers/image-spec/blob/main/descriptor.md) · [Bazel lockfile](https://bazel.build/external/lockfile) · [Guix replicating](https://guix.gnu.org/manual/en/html_node/Replicating-Guix.html) · [Guix inferiors](https://guix.gnu.org/manual/en/html_node/Inferiors.html) · [Home Assistant apps](https://contributors.home-assistant.io/apps/) · [HA config](https://contributors.home-assistant.io/apps/reference/configuration/) · [Obsidian plugins](https://obsidian.md/help/community-plugins) · [Obsidian manifest](https://docs.obsidian.md/Reference/Manifest) · [Figma manifest](https://developers.figma.com/docs/plugins/manifest/) · [Android A/B](https://source.android.com/docs/core/ota/ab) · [Android uses-sdk](https://developer.android.com/guide/topics/manifest/uses-sdk-element) · [Play staged rollout](https://support.google.com/googleplay/android-developer/answer/9859348) · [Kubernetes probes](https://kubernetes.io/docs/tasks/configure-pod-container/configure-liveness-readiness-startup-probes/) · [Node-API](https://nodejs.org/api/n-api.html) · [Windows safe mode](https://support.microsoft.com/en-us/windows/start-your-pc-in-safe-mode-in-windows-92c27cff-db89-8644-1ce4-b3e5e56fe234) · [Emacs options](https://www.gnu.org/software/emacs/manual/html_node/emacs/Initial-Options.html).

**Форматы/безопасность/данные:** [SemVer](https://semver.org/) · [PubGrub](https://github.com/pubgrub-rs/pubgrub) · [npm package.json](https://docs.npmjs.com/cli/v10/configuring-npm/package-json) · [SQLite PRAGMA](https://www.sqlite.org/pragma.html) · [SQLite backup](https://www.sqlite.org/backup.html) · [zstd](https://github.com/facebook/zstd) · [WIT](https://component-model.bytecodealliance.org/design/wit.html) · [Sigstore](https://docs.sigstore.dev/about/overview/) · [minisign](https://jedisct1.github.io/minisign/) · [Apple guidelines](https://developer.apple.com/app-store/review/guidelines/).

**Не подтверждено первоисточником:** автоматическое отключение падающих расширений в Chrome (документация Chromium не найдена; в тексте не используется как факт); процентные шаги staged rollout в Chrome Web Store (страница публикации их не описывает); размеры Flatpak runtime (оценки §6.6 — вывод из анализа); детали CLI `guix time-machine` (страница 403, подтверждено только через «Replicating Guix»).
