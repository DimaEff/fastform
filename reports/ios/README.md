# `reports/ios/` — приёмка iPad (M4 + M5, `design/48 §7.3–7.4`, `design/50 §12`)

## Статус: ожидает человека

Агент не имеет iPad Air и не подменяет device-прогон симулятором. В этом
каталоге **нет** выдуманных CSV, трейсов, скриншотов или чисел p95: device
артефакты предоставляет человек, числа сводит агент только из этих
артефактов (`design/50 §12.7`).

- Host-артефакты агента лежат в `reports/rc/` (`w2.csv`, `t0_batch.csv`,
  `restyle_replay.csv`, `preview_replay.csv`, `import_finish.csv`,
  `memory_host.csv`); все они помечены `proxy` и не заменяют device-гейт.
  В `memory_host.csv` фаза `baseline` обязательна и парсится, но исключена из
  incremental cap ≤96 МиБ: порог считается по `off_main`/`owner`/`finish`.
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
| `metrics.csv` | человек (с устройства) | сырые сэмплы W1-A, W8, W4, M5-проб; `design/50 §12.1` |
| `push.csv` | человек (с устройства) | `PushLog`, push 480 p99; T0 native batch, не W3 |
| `rc-size.csv` | человек (с устройства/архива) | `kind=footprint` (≤250 МиБ) и `kind=archive` (≤50 МБ) с provenance |
| `*.trace` | человек (Instruments) | Metal System Trace / Time Profiler |
| `*.png` | человек | скриншоты состояний, M5-сценария и чек-листа |
| `device-checklist.md` | человек | заполненный чек-лист §7.4 + M5-сценарий + SHA |
| `golden-bless.json` | человек | tracked machine-checkable human bless record |
| `README.md` | агент | эта инструкция и честный статус |

Host-артефакты `reports/rc/{w2,t0_batch,restyle_replay,preview_replay,import_finish,memory_host}.csv`
— агентские, все с `scope=proxy` (у `t0_batch.csv` колонки `scope` нет по
схеме: `run,brush,samples,push,duration_ns`, `samples=480`). Ни один
человеческий файл из таблицы не создаётся агентом.
