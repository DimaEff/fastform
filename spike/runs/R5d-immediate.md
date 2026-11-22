# R5d. Немедленный показ: `UIUpdateLink.wantsImmediatePresentation`

Цель: проверить, снимает ли публичный путь iOS 18 «немедленного показа» один интервал панели
на нашей схеме. Число: задержка `t0 → presented` (p50/p95), мс.

Почему это, а не флаг компоновщика: R6b закрыл `presentsWithTransaction` — сам по себе он тик
не снимает. Заголовки Xcode 27.2 (`UIKit.framework/Headers/UIUpdateLink.h:47–56`) обещают ровно
то, что искали:

> «Request immediate frame presentation. When enabled, system will request immediate rendering of
> the display frame after last `CATransaction` commit for the current UI update. This allows to
> reduce input to display latency, as rendered display frame will be presented one frame duration
> sooner. … This capability is primarily useful for pencil drawing applications…»

Сопутствующее: `wantsLowLatencyEventDispatch` (события пера доставляются в середине UI-обновления,
времени на обработку вдвое меньше, `UIUpdateInfo.h:42–45`), `UIUpdateInfo.completionDeadlineTime`
(«Missing this completion deadline will result in a presentation delay»), `estimatedPresentationTime`,
`isImmediatePresentationExpected`. Все — `API_AVAILABLE(ios(18.0))`, устройство на iPadOS 26.6.1.

Замер R6b, на который это ложится: путь `commit → presented` не константа, а два уровня —
**~20 мс и ~33 мс**; уровень выбирает фаза коммита относительно отсечки UI-обновления. Значит
33 мс живой руки — это не «два тика физики», а регулярный промах мимо `completionDeadlineTime`.

## Метод

Две схемы на одной и той же трассе (реплей дампа R2 и, если человек за пером, живая рука):

- **базовая:** `guarded` — кадр из обработчика ввода, `presentsWithTransaction = false`, в
  простое кадры не рисуются;
- **немедленная:** `-r5-immediate` — `UIUpdateLink` на виде, `isEnabled = true`,
  `wantsImmediatePresentation = true`, кадр рисуется в фазе `afterLowLatencyEventDispatch`
  (при `-r5-immediate-lowlat` ещё и `wantsLowLatencyEventDispatch = true`), слой переведён на
  `presentsWithTransaction = true` при создании (немедленный показ идёт «после последнего
  `CATransaction` commit»).

На каждый кадр в журнал: `completionDeadlineTime`, `estimatedPresentationTime`,
`isImmediatePresentationExpected`, `isPerformingLowLatencyPhases`, и опоздание
`presented − estimatedPresentationTime`. Задержка считается как в R5: `t0` события → `presented`.

## Делает агент

1. Режим `-r5-immediate` в приложении; кадр из фазы UI-обновления, а не из обработчика касания.
2. Журнал по кадрам: отсечка, оценка момента показа, флаги; отдельно — сколько кадров пришло
   с `presented` и сколько промахнулось мимо оценки.
3. `tools/immediate_stats.py`: сравнение двух журналов (базовая и немедленная), p50/p95 по
   стадиям, доля промахов мимо отсечки, самопроверка на синтетике.
4. Прогон на реплее: две ячейки по схеме, базовая против немедленной.
5. Отчёт, CSV, STATE, журнал, коммит.

## Делает человек

1. Держит Apple Pencil и рисует в приложении ~40 с в каждом режиме, когда агент скажет
   (низколатентная доставка событий существует только для пера).
2. Ничего не нажимает: приложение само зовёт режимы.

## Приёмка

- `make immediate-stats BASE=<лог> IMMEDIATE=<лог>` печатает p50/p95 по обеим схемам.
- В немедленной схеме есть кадры с `expected = 1`, и доля опозданий мимо
  `estimatedPresentationTime` меньше, чем в базовой, — иначе режим не включился.
- p95 `t0 → presented` в немедленной схеме ниже базовой; порог решения — 8 мс (половина тика),
  меньше — «не решено», пишется в отчёт.
- Самопроверка на синтетике: сдвиг −16,7 мс находится, сдвиг 0 — нет.

## Артефакты

`reports/R5d-immediate.md`, `reports/r5d-immediate.csv`, `reports/session-r5d-imm.log`
(строки `R5i:` после правки фазы) и `reports/session-r5d-imm-first.log` (первый заход),
`tools/immediate_stats.py`, `-r5-immediate`, `-r5-immediate-lowlat`, `-r5-immediate-plain`,
`-r5-immediate-continuous`, `-r5-immediate-scene` в приложении, `make immediate`,
`make immediate-stats`.

## Стоп-условие

Если `isImmediatePresentationExpected` на устройстве всегда `0`, режим на этой панели не
включается — это ответ «нет», без подбора обходных путей. Повтор — только после разбора, почему
система отказала (нагрузка, сложность кадра, шторка/сцена).

## Не входит

Ввод (R2), геометрия (R1/R8), PencilKit (R4), 120 Гц, стоимость батареи как отдельный замер
(отмечается качественно).

## Смена метода по ходу (22.11)

Первый заход (кадр только из `beforeCATransactionCommit`, транзакционный путь слоя) дал ответ
«режим не включился» и одновременно показал, **почему**: коммит приходил на 0,43…1,18 мс ПОЗЖЕ
`completionDeadlineTime` (98 % кадров), а заголовок `UIUpdateInfo.h` прямо называет условием
«committing `CATransaction` before the `completionDeadlineTime`». Причина довеска — собственный
`waitUntilScheduled()` транзакционного пути (0,16 → 1,24 мс между буфером и коммитом).

Отсюда правки, каждая отдельным прогоном:

1. **Фаза кадра.** Кадр уходит в самой ранней фазе, где уже есть ввод, — `afterEventDispatch`
   (поздние фазы оставлены страховкой); тик дисплея в немедленном режиме кадров больше не рисует,
   потому что коммит из тика идёт вне фаз обновления.
2. **Звено ставится в `viewDidAppear`**, а не в `viewDidLoad`: в `viewDidLoad` окна ещё нет.
3. **`-r5-immediate-plain`** — обычная презентация вместо транзакционной (проверка, не мешает ли
   собственный `CATransaction`).
4. **`-r5-immediate-continuous`** — звено само заказывает обновления. Первый запуск упал с SIGTRAP:
   `UIUpdateLink without associated phase actions can't request continuous updates`; свойство
   ставится только после добавления действий.
5. **`-r5-immediate-scene`** — звено на окне-сцене вместо вида.
6. **`-r5-hz 60`** — просьба 120 Гц на 60-герцовой панели как подозреваемый.

Плюс след по фазам (`R5i: фаза … expected=… lowlat=… confirmed=…`) и строка «первое живое касание»:
без неё молчание журнала в живой сессии неотличимо от «человек не взял перо».

Приёмка в части живого пера остаётся, но с оговоркой: живая сессия в этот заход не состоялась —
первого касания в журнале нет, поэтому вывод по перу не сделан.

**Дополнение (22.11, после запуска человека).** Живые заходы состоялись: `-r5-immediate-lowlat`
(855 кадров от пера) и он же с `-r5-immediate-continuous` (1005 кадров). В обеих сессиях
`expected=0`, `lowlat=0`, `confirmed=0` в каждом кадре, коммит — за 13,8–15,6 мс до отсечки.
То есть режим не включается и на живой руке; стоп-условие прогона сработало окончательно.
