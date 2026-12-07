# 42. Как разрабатываем и как проверяем

**Статус:** проект решения, 2026-12-07. Документ не отменяет `FINAL.md`, `design/40`, `design/41`, `plan/50` и `plan/52`; он фиксирует инженерный каркас фазы P: дерево репозитория, границы, контур проверок, режим TDD, правила для агентов и порядок внедрения. Всё, что требует выбора человека, собрано в §10.

**Основание.** Шесть независимых исследований 2026-12-07: `arch-repo` (ограничения и layout), `arch-external` (внешние практики), `checks-static` (статические проверки), `checks-tests` (тесты и пороги), `tdd-practice` (TDD/ATDD), `ai-process` (процесс, CI, защита гейтов). SearXNG MCP во всех сессиях был недоступен (`localhost:8888`, Docker/colima не запущен), поэтому каждый внешний факт агенты сверяли с первоисточником: crates.io API, GitHub raw/API, docs.rs, официальная документация, локальный SDK. Встроенный WebSearch не использовался. Версии ниже — состояние на 2026-12-07; при внедрении они фиксируются в `mise.lock` и `rust-toolchain.toml`.

**Что уже проверено локально:** `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `cargo 1.100.0 (3acc79c0c 2026-11-05)`, Xcode 27.2 (27B52). Корневого `Cargo.toml` в репозитории нет: продуктового workspace ещё не существует, есть только `spike/{ws,compose,borders}`.

---

## 0. Коротко

1. **Один workspace**, 8–10 крейтов по слоям, `apps/ios` и `spike/` вне Cargo. Платформенный код — только в `fastform-ffi` и `apps/ios`.
2. **Границы держит компилятор там, где может**: отсутствие ребра, `no_std`, `forbid(unsafe_code)`, `[workspace.lints]`. То, чего компилятор не видит (слои внутри крейта, запрещённые символы, public-поверхность), держат `xtask` + clippy + ast-grep + `cargo-deny`/`cargo-shear`.
3. **Логика проверок — в `cargo xtask`**, вход — `mise run ...`. Хуки и CI вызывают те же задачи; в YAML и шелле логики нет.
4. **Контур — лестница**: pre-commit (секунды, без компиляции) → pre-push (минуты) → CI/ночной прогон → устройство и человек. Каждый уровень блокирует своё и не дублирует нижний.
5. **TDD берём не как ритуал, а как исполняемую спецификацию**: строгий режим только для `api`, `math`, `core`, `xtask`; рендер, FFI, iOS и измерения — golden/contract/measurement-first.
6. **Красная фаза доказывается CI, а не агентом**: тест запускается на родительском коммите; хеш-манифест запрещает менять тесты после ревью; `cargo-mutants --in-diff` проверяет, что тесты вообще что-то ловят.
7. **Golden благословляет только человек**; `cargo insta accept` и `xtask golden bless` агенту запрещены.
8. **Реестр плагинов — явная генерация** из `plugin.toml` через `xtask codegen`, файл коммитится, `--check` валит расхождение. `inventory` и `linkme` не берём.
9. **С дня 1**: `Cargo.lock` в git, `--locked`, точный `rust-toolchain.toml`, `cargo-deny`, действия по SHA (когда появится CI).
10. **Пока нет remote, жёсткость локального контура ограничена**: `AGENTS.md` и git-хуки — детекторы, а не замки. Реальная граница — права ОС, локальный `pre-receive` и подписанный человеком `gates.lock`; выбор в §10.

---

## 1. Рамки

### 1.1. Что зафиксировано и не пересматривается

| Что | Где |
|---|---|
| Гибрид: T0 — статический Rust в бандле, T1–T3 — WASM | `design/40-judge-verdict.md`, `FINAL.md` §4 |
| Нативного стороннего тира и `dylib`-плагинов нет | `FINAL.md` §4, `research/06` |
| Один вызов на кадр, батч `&[Sample]`, POD `Sample` 32 Б / `Vertex` 24 Б | `design/41` I1, §«Контракт» |
| `api_level` — целое, хост принимает только точное равенство | `design/41` §11 |
| WIT — схема, не ABI; канонизация на границе | `design/41` §11 |
| Поколение — манифест плагинов и конфига, кода в нём нет | `design/41` §6 |
| История и `ChangeSet` принадлежат ядру, не плагину | `design/41` §7 |
| D1–D3 — побайтово, D4 — SSIM ≥ 0,995 | `design/41` §10 |
| Запрещены `HashMap` с обходом, `libm` sin/cos/pow, часы, `rand`, различия форматирования float | `FINAL.md` §4, `design/41` §10 |
| Код спайка не переносится; переносятся числа и отчёты | `plan/50` §3, `plan/51` |
| В спайке тестов нет — есть скрипты приёмки; юнит-тесты начинаются в фазе P | `plan/52` §7 |
| iOS: без JIT, динамической загрузки и hot reload; `UIScene` обязателен | `FINAL.md`, `spike/STATE.md` |

### 1.2. Что решает этот документ

1. Дерево и границы продуктового репозитория.
2. Из каких проверок состоит контур, чем они исполняются и что блокируют.
3. Где применяется TDD и как он защищён от подгонки.
4. Какие правила получает агент и что из этого — граница, а что — детектор.
5. В каком порядке всё это создаётся до первой строки продуктового кода.

### 1.3. Что остаётся за рамками

- Выбор F1 (ядро+кисть / web-render first / plugin-less) — отдельное решение после §10.
- Пороги гейтов W1–W8, E1–E8, Q1 — уже зафиксированы в `spike/verdict.md` и `design/40`; здесь только инженерные пороги качества кода.
- Числа задержки и размеров — только со ссылкой на `spike/STATE.md` и CSV.

---

## 2. Архитектура репозитория

### 2.1. Один workspace

Один корневой `Cargo.toml`, `resolver = "3"` (edition 2024), `[workspace.dependencies]`, `[workspace.lints]`, `publish = false`. `apps/ios` и `spike/` — вне members: первый собирает Xcode, второй заморожен и не должен попадать в граф продукта.

Почему один: у всех крейтов один тулчейн, один `Cargo.lock`, один набор линтов; `default-members` не даёт `cargo build` собирать всё; кросс-крейтовые проверки (`xtask`) видят весь граф. Несколько workspace'ов оправданы только при независимых релизных циклах — у нас их нет.

### 2.2. Дерево

```
fastform/
├── Cargo.toml                  # workspace, resolver = "3", [workspace.lints]
├── Cargo.lock                  # в git, обновляется отдельным коммитом
├── rust-toolchain.toml         # точный канал, components, targets
├── clippy.toml                 # disallowed-methods/types/macros
├── deny.toml                   # advisories, licenses, bans, sources
├── rustfmt.toml
├── mise.toml + mise.lock       # версии инструментов, задачи-входы
├── AGENTS.md                   # правила для всех агентов
├── CLAUDE.md                   # две строки: @AGENTS.md + Claude-специфика
├── crates/
│   ├── fastform-math/          # Fixed/Vec2/матрицы; только + − × ÷ sqrt
│   ├── fastform-api/           # Sample, Vertex, ChangeSet, CapToken, ошибки, DocView; no_std
│   ├── fastform-core/          # документ, z-order/ID, undo/redo, инварианты, планировщик
│   ├── fastform-store/         # артефакты, хеши, поколения, активация, safe mode
│   ├── fastform-render/        # DrawBatch/GeometryBuf; без GPU-типов
│   ├── fastform-compose/       # разбор манифестов + сгенерированный реестр плагинов
│   ├── fastform-conformance/   # общий harness: golden, кросс-таргетные сценарии
│   ├── fastform-ffi/           # C ABI staticlib; единственный unsafe-крейт на native
│   └── fastform-wasm/          # wasm-bindgen-фасад; появляется вместе с web
├── plugins/
│   ├── brush-pencil/           # T0: геометрия пера
│   ├── eraser/                 # T0: plan(&DocView), без &mut Doc
│   └── selection/              # T0: hit-test и рамка
├── contracts/
│   ├── wit/                    # схема, не ABI
│   └── schema/                 # JSON-схемы plugin.toml и конфига
├── apps/
│   └── ios/                    # Swift + Metal + PencilKit; xcodegen; вне Cargo
├── xtask/                      # verify, codegen, golden, bench, doctor, ci
├── tests/
│   └── conformance/            # D1–D4, kill -9, кросс-крейтовые сценарии
├── golden/
│   ├── inputs/  hashes/  documents/
│   └── manifest.blake3
├── .config/nextest.toml
├── .cargo/mutants.toml
├── .ast-grep/rules/
├── .github/workflows/          # тонкие адаптеры; появятся вместе с remote
└── spike/                      # заморожен, вне workspace
```

Отличия от карты `plan/50` §3: добавлены `fastform-conformance` (общий harness, иначе golden и D1–D4 расползаются по чужим тестам) и `fastform-wasm` (фасад web, когда появится); `fastform-store` выделен из `core`, потому что у него свои тесты на `kill -9` и своя зависимость только от `api`.

### 2.3. Матрица зависимостей

```
fastform-math
      ↑
fastform-api ───────────┬───────────────┬──────────────┐
      ↑                  ↑               ↑              ↑
fastform-core     fastform-store  fastform-render  fastform-compose
      ↑                  ↑               ↑              ↑
      └──────────┬───────┴───────────────┘        plugins/*
                 ↑
        fastform-ffi / fastform-wasm   (два фасада, один композиционный слой)
```

| Разрешённое ребро | Смысл |
|---|---|
| `api → math` | Геометрические типы контракта |
| `core → api, math` | Документ, `ChangeSet`, undo; ничего платформенного |
| `store → api` | Манифесты, хеши, коды ошибок; не знает документа |
| `render → api, math` | Вершины и батчи; не знает ядра |
| `compose → api, plugins/*` | Реестр и разрешение манифестов |
| `plugins/* → api, math` | Плагин видит контракт и математику, не документ |
| `ffi → api, core, store, render, compose` | Нативная сборка; `unsafe` разрешён точечно |
| `wasm → api, core, store, render, compose` | Web-фасад; `unsafe` нет |
| `conformance`, `xtask` → всё | Только dev-dependencies |

| Запрещённое ребро | Почему |
|---|---|
| `math → *` | Лист графа |
| `api → core/store/render/compose/plugins` | Контракт не знает реализации |
| `core → store/render/compose/plugins/ffi` | Ядро не знает ни хранилища, ни рендера, ни плагинов |
| `store → core/render/compose` | Хранилище работает с артефактами |
| `render → core` | `DocView` живёт в `api` |
| `compose → core/store/render` | Композиция работает с манифестами |
| `plugins → core/store/render/compose/ffi` | Плагин получает `DocView`, а не `&mut Doc` |
| `* → ffi`, `* → wasm` | Фасады терминальны |
| любой цикл | Граф обязан быть DAG |

**Поправка к отчёту `arch-repo`.** Там `compose → api` и реестр предлагался в `ffi`. При двух фасадах (`ffi` и `wasm`) реестр должен быть общим, иначе его придётся дублировать. Поэтому `compose → plugins/*` разрешено, а `ffi`/`wasm` зависят от `compose`. Цикла нет: плагины зависят только от `api` и `math`.

### 2.4. Что держит компилятор и что — внешний контур

| Проверка | Компилятор | Внешний контур |
|---|---|---|
| Отсутствие запрещённого ребра | да: крейта нет в `Cargo.toml` — импорт невозможен | `xtask graph` по `cargo metadata` подтверждает белый список |
| Ацикличность | да: Cargo не собирает цикл | — |
| `no_std` в `api`/`math` | да: `#![no_std]` | `cargo check --no-default-features` на хосте и wasm-таргете |
| `unsafe` запрещён | да: `#![forbid(unsafe_code)]` | clippy `undocumented_unsafe_blocks`, `unsafe_op_in_unsafe_fn` в `ffi` |
| Наследование линтов | нет | Cargo lint `missing_lints_inheritance = "deny"` |
| Запрещённые методы/типы (`HashMap`, `SystemTime::now`, `powf`, `sin`) | нет | clippy `disallowed-methods/types/macros` + `xtask` |
| Слои внутри одного крейта | нет | ast-grep по путям; модули делаем маленькими |
| Public-поверхность `api` | частично (`pub`, sealed traits) | `cargo-public-api` (ревью), `cargo-semver-checks` (гейт после 0.1) |
| Манифест против импортов | нет | `xtask` + `cargo-shear` + `cargo-deny` |
| Плагин не трогает ФС/сеть/процессы | нет | ast-grep по `plugins/**` + clippy `disallowed-*` |
| Один вызов на кадр | нет | счётчик на границе в conformance |
| Отсутствие аллокаций в горячем пути | нет | тест со счётчиком аллокаций |
| Детерминизм D1–D3 | нет | golden byte-exact на x86_64, aarch64, wasm32 |
| D4 (пиксели) | нет | `image-compare` на pinned environment |

### 2.5. Жёсткие границы, которые нельзя размыть

1. `fastform-core` не знает GPU, Metal, WebGPU, `CAMetalLayer`.
2. `fastform-render` не знает `core`; на вход — `DocView` из `api`.
3. Плагин не получает `&mut Doc` и не владеет историей.
4. `cfg(target_os = ...)` допустим только в `ffi` и `apps/*`; в `core`/`math`/`render` его быть не должно — иначе D1–D4 ломаются платформенными ветками.
5. Файловые операции — только в `store`, `xtask`, `tests`; в ядре и плагинах — capability.
6. `fastform-ffi` — тонкий: маршалинг, `catch_unwind`, коды ошибок. Логики в нём нет.
7. Сгенерированный реестр не редактируется руками; меняется вход и генератор.

---

## 3. Контур проверок

### 3.1. Лестница

| Уровень | Когда | Команда (единая точка — `mise run ...`) | Время (цель) | Что блокирует |
|---|---|---|---|---|
| **L0 компилятор** | всегда | `cargo check --workspace --all-targets --locked` | секунды–минута | не собралось, нарушено ребро/`no_std`/`unsafe` |
| **L1 быстрый** | pre-commit | `cargo fmt --check`; `typos`; `taplo fmt --check`; `xtask test-manifest check --staged` | ≤ 3 с | стиль, опечатки, TOML, правка защищённого теста |
| **L2 перед push** | pre-push | `cargo clippy --workspace --all-targets -- -D warnings`; `cargo nextest run --workspace --profile ci`; `cargo test --workspace --doc`; `xtask codegen --check` + `git diff --exit-code`; `cargo shear --deny-warnings`; `cargo deny check`; `ast-grep scan`; `xtask red-check --base main` | 5–10 мин тёплыми | предупреждения, упавшие тесты, расхождение кодогенерации, лишние/запрещённые зависимости, архитектурные запреты, отсутствие красной фазы |
| **L3 CI на PR** | каждый push (когда есть remote) | всё из L2 + `cargo llvm-cov`; wasm32-сборка и golden; `fastform-conformance`; `cargo mutants --in-diff`; macOS-симулятор `xcodebuild test`; `actionlint` + `zizmor`; `cargo semver-checks -p fastform-api` после 0.1 | ≤ 20 мин | то же + покрытие-пол, кросс-таргет, мутации в диффе, iOS-логика |
| **L4 ночной** | nightly/weekly | полный `cargo mutants` (8 шардов); `PROPTEST_CASES=4096`; `cargo fuzz` 10–30 мин/цель; `cargo +nightly miri test` по `math`/`core`; golden images на pinned Mac; тренд покрытия | 2–4 ч | регрессии, которые не видны на диффе; не блокирует PR, создаёт задачу |
| **L5 устройство и человек** | weekly / фаза P | W1-A, W1-AΔ, W1-P, 1000 undo/redo, `kill -9` 100/100, установка плагина, safe mode, golden images | 1–2 ч + 15 мин человека | гейты фазы P; без V1-скрипта и V2-проверяющего прогон не закрыт |

### 3.2. Бюджеты и разрешённые противоречия

- **pre-commit без компиляции.** `checks-static` предложил ≤ 3 с (fmt/typos/taplo), `checks-tests` — ≤ 60 с с clippy. Берём первое: компиляция на каждый коммит делает цикл ИИ медленнее и провоцирует `--no-verify`. clippy и тесты — на pre-push.
- **pre-push без мутаций.** `checks-tests` ставил `cargo mutants --in-diff` в pre-push (10–20 мин). Это слишком дорого для каждой отправки; мутации — L3/L4. Pre-push остаётся 5–10 мин.
- **CI и pre-push — одни и те же задачи.** Хук вызывает `mise run verify`; CI вызывает `mise run ci`; `ci` = `verify` + матрица. Расхождение команд считается багом.
- **Пока remote нет**, «CI» — это локальный запуск `mise run ci` перед merge. Это дисциплина, а не замок; честная граница описана в §5.2.

### 3.3. Пороги

| Метрика | Порог | Где | Комментарий |
|---|---|---|---|
| Мутации в диффе | 0 missed в изменённых строках `api`, `math`, `core`; timeout = провал | L3 | `#[mutants::skip]` — только человек, с причиной |
| Мутации, полный прогон | старт 70 %, ratchet +2 п.п./мес до 85 % для `math`/`core`; 65–70 % workspace | L4 | score = caught/(caught+missed), unviable исключён |
| Покрытие | 85 % строк `math`/`core`; 75 % workspace | L3 | Только пол; качество меряют мутации |
| Golden-геометрия | 0 drift, byte-exact | L2/L3 | FNV-1a спайка заменить на BLAKE3 по `design/41` §6 |
| Golden-изображения | MSSIM ≥ 0,995; mean Δ ≤ 0,5/255; ≤ 0,1 % пикселей с Δ > 2; max Δ ≤ 16/255 | L4/L5 | Только pinned iPad/OS/GPU; калибровка на первых 20 эталонах |
| Proptest | 256 кейсов на PR, 4096 ночью; timeout 10 с/кейс | L3/L4 | `proptest-regressions/` коммитится |
| nextest | `slow-timeout = 30s`, `terminate-after = 2`; глобально 20 мин на PR, 60 мин ночью | L2/L3 | Ловит зависания, не наказывает медленный CI |
| Flaky | `--flaky-result fail`; ретраи только для перечисленных known-flaky с тикетом | L3 | Иначе ретраи прячут нестабильность |
| Бенчмарки | walltime в CI не гейтится; CodSpeed ±2 % — алерт при OSS; локально `divan` | L4 | Шум VM больше регресса |

### 3.4. Что не берём

| Инструмент | Почему нет |
|---|---|
| `cargo-pup` | Прибит к `nightly-2026-01-22` и rustc internals; ломается при смене компилятора |
| `cargo-vet` | Требует человеческих аудитов; для соло + ИИ неокупаемо. Вернуться после 50 зависимостей |
| `cargo-machete` | Слабее `cargo-shear`; дубль |
| `cargo-audit` | Дубль `cargo-deny advisories` |
| `loom` | Ядро однопоточное; вводить вместе с потоками, не «на будущее» |
| `iai-callgrind`, `gungraun` | Linux/Valgrind; хост macOS. Максимум — отдельный Linux-джоб для переносимой математики |
| `criterion` как CI-гейт | Walltime шумит; локальный разбор — да, гейт — нет |
| `wgpu` в MVP | Лишний слой, Working Draft, breaking каждые три месяца, всё равно нужен Canvas-fallback |
| `pre-commit` (Python) | Второй рантайм ради того, что `xtask` делает нативно |
| `cargo-make` | Последний релиз 2025-01-18; развитие замедлилось |

### 3.5. Защита от «починки гейта»

1. **Политика — это код.** `Cargo.toml` (`[workspace.lints]`), `clippy.toml`, `deny.toml`, `rust-toolchain.toml`, `mise.toml`, `.config/nextest.toml`, `.cargo/mutants.toml`, `.ast-grep/**`, `.github/workflows/**`, `xtask/**` — защищённые пути.
2. **Policy guard.** Изменение защищённого пути без метки `policy-change` (когда есть PR) — падение. Локально — `xtask doctor` показывает diff политики против базового коммита.
3. **Проверка по конфигу базовой ветки, где возможно:** `cargo deny -c <base>/deny.toml`, `CLIPPY_CONF_DIR`, `easement check -c`. `[workspace.lints]` так не подменить — только policy guard.
4. **Запрет немотивированных подавлений:** `clippy::allow_attributes_without_reason = "deny"`, `unknown_lints = "deny"`, `missing_lints_inheritance = "deny"`.
5. **Рост подавлений виден в diff:** `#[expect(..., reason = "...")]`, а не файл-baseline. Для easement baseline обязан уменьшаться; `--accept-new` в CI запрещён.
6. **Подпись человеком** (если решим брать): `gates.lock` с порогами и BLAKE3-хешами политики, minisign-ключ вне репозитория и вне машины агента.

---

## 4. TDD/ATDD: что берём и в каком виде

### 4.1. Что говорит доказательная база

| Утверждение | Данные | Вывод |
|---|---|---|
| Red-green-refactor как ритуал | Метаанализ Rafique & Mišić: качество Hedges g = 0,106 (95 % CI −0,056…0,267, p = 0,201), продуктивность незначима; Fucci et al. (TSE 43(7), 2017): порядок «тест раньше/позже» не влияет, влияют гранулярность и однородность шагов | Ритуал сам по себе эффекта не даёт |
| TDD в промышленности | Nagappan et al. (ESE 13(3), 2008): 4 команды Microsoft/IBM, плотность дефектов −40…90 %, начальное время +15…35 % (самоотчёт) | Ценность есть, но она в тестовых усилиях и обратной связи, а не в порядке |
| ATDD / specification by example | Контролируемых исследований нет; косвенно: тесты как вход для LLM дают +12,0 % MBPP и +8,5 % HumanEval (Mathews & Nagappan, ASE 2024, arXiv:2402.13521) | Самая подходящая школа: критерий до кода, исполняемый пример |
| Мутационное тестирование | Just et al. (FSE 2014): корреляция detection мутантов и реальных дефектов сохраняется при контроле покрытия; Google: diff-based мутации в code review у 6 000 инженеров (ICSE-SEIP 2018) | Не «школа», а аудит тестов; берём как гейт |
| Property-based | Goldstein et al. (ICSE 2024): сила в сложном коде, слабость — трудно писать свойства и генераторы | Для `math` и `core`, всегда вместе с примерами |

**Тезис.** TDD для FastForm ценен не как red-green-ритуал, а как **исполняемая спецификация и доказательство, что проверка была до кода**. В цикле с ИИ это единственный способ отличить «тест написан» от «тест написан после и подогнан».

### 4.2. Режимы по крейтам

| Крейт | Режим | Первый артефакт | Почему |
|---|---|---|---|
| `fastform-api` | contract-first + compile-fail | `tests/contract.rs`, `tests/ui/*.rs`, `static_assertions` на размеры | Это ABI и I1–I19; «нельзя использовать неправильно» проверяется компилятором |
| `fastform-math` | property-first + golden-first | Векторы golden (x86_64/aarch64/wasm32) + свойства (round-trip, монотонность, идемпотентность) | Детерминизм — утверждение «для всех входов и обеих целей» |
| `fastform-core` | test-first + model-based property | `apply ∘ invert = identity`; 1000 случайных undo/redo | Плотная логика, высокая цена ошибки |
| `fastform-store` | test-first + crash-матрица | `kill -9` на стадиях активации; safe mode | Поколения и восстановление не проверяются примером «всё хорошо» |
| `fastform-render` | golden-first + property-инварианты | Хеш вершинного буфера для фиксированных сэмплов | Пиксели нестабильны, геометрия стабильна |
| `fastform-ffi` | contract-first + measurement-first | `static_assertions`, golden C-заголовка, тест «panic не пересекает границу» | ABI — контракт; задержка — измерение |
| `fastform-compose` | golden-first | `insta`-снапшот сгенерированного `plugins.rs` | Генератор детерминирован, дифф читается человеком |
| `plugins/*` | conformance-first + test-first для математики | Общий conformance-сьют + golden-геометрия | Все кисти обязаны проходить один контракт |
| `xtask` | test-first + self-test | Порча входа → `verify` падает | Приёмка обязана падать на испорченном входе |
| `apps/ios` | measurement-first | Чек-лист + инструментированная сборка | TDD не измеряет кадр и палец |
| `spike/` | не трогать | Скрипты приёмки, как в `plan/52` | Ретрофит нарушит стандарт и не ответит ни на один гейт |

### 4.3. Цикл с ИИ: десять шагов

1. **Спека.** Одна страница: цель, критерий = команда + ожидаемый результат, ID инварианта (I1–I19 / D1–D3 / W-гейт). Пишется до кода.
2. **Фиксация API.** Для `api`/`core` сигнатуры фиксируются до тестов — иначе тесты начнут диктовать API, и реализатор «подгонит» его под тест.
3. **Красная фаза.** Агент-спека пишет тесты/свойства и коммитит отдельно (`test(scope): ...`). CI запускает их **на родительском коммите** и требует падения именно assertion'ом нового теста, а не ошибкой компиляции; для compile-fail — наоборот.
4. **Артефакт красной фазы.** CI пишет `red/<run>/<test>.json`: SHA, команда, exit code, sha256 stderr, имя упавшего assertion. Локальный текстовый лог агента не принимается.
5. **Манифест тестов.** В том же коммите: путь, sha256, инвариант, тип (unit/prop/golden/compile-fail), `red_commit`. Манифест — единственный источник «какие тесты неприкосновенны».
6. **Реализация.** Агент-реализатор меняет только non-test файлы. CI сверяет хеши с манифестом **базовой ветки**; при расхождении — отказ.
7. **Зелёный.** Полный прогон: x86_64 + `wasm32-wasip1` + doctests + trybuild. Если тест неверен — стоп, отдельный PR `test-fix` с человеком.
8. **Мутации.** `cargo-mutants --in-diff` по `api`/`math`/`core`. Выживший мутант — дыра в тестах или мёртвый код; и то и другое — результат, не шум.
9. **Golden.** Только `xtask golden bless`, отдельный коммит `golden(scope): ...`; человек утверждает D1–D3. Изображения — допуск + артефакт диффа.
10. **Запись.** `STATE.md`/журнал — только в конце, как в `plan/52` §2 шаг 8.

### 4.4. Артефакты и коммиты

| Артефакт | Где | Кто пишет | Гейт |
|---|---|---|---|
| Red-run JSON | `red/<run>/<test>.json` | CI, не агент | Новый тест без красной фазы на родителе → отказ |
| Test manifest | `tests/manifest.sha256` + `tests/manifest.toml` | Агент-спека в red-коммите | Хеш не совпал → отказ; правка теста — отдельный PR |
| Mutation report | `mutants/summary.json` | CI | 0 missed в диффе `api`/`math`/`core` |
| Golden registry | `golden/manifest.blake3` | `xtask golden bless` после подтверждения человека | Изменение golden в `feat`-коммите → отказ |
| Conformance report | `reports/conformance.md` | CI | Плагин без сьюта не собирается |

Коммиты: `test(scope): ...` отдельно от `feat(scope): ...`; `golden(scope): ...` отдельно от логики; `docs(...)` — как уже принято в `plan/52` §6. Один PR может содержать test- и feat-коммиты, но не один смешанный.

### 4.5. Где TDD не работает

| Область | Режим | Почему |
|---|---|---|
| Задержка, кадры | measurement-first | Юнит-тест не измеряет p95; порог — статистика |
| Рендер-картинка | golden-изображения с допуском | GPU/драйверы дают разные пиксели |
| FFI/ABI | contract-first | Ошибка обязана ловиться на компиляции/линковке |
| iOS-интеграция | smoke + чек-лист + устройство | Критерий — палец и кадр, не mock |
| Детерминизм | golden + дифференциальный прогон двух таргетов | Утверждение «∀ входов, обе цели» примером не доказывается |
| «Как ощущается кисть» | characterization/approval после факта | Критерий перцептивный, до кода его нет |

---

## 5. Правила для агентов и защита гейтов

### 5.1. `AGENTS.md` — один источник правил

`AGENTS.md` — обычный Markdown в корне; его читают Codex, Cursor, Copilot agent, Gemini CLI, Claude Code (последний — если рядом нет `CLAUDE.md`). `CLAUDE.md` оставляем из двух строк для совместимости:

```markdown
@AGENTS.md
<!-- Claude-специфика: ничего, что должно быть у всех агентов -->
```

Скелет `AGENTS.md`:

```markdown
# FastForm — правила для агентов

## Одна команда
- Проверка: `mise run verify`.
- Перед push: `mise run pre-push`.
- Полный локальный CI: `mise run ci`.
- Не вызывай `cargo`, `xcodebuild`, `easement` напрямую: только задачи mise/xtask.

## Границы
- Пиши только в `crates/`, `plugins/`, `apps/ios/Sources/`, `xtask/`, `tests/`.
- Не правь `deny.toml`, `clippy.toml`, `Cargo.toml` (линты), `rust-toolchain.toml`,
  `golden/**`, `tests/manifest.*`, `Cargo.lock` без разрешения человека.
- Документы (`plan/`, `design/`, `FINAL.md`) — отдельным коммитом `docs(...)`.
- Тесты после ревью заморожены; не меняй их, чтобы «позеленить».

## Сгенерированное
- Файлы с `@generated` не редактируй. Меняй вход и генератор, затем `mise run codegen`.
- CI проверяет `git diff --exit-code`; расхождение — ошибка.

## Когда гейт упал
- Чини код, а не гейт. Не добавляй `allow`, `ignore`, `disable`, не пересоздавай baseline.
- Если гейт кажется неверным — остановись и спроси человека.

## Доказательство
- «Готово» = команда и её вывод, а не описание.
- Для чисел: N, единица, p50/p95/p99, артефакт в коммите.
- Максимум две итерации «нашёл–исправил»; третья — вопрос человеку.
```

### 5.2. Что реально защищает, а что — детектор

| Механизм | Кто исполняет | Блокирует | Обход |
|---|---|---|---|
| `AGENTS.md` / `CLAUDE.md` | модель | нет | игнорирование, «забыл» |
| `.claude/settings.json` deny + `PreToolUse` | харнесс Claude Code | частично | Bash пишет в файл в обход Edit/Write; не security boundary |
| git hooks | git | нет | `--no-verify`, смена `core.hooksPath` |
| локальный bare-репозиторий с `pre-receive` под другим пользователем ОС | ОС + git | да | нужен второй пользователь/машина |
| `chown root` + `chmod 444` на файлы политики | ОС | да, если у агента нет sudo | неудобно в ежедневной работе |
| `CODEOWNERS` | GitHub | только запрос ревью | без branch protection ничего не блокирует |
| branch protection / rulesets | GitHub | да | admin bypass включён по умолчанию, пока не выключен |
| `gates.lock` + minisign, ключ офлайн | криптография | да | кража ключа; ключ вне машины агента |
| хеш-манифест тестов + `red-check` | `xtask` в CI | да, если CI запускается | локальный CI можно не запускать |

**Честный вывод.** Пока нет remote и CI, жёсткой границы нет. Есть три варианта, и они в §10: (а) оставить детекторы и полагаться на человеческий merge; (б) поднять локальный bare-репозиторий с `pre-receive`; (в) добавить `gates.lock` с подписью minisign и права ОС на файлы политики.

### 5.3. Проверяющий V2 и шестой вопрос

Правило `plan/52` §3 сохраняется: проверяющий получает только артефакты (diff, логи, числа, отчёт), не рассуждения автора, и отвечает на пять вопросов. Для фазы P добавляется шестой:

> **«Тестовый дифф ослабляет проверку?»** Сверь `tests/manifest.*`, `red.log`, удалённые `#[test]`/`proptest!`/`assert*`, добавленные `#[ignore]`/`should_panic`/`prop_assume`, уменьшенный `PROPTEST_CASES`, новые `#[mutants::skip]`.

`xtask test-diff-guard` автоматизирует этот вопрос и требует метку `tests-reviewed` при любом срабатывании.

---

## 6. Кодогенерация, реестр, контракты

### 6.1. Реестр плагинов

`plugin.toml` → `schemars`-схема → `xtask codegen` → `crates/fastform-compose/src/generated/plugins.rs` (файл коммитится) → `--check` в pre-push/CI.

Почему не `inventory`/`linkme`: `inventory` не гарантирует порядок обхода (а порядок влияет на D3); `linkme` не поддерживает iOS и Wasm по таблице платформ. `build.rs` для реестра не годится: он не коммитится и выполняется на каждой сборке. `build.rs` допустим только для мелочи в `OUT_DIR` (заголовки, версия).

Генератор обязан быть детерминированным: сортировка по `id`, без времени, без абсолютных путей, без `HashMap`.

### 6.2. C-заголовок

`cbindgen` генерирует `fastform.h` из `fastform-ffi`; файл коммитится; `xtask codegen --check` ловит расхождение. `static_assertions` в Rust и `_Static_assert` в C/Swift прибивают размеры и смещения `Sample`/`Vertex`.

### 6.3. Схемы и биндинги

| Инструмент | Когда | Зачем |
|---|---|---|
| `schemars` | фаза P | JSON Schema `plugin.toml` и конфига |
| `typify` | если схема приходит извне | Rust-типы из JSON Schema |
| `ts-rs` | когда появится web | TS-типы из Rust |
| `uniffi` | только для холодного API, не для рендера | Swift/Kotlin-биндинги; pre-1.0 и сериализует структуры |
| `wit-bindgen` | когда появятся реальные WASM-плагины | Component Model; сейчас WIT — только схема |

---

## 7. Воспроизводимость и supply chain

| Мера | Зачем | Когда |
|---|---|---|
| `Cargo.lock` в git | воспроизводимость сборки | день 1 |
| `--locked` в pre-push и CI | запрет тихого обновления | день 1 |
| `rust-toolchain.toml` (точный `1.100.0`, components, targets) | один компилятор у человека и агента | день 1 |
| `mise.toml` + `mise.lock` | пины внешних бинарей | день 1 |
| `cargo-deny` | лицензии, bans, advisories, sources | день 1 |
| actions по полному SHA, `GITHUB_TOKEN` с `contents: read` | защита CI | первый workflow |
| `minisign` для встроенных артефактов | подпись плагинов | неделя 4 по `plan/50` |
| `cargo-vet` | аудит зависимостей | после 50 зависимостей |
| `cargo vendor` | офлайн-сборка | только по требованию |

Правила: обновление `Cargo.lock` — отдельным коммитом с объяснением; мажорные зависимости — только человек; `deny.toml` для проприетарного продукта не разрешает GPL/AGPL/LGPL, MPL-2.0 — после юридической проверки; `multiple-versions = "deny"` с первых дней, `skip` только с причиной.

---

## 8. Неделя 0: что именно создать

Неделя 0 идёт **до** первой строки продуктового кода. Иначе ИИ напишет и тест, и код, и гейт станет театром.

| День | Что | Приёмка (скрипт, не глаза) |
|---|---|---|
| 1 | Корневой `Cargo.toml`, `rust-toolchain.toml`, `rustfmt.toml`, `[workspace.lints]`, пустые `fastform-api`/`fastform-math`, `xtask` с `doctor` и `verify` | `mise run verify` зелёный на пустом дереве; `verify` падает, если в `api` добавить `unsafe` или `std::collections::HashMap` |
| 2 | `clippy.toml` (`disallowed-*`), `deny.toml`, `cargo-shear`, `typos`, `taplo`, `.ast-grep/rules` | Каждая засеянная ошибка валит `mise run verify`; чистое дерево проходит |
| 3 | `tests/manifest.*`, `xtask test-manifest`, `xtask red-check`, `xtask test-diff-guard` с self-test | Подмена теста после ревью → отказ; тест, проходящий на родительском коммите, → отказ |
| 4 | `.config/nextest.toml`, `proptest`, `insta` с защитой, `fastform-conformance` (пустой harness) | `INSTA_UPDATE=no`; `*.snap.new` валит; `cargo insta accept` агенту запрещён |
| 5 | `golden/`, `xtask golden compare/bless` (BLAKE3), кросс-таргетный прогон x86_64/aarch64/wasm32 | Расхождение хеша на одном таргете валит; `bless` отказывает при `CI=true` |
| 6 | `cargo-mutants` конфиг, `xtask mutants-gate`, `xtask codegen --check`, `.cargo/mutants.toml` | Засеянный выживший мутант валит; правка сгенерированного файла валит |
| 7 | `AGENTS.md`, `CLAUDE.md`, `mise.toml`, `.githooks/*`, заготовки `.github/workflows/*` | Новый чат агента видит команды и границы; хук вызывает те же задачи, что CI |

**Приёмка недели 0 целиком:** `mise run verify` на чистом дереве проходит; каждая из засеянных ошибок (unsafe, HashMap, сломанный тест, проходящий «красный» тест, расхождение кодогенерации, выживший мутант, drift golden) валит соответствующую команду. Без этого контур не считается построенным.

---

## 9. Риски

| Риск | Что ломается | Смягчение |
|---|---|---|
| `easement` молодой (0.11.x, 70★, один мейнтейнер) | Гейт падает после обновления инструмента | Pinned version, baseline, `--diff`; fallback «`xtask graph` + ast-grep + cargo-deny»; решение в §10 |
| Мутации дороги | PR ждёт 10–20 мин | `--in-diff` на PR, полный прогон ночью, профиль `mutants` только unit+property |
| iOS не в golden-матрице W6 | Детерминизм D1–D3 не подтверждён на целевой платформе | Добавить `aarch64-apple-ios-sim` и устройство в матрицу до beta |
| `panic=unwind` на C ABI не измерен по размеру | W8 может поехать | Замерить размер staticlib в неделю 1; решение в §10 |
| Нет remote и CI | Гейты не исполняются автоматически | Локальный `pre-receive` или GitHub private; решение в §10 |
| ИИ «чинит» тест или golden | Контур зеленеет на сломанном коде | Хеш-манифест, red-check, `test-diff-guard`, bless только человеком |
| Снимки шумят | Массовый `insta accept` | `INSTA_UPDATE=no`, `--unreferenced=reject`, CODEOWNERS/метка |
| `D4` означает две разные вещи | Путаница в документах и тестах | Переименовать одно из имён при переносе в продукт |
| Спайковые размеры `Sample` 24/`Vertex` 16 | Молчаливое расхождение с контрактом 32/24 | Тест на `size_of` из `design/41`, а не из спайка |
| `mul_add` запрещён в одном отчёте и разрешён в другом | Противоречивое правило | Разрешён: std гарантирует корректно округлённый FMA; запрещать надо `powf`/`powi`/`sin`/`cos`/`algebraic_*` |
| App Store и WASM | Юридический статус исполнения не определён | Первый релиз — встроенные плагины; WASM-хост позже |

---

## 10. Решения, которые нужны от человека

| № | Вопрос | Варианты | Рекомендация | Цена ошибки |
|---|---|---|---|---|
| 1 | `easement` в контуре | (а) жёсткий гейт; (б) advisory, блокировать только ухудшение по `--diff`; (в) не брать | **(б)** до 1.0: пины, baseline, `--diff`; fallback на `xtask graph` + ast-grep. Это же советует `ai-process`; `checks-static` допускает (а) с оговорками | (а) ложные блокировки на молодом инструменте; (в) теряем семантические слои и public-поверхность |
| 2 | Стратегия паник на C ABI | (а) `unwind` + `catch_unwind` на входах; (б) `abort` | **(а)** для native staticlib, `abort` для wasm (там `catch_unwind` не работает); замерить размер в неделю 1 | (б) любая паника плагина = краш приложения; (а) неизмеренный рост размера |
| 3 | CI | (а) только локально; (б) GitHub private; (в) self-hosted Mac + iPad | **(а) сейчас, (б) когда появится remote**: Linux на push, macOS-симулятор ночью/по тегу, устройство — локально | (б) сейчас: $37,2/мес сверх кредита (600 мин × $0,062); (а) гейты не автоматические |
| 4 | Жёсткость локального контура | (а) git-хуки; (б) bare-репо с `pre-receive`; (в) `gates.lock` + minisign + права ОС | **(б) + (в)**, если нужна настоящая граница; иначе (а) и честно называть это детектором | (а) агент обходит `--no-verify`; (б/в) трение в ежедневной работе |
| 5 | Объём TDD | (а) строгий везде; (б) по крейтам (§4.2); (в) только golden | **(б)**: строгий для `api`/`math`/`core`/`xtask`, остальное — contract/golden/measurement | (а) цикл дороже продукта; (в) логика остаётся без красной фазы |
| 6 | Правка теста в том же PR | (а) разрешить; (б) отдельный PR с меткой `test-change` | **(б)**; исключение — смена контракта, но тогда тремя коммитами: контракт → тесты → реализация | (а) ИИ подгоняет тест под код, гейт теряет смысл |
| 7 | Мутационный порог на старте | (а) 0 missed сразу; (б) 0 только `api`/`math`, `core` — 90 % | **(а)** для диффа всех трёх; `#[mutants::skip]` только человеком; ночной score растёт 70→85 % | (б) дыры в `core`; (а) больше ручных skip в первые недели |
| 8 | `no_std` для `api`/`math` | (а) да; (б) нет | **(а)**: компилятор сам держит переносимость; трение окупается | (б) `std` протечёт в контракт и на wasm |
| 9 | Раскладка и имена | (а) один workspace, `fastform-*`; (б) короткие `ff-*`; (в) несколько workspace | **(а)**; `store` отдельным крейтом; реестр в `compose` с ребром `compose → plugins` | (в) зоопарк версий; (б) расхождение с символами C ABI |

Технические решения, которые я предлагаю принять по умолчанию, если нет возражений: `resolver = "3"`, edition 2024, точный тулчейн `1.100.0`; `fastform-store` отдельно; `DocView` в `api`; `fastform-compose` владеет реестром; golden-хеши BLAKE3; FNV-1a спайка не переносится; `wasmi` для T1–T3; прямой Metal + WebGPU/Canvas2D, без `wgpu`; inverse `ChangeSet` + чекпоинты.

После этих решений — F1 (ядро+кисть / web-render first / plugin-less), затем неделя 0 и фаза P.

---

## 11. Источники

Ключевые первоисточники, сверенные 2026-12-07 (полные списки — в отчётах агентов):

- std: `https://doc.rust-lang.org/std/primitive.f32.html` — `powf`/`powi` недетерминированы, `mul_add` гарантирует корректно округлённый FMA.
- WebAssembly numerics: `https://webassembly.github.io/spec/core/exec/numerics.html` — NaN недетерминирован, relaxed SIMD запрещён.
- `cargo-mutants --in-diff`: `https://mutants.rs/in-diff.html` — «The diff is only matched against the code under test, not the test code».
- clippy configuration: `https://doc.rust-lang.org/clippy/lint_configuration.html`.
- cargo-deny: `https://embarkstudios.github.io/cargo-deny/`.
- nextest: `https://nexte.st/docs/features/slow-tests/`, `https://nexte.st/docs/features/retries/`.
- insta: `https://insta.rs/docs/advanced/`, `https://insta.rs/docs/cli/`.
- trybuild: `https://docs.rs/trybuild`.
- AGENTS.md: `https://agents.md/`; Claude Code memory: `https://code.claude.com/docs/en/memory`.
- GitHub Actions: runners, limits, billing, cache, security hardening — `https://docs.github.com/en/actions`.
- Apple Personal Team: `https://developer.apple.com/support/compare-memberships/`.
- wasmi: `https://github.com/wasmi-labs/wasmi`, `https://docs.rs/wasmi/2.0.5/`.
- wasmtime: `https://docs.wasmtime.dev/`.
- wasm-bindgen: `https://github.com/rustwasm/wasm-bindgen`.
- minisign: `https://jedisct1.github.io/minisign/`.
- easement: `https://github.com/mokevnin/easement`.
- std HashMap: `https://doc.rust-lang.org/std/collections/struct.HashMap.html`.

Внутренние документы: `FINAL.md`, `design/40-judge-verdict.md`, `design/41-recommended-api-contract.md`, `plan/50-implementation-plan.md`, `plan/52-run-standards.md`, `spike/STATE.md`, `spike/verdict.md`, `spike/Makefile`.
