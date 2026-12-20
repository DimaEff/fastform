# Device checklist §7.4 — iPad Air

**Статус: ожидает человека (не пройдено агентом).**

- Устройство: ______________________
- iPadOS / build: ______________________
- Дата и тестировщик: ______________________
- Ссылка на `*.trace` / `*.png` / `metrics.csv` / `push.csv`: ______________________

## Сценарий (`design/48 §7.4`)

10 минут рисования без падений/утечек; double-tap; два пальца во время
штриха; поворот; save/open через Files; PNG/PDF визуально корректны;
VoiceOver.

## Чек-лист (отметить после ручной проверки)

| # | Что | Только устройство — почему | Статус |
|---|---|---|---|
| 1 | Pressure / tilt / hover Pencil | симулятор не отдаёт force/tilt | [ ] pending |
| 2 | Palm rejection | нет ладони | [ ] pending |
| 3 | Pencil Pro squeeze / double-tap / barrel roll | нет железа | [ ] pending |
| 4 | Два пальца + Pencil одновременно | жестовая конкуренция | [ ] pending |
| 5 | Реальная задержка / 60 Гц | композитор | [ ] pending |
| 6 | Safe areas / rotation / Stage Manager | симулятор частично | [ ] pending |
| 7 | Цвет / контраст (4.5:1) | другая панель | [ ] pending |
| 8 | Память / нагрев 10 минут | симулятор не показатель | [ ] pending |
| 9 | Files save/open, share sheet | реальная система | [ ] pending |
| 10 | VoiceOver-проход, Dynamic Type | реальная система | [ ] pending |
| 11 | Canvas golden D4 (pixel/SSIM, human bless) | GPU/драйвер | [ ] pending |
| 12 | «Draw with finger»: iPad default off, simulator on, первый Pencil latch, ручной выбор перекрывает | устройство | [ ] pending |

## Числа p95 (заполнить из `metrics.csv` / `*.trace`, не выдумывать)

| Метрика | Бюджет | Факт (p95) | Артефакт | Вердикт |
|---|---|---|---|---|
| committed rebuild 10k | ≤ 16.7 мс | ______ | ______ | ______ |
| incremental edit 10k | ≤ 16.7 мс | ______ | ______ | ______ |
| selection preview 10k | ≤ 16.7 мс | ______ | ______ | ______ |
| hit-test 10k | ≤ 1 мс | ______ | ______ | ______ |
| tool update | ≤ 2 мс | ______ | ______ | ______ |
| save 1k / 10k | ≤ 16.7 / ≤ 100 мс | ______ | ______ | ______ |
| open parse 10k | ≤ 100 мс | ______ | ______ | ______ |

**Подпись человека:** ______________________ (M4 не подписан, пока чек-лист
и canvas golden не закрыты; M3 не становится signed от этой подписи.)
