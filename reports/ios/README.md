# `reports/ios/` — приёмка iPad (M4 + M5, `design/48 §7.3–7.4`, `design/50 §12`)

## Статус: машинные device-артефакты собраны, человеческая приёмка ожидает человека

2026-12-27 к рабочей станции подключён физический iPad Air 11-inch (M3)
(`iPad15,3`, iPadOS 27.2.1 build 24B156, UDID
`00008122-000C184022DA801C`); агент снял реальные device-прогоны и
машинные артефакты через Release XCTest/XCUITest и Instruments (подробно
ниже). Это **не** человеческая приёмка §7.4 / M5-сценарий:
`device-checklist.md` остаётся пустым (`[ ] pending`), подпись человека,
golden/canvas bless, M3/M4 signatures, M5-D15/D7 и go/no-go не
заполнены; строгий `release-check` остаётся NO-GO. Никакие числа не
выдуманы; где gate не проходит, это записано как FAIL, а не подменено
симулятором или фильтрацией строк.

Агент не подменяет device-прогон симулятором и не фабрикует CSV, трейсы,
скриншоты или числа p95: машинные device-артефакты получены с реального
iPad, человеческие артефакты (заполненный `device-checklist.md`, подпись,
`golden-bless.json`, human bless) остаются за человеком; числа сводятся
только из артефактов (`design/50 §12.7`).

- Host-артефакты агента лежат в `reports/rc/` (`w2.csv`, `t0_batch.csv`,
  `restyle_replay.csv`, `preview_replay.csv`, `import_finish.csv`,
  `memory_host.csv`); все они помечены `proxy` и не заменяют device-гейт.
  В `memory_host.csv` фаза `baseline` обязательна и парсится, но исключена из
  incremental cap ≤96 МиБ: порог считается по `off_main`/`owner`/`finish`.
  `reports/rc/archive.txt` — машинный лог подписи архива;
  `reports/rc/release-check.txt` — последний strict `release-check` (NO-GO:
  W1A/W8 FAIL, binary Info.plist gate `build.info_plist`/`build.changelog`,
  отсутствующий `mutants.out/outcomes.json`, человеческие и scope-гейты).
  Эти отчёты — машинные capture, не человеческая подпись; `release-check`
  остаётся NO-GO.
- Пороги `target=device` считаются только для строк с `target=device`;
  `proxy`/`simulator`/`host`/`ci` для device-гейтов отклоняются. Симулятор —
  только proxy и явно помечается; `mise run ios-test` / `mise run ios-accept`
  на нём не являются device-приёмкой.
- Canvas golden (pixel/SSIM против эталона, D4 дизайна 41) ждёт
  человеческой подписи; `apps/ios/Tests/Conformance/canvas-golden-ios.json`
  остаётся `"human_bless": "pending"` (SSIM ≥0.995). Golden-документы D1–D3
  пока только кандидаты в `reports/rc/golden-candidates/documents/` и не
  blessed.
- M3 и M4 остаются `status: review` и не объявляются signed; P7a gate закрыт
  ADR-0003 + pinned fixture (path B), это не подпись M3. Подпись M3/M4
  добавляется только человеком в `plan/milestones/{M3,M4}.md`.
- TestFlight и Scope M5-D15 не подтверждены человеком: строки TestFlight и
  scope override в go/no-go — NO-GO до записи с датой в отслеживаемом
  `plan/milestones/M5.md` (`RELEASING.md`).

### Машинные device-артефакты 2026-12-27 (не human-приёмка)

Устройство: iPad Air 11-inch (M3) (`iPad15,3`), iPadOS 27.2.1 (24B156),
UDID `00008122-000C184022DA801C`; Release-приложение
`dev.fastform.spike` 0.5.0 (5), arm64, подпись Apple Development (free
team, Team `A68XWF77X2`). Прогоны шли через `xcodebuild test` /
`test-without-building` (Release test bundle) и Instruments
`xcrun xctrace record`; подключение к iPad — Wi-Fi/USB (`devicectl` видел
`available (paired)`). Apple Pencil Pro сопряжён, но XCUITest синтезирует
только finger touch, не Pencil hardware, поэтому W1-A/W8 числа ниже — это
честные XCUITest-прогоны с FAIL там, где синтетика не проходит бюджет.

- `metrics.csv` — чистый снимок 1006 data-строк Release-прогона **до**
  trace-прогонов: 40×`w1a.latency`/`w1a.cold` (30 штрихов cold + 10
  first-stroke строк W8), 30×`w1a.latency`/`w1a.warm`, 12×W8
  (`w8.cold_start`, `w8.activation`, `w8.first_stroke`), 30×
  `edit.restyle`/`samples=5000`, 50×`stroke.preview_replay`/`samples=2000`,
  20×`import.resource.finish`/`import`, 800×`PerformanceTests`
  (`scene.rebuild`, `edit.incremental`, `selection.preview`, `hit_test`,
  `tool.update` по 100 на `strokes=10000`; `doc.save` 100×`strokes=1000` +
  100×`strokes=10000`; `doc.open` 100×`strokes=10000`). Trace-прогоны ниже
  дописали дополнительные строки в `Documents/metrics.csv` на устройстве;
  они не включены в этот снимок и не смешаны с ним (снимок не фильтровался
  задним числом).
- W4/M4 и M5-пробы в чистом снимке проходят: `scene.rebuild` p95
  2,408,583 ns; `edit.incremental` p95 3,558,666 ns; `selection.preview`
  p95 113,042 ns; `hit_test` p95 1,084 ns; `tool.update` p95 382,125 ns;
  `doc.save` p95 3,952,666 ns (1k) и 39,637,917 ns (10k); `doc.open` p95
  11,038,167 ns; `edit.restyle` p95 370,333 ns; `stroke.preview_replay`
  p95 179,042 ns; `import.resource.finish` p95 12,543,709 ns (24 MiB PNG,
  без trace-hold, тест 0.272 s).
- W1-A/W8 в чистом снимке — fail, не скрыто: `w1a.cold` N=40 p95
  65,106,541 ns / p99 76,963,084 ns (бюджет p95≤55 ms, p99≤60 ms);
  `w1a.warm` N=30 p95 64,821,000 ns / p99 65,357,166 ns; `w8.cold_start`
  N=12 p95/p99/max 428,570,875 ns (первый запуск после установки; остальные
  331–364 ms, но `release-check` считает max по всем строкам, поэтому FAIL
  ≤400 ms); `w8.first_stroke` max 9,166,745,166 ns — синтетический drag
  XCUITest добавляет секунды до/после касания, это не Pencil и не
  человеческая приёмка; `w8.activation` N=12 присутствует.
- `import-footprint.trace` — реальный Activity Monitor + Points of
  Interest trace (PID приложения, 15 s) во время `testImportResourceFinish`
  с `FASTFORM_IMPORT_TRACE_HOLD_MS=200`: baseline 44,140,384 B → peak
  94,832,552 B → post 69,060,496 B; incremental `phys_footprint` =
  50,692,168 B (48.34 MiB ≤96 MiB), записано в `rc-size.csv` как
  `instruments:import:import-footprint.trace`. Важно: trace-прогон с
  паузами дописал на устройство строки `import.resource.finish` с p95
  30,072,042 ns (>16.7 ms) — это цена пауз для семплинга, они не входят в
  чистый `metrics.csv`; чистый прогон без hold имеет p95 12,543,709 ns.
- `footprint-10k.trace` — реальный Activity Monitor + Points of Interest
  trace (PID приложения, 10 s) во время `testOpenParseP95Under100msAt10k` с
  `FASTFORM_PERF_TRACE_HOLD_MS=15000`: peak 116,492,224 B (111.10 MiB
  ≤250 MiB), steady ≈96.5 MB; записано в `rc-size.csv` как
  `instruments:footprint-10k.trace`. Это workload open/parse 10k, **не**
  10-минутный drawing soak ≤250 МиБ — человеческий 10-минутный прогон
  остаётся незакрытым.
- `w1a-cold.trace` — Time Profiler + Points of Interest (PID приложения,
  46 s) во время `testW1ACold30StrokesOnDevice`; в trace есть signposts
  `acceptance.w1a` и `stroke.first_ink`.
- `w1a-warm.trace` — Time Profiler + Points of Interest (PID приложения,
  45 s) во время `testW1AWarm30StrokesOnDevice` (hold 90 s, тест прошёл за
  134.78 s); в trace есть `acceptance.w1a`. Trace attach снят уже после
  старта/первого штриха, поэтому launch- и `stroke.first_ink` signposts в
  нём отсутствуют; полный cold-набор есть в `w1a-cold.trace`.
- `w8-launch.trace` — Time Profiler + Points of Interest, один
  представительский cold launch через
  `xcrun xctrace record --launch -- dev.fastform.spike` с
  `FASTFORM_ACCEPTANCE=1` (10 s); в trace есть `app.launch`,
  `app.first_frame`, `app.activation`. Это **не** 10-launch trace и без
  `stroke.first_ink`: 10 холодных запусков покрыты чистыми строками W8 в
  `metrics.csv`, `stroke.first_ink` есть в `w1a-cold.trace`; длинные
  `--all-processes`-трейсы на устройстве зависали на финализации и были
  убиты без сохранения (не выдаются за снятый артефакт).
- `w4-performance.trace` — Time Profiler + Points of Interest (PID
  приложения, 30 s) во время `PerformanceTests` с
  `FASTFORM_PERF_START_HOLD_S=8` и `FASTFORM_PERF_END_HOLD_MS=60000`;
  все 7 W4-тестов прошли; в trace есть signposts `scene.rebuild`,
  `edit.incremental`, `selection.preview`, `hit_test`, `tool.update`,
  `doc.save`, `doc.open` (attach после launch, поэтому `app.launch` нет).
  Hold — только sleep тестового харнесса, чистые p95 в `metrics.csv` не
  менялись.
- `device-canvas-empty.png` — реальный скриншот iPad (normal launch):
  пустой документ, 0 strokes, Export disabled, онбординг-карточка
  «Nothing here yet». `device-canvas-30-strokes.png` — скриншот во время
  W1A-warm trace-прогона после 30 синтетических finger-штрихов XCUITest
  (не Pencil и не человеческий M5-сценарий; человеческий сценарий
  остаётся pending).
- `push.csv` — T0 native batch, запущен последним после UI-тестов на
  реальном iPad (тест `testT0Push480P99Under0_8msOnDevice` прошёл за
  0.081 s): 900 строк, один run (id в `push.csv`), target=device,
  samples=480, 30 strokes × 30 pushes; min 30,625 ns, p99 34,792 ns,
  max 37,042 ns
  (бюджет p99 ≤800,000 ns). Это T0, не W3; human-подпись остаётся
  человеку.
- Trace-hold: тесты принимают opt-in env-переменные (по умолчанию 0/off)
  `FASTFORM_IMPORT_TRACE_HOLD_MS` (import), `FASTFORM_PERF_TRACE_HOLD_MS`
  (open parse; использован для `footprint-10k.trace`),
  `FASTFORM_PERF_START_HOLD_S` и `FASTFORM_PERF_END_HOLD_MS` (W4 trace:
  hold до suite и в конце `tool.update`), `FASTFORM_UI_TRACE_HOLD_S`
  (W1A UI-тесты); они только удерживают процесс живым, пока Instruments
  заканчивает съёмку, и не входят в чистый снимок `metrics.csv`
  (trace-прогоны дописывают отдельные строки в `Documents/metrics.csv` на
  устройстве, снимок не фильтровался и не смешивался с ними).
- Системная настройка iPad «Only Draw with Apple Pencil» на время
  XCUITest finger-прогонов временно выключалась и после UI-прогонов
  восстановлена в ON (`value=1`) старым debug-хелпером до его удаления и
  пересборки; в отслеживаемых исходниках и финальной Release-сборке
  debug-хелперов нет.

## Форматы device-артефактов (`design/50 §12.1`)

Один артефакт — своя схема; generic-заголовок отклоняется.

### `metrics.csv`

Заголовок: `run,target,metric,scope,sample,duration_ns`.

- `target`: `device` для device-гейтов (только реальный iPad); `simulator`,
  `host`, `ci`, `proxy` — не device.
- `metric` — точное CSV-имя (`SignpostMetric.rawValue`): `w1a.latency`,
  `w8.cold_start`, `w8.activation`, `w8.first_stroke`, `canvas.frame`,
  `scene.build`, `scene.rebuild`, `edit.incremental`, `selection.preview`,
  `hit_test`, `tool.update`, `doc.save`, `doc.open`, `edit.restyle`,
  `stroke.preview_replay`, `import.resource.finish`, `export`.
  Диагностические имена signpost'ов (`acceptance.w1a`, `app.launch`,
  `app.first_frame`, `app.activation`, `stroke.first_ink`) в CSV не пишутся;
  `app.first_frame` — diagnostic event без CSV-строки.
- `scope` — точные строки producer'ов: `strokes=10000`, `strokes=1000`,
  `samples=2000`, `samples=5000`, `import`, а для W1-A/W8 — ровно пять
  документированных значений: `w1a.cold`, `w1a.warm`, `w8.cold_start`,
  `w8.activation`, `w8.first_stroke` (не `10k`/`1k`). Для `canvas.frame`,
  `scene.build` и `export` принимается только `strokes=10000`: это
  документированный producer-scope, остальные известные scopes отклоняются.
- `duration_ns` — наносекунды; `sample` — индекс сэмпла в прогоне.

### `push.csv`

Точный формат `PushLog`: `run,target,stroke,push,samples,duration_ns`.

- Device-гейт берёт строки `samples=480` и `target=device`; `stroke`/`push` —
  индексы, процентили считаются по `duration_ns`.
- Порог: push 480 p99 ≤ 0.8 мс. Это T0 native batch, **не W3**; W3 в M5 не
  измеряется и не принимается как закрытая proxy/device-строкой.

### `rc-size.csv`

Заголовок: `run,kind,target,metric,value,unit,provenance`. Два вида строк
разделены; `duration_ns`/сэмплы здесь не используются.

- `kind=footprint`: `metric=phys_footprint`, `value` — байты, `unit=bytes`,
  `target=device`. Явная конвенция provenance:
  - общий footprint (10k, 10 минут рисования) — `provenance=instruments:<trace/имя>`,
    порог ≤250 МиБ; в `<trace/имя>` не должно быть подстроки `import`
    (регистр не важен), иначе строка отклоняется как неоднозначная;
  - incremental import footprint — `provenance=instruments:import:<trace/имя>`,
    порог ≤96 МиБ (и, как любая footprint-строка, ≤250 МиБ).
  - Каждая footprint-строка проверяется по порогу; нужна минимум одна
    import-строка (`import:`) и минимум одна footprint-строка. Строка без
    явного маркера (`instruments:import.trace`, `instruments:my-import.trace`)
    или с пустым именем после `import:` отклоняется fail-closed.
- `kind=archive`: `metric=app_bytes|ipa_bytes`, `value` — байты, `unit=bytes`,
  `target=archive` (или `ios`), `provenance=sha256:<64hex>;path=<repo-relative
  путь к .app/.ipa/архиву>`; порог `.app`/`.ipa` ≤50 МБ. `path` обязан лежать
  под `target/` или `reports/ios/archive/` и заканчиваться на `.app`, `.ipa`
  или `.xcarchive`. Симлинки отклоняются до метаданных/хеширования: и в любом
  компоненте пути, и внутри дерева архива. `value` обязан совпадать с
  фактическим размером файла или дерева по `path` (mismatch → NO-GO), как и
  `sha256`.

#### Как воспроизвести digest и размер `.app`/`.ipa`

`release-check` использует два детерминированных алгоритма:

- **Файл** (`.ipa` или файл архива): `sha256` — SHA-256 байтов файла;
  размер — длина файла в байтах. Это `sha256sum <file>`.
- **Каталог** (`.app`): допустимы только обычные файлы; любой симлинк в дереве
  отклоняет проверку до хеширования. Относительный путь внутри каталога пишется
  с `/`, список сортируется лексикографически по UTF-8 байтам относительного
  пути; digest считается по конкатенации
  `relpath(UTF-8) || 0x00 || file_bytes || 0x00` для каждого файла;
  размер — сумма длин содержимого файлов. Пустой каталог недопустим.
  В `rc-size.csv` для `.app` (`metric=app_bytes`) указываются этот digest и
  эта сумма; для `.ipa` (`metric=ipa_bytes`) — digest и длина файла.

Копируемая команда (Python 3, путь — repo-relative или абсолютный):

```sh
python3 - "$PATH" <<'PY'
import hashlib, os, sys

path = sys.argv[1]
if os.path.islink(path):
    raise SystemExit(f"{path}: symlinks are rejected")
if os.path.isfile(path):
    with open(path, "rb") as handle:
        content = handle.read()
    digest, size = hashlib.sha256(content).hexdigest(), len(content)
else:
    files = []
    for root, dirs, names in os.walk(path, followlinks=False):
        for name in names + dirs:
            full = os.path.join(root, name)
            if os.path.islink(full):
                raise SystemExit(f"{full}: symlinks are rejected")
        for name in names:
            full = os.path.join(root, name)
            if os.path.isfile(full):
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

Пример для `.app`: `python3 - "$PWD/target/FastFormDemo.xcarchive/Products/Applications/FastFormDemo.app"`.
Положите `size` в `value`, а `sha256=<digest>;path=<repo-relative путь>`
в `provenance`.

#### Проверка путей в SHA-256 таблице checklist

Пути артефактов в таблице SHA-256 `device-checklist.md` должны быть
repo-relative строго внутри `reports/ios/` (без абсолютных путей, `.`/`..`,
пустых сегментов и `\`). Глоб допускается только в виде ведущей `*` в имени
файла (`reports/ios/*.png`). Симлинки (файл или каталог) и выход
канонического пути за `reports/ios` отклоняются fail-closed; совпавшие файлы
должны иметь записанный SHA-256.

#### Проверка статусов checklist

`human.checklist` считает незакрытыми только статусные элементы:
Markdown-чекбоксы `- [ ]` / `* [ ]` / `+ [ ]` и последнюю (статусную) ячейку
строки таблицы, где есть `[ ]` или `pending` (регистр не важен). Статическая
проза со словом `pending` или `[ ]` вне статусной ячейки не блокирует GO;
строка подписи человека проверяется отдельно.

### Acceptance-режим приложения (opt-in)

Приложение пишет `Documents/metrics.csv` только в явном acceptance-режиме:
переменная окружения `FASTFORM_ACCEPTANCE=1` или launch argument
`--acceptance`. В обычном запуске `AcceptanceHarness` неактивен и CSV не
создаёт; ошибки записи диагностики локальны и молчаливы. W1-A scope задаётся
`FASTFORM_W1A_SCOPE=w1a.cold` или `FASTFORM_W1A_SCOPE=w1a.warm` (по умолчанию
`w1a.cold`; любое другое значение fail-closed — harness неактивен).

Что именно измеряется и где проводка:

- **crash lifecycle**: на старте потребляется `exception_marker.bin`
  (`CrashCapture.recordExceptionMarker()`), затем `.launch` (unclean detection),
  регистрируется `CrashMetricKitSubscriber`; marker документа создаётся только
  для реальной открытой сессии (`documentOpened`/`documentClosed`), поэтому
  запуск/завершение без документа не даёт ложного `unclean_exit`; на
  background/willTerminate вызывается save hook документа, ошибка сохранения
  всё равно оставляет `backgrounded` marker и пишет `save.failed`.
- **W8**: `beginLaunch` — самый ранний код приложения (`AppEnvironment.start`),
  `markFirstFrame` — после фактического presented кадра, `beginActivation` — на
  активации сцены, `markActivated` — когда UI готов, `markFirstInk` — на
  presented первого штриха. Особенность: `beginLaunch` не включает время до
  входа в код приложения (dyld/SpringBoard/загрузка процесса), поэтому это
  измерение «от старта кода приложения», а не полный cold start ОС.
- **W1-A**: delivered touch timestamp (`MetalCanvasView`) → `CAMetalLayer.presentedTime`
  в presented handler после `present`/`commit` (`MetalRenderer`), только на
  устройстве; на симуляторе ветка no-op и W1-A-строки не фабрикуются.
- **`edit.restyle`**: тайминг вокруг `ff_edit_restyle` в `DocumentEditingAdapter`.
- **`stroke.preview_replay`**: тайминг replay в `StrokePreviewScratch.preview`
  с реальным числом сэмплов (допустимо 1…2000, иначе строка не пишется).
- **`import.resource.finish`**: тайминг вокруг `ff_resource_add_finish` в
  `ResourceAddAdapter`.
- Буферы сбрасываются на background/terminate и после probe-событий.
- На устройстве `CAMetalLayer.presentedTime`/`addPresentedHandler` доступны
  только в device SDK; без физического iPad W1-A runtime-путь не проверяется.

## Протокол device-прогона

Подготовка: `mise run ios-ffi`, `cd apps/ios && xcodegen generate`,
`xcodebuild ... -allowProvisioningUpdates build`, установка через
`xcrun devicectl device install app` (см. `apps/ios/README.md`). Идентификатор
устройства — `xcrun devicectl list devices`.

1. **Фикстуры** (детерминированные, seed 7):

   ```sh
   mise run ios-fixture --strokes 1000 --seed 7 --out target/ios-fixture-1000-seed7.fastform
   mise run ios-fixture --strokes 10000 --seed 7 --out target/ios-fixture-10000-seed7.fastform
   ```

   `PerformanceTests` читает `FASTFORM_IOS_FIXTURE_1000` /
   `FASTFORM_IOS_FIXTURE_10000` (путь к файлу), затем
   `target/ios-fixture-<n>-seed7.fastform`, иначе строит эквивалентный
   документ через публичный stroke FFI. Неизвестные seed/size отклоняются
   генератором.

2. **W1-A** (Air 60 Гц): 30 штрихов cold и 30 штрихов warm (30 strokes/cell);
   запуск с `FASTFORM_ACCEPTANCE=1` и `FASTFORM_W1A_SCOPE=w1a.cold` / `w1a.warm`;
   delivered touch time → `CAMetalLayer.presentedTime`; `metrics.csv`:
   `metric=w1a.latency`, `scope=w1a.cold` / `w1a.warm`, `target=device`;
   signpost `acceptance.w1a`; порог p95 ≤55 мс, p99 ≤60 мс; приложить trace.

3. **W8**: 10 холодных запусков подряд (10 cold launches) через скрипт с
   `FASTFORM_ACCEPTANCE=1`; `metrics.csv`: `metric=w8.cold_start`
   (`scope=w8.cold_start`), `metric=w8.activation` (`scope=w8.activation`),
   `metric=w8.first_stroke` (`scope=w8.first_stroke`); diagnostic signposts
   `app.launch`, `app.first_frame` (без CSV-строки), `app.activation`,
   `stroke.first_ink`; пороги: cold start ≤400 мс, первый штрих ≤500 мс от
   активации. `beginLaunch` стартует в коде приложения, не в ОС-загрузчике
   (см. ограничение выше).

4. **W4 / M4-бюджеты** (`PerformanceTests` на устройстве, только device):
   `scene.rebuild`, `edit.incremental`, `selection.preview` — `strokes=10000`,
   ≤16.7 мс; `hit_test` — ≤1 мс; `tool.update` — ≤2 мс; `doc.save` —
   `strokes=1000` ≤16.7 мс и `strokes=10000` ≤100 мс; `doc.open` —
   `strokes=10000`, ≤100 мс. Существующие `canvas.frame`, `scene.build`,
   `export` пишутся в ту же схему и принимаются только со scope
   `strokes=10000`. Симулятор пропускается (`XCTSkip`).
   При превышении save/open — **стоп и ADR**, а не `DocumentQueue` в импровизации.

5. **M5-пробы** (те же writer'ы, `target=device`):
   - `edit.restyle`, `scope=samples=5000`, p95 ≤16.7 мс (T0 replay, не W3);
   - `stroke.preview_replay`, `scope=samples=2000` (чанкованный
     `ff_stroke_push`), p95 ≤4 мс, иначе tail fallback;
   - `import.resource.finish`, `scope=import`, p95 ≤16.7 мс; Incremental
     footprint ≤96 МиБ (`rc-size.csv` `kind=footprint`);
   - `push.csv`: `samples=480`, p99 ≤0.8 мс.

6. **M5-сценарий** (ручной, вместе с 12 пунктами §7.4 в
   `device-checklist.md`): pixel erase (pixel eraser `Split`/`Mask`),
   restyle уже нарисованных штрихов, live import изображения, export frame
   (PNG/PDF, пустой документ — Export disabled), double-tap / Pencil Pro
   squeeze / barrel roll, два пальца + Pencil, поворот/Stage Manager,
   save/open через Files, VoiceOver/Dynamic Type, 10 минут рисования.

7. **Trace + PNG**: Metal System Trace / Instruments (`*.trace`) с устройства
   (W1-A, W8, W4, память/import) и скриншоты (`*.png`) ключевых состояний и
   M5-сценария. Числа не переименовывать.

8. **Подпись и SHA**: в `device-checklist.md` человек вписывает дату,
   тестировщика, ссылки и SHA-256 для `metrics.csv`, `push.csv`,
   `rc-size.csv`, `*.trace`, `*.png`, `golden-bless.json`; все пункты
   остаются не отмеченными (`[ ]`) до ручной проверки. `release-check` сверяет
   sha256, но не может доказать авторство артефактов — `go/no-go` подписывает
   человек.

### Как снять артефакты с устройства

```sh
# идентификатор устройства — из xcrun devicectl list devices
xcrun devicectl device copy from \
  --device "$DEVICE_ID" \
  --domain-type appDataContainer \
  --domain-identifier dev.fastform.spike \
  --source Documents/metrics.csv \
  --destination ./reports/ios/metrics.csv
xcrun devicectl device copy from \
  --device "$DEVICE_ID" \
  --domain-type appDataContainer \
  --domain-identifier dev.fastform.spike \
  --source Documents/push.csv \
  --destination ./reports/ios/push.csv
```

Trace/PNG снимаются через Instruments/Xcode Organizer (или `xcrun devicectl
device capture --help`). Crash log локален:
`Library/Application Support/FastForm/diagnostics/crashes.jsonl` копируется
вручную при разборе инцидента; правила — `docs/incidents.md`.

## Human bless: golden и canvas

Порядок (`design/50 §12.2`, `golden/README.md`):

1. **Кандидаты (агент)**: `reports/rc/golden-candidates/documents/*.fastform`
   + `documents.blake3` — не эталон и лежит вне `golden/`. До bless агент
   гоняет только `FASTFORM_GOLDEN_CANDIDATES=1 cargo run -q -p xtask --
   golden-cross --suite documents` (x86_64/aarch64/wasm32), не `--suite all`:
   `golden/inputs/geometry/` пуст, `--suite all` fail-closed до
   документированного human geometry bless.
2. **Ревью и перенос (человек)**: человек ревьюит байты, переносит одобренные
   файлы в `golden/documents/` и запускает `GOLDEN_BLESS=human cargo run -q -p
   xtask -- golden bless` (пересобирает `golden/manifest.blake3`; агент его
   не правит).
3. **Canvas golden (человек)**: `canvas-golden-ios.json` переводится в
   `"human_bless": "blessed"` (SSIM ≥0.995); до этого — `pending`.
4. **Запись bless (человек)**: создаётся tracked `reports/ios/golden-bless.json`
   со схемой `fastform.golden-bless/1`; поля:

   ```json
   {
     "schema": "fastform.golden-bless/1",
     "blessed_by": "human",
     "blessed_at": "<ISO date>",
     "manifest_blake3": "<BLAKE3 bytes of golden/manifest.blake3>",
     "documents": { "<path>": "<blake3>" },
     "canvas_human_bless": "blessed",
     "canvas_golden_sha256": "<sha256 of canvas-golden-ios.json>"
   }
   ```

   `documents` — записи `golden/documents/*` из манифеста;
   `canvas_golden_sha256` — SHA-256 файла
   `apps/ios/Tests/Conformance/canvas-golden-ios.json`. Наличие только
   манифеста/файлов не заменяет запись: `release-check` сверяет её с
   манифестом и canvas golden.
5. **Follow-up агента (M5b-H, `test-change`)**: после human bless — обновление
   pinned `ExportAcceptanceTests`/`RendererConformanceTests` (pending→blessed).
   В M5b-03 это не выполняется.

## Состав каталога после human-прогона

| Файл | Кто | Назначение |
|---|---|---|
| `metrics.csv` | машинный прогон 2026-12-27 (агент, реальный iPad); human-приёмка/подпись — человек | сырые сэмплы W1-A, W8, W4, M5-проб; `design/50 §12.1` |
| `push.csv` | машинный прогон 2026-12-27 (агент, реальный iPad); подпись — человек | `PushLog`, push 480 p99; T0 native batch, не W3 |
| `rc-size.csv` | машинный прогон 2026-12-27 (агент, реальный iPad/архив); подпись — человек | `kind=footprint` (≤250 МиБ) и `kind=archive` (≤50 МБ) с provenance |
| `*.trace` | машинный прогон 2026-12-27 (агент, Instruments); human-ревью — человек | Instruments-трейсы W1-A/W8/W4/памяти/import |
| `*.png` | машинные скриншоты состояний 2026-12-27 (агент, `devicectl`); M5-сценарий — человек | скриншоты ключевых состояний; человеческий M5-сценарий остаётся pending |
| `device-checklist.md` | человек | заполненный чек-лист §7.4 + M5-сценарий + SHA |
| `golden-bless.json` | человек | tracked machine-checkable human bless record |
| `README.md` | агент | эта инструкция и честный статус |

Host-артефакты `reports/rc/{w2,t0_batch,restyle_replay,preview_replay,import_finish,memory_host}.csv`
— агентские, все с `scope=proxy` (у `t0_batch.csv` колонки `scope` нет по
схеме: `run,brush,samples,push,duration_ns`, `samples=480`). Машинные
device-артефакты 2026-12-27 собраны агентом на реальном iPad и не выдаются
за человеческую приёмку; `device-checklist.md` и `golden-bless.json` агентом
не заполняются.
