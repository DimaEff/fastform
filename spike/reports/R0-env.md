# R0. Окружение — отчёт

Статус: **закрыт после `R0-F`** (раздел «Закрытие после R0-F» в конце). Разделы ниже описывают
состояние до развилки и не переписывались.

## Итог
Инструменты поставлены, скелет собран и протестирован на хосте, `staticlib` под
`aarch64-apple-ios` собирается, проект генерируется. **На устройство сборка не доезжает**, и
причина не в нашем коде: Xcode 16.4 на этом Mac урезан (4.9 ГБ вместо ~15) — в нём отсутствует
iOS-платформа, а iPadOS 26.6.1 в любом случае требует Xcode 26 или новее, который требует
macOS 26.2+. Открыта развилка `R0-F` (`plan/51 §5`), решение — за человеком.

## Числа и факты

| Проверка | Команда | Факт |
|---|---|---|
| Хост | `sw_vers` | macOS 15.3.2 (24D81), Apple M4 |
| Xcode | `xcodebuild -version` | 16.4 (16F6), выбран корректно после `xcode-select` |
| Размер Xcode | `du -sh /Applications/Xcode.app` | **4.9 ГБ** — iOS-платформа вырезана |
| SDK «на бумаге» | `xcodebuild -showsdks` | iOS 18.5 присутствует |
| Сборка | `make build` | ошибка: `iOS 18.5 is not installed. To use with Xcode, first download and install the platform` |
| Устройство | `xcrun devicectl list devices` | `iPad15,3`, `00008122-000C184022DA801C`, available |
| iOS на устройстве | со слов человека | **iPadOS 26.6.1** |
| Подпись | `security find-identity -v -p codesigning` | **0 valid identities**, профилей нет, Apple ID в Xcode не добавлен |
| Rust | `rustc --version` | 1.100.0, таргеты `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `wasm32-unknown-unknown` |
| xcodegen | `xcodegen --version` | поставлен (`arch -arm64 brew install xcodegen`) |
| Диск | `df -h` | 53 ГБ свободно |
| Обновления ОС | `softwareupdate --list` | macOS 27.2.1 (12.99 ГБ, recommended), macOS 15.8.3 (только безопасность) |

**Отдельный факт про окружение агента.** Оболочка работает под Rosetta
(`sysctl.proc_translated = 1`), поэтому `brew` отказывается ставить в `/opt/homebrew`. Правило:
`arch -arm64 brew …`. Rust при этом поставился нативно (`host: aarch64-apple-darwin`).

## Что сделано и чем

```
spike/ws/Cargo.toml            workspace, release: lto=thin, panic=abort
spike/ws/api/src/lib.rs        Sample, Vertex, GeometryBuf, stroke_strip, demo_samples, q()
spike/ws/ffi/src/lib.rs        ff_api_version, ff_vertex_capacity, ff_stroke_vertices, ff_demo_vertices
spike/app/project.yml          xcodegen, iOS 18.0, bridging header, -lfastform_spike, prebuild cargo
spike/app/App/main.swift       CAMetalLayer + CADisplayLink, штрих из Rust, без ввода и документа
spike/app/App/Shaders.metal    ff_vs/ff_fs: только трансформация, геометрию строит Rust
spike/app/App/fastform_spike.h C ABI, сверяется тестом layout_matches_header
spike/Makefile                 lib, test, project, build, signed, install, run, devices, logs
```

Проверено: `cargo test` — 7 тестов зелёные (api 4, ffi 3), в том числе layout заголовка против
Rust-структур и отказ от частичной записи в маленький буфер. `cargo build --release --target
aarch64-apple-ios` → `libfastform_spike.a` 18.6 МБ. `xcodegen generate` → проект создаётся,
`xcodebuild` доходит до выбора destination и падает на отсутствующей платформе.

## Что не получилось

1. **Установка на устройство.** Два независимых блокера: (а) нет iOS-платформы в Xcode 16.4;
   (б) нет подписи — 0 identities и ни одного Apple ID в Xcode. Второй блокер не снимается
   обновлением Xcode: он требует входа в Apple ID в Xcode (бесплатный Personal Team).
2. **Проверка на устройстве, что штрих рисуется.** Код компилируется в staticlib, но кадр на
   экране никто не видел. Поэтому R1 формально не закрыт — только подготовлен.

## Влияние на гейты

| Гейт | Статус после R0 |
|---|---|
| W1-A, W1-AΔ | Нет данных; недостижимы до `R0-F` |
| W1-P | Прогноз невозможен: нет ни одного замера |
| W8, W3 | Блокированы тем же |
| D1–D3 (R8) | **Не блокированы**: детерминизм проверяется на хосте и wasm32, устройство не нужно |

## Дальше

- `R0-F` — единственная развилка, которая сейчас что-то решает: обновлять macOS до 26.2+ и ставить
  Xcode 26/27, или продолжать без устройства.
- Независимо от выбора: R8 можно вести сразу, `make test` уже работает.
- После появления Xcode 26+ и Apple ID: `make signed TEAM=…`, `make install DEVICE=…`, затем R1.

## Закрытие после R0-F (2026-11-15)

Развилка `R0-F` решена человеком в пользу обновления (`decisions.md`, D1, D2). Ниже — что изменилось
относительно разделов выше, проверено командами.

| Проверка | Команда | Факт после обновления |
|---|---|---|
| Хост | `sw_vers` | macOS 27.2.1 (Darwin 27.2.0), Apple M4 |
| Xcode | `xcodebuild -version` | 27.2 (27B52), `xcode-select -p` → `/Applications/Xcode.app/Contents/Developer` |
| iOS-платформа | `make build` | собирается; Metal Toolchain доустановлен (`xcodebuild -downloadComponent MetalToolchain`, 838.9 МБ, 27B47) |
| Устройство | `xcrun devicectl list devices` | `iPad15,3`, iPadOS 26.6.1, `00008122-000C184022DA801C`, available по кабелю |
| Developer Mode | ошибка при установке | был выключен; включён человеком (Settings → Privacy & Security → Developer Mode, перезагрузка) |
| Подпись | `security find-identity -v -p codesigning` | Personal Team `A68XWF77X2`; сертификат `Apple Development: fominienkovd@mail.ru (9ZN2GGXHNM)`; профиль `a20b1791-…mobileprovision` |
| Регистрация устройства | первая сборка с `-destination 'id=…'` | iPad зарегистрирован автоматически; при `generic/platform=iOS` сборка падала с «team has no devices» |
| Установка и запуск | `devicectl device process launch` | приложение установлено и запускается: PID 686, затем 691; `reports/R1-console.txt` |
| Доверие профилю | ошибка запуска | «profile has not been explicitly trusted» — снято человеком (Settings → General → VPN & Device Management) |
| Запись экрана | `devicectl device capture screen-record` | **не поддерживается** (CoreDeviceError 1001); снимок экрана работает |
| Срок профиля | — | бесплатный Personal Team: 7 дней, затем переподписать |

**Чем это закончилось.** Все предусловия R1 выполнены: сборка доезжает до устройства, штрих из Rust
виден на экране (`reports/R1-stroke.md`). Блокеров у R2–R7 нет.
