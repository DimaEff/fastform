# История изменений

## 0.5.0 — M5 (build 5)

Release candidate для iPad (iPadOS 27.2, Team `A68XWF77X2`). Версия `0.5.0` и build `5`
заданы в `apps/ios/project.yml` (`MARKETING_VERSION`, `CURRENT_PROJECT_VERSION`) и
подставляются в `apps/ios/Support/Info.plist`; номер соответствует правилу R4 `0.x.y`.
Статус пакета — `plan/milestones/M5.md` (`status: review`), не подписан; device-прогон,
human bless, подписи M3/M4 и решение по TestFlight ожидают человека.

### Состав M5a / M5b

- **M5a** (ядро и приложение): ластик пикселей, restyle стиля (`ff_edit_restyle`),
  экспорт кадра, живой импорт изображения (document picker, PNG/ImageIO, лимиты
  входа), Pencil-сценарии (double-tap, squeeze, barrel roll — нейтрально/без
  изменения жестов платформы), предикция штриха, локальный crash log
  (`fastform.crash/1`, без сети/автоотправки).
- **M5b** (приёмка и выпуск): acceptance probes/signposts и CSV-схемы (`metrics.csv`,
  `push.csv`, `rc-size.csv`), app-owned `AcceptanceHarness` и проводка проб в
  приложение (opt-in `FASTFORM_ACCEPTANCE=1`/`--acceptance`, W1-A с device
  presentedTime, W8, `edit.restyle`, preview replay, import finish), проводка
  crash lifecycle (`CrashLifecycleCoordinator`, потребление exception marker,
  document markers с background save hook, MetricKit subscriber), host-proxy
  бенчи (`reports/rc/*.csv`), host golden candidates
  (`reports/rc/golden-candidates/documents/`, не blessed), этот пакет
  документов выпуска, `release-check` (M5b-04), версия `0.5.0`, privacy manifest,
  `RELEASING.md`, `docs/incidents.md`, `plan/milestones/M5.md`.
- ABI: `ff_api_version = 3`; WIT `fastform:api@1.1.0`; `brush-eraser 0.2.0`.
  Формат документа и контейнера не менялись: `format_version = 1`,
  `container_version = 1`.

### Ограничения и статус

- **W3**: не закрыт и не измеряется в M5; предложенный агентом перенос W3 → M6
  (M5-D15) требует явного подтверждения человека записью с датой в отслеживаемом
  `plan/milestones/M5.md`; без подтверждения действует NO-GO `design/43`.
  `push.csv` и `reports/rc/t0_batch.csv` — T0 native batch, **не W3**.
- **W1-AΔ**: унаследованные доказательства spike; новых гейтов/чисел в M5 не
  добавляется; собственная W1-A/W8-приёмка — device-прогон человека (W1-A: 30
  штрихов cold/warm, p95 ≤55 мс, p99 ≤60 мс; W8: 10 cold launches, ≤400 мс cold
  start и ≤500 мс до первого штриха).
- **P7b / `DocumentQueue`**: исключены из M5 scope (M5-D15, требует подтверждения);
  при нарушении pin-порогов save/open — стоп и ADR, а не импровизация.
- **TestFlight и платный аккаунт**: решение за человеком (M5-D7/M5-D15). Предложенный
  агентом путь (b) без платежа — signed free-team архив на устройстве; TestFlight не
  заявлен как включённый/отключённый до явного решения. Пока строки go/no-go для
  TestFlight, device-гейтов и подписей — NO-GO/pending.
- Device-числа, device-артефакты, `reports/ios/golden-bless.json`, подписи M3/M4 не
  созданы агентом. Host-артефакты в `reports/rc/*.csv` помечены `proxy` и не
  заменяют устройство.
- Сеть/WASM-рантайм не входят в приложение; Web/CLI вне M5.
- Canvas golden: `human_bless: pending` (SSIM ≥0.995, требует human bless по
  `golden/README.md`).

### Проверка выпуска

- `mise run release-check` (strict) — L4-гейт; до закрытия человеческих гейтов
  ожидаемо NO-GO. Процедура — `RELEASING.md`, протокол — `reports/ios/README.md`,
  шаблон — `reports/ios/device-checklist.md`.
