# FastForm

Кроссплатформенный редактор бесконечного холста — лёгкий аналог Apple Freeform:
свободное рисование пером/пальцем/мышью, фигуры, текст, стикеры, изображения/PDF/файлы,
выделение/перемещение/масштабирование, экспорт. Одно ядро (данные и логика документа) на
Rust, тонкие платформенные оболочки; всё прикладное поведение — плагины, насколько это
технически возможно. Первая и пока единственная реализованная оболочка — iPadOS
(SwiftUI + Metal).

## Цель

Формулировка из брифа и итога исследования (`00-brief.md`, `FINAL.md §8.1`): цель — не
просто продукт, а проверка гипотезы — **собирается ли «всё есть плагин» без потери кадра,
детерминизма и управляемости**.

- **Один бэкенд логики на Rust.** Документ, инструменты, undo, хранение и геометрия кадра
  общие для всех платформ, без форков «для iOS» и «для web»; Swift/JS — только там, где это
  неизбежно (платформенные API, ввод, композитинг).
- **Плагинная архитектура.** Ядро — минимальный host/loader; кисти, ластик, инструменты
  выделения, работа с файлами и изображениями, панели, экспорт задуманы заменяемыми
  плагинами с явным контрактом (`ChangeSet`, `CapToken`, capability-права).
- **Поставка и конфигурация в духе NixOS, но проще.** Декларативный конфиг набора плагинов,
  lock, поколения, атомарная активация, откат, safe mode.
- **Инварианты** (`00-brief.md §2`): низкая задержка ввода, кроссплатформенный
  детерминизм, offline-first, долгая жизнь документа (версионирование формата), изоляция
  плагинов.
- **Порядок платформ** (`design/43`, P3): сначала iPadOS, затем web и desktop. Web- и
  desktop-оболочек в репозитории пока нет.

## Текущее состояние

Статусы майлстоунов — из `plan/milestones/` (актуально для коммита, на который указывает
ветка):

| Майлстоун | Содержание | Статус |
|---|---|---|
| **M0** | Каркас разработки ИИ-агентами: workspace, гейты L1/L2, `xtask`, тестовые/golden-манифесты, задачи | `review` |
| **M1** | Контракт API v0: `fastform-api`, `fastform-math`, канонический CBOR и контейнер FFRM, `ChangeSet`, WIT, C ABI v1, коды ошибок | `signed` |
| **M2** | Документ и карандаш: `fastform-core`, `fastform-render`, плагин `brush-pencil`, FFI, golden-геометрия, бенчмарк `push`, iOS-демо | `signed` |
| **M3** | Store и отказоустойчивость: поколения, lock, trial, safe mode, dev-подпись, quilt-карантин, GC, crash-harness `kill -9` | `review` |
| **M4** | UI и взаимодействие: iPad-приложение (бесконечный холст, палитра, T0-ластик, выделение и трансформации, панель кисти, save/open/export, recovery, a11y, en/ru), ABI v2 | `review` |
| **M5** | Release candidate: M5a (пиксельный ластик `Split`/`Mask`, restyle, живой импорт/resource-add, export frame, ABI v3) и M5b (crash log, измерения, `release-check`, упаковка 0.5.0, TestFlight) | в работе |

Пояснения к статусам:

- `signed` у M1 и M2 (подписаны 2026-12-13). У M0, M3 и M4 пакеты находятся в
  `status: review`: задачи и машинные гейты закрыты, но подпись человека и финальное ревью
  пакета не проставлены (M3 — V2 ACCEPT; у M4 подтверждены решения D1–D6, но device p95,
  `reports/ios/device-checklist.md §7.4` и canvas golden ждут человека).
- **M5 в работе.** Спека — `design/50-m5-release.md` (v4), план — `plan/60-m5-release.md`;
  пакета `plan/milestones/M5.md` ещё нет. В HISTORY до HEAD (коммит `4367e1a`) вошли
  коммиты M5a: world-bounds и общие хелперы, пиксельный ластик `Split`/`Mask` и
  `brush-eraser 0.2.0`, restyle через `replay_stroke`, resource-add ABI и вставка
  Image/Embedded, promotion ABI v3 с заголовком и C-smoke, Swift-контракты и FFI-адаптеры.
  M5b (crash log, device-измерения, `release-check`, упаковка 0.5.0, TestFlight) и
  человеческий гейт M5b-H не выполнялись.
- **iOS-приёмка M4 не закрыта.** `reports/ios/README.md` фиксирует статус «ожидает
  человека»: device-метрики p95 (`metrics.csv`, `push.csv`, `*.trace`) и заполненный
  чек-лист предоставляет человек, агент их не выдумывает. Canvas golden имеет
  `"human_bless": "pending"`.

## Измерения

Числа ниже — из закоммиченных отчётов и CSV. У каждого указаны стенд/условия, потому что
часть замеров сделана на хосте (Mac / `wasmi`), а часть — на устройстве.

| Что (гейт) | Результат | Условия | Источник |
|---|---|---|---|
| Живая задержка ввода (W1-A) | p95 **52,4** / p99 **53,8** мс (cold), p95 **53,2** / p99 **53,8** мс (warm) при пороге D5 55/60 мс; N = 1003 и 1002 доставленных событий | iPad Air 11" (M3), 60 Гц, iPadOS 27.2.1, Release | `spike/reports/R5m-second-day.md`, `latency-r5m.csv` |
| Повторяемость R5 | Δ p95 к R5g: +8,0 / +1,0 / +0,9 / +7,1 % при допуске 15 %; медианы 36,6–36,8 мс | та же сессия | `R5m-second-day.md` |
| Цена границы (W1-AΔ) | T0 − WASM = +3,0 (cold) / +0,5 (warm) мс при пороге 16,7 мс; (wasm − static = −3,0 / −0,5) | та же сессия | `R5m-second-day.md` |
| W1-P (120 Гц) | **не измерялся**; прогноз `[В]` 18,5 ± 8,3 мс при пороге p95 ≤ 20 / p99 ≤ 33 мс | нет устройства с 120 Гц | `spike/verdict.md`, `review-rendering-speed.md §7` |
| Предсказание кончика | R5i: воспринимаемая p95 40,6 → 33,1 мс, p50 36,3 → 28,1 мс; R4b: медиана 36,72 → 24,37 мс (−12,35) | живая рука, iPad | `R5i-prediction.md`, `R4b-live-compare.md` |
| Своё предсказание | отклонено: R5j/R5k/R5l не прошли объявленные правила (в продукте только системные `predictedTouches`) | — | `spike/STATE.md`, `verdict.md` |
| Граница C ABI (W2/E2) | разница p95 вызова **0,0000** мкс (0,0008 мкс на вызов); обвязка wasm-bindgen +0,042 мкс; возврат `Vec<f32>` +7,459 мкс (порог 3 мкс не держит → контракт «число/out-buffer») | хост Mac M4, Release | `R12-borders-build.md`, `r12-summary.csv` |
| WASM-интерпретатор (W3) | окно 480 сэмплов, 17 окон: медиана p99 71,9 мкс, максимум 92,1 мкс (порог 300 мкс); полный штрих 408,8 мкс; restyle 5k не измерялся | `wasmi` на хосте | `R3-wasm.md`, `wasm.csv` |
| Стоимость кадра (W4/E5) | 10k штрихов: p95 7,41 мс (порог 8,33); 50k с отсечением видимого: p95 **3,33** мс (N = 240), без отсечения 20,13 мс; риск: 50k/zoomanim p95 13,55 мс (N = 226) | iPad Air 11" (M3), 60 Гц, iPadOS 26.6.1, Release | `R10-scale.md`, `r10-summary.csv` |
| Масштаб (E8) | открытие 1M точек 109,0 мс (порог 1 с); рисование поверх 1M: p95 9,48 мс native / 8,79 мс wasm (порог 20 мс) | там же | `R10-scale.md`, `r10-docs.csv`, `r10-stroke.csv` |
| Старт и память (W8/E6) | холодный старт p50 102,9 / p95 116,7 мс (порог 400, N = 10); первый штрих 40,2 мс после активации (активация 462,0 мс), 500,2 / 506,3 мс от запуска; 3 747,7 байт/штрих (50k × 64 сэмпла) | iPad Air 11" (M3), iPadOS 26.6.1, до `UIScene` | `R7-startup.md`, `r7-summary.csv` |
| Сборка 30 плагинов (W7) | чистая 2,110 с, инкрементальная медиана 1,365 с (порог 90 с) | хост Mac M4 | `R12-borders-build.md`, `r12-build.csv` |
| Детерминизм геометрии (W6/D1–D3) | побайтовое совпадение хешей на `aarch64-apple-darwin`, `x86_64-apple-darwin` (Rosetta), `wasm32-wasip1` в домене `|x|,|y| ≤ 1e6`, `0 < width ≤ 1e6`; вне домена вход отвергается | три цели | `R8-determinism.md` |
| Push-бенчмарк (proxy) | 480 Гц: p50 28 000 / p95 30 542 / p99 34 625 нс (N = 10 000; порог p95 ≤ 800 000 нс); baseline 120 Гц p95 7 375 нс | хост `aarch64-apple-darwin`, не iPad | `reports/bench/push_*.csv`, `plan/milestones/M4.md` |
| Store, `kill -9` | 30 точек × 100 итераций = 3100 строк CSV, 0 расхождений `outcome`/`expected`; boot verify N = 100: p50 1079 / p95 1703 / p99 1920 мкс (порог 400 000 мкс); 429 store-тестов, 0 падений | aarch64, macOS | `reports/store/*.csv`, `plan/milestones/M3.md` |
| Ввод пера и пальца (R2) | перо 239,1 coalesced-сэмпла/с при 60,8 доставленных событий/с (×3,9); палец 118,1 при 61,4 (×1,9); дамп 48 штрихов воспроизводится побайтово | iPad Air 11" (M3) | `R2-input.md` |

**Что не измерено** (честные границы, зафиксированные в отчётах): W1-P на 120 Гц; restyle
5k и батч ровно 1000 точек; D4-детерминизм (golden-документ, SSIM); Δ до PencilKit; M4 device
p95, `device-checklist.md §7.4` и canvas golden; `kill -9` доказывает consistency при
SIGKILL, а не power-loss; подписи 30 плагинов; RSS 1000 штрихов (E7). Подробности —
`spike/verdict.md`.

## Структура репозитория

- `crates/` — Rust-крейты Cargo workspace (edition 2024, Rust 1.100.0, сборки `--locked`):
  - `fastform-api` — `no_std`-контракты: документ, `ChangeSet`/`Op`, коды ошибок, API плагинов;
  - `fastform-math` — `no_std` без `alloc`: детерминированная математика геометрии;
  - `fastform-core` — документ, `apply` и инверсия, undo/redo, bounds/R-tree, пиксельный
    ластик, restyle, ресурсы;
  - `fastform-render` — `Mesh`/`MeshBuilder`, `DrawBatch`, `MeshCache` (без GPU-типов);
  - `fastform-compose` — манифест, конфиг, lock, реестр плагинов, JSON Schema/CDDL;
  - `fastform-store` — поколения, атомарная запись, lock, trial, safe mode, подписи, GC;
  - `fastform-ffi` — единственное место с `unsafe`; C ABI (`ff_api_version = 3` в HEAD),
    cbindgen-заголовок, C-smoke;
  - `fastform-conformance` — conformance, golden, бенчмарки и crash-harness.
- `plugins/` — T0-плагины кистей: `brush-pencil` (0.1.0) и `brush-eraser` (в разработке
  M5 — 0.2.0).
- `apps/ios/` — iPad-приложение: SwiftUI + UIKit/Metal, раскладка FSD-lite
  (`App → Screens → Features → Entities → Shared`), Xcode-проект генерируется `xcodegen`;
  `apps/ios` вне Cargo workspace. Тесты — `apps/ios/Tests`, UI-тесты — `apps/ios/UITests`.
- `contracts/` — C-заголовок (`ffi/`), JSON Schema и CDDL (`schema/`), WIT-пакет (`wit/`),
  UI-схемы и фикстуры (`ui/`), примеры и фикстуры (`examples/`, `fixtures/`).
- `xtask/` — инструмент гейтов, кодогенерации, golden и задач (`verify`, `codegen`,
  `golden`, `doctor`, `ios` и др.); `.githooks/` и `.github/workflows/ci.yml` (CI на Linux
  запускает `mise run ci`).
- `design/` — спецификации и ADR: `44` (стандарт разработки ИИ-агентами), `45` (API v0),
  `46` (M2), `47` (store), `48` (UI M4), `49` (edit ABI), `50` (M5), `design/adr/`.
- `plan/` — планы реализации (`50`–`60`) и пакеты майлстоунов `plan/milestones/M0.md`…`M4.md`.
- `research/`, `analysis/`, `00-brief.md`, `00-README.md`, `FINAL.md` — исследовательская
  фаза: прецеденты, три архитектурных предложения, разбор, вердикт и итог.
- `spike/` — ранние прототипы и замеры фазы S на iPad (`STATE.md`, `journal.md`,
  `verdict.md`, `decisions.md`, `reports/`); `spike` вне Cargo workspace.
- `reports/` — закоммиченные артефакты: `bench/`, `store/`, `m4/`, `ios/` (человеческие
  device-гейты ждут).
- `golden/`, `tasks/` — golden-манифест и задачи `T-…`; `.config/` — пины версий, политика и
  тестовые манифесты.

## Сборка и проверка

Требования: Rust 1.100.0 (`rust-toolchain.toml`), `mise` (задачи — `mise.toml`). Для iOS —
macOS, Xcode 27.x и `xcodegen` (2.46, проект генерируется из `apps/ios/project.yml`).

Основные команды (из `AGENTS.md` и `mise.toml`):

```sh
mise run verify          # L1: быстрые статические проверки перед коммитом
mise run verify-l2       # L2: сборка, clippy, no_std, границы импортов, golden + iOS arch-check/test-guard
mise run test            # cargo nextest run --workspace --locked
mise run ci              # полный CI-набор (L2 + Swift-гейты + nextest --profile ci + doctests)
mise run verify:selftest # доказывает, что каждая проверка ловит засеянную ошибку
```

Дополнительно:

```sh
mise run ffi-smoke       # C ABI smoke: cc -std=c11 -Wall -Werror
mise run golden          # golden compare; golden-cross — aarch64/x86_64/wasm32
mise run store-tests     # набор тестов fastform-store + CSV-отчёт
mise run store-kill9     # crash-матрица 30 точек (--ignored)
mise run bench-push      # push-бенчмарк; bench-compare / bench-baseline
mise run ios-arch-check  # скан границ слоёв Swift
mise run ios-build       # сборка приложения через xtask ios build
mise run ios-test        # тесты iOS + Swift test-guard
mise run ios-accept      # фикстуры + simulator-пакет (не device-приёмка)
```

Отдельные проверки запускаются через `xtask`, например
`cargo run -q -p xtask -- verify --only <name>`, `xtask codegen --check`,
`xtask doctor`, `xtask agents check`. Мутационный гейт (`mise run mutants`) в L1/L2 не
входит. Правило из `AGENTS.md`: `fastform-api` и `fastform-math` — `no_std`,
`unsafe` разрешён только в `fastform-ffi`, платформенный `cfg` — только в оговорённых
крейтах.

## Где читать детали

- `FINAL.md` — человекочитаемый итог исследования: что строим и почему.
- `00-README.md` и `00-brief.md` — исходный бриф и индекс исследования.
- `design/44-ai-development-standard.md` — стандарт разработки ИИ-агентами и то, как его
  удерживают гейты.
- `design/45`–`design/50` — контракт API, спеки M2–M5; `design/adr/` — принятые решения.
- `plan/` и `plan/milestones/` — планы, статусы и приёмка майлстоунов.
- `AGENTS.md` — карта репозитория для агентов и команды проверок.
- `spike/verdict.md`, `spike/STATE.md`, `spike/reports/` — замеры фазы S и их ограничения.
- `reports/ios/README.md` — что именно должен предоставить человек для device-приёмки.

## Лицензия

Проект распространяется под GNU Affero General Public License v3.0 или любой более
поздней версией (`AGPL-3.0-or-later`). Полный текст — [`LICENSE`](LICENSE).
