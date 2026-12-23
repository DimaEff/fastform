# Выпуск FastForm для iPad

Документ описывает подготовку release candidate `0.5.0` (M5) и последующих версий:
версия/build, privacy manifest, export compliance, подпись, архив, `release-check`,
TestFlight, откат и журнал инцидентов. Процедура следует `design/50-m5-release.md`
§12.4–§12.6 и `design/43` (R3/R4).

Статус на момент черновика M5b-03: **release candidate, не выпуск**. Пакет
`plan/milestones/M5.md` — `status: review`; device-артефакты, human bless, подписи
M3/M4 и решение по TestFlight (M5-D7/M5-D15) ожидают человека. Документ не заменяет
эти гейты.

## Версия и build

- Версия приложения: `0.5.0` (`MARKETING_VERSION`), build `5`
  (`CURRENT_PROJECT_VERSION`) — заданы в `apps/ios/project.yml`.
- `apps/ios/Support/Info.plist` подставляет `$(MARKETING_VERSION)` и
  `$(CURRENT_PROJECT_VERSION)`; правило R4 — `0.x.y`.
- `CHANGELOG.md` содержит запись `0.5.0 — M5` с тем же номером и build; `release-check`
  сверяет `Info.plist`, `PrivacyInfo.xcprivacy` и `CHANGELOG.md`.
- Новый выпуск: поднять `MARKETING_VERSION` и `CURRENT_PROJECT_VERSION` в
  `apps/ios/project.yml`, добавить запись в `CHANGELOG.md`, прогнать `release-check`.
  Номера ABI/формата не путать с версией приложения: `ff_api_version = 3`,
  WIT package `fastform:api@1.1.0`, `format_version = 1`, `container_version = 1`.
- Bundle id: `dev.fastform.spike`. До решения человека (M5-D7) bundle id не меняется;
  он также нужен до создания записи App Store Connect.

## Privacy manifest

`apps/ios/Support/PrivacyInfo.xcprivacy` — валидный plist, добавляется в ресурсы
бандла в `apps/ios/project.yml` (`buildPhase: resources`).

- `NSPrivacyTracking` = `false`, `NSPrivacyTrackingDomains` пуст.
- `NSPrivacyCollectedDataTypes` пуст: приложение не собирает и не передаёт данные;
  сеть не используется, crash log хранится локально (без сети/автоотправки/SDK).
- `NSPrivacyAccessedAPITypes` — только реально используемые required-reason API:
  - `NSPrivacyAccessedAPICategoryUserDefaults`, причина `CA92.1` — настройки,
    состояние «нарисовать пальцем», камера/export frame и onboarding в
    `UserDefaults.standard`.
  - `NSPrivacyAccessedAPICategoryFileTimestamp`, причины `C617.1` (метаданные файлов
    внутри контейнера приложения: библиотека документов, `contentModificationDate`)
    и `3B52.1` (размер выбранного пользователем файла импорта через document picker).
- Аудит обязателен при появлении новых API: не добавлять категории без
  использования. Диск, системное время загрузки и другие категории сейчас не
  используются и не заявлены.

## Export compliance

- `ITSAppUsesNonExemptEncryption = false` в `apps/ios/Support/Info.plist`: приложение
  использует только стандартные API платформы и не реализует собственное шифрование.
- Сетевых вызовов и внешних сервисов нет. Если в будущем появятся сеть или
  криптография, значение пересматривается отдельно до upload.

## Подпись и Team

- Team: `A68XWF77X2`, `CODE_SIGN_STYLE: Automatic`, deployment target iOS 27.2,
  iPad only (`TARGETED_DEVICE_FAMILY: 2`).
- Ключи, профили и сертификаты не коммитятся.
- Free Personal Team (R3): профиль живёт 7 дней; установка на iPad — через
  `xcodebuild ... -allowProvisioningUpdates` и `xcrun devicectl`. Это путь по
  умолчанию (b) no-payment fallback, предложенный агентом (M5-D7, M5-D15) и
  требующий явного подтверждения человека в `plan/milestones/M5.md`.
- Платный Apple Developer Program ($99), App Store Connect record, distribution
  cert/profile и выбор bundle id — только по явному решению человека (M5-D7=a).

## Сборка, архив, экспорт и загрузка

Rust-срез и Xcode-проект:

```sh
mise run ios-ffi          # aarch64-apple-ios release libfastform_ffi.a → apps/ios/Vendor/
cd apps/ios && xcodegen generate
```

Архив для устройства (generic iOS, Automatic signing):

```sh
xcodebuild archive \
  -project apps/ios/FastFormDemo.xcodeproj \
  -scheme FastFormDemo \
  -destination 'generic/platform=iOS' \
  -archivePath target/FastFormDemo.xcarchive \
  -allowProvisioningUpdates
```

- Для CI-компиляции без подписи допустим `CODE_SIGNING_ALLOWED=NO`; это только
  compile-check, а не подписанный архив (`release-check --ci-unsigned` всегда
  завершается NO-GO).
- Экспорт `.ipa` (distribution) и загрузка в App Store Connect/Transporter
  выполняются только человеком при D7=a; результат и ключи не хранятся в
  репозитории. Пути и sha256 архива фиксируются человеком в
  `reports/ios/rc-size.csv` (`kind=archive`, `metric=app_bytes|ipa_bytes`).
- Вывод сборки/подписи и версии сохраняется в `reports/rc/archive.txt` (человек
  дополняет ключами и подписью). Версия/сборка должны совпадать с `CHANGELOG.md`.
- `reports/ios/rc-size.csv`: `kind=archive` (`value`/`sha256`) обязан совпадать
  с фактическим размером и digest по `path`. Для файла (`.ipa`) — SHA-256
  байтов и длина файла; для каталога (`.app`) — детерминированный digest:
  обычные файлы (без симлинков), относительные пути с `/`, сортировка по
  UTF-8, конкатенация `relpath || 0x00 || bytes || 0x00`, размер — сумма длин
  файлов. Копируемая команда для обоих случаев:

  ```sh
  python3 - "$PATH" <<'PY'
  import hashlib, os, sys

  path = sys.argv[1]
  if os.path.isfile(path):
      with open(path, "rb") as handle:
          content = handle.read()
      digest, size = hashlib.sha256(content).hexdigest(), len(content)
  else:
      files = []
      for root, _dirs, names in os.walk(path, followlinks=False):
          for name in names:
              full = os.path.join(root, name)
              if os.path.isfile(full) and not os.path.islink(full):
                  rel = os.path.relpath(full, path).replace(os.sep, "/")
                  files.append((rel, full))
      if not files:
          raise SystemExit(f"{path}: empty directory")
      files.sort(key=lambda item: item[0].encode("utf-8"))
      hasher = hashlib.sha256()
      size = 0
      for rel, full in files:
          with open(full, "rb") as handle:
              content = handle.read()
          hasher.update(rel.encode("utf-8"))
          hasher.update(b"\0")
          hasher.update(content)
          hasher.update(b"\0")
          size += len(content)
      digest = hasher.hexdigest()
  print(f"sha256={digest} size={size}")
  PY
  ```

  Подробности и конвенция footprint (`instruments:import:<trace>` ≤96 МиБ,
  `instruments:<trace>` ≤250 МиБ, без подстроки `import` в общем имени) —
  `reports/ios/README.md`.

## `release-check`

Гейт `mise run release-check` (`xtask release-check`, M5b-04) — локальный L4, не
заменяет `verify`/`verify-l2`; strict-режим по умолчанию, `--ci-unsigned` — только
CI-компиляция и NO-GO. Он проверяет машинные гейты, ABI/версии, `plan/milestones/M5.md`
и таблицу «Числа», device-артефакты по схемам §12.1, шесть host CSV в `reports/rc/`,
человеческие гейты (checklist без `pending`, `reports/ios/golden-bless.json`, подписи
M3/M4), подтверждение scope M5-D15, подпись/Info.plist/PrivacyInfo/CHANGELOG и
триаж мутантов.

- До закрытия человеческих гейтов strict-запуск ожидаемо возвращает **NO-GO** со
  списком; это честный результат, а не баг.
- Гейт проверяет наличие, схему, подпись и хеши, но не может доказать авторство
  артефактов; go/no-go подписывает человек.
- Вывод strict-прогона сохраняется в `reports/rc/release-check.txt`.
- Гейт не подписывает, не загружает сборку, не заполняет device-артефакты, не
  благословляет golden, не измеряет W3 и не снижает лимиты.

## Человеческие гейты и артефакты

Порядок и протокол — `reports/ios/README.md`; шаблон — `reports/ios/device-checklist.md`.

1. Device-прогон на iPad Air (W1-A, W8, W4/M4, память/размер, import, M5-сценарий):
   `metrics.csv`, `push.csv`, `rc-size.csv`, `*.trace`, `*.png`, заполненный checklist
   с sha256 артефактов. Агент device-числа не выдумывает; host-артефакты в
   `reports/rc/*.csv` помечены `proxy`.
2. Golden bless и canvas golden: `golden/README.md` и `reports/ios/README.md` описывают
   порядок и `reports/ios/golden-bless.json`
   (`schema: fastform.golden-bless/1`, `blessed_by: human`, ISO дата,
   `manifest_blake3`, `documents`, `canvas_human_bless: blessed`,
   `canvas_golden_sha256`). Агент golden-данные и `golden/manifest.blake3` не меняет.
3. Подписи M3/M4 в `plan/milestones/{M3,M4}.md` — только человек; старт M5 и
   go-ahead 2026-12-20 подписью не являются.
4. Явное подтверждение scope M5-D15 (M5a/M5b split, P7b/`DocumentQueue` исключены,
   W3→M6, TestFlight (b)) и решение D7 — запись с датой в отслеживаемом
   `plan/milestones/M5.md`. Gitignored `.superpowers/` доказательством не является.
   Без подтверждения действует строка M5 `design/43` → NO-GO. Строки go/no-go
   сверяются строго: Scope M5-D15 — ровно `confirmed YYYY-MM-DD`; при D7=b
   TestFlight — ровно `deferred (D7=b, confirmed YYYY-MM-DD)`; при D7=a —
   ровно `accepted (YYYY-MM-DD)` с реальной календарной датой. Отрицания
   (`not confirmed`, `not accepted`, `не принята`) и иные формы отклоняются;
   раздел `## Work packages` обязателен для проверки исключения P7b.
5. Go/no-go — шаблон в `plan/milestones/M5.md` (`design/50 §12.5`).

## TestFlight

TestFlight не подтверждён и не заявлен для `0.5.0`: по умолчанию предложен путь (b)
без платежа; до явного решения человека (M5-D15, M5-D7) строка TestFlight в go/no-go
— NO-GO. При подтверждённом D7=b в `plan/milestones/M5.md` фиксируется решение и
дата, а RC остаётся подписанным free-team архивом на устройстве. При D7=a (явное
одобрение $99 и bundle id) чек-лист:

- [ ] App Store Connect app record создан; bundle id выбран человеком.
- [ ] Distribution certificate и provisioning profile выпущены; ключи не в git.
- [ ] `xcodebuild archive` и export `.ipa` выполнены; версия `0.5.0`, build `5`.
- [ ] Сборка загружена в App Store Connect (Xcode Organizer/Transporter) — человек.
- [ ] Internal testing: сборка обработана и доступна тестировщикам.
- [ ] Установка с TestFlight на iPad Air; пройден M5-сценарий и device checklist.
- [ ] Скриншот/лог принятия приложен к отчёту; строка TestFlight в go/no-go —
      ровно `accepted (YYYY-MM-DD)`.

Все пункты выше — `pending` до выполнения человеком; ни один не отмечен агентом.

## Откат и rollback

- До коммита M5b-04 откат — revert/docs-коммит в пределах worktree; после — только
  новым решением, гейты не ослабляются.
- Если `release-check` (strict) не зелёный или нарушен pin-порог M5-D8: выпуск не
  объявляется, голова ветки фиксирует NO-GO и перечень. Нарушение save/open — стоп и
  ADR (`DocumentQueue` в M5 не импровизируется); нарушение import cap — стоп и
  решение человека, а не снижение лимита агентом.
- Формат документа и контейнера не менялись (`format_version = 1`,
  `container_version = 1`), поэтому документы `0.5.0` читаемы M4-хостом; откат
  приложения на предыдущую подписанную сборку на устройстве не требует миграции
  данных. Crash log локальный и не входит в документ.
- Для TestFlight (если D7=a): остановить раздачу/убрать сборку из testing, установить
  предыдущую принятую сборку; запись — в `docs/incidents.md` при реальном инциденте.

## Журнал инцидентов

Шаблон и правила — `docs/incidents.md`. Запись создаётся при первом реальном
инциденте или серии crash-записей; только закрытые коды, версии, даты и счётчики —
без PII, путей и строк документа. Crash log (`$APP_DATA/diagnostics/crashes.jsonl`,
схема `fastform.crash/1`) локален: передача файла — вручную через Files/`devicectl`,
автоотправки и сетевых SDK нет.

## Ссылки

- `CHANGELOG.md` — состав `0.5.0 — M5`, ограничения и статус W3/W1-AΔ.
- `golden/README.md` — golden-манифест и порядок human bless.
- `reports/ios/README.md` — протокол device-прогона, схемы CSV, `golden-bless.json`.
- `reports/ios/device-checklist.md` — шаблон чек-листа §7.4 + M5-сценарий.
- `apps/ios/README.md` — сборка, запуск и диагностика приложения.
- `plan/milestones/M5.md` — пакет M5, scope-confirmation (M5-D15), go/no-go.
