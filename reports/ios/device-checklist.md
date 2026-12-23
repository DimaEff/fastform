# Device checklist §7.4 + M5 — iPad Air

**Статус: ожидает человека (не пройдено агентом).** Все пункты ниже остаются
`[ ] pending` до ручной проверки на физическом iPad Air; агент не проставляет
галочки и не вписывает числа.

- Устройство: ______________________
- iPadOS / build: ______________________
- Версия приложения / build: `0.5.0` (`5`) / ______________________
- Дата и тестировщик: ______________________
- Ссылка на `*.trace` / `*.png` / `metrics.csv` / `push.csv` / `rc-size.csv`:
  ______________________

## Сценарий (`design/48 §7.4`, `design/50 §12.2`)

10 минут рисования без падений/утечек (Instruments: footprint ≤250 МиБ);
W1-A: 30 штрихов cold и 30 штрихов warm (p95 ≤55 мс, p99 ≤60 мс); W8: 10
холодных запусков (cold start ≤400 мс, первый штрих ≤500 мс от активации);
double-tap; два пальца во время штриха; поворот; save/open через Files;
PNG/PDF визуально корректны; VoiceOver.

**M5-сценарий:** pixel erase (`Split`/`Mask`, preview/commit/undo), restyle
уже нарисованных штрихов (инспектор, undo), live import изображения (picker,
нормализация, лимиты; без сети), export frame (PNG/PDF, пустой документ —
Export disabled), double-tap / Pencil Pro squeeze / barrel roll (нейтрально,
без выдуманных жестов), два пальца + Pencil.

## Чек-лист (отметить после ручной проверки)

| # | Что | Только устройство — почему | Статус |
|---|---|---|---|
| 1 | Pressure / tilt / hover Pencil | симулятор не отдаёт force/tilt | [ ] pending |
| 2 | Palm rejection | нет ладони | [ ] pending |
| 3 | Pencil Pro squeeze / double-tap / barrel roll | нет железа | [ ] pending |
| 4 | Два пальца + Pencil одновременно | жестовая конкуренция | [ ] pending |
| 5 | Реальная задержка / 60 Гц (W1-A 30 штрихов cold/warm) | композитор | [ ] pending |
| 6 | Safe areas / rotation / Stage Manager | симулятор частично | [ ] pending |
| 7 | Цвет / контраст (4.5:1) | другая панель | [ ] pending |
| 8 | Память / нагрев 10 минут (footprint ≤250 МиБ) | симулятор не показатель | [ ] pending |
| 9 | Files save/open, share sheet | реальная система | [ ] pending |
| 10 | VoiceOver-проход, Dynamic Type | реальная система | [ ] pending |
| 11 | Canvas golden D4 (pixel/SSIM ≥0.995, human bless) | GPU/драйвер | [ ] pending |
| 12 | «Draw with finger»: iPad default off, simulator on, первый Pencil latch, ручной выбор перекрывает | устройство | [ ] pending |
| 13 | M5: pixel erase (`Split`/`Mask`) + undo | GPU/жесты | [ ] pending |
| 14 | M5: restyle стиля (инспектор) + undo | GPU/жесты | [ ] pending |
| 15 | M5: live import изображения (picker, нормализация, лимиты) | реальная система Files | [ ] pending |
| 16 | M5: export frame (PNG/PDF), пустой документ — Export disabled | реальная система экспорта | [ ] pending |
| 17 | M5: double-tap / squeeze / barrel roll без конфликтов жестов | нет железа | [ ] pending |
| 18 | M5: W8 10 cold launches (cold start ≤400 мс, первый штрих ≤500 мс) | реальный запуск/UI | [ ] pending |
| 19 | M5: crash log локален (`fastform.crash/1`, без сети) | контейнер устройства | [ ] pending |

## Числа p95 / гейты (заполнить из `metrics.csv` / `push.csv` / `rc-size.csv` / `*.trace`, не выдумывать)

| Метрика | Бюджет | Факт | Артефакт | Вердикт |
|---|---|---|---|---|
| committed rebuild 10k (`scene.rebuild`, `strokes=10000`) | ≤ 16.7 мс | ______ | metrics.csv | ______ |
| incremental edit 10k (`edit.incremental`, `strokes=10000`) | ≤ 16.7 мс | ______ | metrics.csv | ______ |
| selection preview 10k (`selection.preview`, `strokes=10000`) | ≤ 16.7 мс | ______ | metrics.csv | ______ |
| hit-test 10k (`hit_test`) | ≤ 1 мс | ______ | metrics.csv | ______ |
| tool update (`tool.update`) | ≤ 2 мс | ______ | metrics.csv | ______ |
| save 1k / 10k (`doc.save`, `strokes=1000`/`strokes=10000`) | ≤ 16.7 / ≤ 100 мс | ______ | metrics.csv | ______ |
| open parse 10k (`doc.open`, `strokes=10000`) | ≤ 100 мс | ______ | metrics.csv | ______ |
| W1-A cold (`w1a.latency`, `w1a.cold`) | p95 ≤ 55 мс, p99 ≤ 60 мс | ______ | metrics.csv + trace | ______ |
| W1-A warm (`w1a.latency`, `w1a.warm`) | p95 ≤ 55 мс, p99 ≤ 60 мс | ______ | metrics.csv + trace | ______ |
| W8 cold start (`w8.cold_start`, 10 запусков) | ≤ 400 мс | ______ | metrics.csv + trace | ______ |
| W8 activation / first stroke (`w8.activation`, `w8.first_stroke`) | первый штрих ≤ 500 мс | ______ | metrics.csv + trace | ______ |
| T0 push 480 (`push.csv`, `samples=480`) | p99 ≤ 0.8 мс (не W3) | ______ | push.csv | ______ |
| restyle replay 5k (`edit.restyle`, `samples=5000`) | p95 ≤ 16.7 мс | ______ | metrics.csv + trace | ______ |
| preview replay 2000 (`stroke.preview_replay`, `samples=2000`) | p95 ≤ 4 мс | ______ | metrics.csv + trace | ______ |
| import finish (`import.resource.finish`, `import`) | p95 ≤ 16.7 мс | ______ | metrics.csv + trace | ______ |
| incremental footprint (`kind=footprint`, `phys_footprint`) | ≤ 96 МиБ (import), ≤ 250 МиБ (10k/10 мин) | ______ | rc-size.csv + trace | ______ |
| archive `.app`/`.ipa` (`kind=archive`) | ≤ 50 МБ | ______ | rc-size.csv | ______ |

## SHA-256 артефактов (вписать после снятия; `release-check` сверяет, авторство подписывает человек)

| Артефакт | SHA-256 |
|---|---|
| `reports/ios/metrics.csv` | ______________________ |
| `reports/ios/push.csv` | ______________________ |
| `reports/ios/rc-size.csv` | ______________________ |
| `reports/ios/*.trace` | ______________________ |
| `reports/ios/*.png` | ______________________ |
| `reports/ios/golden-bless.json` | ______________________ |

Golden bless (человек, порядок — `golden/README.md` и `reports/ios/README.md`):
кандидаты `reports/rc/golden-candidates/documents/` → перенос в
`golden/documents/` → `GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless`
→ canvas golden `human_bless: blessed` → tracked `reports/ios/golden-bless.json`
(`schema: fastform.golden-bless/1`). Всё это — `pending` до человека.

**Подпись человека:** ______________________ (M3 и M4 остаются
`status: review`, пока не подписаны отдельно; эта подпись не делает M3/M4
signed и не заменяет запись M5-D15/go/no-go в `plan/milestones/M5.md`.)
