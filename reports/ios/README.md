# `reports/ios/` — приёмка iPad (Task 22, `design/48 §7.3–7.4`)

## Статус: ожидает человека

Агент не имеет iPad Air и не подменяет device-прогон симулятором. В этом
каталоге **нет** выдуманных CSV, трейсов, скриншотов или чисел p95: device
артефакты предоставляет человек, числа сводит агент только из этих
артефактов (`plan/59`, таблица «Agent vs human»).

- p95 10k (committed rebuild, incremental edit, selection preview ≤ 16.7 мс;
  hit-test ≤ 1 мс; tool update ≤ 2 мс; save ≤ 16.7 мс/1k и ≤ 100 мс/10k; open
  parse ≤ 100 мс/10k) — **device-only**, `PerformanceTests` на симуляторе
  пропускается (`XCTSkip`) и не засчитывается как прохождение.
- Симулятор — только proxy и явно помечается; `mise run ios-test` /
  `mise run ios-accept` на нём не являются device-приёмкой.
- Canvas golden (pixel/SSIM против эталона, D4 дизайна 41) ждёт
  человеческой подписи; `canvas-golden-ios.json` остаётся
  `"human_bless": "pending"`.
- M3 остаётся `status: review` и не объявляется signed; P7a gate закрыт
  ADR-0003 + pinned fixture (path B), это не подпись M3.

## Что нужно предоставить (человек)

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

2. **Device-тесты p95** на физическом iPad Air (`xcodebuild test` с
   приложением на устройстве). Тесты пишут сырые сэмплы в
   `Documents/metrics.csv` (заголовок
   `run,target,metric,scope,sample,duration_ns`; `target=device`) и
   `os_signpost`-интервалы `dev.fastform.spike/pointsOfInterest`
   (`scene.rebuild`, `edit.incremental`, `selection.preview`, `hit_test`,
   `tool.update`, `doc.save`, `doc.open`, `export`, `canvas.frame`,
   `scene.build`).

3. **Metal System Trace / Instruments trace** (`*.trace`) с устройства и
   скриншоты (`*.png`) ключевых состояний. Приложить к отчёту без
   переименования чисел.

4. **`push.csv`** из `Documents/push.csv` (заголовок
   `run,target,stroke,push,samples,duration_ns`, `design/46 §6.1`).

5. **Чек-лист §7.4** — заполнить `device-checklist.md`: pressure/tilt/hover,
   palm rejection, два пальца + Pencil, squeeze/double-tap/barrel roll, 60 Гц,
   safe areas/rotation/Stage Manager, цвет/контраст, память/нагрев 10 минут,
   Files save/open/share sheet, VoiceOver.

## Как снять артефакты с устройства

```sh
# из apps/ios/README.md; идентификатор устройства — из xcrun devicectl list devices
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

Положить `*.trace`, `*.png` и подписанный `device-checklist.md` рядом.
Если budget превышен: зафиксировать число и fallback (committed frame +
selection sub-frame/outline, commit на gesture end) в отчёте; M5
`DocumentQueue` — только при нарушении save/open.

## Состав каталога после human-прогона

| Файл | Кто | Назначение |
|---|---|---|
| `metrics.csv` | человек (с устройства) | сырые p95-сэмплы `PerformanceTests` |
| `push.csv` | человек (с устройства) | `ff_stroke_push` p95, `design/46 §6.1` |
| `*.trace` | человек (Instruments) | Metal System Trace / Time Profiler |
| `*.png` | человек | скриншоты состояний/чек-листа |
| `device-checklist.md` | человек | заполненный чек-лист §7.4 |
| `README.md` | агент | эта инструкция и честный статус |

Ни один из перечисленных человеческих файлов не создаётся агентом.
