# R5. Прецеденты ink/canvas-приложений и модель документа

> Исследование для FastForm. Фокус: что реально влияет на архитектуру — модель документа,
> undo, совместная работа, эволюция схемы, ассеты и точки расширения. Продуктовые обзоры
> сжаты до архитектурно значимого.
>
> Легенда: **[Ф]** — факт с первоисточником; **[В]** — вывод из анализа (не цитата источника);
> **[П]** — по памяти, требует проверки перед использованием в решениях.

---

## 0. TL;DR — двенадцать выводов, которые меняют дизайн

1. **У note-taking/ink-приложений почти нет плагинных экосистем не потому, что «ink сложный», а потому что нет трёх вещей одновременно: структурированной объектной модели, платформы, разрешающей исполнять чужой код, и экономического мотива.** Дизайн-инструменты (Figma, Miro) имеют все три. Desktop-редакторы (Blender, Krita, Obsidian, Xournal++) имеют две из трёх и тоже имеют экосистемы. **[В]**
2. **Figma — самый подробно публично разобранный пример плагинной архитектуры поверх canvas-редактора.** Она стоила компании нескольких лет и трёх смен sandbox-модели; ключевая цифра: сериализация одного файла для плагина занимала **14 секунд**, что убило модель «плагин получает копию документа» ([Figma blog](https://www.figma.com/blog/how-we-built-the-figma-plugin-system/)). **[Ф]**
3. **Правильный уровень плагинов для FastForm — не «плагин = произвольный код», а три уровня: данные (кисти, темы, шаблоны), декларативные пайплайны (DSL/граф), код в sandbox.** Данные работают на iOS без ограничений; произвольный код — нет. **[В]**
4. **Модель документа должна быть нормализованной (записи с ID), а не деревом полиморфных объектов.** tldraw, Excalidraw, Rnote независимо пришли к разным формам одного и того же: плоские адресуемые записи + индексы. **[Ф+В]**
5. **Неизвестный тип записи не должен ронять документ.** tldraw честно моделирует отказ **миграции** (`UnknownType`, `TargetVersionTooNew`), но в рантайме незарегистрированный тип роняет загрузку снапшота целиком: встроенный `onValidationFailure` перебрасывает ошибку (`research/10 §7`). Excalidraw чинит элементы по одному и выбрасывает невосстановимые, Xournal++ наоборот отвергает файл при неизвестном атрибуте — и это худший вариант для плагинной системы. **[Ф]**
6. **Undo должен принадлежать ядру и быть diff-based, а не command-based.** tldraw хранит обратные diff'ы записей, а не команды; Rnote хранит снапшоты store. Плагин не должен поставлять свой `undo()` — под совместной работой и replay это ломается. **[Ф]**
7. **CRDT и undo — отдельная тяжёлая проблема.** Loro, зрелая CRDT-библиотека, имеет отдельные design-документы про атомарность undo, no-op инверсии после remote-правок и границы истории; это не «встроено бесплатно» ([Loro undo atomicity](https://github.com/loro-dev/loro/blob/main/context/undo-atomicity.md)). **[Ф]**
8. **Штрих надо хранить как сэмплы + ссылку на кисть, а не как «готовый bezier».** PencilKit хранит 7 каналов на точку; Rnote — только позицию и давление; Excalidraw — точки + давления + параметры сглаживания. Потеря каналов необратима, потеря вычисляемых данных — нет. **[Ф]**
9. **Кэши (bounds, outline, тесселяция, тайлы) не сериализуются как истина.** Rnote помечает render-компоненты `#[serde(skip)]` и пересчитывает их; это же позволяет менять рендерер без миграции документа. **[Ф]**
10. **Пространственный индекс — обязателен уже на 10k штрихов.** Rnote использует R-tree (`rstar`) поверх SlotMap и отдельный R-tree для bounds; запрос — `O(log_M n)` ([R-tree](https://en.wikipedia.org/wiki/R-tree)). **[Ф]**
11. **Детерминизм достижим на уровне геометрии и семантики, но не пикселей.** Общий CPU-растеризатор нужен для экспорта/миниатюр; на экране GPU-различия (AA, gamma) неизбежны. Поэтому «одинаково выглядит» надо определять как «одинаковая геометрия + зафиксированный render profile», а не «побитово равные пиксели». **[В]**
12. **Совместную работу не надо делать в MVP, но журнал операций и стабильные ID надо заложить сразу.** Иначе переход на CRDT — это переписывание документа, а не добавление транспорта. **[В]**

---

## 1. Метод и охват

- Сделано ~45 обращений к источникам: официальная документация (Apple, Figma, tldraw, Krita, Xournal++, Obsidian, Microsoft, Miro), исходный код (Excalidraw, tldraw, Rnote), спецификации (InkML, JSON Canvas), OWASP, MDN.
- Приоритет — код и docs, а не обзоры. Там, где страница отдавала только навигацию (Blender manual), утверждения помечены **[П]**.
- Не проверено первоисточником: точные форматы `.procreate`, `.goodnotes`, `.note` (закрыты и/или реверс-инжинирены сообществом); история COM add-ins в OneNote; детали undo в Automerge. Всё помечено.
- Числа производительности, которые не удалось подтвердить, не приводятся; вместо них — расчёты с явной пометкой.

---

## 2. Прецеденты

### 2.1 Сводная таблица

| Продукт | Модель документа | Формат | Расширяемость | Архитектурный урок |
|---|---|---|---|---|
| **Apple Freeform** | Неизвестна; закрытая | Закрытый, экспорт только PDF | Нет публичного API | Vendor lock-in; AI-функции first-party, не плагины |
| **Procreate** | Растровые слои + метаданные | `.procreate` (zip, не документирован) | Только обмен кистями `.brush` | Богатая параметризация без кода — реальная альтернатива плагинам |
| **Concepts** | Векторно-растровый гибрид | Собственный + экспорт PDF/PNG/PSD/SVG/DXF | Нет | «Каждый штрих — редактируемый вектор» как продуктовое обещание |
| **GoodNotes** | Страницы/тетради, handwriting | Закрытый | Нет | AI и совместная работа — first-party |
| **Notability** | Страницы + аудио | Закрытый `.note` **[П]** | Нет | Аудио, привязанное к штрихам, — отдельный тип данных |
| **LiquidText** | PDF + excerpts + связи | Закрытый | Нет | Модель «документ + граф ссылок», а не холст |
| **Muse / Allume** | Вложенные доски | Закрытый | Нет | Вложенность досок как модель; экспорт PDF/PNG |
| **OneNote** | Иерархия notebook/section/page | Закрытый | Office.js add-ins (manifest + web page) | Bolt-on API: плагин не видит ink и не управляет рендером |
| **Miro** | Board + items | Закрытый | Web SDK 2.0 (iframe + scopes) | Хост владеет рендером; плагин — панель и CRUD items |
| **Figma / FigJam** | Дерево nodes + props | Закрытый `.fig` | Plugin API + sandbox + pluginData | Самый полный референс; огромная цена |
| **Excalidraw** | Плоский массив elements | `.excalidraw` JSON | Нет runtime-плагинов; библиотеки как данные | Permissive restore + seed + versionNonce |
| **tldraw** | Нормализованный store записей | Snapshot JSON | SDK: ShapeUtil, tools, sync | Строгая схема + миграции + diff-undo |
| **Obsidian Canvas** | JSON Canvas граф | `.canvas` JSON | Плагины Obsidian (полный доступ) | Формат открыт; экосистема — из платформы, не из canvas |
| **Rnote** | ECS: SlotMap + компоненты | `.rnote` gzip JSON | Нет (CLI) | Rust-референс: R-tree, кэш рендера, semver-формат |
| **Xournal++** | Страницы/слои/штрихи | `.xopp` gzip XML | Lua-плагины | Строгий парсер убивает forward-compat |
| **Krita** | Растровые слои | `.kra` zip + XML | Python-плагины, ресурсы, 18 brush engines | Кисть = именованный engine + параметры |
| **Blender** | Сцена, data-blocks | `.blend` | Python add-ons | Неограниченный код требует desktop и доверия **[П]** |

### 2.2 Apple Freeform

**Что умеет.** Бесконечные доски, sticky notes, текст, фигуры, линии, стрелки, таблицы, диаграммы, изображения, сканы, ссылки, файлы; перемещение, resize, выравнивание, поворот, блокировка, копирование, описания; папки, поиск, презентация по сценам; совместная работа в реальном времени; синхронизация через iCloud; Mac/iPhone/iPad ([Apple Freeform User Guide](https://support.apple.com/guide/freeform/welcome/mac)).

**Чего не умеет / что важно.**
- Экспорт документирован только как PDF ([там же](https://support.apple.com/guide/freeform/welcome/mac)). Нет открытого обменного формата → нет интеропа, нет внешних инструментов, нет плагинов. **[Ф]**
- Нет публичного API/plugin API для Freeform (в developer documentation Apple такой поверхности нет). **[В]**
- AI-функции пришли как first-party подписка Creator Studio, а не как расширения ([Wikipedia](https://en.wikipedia.org/wiki/Freeform_(software))). **[Ф]**
- Ограничения по размеру доски/количеству элементов публично не заявлены; говорить о них нельзя. **[Ф — отсутствие данных]**

**Урок для FastForm.** Freeform — это «продукт-остров»: отличный UX, нулевая расширяемость и нулевой интероп. Для проекта, у которого плагины — центральная идея, Freeform — анти-референс по модели поставки и референс по UX-ожиданиям (sticky notes, сцены, простота).

### 2.3 Procreate

**Кисти.** Brush Studio имеет 14 групп параметров: Stroke Path (spacing, jitter, fall-off), Stabilization (StreamLine, motion filtering), Taper, Shape (источник формы, rotation, scatter, count), Grain (moving/texturized, scale, blend mode), Rendering (6 режимов, flow, wet edges), Wet Mix (dilution, charge, attack, pull), Color Dynamics, Dynamics (speed-driven size/opacity), Apple Pencil (pressure/tilt/barrel-roll graphs), Properties, Materials (3D), Preview, About ([Procreate Handbook](https://help.procreate.com/procreate/handbook/brushes/brush-studio-settings)).

**Расширяемость.** Только обмен кистями `.brush`; в официальном handbook нет ни слова о кастомных brush engines, плагинах или скриптинге ([там же](https://help.procreate.com/procreate/handbook/brushes/brush-studio-settings)). **[Ф — отсутствие в документации]**

**Формат.** `.procreate` — zip-контейнер; внутренняя структура не документирована, разбирается сообществом и ломается между версиями. **[П]**

**Урок.** Огромная вариативность достижима **параметрами**, а не кодом. Это прямой аргумент за «brush = данные + чистый интерпретатор», а не «brush = плагин с функцией render()». Parameters + graphs дают 90% кастомизации при нулевом риске для детерминизма.

### 2.4 Note-taking: Concepts, GoodNotes, Notability, LiquidText, Muse/Allume

| Продукт | Ключевая модель | Формат/экспорт | Плагины |
|---|---|---|---|
| Concepts | Vector-raster hybrid: каждый штрих — редактируемый вектор; бесконечные слои | Импорт images/PDF; экспорт PDF, PNG, PSD, SVG, DXF ([concepts.app](https://concepts.app/en/)) | Нет; расширение — библиотеки кистей/объектов |
| GoodNotes | Handwriting-first, PDF markup, AI-поиск по рукописному тексту, audio | Экспорт аннотированных PDF; нативный формат не описан ([goodnotes.com](https://www.goodnotes.com/)) | Нет |
| Notability | Заметки + аудио, синхронное с записью | Закрытый; iCloud **[П]** | Нет **[П]** |
| LiquidText | PDF + highlights + excerpts + связи между идеями; проект как карта документов | Экспорт PDF/DOCX ([liquidtext.net](https://www.liquidtext.net/)) | Нет |
| Muse → Allume | Вложенные доски (board внутри board), ink/text/cards/images/PDF/links, Inbox | Экспорт PDF/PNG; iPad/iPhone/Mac ([allume.com](https://allume.com/)) | Нет |

**Урок.** Все пять — закрытые форматы, first-party AI, ноль расширяемости, при этом успешные продукты. Значит, плагины **не являются обязательным условием** успеха в этой категории; они — дифференциатор для профессионального сегмента. **[В]**

### 2.5 OneNote: почему «add-ins» не спасли

**Модель.** Office Add-in = манифест + веб-страница, которая хостится отдельно; в OneNote на вебе она показывается в webview/iframe. API — прокси-объекты `Notebook → Section → Page`, работа через `load()`/`context.sync()` ([Microsoft Learn](https://learn.microsoft.com/en-us/office/dev/add-ins/onenote/onenote-add-ins-programming-overview)).

**Что это значит.** Плагин видит **иерархию страниц**, но не ink-модель, не рендер, не инструменты. Он не может добавить кисть, ластик или новый тип объекта. Это «bolt-on» расширяемость: API построен над готовым продуктом, а не продукт — над API.

**История.** OneNote 2016 поддерживал COM add-ins (нативный код, полный доступ к объектной модели); OneNote for Windows 10 (UWP) их не поддерживал; Microsoft ушла в Office.js + Graph API. **[П]** Точную хронологию надо проверять; архитектурный вывод от этого не меняется: **смена платформенной модели расширяемости ломает экосистему**, и Microsoft выбрала безопасность/кроссплатформенность ценой глубины.

**Урок для FastForm.** Если плагины — центральная идея, API должен проектироваться **до** продукта и покрывать ядро (документ, инструменты, рендер), иначе получится OneNote: плагин умеет вставлять текст на страницу, но не умеет быть кистью.

### 2.6 Miro: iframe + scopes, хост владеет сценой

**Модель.** Miro-приложение — отдельно захостенное веб-приложение, указанное в `sdkUri` манифеста; Miro рендерит его на доске. Манифест (YAML) содержит `appName`, `sdkVersion`, `scopes`, `sdkUri`, OAuth redirect, иконки. Скоупы (`boards:read`, `boards:write`, `identity:read`, `team:write`, `microphone:listen`, `screen:record`, …) подтверждаются пользователем при установке ([Miro app manifest](https://developers.miro.com/docs/app-manifest)).

**API.** Board/items/viewport/UI/notifications/events; поддержаны cards, connectors, embeds, images, frames, shapes, sticky notes, text; часть типов помечена как unsupported ([Miro Web SDK reference](https://developers.miro.com/docs/web-sdk-reference)).

**Экосистема.** Marketplace заявляет 250+ приложений ([miro.com/marketplace](https://miro.com/marketplace/)).

**Урок.** Работающая модель для canvas-продукта: **плагин не рисует сцену, он вызывает coarse-grained API; хост владеет рендером, undo и моделью.** Это ровно тот уровень, который совместим с кроссплатформенностью и детерминизмом. Цена — плагин не может сделать новую кисть.

### 2.7 Figma / FigJam: самый подробный референс

**Эволюция sandbox** ([Figma blog](https://www.figma.com/blog/how-we-built-the-figma-plugin-system/)):

| Этап | Модель | Почему отказались |
|---|---|---|
| 1 | Null-origin iframe + message passing, `loadScene()`/`updateScene()` | Асинхронность заражает API; копирование документа медленное — **14 секунд на сериализацию одного файла** |
| 2 | Duktape (C++) → WASM, main thread, ES5 | Медленно, нужна WASM-компиляция, нет нормального дебага |
| 3 | Realms shim: same JS VM, `with` + Proxy whitelist, same-origin iframe | Быстро и удобно, но в сентябре 2019 нашлись sandbox escapes |
| 4 | QuickJS → WASM + membrane (~500 строк) на opaque handles | Медленнее Realms, но «intrinsically more secure»; объекты снаружи и внутри представлены по-разному |

**Текущий runtime.** Две части: main-thread sandbox с доступом к документу (без DOM/fetch/timers) и null-origin iframe для UI и браузерных API; общение через message passing ([How plugins run](https://developers.figma.com/docs/plugins/how-plugins-run/)).

**Manifest.** `id`, `api`, `main`, `ui`, `editorType` (figma/figjam/dev/slides/buzz), `capabilities` (textreview, codegen, inspect, vscode), `permissions` (currentuser, activeusers, fileusers, payments, teamlibrary), `networkAccess.allowedDomains` с обязательным `reasoning` для `"*"`, `documentAccess: "dynamic-page"` ([manifest docs](https://developers.figma.com/docs/plugins/manifest/)).

**pluginData.** `setPluginData(key, value)`; запись (`pluginId` + `key` + `value`) ≤ **100 kB**; данные скоупятся по plugin ID и недоступны другим плагинам ([setPluginData](https://developers.figma.com/docs/plugins/api/properties/nodes-setplugindata/)). Это готовый паттерн для «чужих» данных в документе.

**Уроки.**
1. Sandbox — это не «галочка», а многолетняя инженерия; для маленькой команды неподъёмно в полном виде.
2. Разделение «доступ к документу» и «браузерные API» — правильная граница; UI-панель не должна иметь доступ к документу напрямую.
3. `pluginData` с namespace + лимитом — минимальная модель forward-compat для данных плагинов.
4. Плагины не могут сами стартовать, не видят другие файлы, не меняют UI вне своего диалога ([Figma security update](https://www.figma.com/blog/an-update-on-plugin-security/)) — это ограничения, которые делают экосистему безопасной.

### 2.8 Excalidraw: JSON-сцена и permissive restore

**Формат.** `.excalidraw` — plaintext JSON: `type: "excalidraw"`, `version: number`, `source`, `elements[]`, `appState`, `files` ([JSON schema docs](https://plus.excalidraw.com/docs/sdk/codebase/json-schema)).

**Элемент.** База: `id`, `x`, `y`, `width`, `height`, `angle`, стили, `seed`, `version`, `versionNonce`, `index` (fractional indexing), `isDeleted`, `groupIds`, `frameId`, `boundElements`, `updated`, `created`, `link`, `locked`, `customData` ([types.ts](https://github.com/excalidraw/excalidraw/blob/master/packages/element/src/types.ts)).

Два поля прямо про детерминизм и коллаборацию:
- `seed` — «Random integer used to seed shape generation so that the roughjs shape doesn't differ across renders»;
- `version` / `versionNonce` — «used to reconcile elements during collaboration ... in case the versions are identical».

**Freedraw.** `points: LocalPoint[]`, `pressures: number[]`, `simulatePressure: boolean`, `strokeOptions: StrokeOptions` ([types.ts](https://github.com/excalidraw/excalidraw/blob/master/packages/element/src/types.ts)). То есть хранится не «готовая ширина», а входные данные + параметры генерации.

**Restore.** `restoreElements()` обрабатывает каждый элемент в `try/catch`, при ошибке логирует и **выбрасывает только этот элемент**; затем чинит ссылки: удаляет bindings на отсутствующие элементы, восстанавливает frame membership, контейнеры текста, sticky notes ([restore.ts](https://github.com/excalidraw/excalidraw/blob/master/packages/excalidraw/data/restore.ts)). Основной механизм — нормализация полей с дефолтами и починка ссылок, а не цепочка версионных миграций, как в tldraw/Rnote.

**Плагины.** Runtime-плагинов нет. Расширение — библиотеки элементов (данные) и React-обёртка `Excalidraw` для встраивания. **[В]**

**Урок.** Для плагинной системы важнее не «миграции», а **устойчивый restore**: один битый/неизвестный элемент не должен убивать документ, а висячие ссылки надо чинить, а не падать.

### 2.9 tldraw: строгая схема, миграции, diff-undo

**ShapeUtil.** Каждый тип фигуры — класс с `static type`, `static props` (runtime-валидаторы), `getDefaultProps`, `getGeometry`, `component`, `getIndicatorPath`. Без `static props` «props accepts any JSON value», и «typos or stale data pass through unchecked» ([shapes docs](https://tldraw.dev/docs/shapes)). Регистрация — `shapeUtils={[CardShapeUtil]}`.

**Store.** Все фигуры — JSON-записи в реактивном store; props и meta должны быть JSON-serializable; схема создаётся `createTLSchema`, store — `createTLStore({ schema })` ([там же](https://tldraw.dev/docs/shapes)).

**Миграции.** `createMigrationSequence({ sequenceId, sequence, retroactive })`, `createMigrationIds('com.myapp.book', { addGenre: 1, ... })` → ID вида `com.myapp.book/1`. Миграция имеет `scope: 'record' | 'store'`, `up`, опциональный `down`, `dependsOn`; номера обязаны идти по +1 ([migrate.ts](https://github.com/tldraw/tldraw/blob/main/packages/store/src/lib/migrate.ts)).

Критично: у системы есть **явная таксономия отказов** — `UnknownType`, `IncompatibleSubtype`, `UnrecognizedSubtype`, `TargetVersionTooNew`, `TargetVersionTooOld`, `MigrationError` ([migrate.ts](https://github.com/tldraw/tldraw/blob/main/packages/store/src/lib/migrate.ts)). Это не «упало», а «мы знаем, почему не можем прочитать».

**Важное уточнение (2026-11-15, `research/10 §7`).** `UnknownType` — причина отказа **миграции**, а не рантайм-плейсхолдер. В рантайме `getShapeUtil` бросает `No shape util found`, а схема шейпов — `T.union` по зарегистрированным `type` с `onValidationFailure`, который перебрасывает ошибку и не переопределяется: снапшот с незарегистрированным типом не загружается. То есть таксономия хороша для миграций, а деградация «неизвестный тип как объект» у tldraw не реализована — это аргумент за наше состояние `Unavailable` (`analysis/14`, `design/41 §3.3`).

**Undo.** HistoryManager хранит два стека записей типа `diff | mark`. Изменения накапливаются в pending diff, `markHistoryStoppingPoint()` сбрасывает их одним шагом; `undo()` применяет обратный diff атомарно. Есть `bailToMark` (откат без redo), `squashToMark` (склеить), режимы `record | record-preserveRedoStack | ignore`. Захватываются только изменения с source `'user'`; `'remote'` игнорируются ([history docs](https://github.com/tldraw/tldraw/blob/main/apps/docs/content/sdk-features/history.mdx), [HistoryManager.ts](https://github.com/tldraw/tldraw/blob/main/packages/editor/src/lib/editor/managers/HistoryManager/HistoryManager.ts)).

**Sync.** `@tldraw/sync` запускает миграции, чтобы клиенты разных версий могли работать вместе; но **обе стороны должны зарегистрировать одинаковые типы, иначе schema validation fails**; схема читает только `props`, `meta`, `migrations`; отсутствие `migrations` на сервере даёт cross-version ошибки ([sync docs](https://tldraw.dev/docs/sync)).

**Assets.** Отдельные asset records; фигуры ссылаются по ID; `TLAssetStore` с `upload`/`resolve`; `resolve` получает scale/DPR и может вернуть resized image; дедупликации нет — только переиспользование по ID ([assets docs](https://tldraw.dev/docs/assets)).

**Урок.** Строгая схема даёт предсказуемость и качественные ошибки, но **плохо совместима с «плагином, которого нет на другой платформе»**. Для FastForm нужна строгая схема ядра + явно «непрозрачные» расширения, а не требование зарегистрировать все типы на всех клиентах.

### 2.10 Obsidian Canvas + Excalidraw plugin

**Canvas.** `.canvas` — открытый JSON Canvas 1.0: `nodes[]` (`id`, `type: text|file|link|group`, `x`, `y`, `width`, `height`, `color`), `edges[]` (`id`, `fromNode`, `toNode`, `fromSide`, `toSide`, `fromEnd`, `toEnd`, `label`); порядок узлов задаёт z-order ([JSON Canvas spec](https://jsoncanvas.org/spec/1.0/), [Obsidian Canvas help](https://obsidian.md/help/plugins/canvas)).

**Экосистема.** Плагины Obsidian — обычные JS/TS-плагины в `.obsidian/plugins/<id>/` с `manifest.json` и `main.js`, класс extends `Plugin`, `onload()`, `addRibbonIcon()` и т.д. ([Obsidian docs](https://docs.obsidian.md/Plugins/Getting+started/Build+a+plugin)). Это full-trust код в Electron-приложении, с предупреждением «one mistake can lead to unintended changes to your vault».

**Excalidraw plugin.** Хранит рисунки как Markdown-файлы (с v1.2.0), поддерживает frontmatter, теги, embeds, OCR, скриптование через ExcalidrawAutomate ([GitHub](https://github.com/zsviczian/obsidian-excalidraw-plugin)).

**Урок.** Экосистема выросла не из canvas-формата, а из **платформы плагинов Obsidian** (desktop, локальные файлы, полный доступ). Сам по себе открытый формат `.canvas` экосистемы не создаёт — он создаёт интероп.

### 2.11 Rnote: Rust-референс для ink

**Стек.** Rust + GTK4, векторный infinite canvas, pressure-sensitive strokes, Rough.js-подобные фигуры; `.rnote` — **gzipped JSON**, формат нестабилен ([GitHub](https://github.com/flxzt/rnote)).

**Формат и версии.** Файл — wrapper `{ version: semver::Version, data: IValue }`; при загрузке версия матчится диапазонами, затем старые структуры конвертируются цепочкой `TryFrom`: `Maj0Min9 → Maj0Min13 → Maj0Min15`. Для каждой минорной версии — отдельный модуль `maj0minN.rs` ([rnoteformat/mod.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/fileformats/rnoteformat/mod.rs)).

**Модель.** `StrokeStore` — явный ECS: `SlotMap<StrokeKey, Arc<Stroke>>` + `SecondaryMap` компоненты: trash, selection, chrono, render. В коде прямо написано: «StrokeStore implements a Entity - Component - System pattern» ([store/mod.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/mod.rs)).

- `render_components` — `#[serde(skip)]`: кэш рендера не часть документа.
- `history: VecDeque<HistoryEntry>`, где `HistoryEntry` хранит `Arc<SlotMap<...>>` — то есть undo через снапшоты store (с Copy-on-Write через `Arc`).
- `key_tree: KeyTree` — R-tree (`rstar`) по bounds штрихов, `#[serde(skip)]`, обновляется при изменении геометрии ([keytree.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/keytree.rs)).

**Штрих.** `BrushStroke { path: PenPath, style: Style }`; `PenPath` состоит из `Element { pos, pressure }` и сегментов; hitboxes кэшируются и `#[serde(skip)]` ([brushstroke.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/strokes/brushstroke.rs), [element.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-compose/src/penpath/element.rs)).

**Рендер.** `RenderComponent` имеет состояние `Complete | ForViewport(Aabb) | BusyRenderingInTask | Dirty`; viewport расширяется на `VIEWPORT_EXTENTS_MARGIN_FACTOR = 0.4`, tolerance масштаба `0.01`; большие/широкие/полупрозрачные штрихи рендерятся одним изображением, иначе — по сегментам ([render_comp.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/render_comp.rs)).

**Плагинов нет**, есть CLI для автоматизации ([GitHub](https://github.com/flxzt/rnote)).

**Урок.** Это ближайший к FastForm по стеку проект. Он подтверждает: (а) ECS + R-tree + кэш — рабочая связка для ink на Rust; (б) документ можно сериализовать как gzip JSON и жить с этим; (в) версии формата лучше раскладывать по модулям и конвертировать цепочкой; (г) без плагинной архитектуры всё это не даёт экосистемы.

### 2.12 Xournal++: строгий формат и Lua сверху

**Формат.** `.xopp` — gzipped XML, «basically the same file format as `.xoj`»; PDF не встраивается, а линкуется: если PDF удалить, фон пропадёт. Новые файлы сохраняются как `.xopp`, чтобы пометить Xournal++-only фичи; Xournal открывает их, только если не использованы новые фичи, и **отвергает неизвестные атрибуты или значения** ([README](https://github.com/xournalpp/xournalpp/blob/master/README.md)).

**Плагины.** Lua 5.3+, папка плагина с `plugin.ini` и Lua-файлом; `initUi` вызывает `app.registerUi({ menu, callback, accelerator })`; API позволяет симулировать UI-действия, читать структуру документа (страницы, размеры, PDF-фон, слои, видимость), вызывать внешние программы, определять экспорт ([Xournal++ plugin guide](https://xournalpp.github.io/guide/plugins/plugins/)).

**Урок.** Два провала: (1) строгий парсер → нет forward-compat, старые версии не открывают новые файлы; (2) API — «нажимать кнопки», а не «управлять моделью» → плагины хрупкие и не могут быть первоклассными инструментами. Оба урока прямо релевантны FastForm.

### 2.13 Krita: brush engines как данные, Python — как UI

**Кисти.** 18 brush engines: Bristle, Chalk, Clone, Color Smudge, Curve, Deform, Dyna, Filter, Grid, Hatching, MyPaint, Particle, Pixel, Quick, Shape, Sketch, Spray, Tangent Normal ([Krita docs](https://docs.krita.org/en/reference_manual/brushes/brush_engines.html)).

**Ресурсы.** Ресурсы — «pluggable bits of data»: brush presets, brush tips, gradients, patterns, workspaces, SeExpr scripts. Основной формат обмена — Resource Bundle: сжатый файл с ресурсами + metadata + manifest для проверки целостности. Krita также читает Adobe `.abr` и `.asl`, документ-встроенные и in-memory ресурсы; метаданные кэшируются в SQLite ([resource management](https://docs.krita.org/en/reference_manual/resource_management.html)).

**Python.** Плагин = папка + `.desktop` с `X-KDE-Library`, `__init__.py`, активация в Python Plugin Manager; можно делать Extension (старт), actions, DockWidget, signals/slots, shortcuts (через отдельный `.action` XML) ([Krita Python howto](https://docs.krita.org/en/user_manual/python_scripting/krita_python_plugin_howto.html)). Ставится ZIP-ом через Python Plugin Importer ([default plugins](https://docs.krita.org/en/reference_manual/default_python_plugins.html)).

**Урок.** Правильное разделение: **движок кисти — это параметризованный ресурс, а не плагин; плагин — это UI и автоматизация.** Krita не даёт Python-плагину писать новый brush engine — и это осознанное ограничение, а не недоработка. Для FastForm это сильный аргумент за «brush DSL/parameters», а не «brush = произвольный код».

### 2.14 Blender: неограниченный код как модель

Add-ons — Python-модули с регистрацией в `bpy`, полный доступ к сцене; ассеты (включая кисти) — отдельные asset libraries с каталогами; с 4.2 развивается extensions platform (add-on/theme, манифест, permissions, онлайн-каталог). **[П]** — детали манифеста и permission-полей нужно проверять по актуальной документации; в ходе исследования страница отдавала только навигацию.

**Урок.** Неограниченный код возможен только на desktop, где пользователь осознанно устанавливает расширения и несёт риск. Это не модель для iOS/веба.

### 2.15 Почему у ink-приложений нет плагинов, а у дизайн-инструментов есть

| Фактор | Ink/note apps | Design tools | Что это значит для FastForm |
|---|---|---|---|
| Структурированность модели | Часто растровые слои/страницы; ink-модель закрыта | Унифицированные nodes + props | Нужна нормализованная объектная модель, иначе плагинам нечего вызывать |
| Критичность latency | Рендер и ввод неразделимы; плагин в горячем пути = риск | Плагин работает по явному действию, рендер хоста отдельно | Плагины не должны быть в per-point pipeline |
| Платформа | iOS: Guideline 2.5.2 запрещает скачивать исполняемый код, меняющий функциональность; 4.7 делает исключения для mini apps/plug-ins под ответственность разработчика | Desktop/web: код разрешён | Только данные/DSL на iOS; код — web/desktop |
| Экономика | Подписка/покупка приложения; нет marketplace-культуры | Marketplace, network effects, pro-сегмент | Плагины должны продаваться/шариться, иначе не появятся |
| Команда | Малые команды, фокус на UX | Крупные продуктовые команды с platform-группой | Полный Figma-путь недоступен; нужен дешёвый вариант |
| Формат | Закрытый, vendor lock-in | Открытые API/плагины как moat | Открытый формат + плагины усиливают друг друга |

Apple-ограничение дословно: «Apps should be self-contained in their bundles, and may not read or write data outside the designated container area, nor may they download, install, or execute code which introduces or changes features or functionality of the app, including other apps» ([App Store Review Guidelines, 2.5.2](https://developer.apple.com/app-store/review/guidelines/)). При этом 4.7 допускает «HTML5 and JavaScript mini apps ... and plug-ins» при ответственности разработчика, а 3.1.1 разрешает Mac App Store приложениям хостить плагины, включаемые вне App Store ([там же](https://developer.apple.com/app-store/review/guidelines/)).

**Вывод [В].** Для FastForm реалистична **platform-tiered extensibility**: iOS — данные + декларативные пайплайны (+, возможно, интерпретируемый DSL/WASM-interpreter без JIT); web/desktop — sandboxed WASM; desktop — опционально native-плагины. Один и тот же документ открывается везде, но набор доступных плагинов разный, и это нормальное, а не аварийное состояние.

---

## 3. Модель документа

### 3.1 Пять конкурирующих моделей

```mermaid
flowchart TB
  subgraph SG["Scene graph (Figma-like)"]
    N1[Board] --> N2[Group]
    N2 --> N3[Stroke]
    N2 --> N4[Image]
  end
  subgraph FL["Flat list + index (Excalidraw)"]
    E1["elements[] + fractional index"]
  end
  subgraph NS["Normalized store (tldraw)"]
    R1["records{id → record}"]
    R2["shape / binding / asset / page"]
    R1 --- R2
  end
  subgraph ECS["ECS (Rnote)"]
    K["SlotMap<StrokeKey, Stroke>"]
    C1[trash]
    C2[selection]
    C3[render cache]
    K --- C1
    K --- C2
    K --- C3
  end
  subgraph OL["Op log / CRDT (Automerge/Loro/Yjs)"]
    O1[op1] --> O2[op2] --> O3[op3]
    O3 --> S[state]
  end
```

| Модель | Плюсы | Минусы | Где работает | Пригодность для плагинов |
|---|---|---|---|---|
| Scene graph (дерево узлов, transforms) | Естественные группы/вложенность; простая иерархия | Сложные ссылки между ветками; перемещение = смена родителя; плохой partial load | Figma, SVG, CAD | Хорошо, если API — «узлы и props» |
| Flat list + fractional index | Простой экспорт/импорт; стабильный z-order; легко diff'ить | Нет вложенности (только groupIds); O(n) выборки без индексов | Excalidraw, Figma-подобные упрощения | Средне: плагин манипулирует массивом |
| Normalized record store | ID-ссылки, частичная загрузка, строгая схема, diff-undo | Нужны индексы и запросы; сложнее для новичка | tldraw, Redux-подобные, БД | Лучше всего: плагин = CRUD записей |
| ECS | Быстрые выборки по компонентам; кэши отдельно от данных; cache-friendly | Нет естественного z-order/иерархии; сложнее сериализация | Rnote, game engines | Плохо как публичная модель, хорошо как внутренняя |
| Op log / event sourcing | Replay, undo, sync, аудит, time travel | Рост лога, компакция, сложность чтения | CRDT, collaborative editors | Хорошо, если ops типизированы и namespaced |

**Рекомендуемая комбинация [В]:** публичная модель — нормализованные записи (как tldraw), внутренние кэши — ECS-подобные компоненты (как Rnote), история — diff/op log (как tldraw/Loro). Это не «одна из пяти», а гибрид, который эксплуатирует сильные стороны каждой.

### 3.2 Представление штриха

**Каналы точки.**

| Канал | PencilKit `PKStrokePoint` | InkML | Excalidraw `freedraw` | Rnote `Element` |
|---|---|---|---|---|
| x, y | `location` | X, Y | `points[]` | `pos` |
| pressure | `force` | F | `pressures[]` | `pressure` |
| time | `timeOffset` | T / timestamps | нет (только `created` элемента) | нет |
| tilt | `altitude`, `azimuth` | OTx, OTy | нет | нет |
| size | `size` | width channel | из `strokeOptions` | `style.stroke_width` |
| opacity | `opacity` | channel | element opacity | цвет с alpha |

Источники: [PKStrokePoint](https://developer.apple.com/documentation/pencilkit/pkstrokepoint), [InkML](https://www.w3.org/TR/InkML/), [Excalidraw types.ts](https://github.com/excalidraw/excalidraw/blob/master/packages/element/src/types.ts), [Rnote element.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-compose/src/penpath/element.rs).

**Что это значит.**
- PencilKit — самый богатый набор каналов; Apple отдельно предупреждает, что azimuth/altitude могут быть оценены, а force приходит с задержкой по Bluetooth, и советует «back-fill» после появления второй точки и продолжать слушать force после отрыва пера ([WWDC19](https://developer.apple.com/videos/play/wwdc2019/221/)). Если FastForm пишет свой движок, эти каналы надо либо сохранять, либо явно объявить, что они не поддерживаются.
- Rnote хранит только pos+pressure — этого достаточно для «красивого» штриха, но tilt-зависимые кисти (карандаш плашмя) невозможны.
- Excalidraw хранит точки + давления + **параметры генерации** (`strokeOptions`), а не результат. Это правильный принцип: документ хранит вход и параметры, рендер вычисляется.

**Пайплайн штриха.**

```mermaid
flowchart LR
  A["raw samples<br/>240 Hz, x/y/p/tilt"] --> B["filter<br/>1€ / EMA smoothing"]
  B --> C["resample / simplify<br/>RDP, ε"]
  C --> D["fit centerline<br/>cubic bezier (Schneider)"]
  D --> E["width profile<br/>pressure/speed/taper"]
  E --> F["outline polygon<br/>perfect-freehand-like"]
  F --> G["tessellate / GPU path"]
  G --> H["raster cache per tile"]
```

- **Сглаживание.** Два разных этапа: фильтрация входа (убрать jitter, не убив latency) и геометрическое сглаживание (уже после фиксации штриха). Смешивать их нельзя: фильтр в реальном времени не должен зависеть от будущих точек.
- **Упрощение.** Ramer–Douglas–Peucker: ε — допуск; худший случай `O(n²)`, лучший `Ω(n log n)` ([Wikipedia](https://en.wikipedia.org/wiki/Ramer%E2%80%93Douglas%E2%80%93Peucker_algorithm)). Применять **после** завершения штриха, не в горячем пути.
- **Bezier-фитинг.** Классический алгоритм Schneider (Graphics Gems) — кубические сегменты с порогом ошибки; даёт компактную центральную линию, но теряет высокочастотные детали давления. Поэтому хранить и сэмплы, и фит.
- **Переменная ширина.** Три подхода: (а) дублировать путь со смещением (быстро, но артефакты на изломах); (б) построить outline-полигон по точкам и давлениям (perfect-freehand: input points → spline → outline points) ([README](https://github.com/steveruizok/perfect-freehand)); (в) SDF/дистанционное поле (дорого, но стабильно). Для ink-приложения — (б) с кэшем outline.

**Что хранить [В].** Полный набор сэмплов в сжатом виде (квантованные координаты + pressure, опционально tilt/time) + ссылку на brush preset + параметры стиля. Производные (outline, bounds, тесселяция) — только кэш.

### 3.3 Масштаб: 10k–100k штрихов

**Расчёт размера (не измерение).** 240 Hz — подтверждённая частота сэмплирования Apple Pencil ([WWDC19](https://developer.apple.com/videos/play/wwdc2019/221/)). Средний штрих 1.5 с → 360 точек.

| Параметр | Значение |
|---|---|
| Сырая точка: x,y f32 + pressure f32 + time u16 + tilt 2×i8 | 16 B |
| Сырой штрих (360 точек) | 5.8 kB |
| Упрощённый штрих (~60 контрольных точек) | 1.0 kB |
| 10k штрихов | 10–58 MB |
| 100k штрихов | 100–580 MB |
| gzip/brotli на float-данных | сжатие 2–4× (оценка) |

Вывод: **100k штрихов — это сотни мегабайт**, и держать их все в памяти в виде объектов с кэшами нереально. Нужны:
- **ленивая загрузка по тайлам/страницам**;
- **culling по R-tree** (см. ниже);
- **кэш рендера с ограничением по памяти** (LRU по тайлам);
- **LOD**: на дальнем зуме — упрощённые полилинии, на близком — полные outline;
- **бинарное кодирование** geometry (не JSON) — JSON с f64 в Rnote-style даёт ~30–40 B на точку.

**Доказательство из Rnote.** `gen_images` принимает `viewport` и `image_scale`; если штрих больше порога `IMAGES_SIZE_THRESHOLD = 1000.0` px (с учётом scale) или ширина > 20% bounds, или есть прозрачность — рендерит одним изображением, иначе по сегментам ([brushstroke.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/strokes/brushstroke.rs)). Кэш помечается `ForViewport(Aabb)` и переиспользуется при совпадении scale в пределах `0.01` ([render_comp.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/render_comp.rs)). Это готовый рецепт.

**Кэш путей.** Outline/тесселяция кэшируются на запись и инвалидируются по паре `(hash(geometry), render_profile)`; при изменении кисти или геометрии — пересчёт. Кэш не сериализуется и не участвует в undo.

### 3.4 Пространственные индексы

| Индекс | Сложность запроса | Плюсы | Минусы | Когда брать |
|---|---|---|---|---|
| Линейный скан | O(n) | Просто | 100k → больно | < 1k |
| Uniform grid | O(1+k) | Быстро, просто | Плохо при неравномерной плотности | Равномерные сцены |
| Quadtree | O(log n) | Адаптивность | Перестройка, pointer chasing | Разреженные |
| R-tree | O(log_M n) средн., O(n) худш. ([Wikipedia](https://en.wikipedia.org/wiki/R-tree)) | Хорош для bboxes, bulk-load, диапазоны | Сложнее обновлять | **Основной выбор** |
| BVH | O(log n) | Оптимален для рендера/ray | Дорогая перестройка | GPU-рендер |

Rnote использует `rstar::RTree<GeomWithData<Rectangle, StrokeKey>>`; операции `keys_intersecting_bounds`, `keys_in_bounds`, `update_with_key` (remove+insert), `rebuild_from_vec` ([keytree.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/keytree.rs)).

**Важно [В].** Индекс — производная структура: он не сериализуется и перестраивается при загрузке. Иначе документ становится заложником конкретной библиотеки.

### 3.5 Что даёт детерминизм

Детерминизм нужен не «для красоты», а для:
1. одинакового hit-testing и выделения на всех платформах;
2. воспроизводимых тестов документов и миграций;
3. replay операций для undo/sync;
4. одинаковых миниатюр и экспорта;
5. предсказуемого поведения плагинов (один и тот же вход → один и тот же выход).

**Что ломает детерминизм и что с этим делать.**

| Фактор | Уровень | Решение |
|---|---|---|
| `sin/cos/pow/exp` в геометрии | семантика | Избегать трансцендентных функций в core-геометрии; при необходимости — фиксированная реализация (libm-версия) или fixed-point |
| Random без seed | семантика | Seed в документе; PRNG от `(doc_seed, record_id, op_index)` — как `seed` у Excalidraw |
| Системное время | семантика | Инжектируемый clock; время — только явный канал сэмпла, не «now» |
| Системные шрифты | layout | Только встроенные/контент-адресуемые шрифты, без fallback |
| Порядок обхода HashMap | сериализация | BTree/индексный порядок; стабильный tie-break по ID |
| GPU AA/gamma | пиксели | Канонический CPU-растеризатор для export/thumbnails; render profile зафиксирован |
| Версия плагина | семантика | Версия плагина пишется в документ; миграция при открытии |

**Ключевое различие [В]:** *семантический* детерминизм (геометрия, bounds, z-order, hit-test) обязателен и достижим. *Пиксельный* детерминизм между Metal/D3D/WebGL — практически нет; его не надо обещать. Вместо этого — «render profile» и канонический растеризатор для экспорта.

---

## 4. Undo/redo

### 4.1 Четыре подхода

| Подход | Как работает | Плюсы | Минусы | Примеры |
|---|---|---|---|---|
| Command pattern | Каждая операция — объект с `do()`/`undo()` | Просто, точечно | Команды дублируют состояние; трудно слить; плагин должен писать undo | Классические редакторы |
| Inverse ops | Хранить обратную операцию | Компактно | Требует точной инверсии; ошибки накапливаются | Некоторые CAD |
| Diff-based | Хранить до/после записей, инверсия вычисляется | Универсально, не зависит от типа; работает для плагинов | Нужен доступ к before-state; память на diff | tldraw |
| Snapshot | Хранить снапшот состояния | Просто, надёжно | Память; дорого для 100k штрихов | Rnote (`Arc<SlotMap>`) |

**Факты.**
- tldraw: стеки `diff | mark`, pending diff, marks, `bail`, `squash`, режимы `record | record-preserveRedoStack | ignore`; remote-изменения не записываются ([history.mdx](https://github.com/tldraw/tldraw/blob/main/apps/docs/content/sdk-features/history.mdx)).
- Rnote: `HistoryEntry { stroke_components: Arc<SlotMap<...>>, trash_components, chrono_components, chrono_counter }` — снапшот компонентов, а не команд ([store/mod.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/mod.rs)).
- Loro: undo обрабатывает **не более одного** элемента истории за вызов; ошибка применения откатывает инверсию; remote-правки могут сделать инверсию no-op, и это не должно «съедать» следующий элемент ([undo-atomicity.md](https://github.com/loro-dev/loro/blob/main/context/undo-atomicity.md), [undo-history-boundaries.md](https://github.com/loro-dev/loro/blob/main/context/undo-history-boundaries.md)).

### 4.2 Почему плагинные архитектуры ломаются именно на undo

Семь типовых отказов **[В, подкреплено источниками]**:

1. **Плагин мутирует состояние в обход транзакции.** Ядро не видит изменение → undo его не откатит. Лечение: единственный путь мутации — `ChangeSet`.
2. **Плагин поставляет свой `undo()`.** Под remote-правками и replay он даёт неверный результат. Лечение: инверсия вычисляется ядром из before/after.
3. **Плагин хранит состояние в памяти, а не в документе.** Ядро откатывает документ, плагин продолжает думать, что состояние старое. Лечение: состояние плагина — записи в документе или явно эфемерное (не влияет на документ).
4. **Плагин пересоздаёт ID при undo.** Ссылки других записей ломаются. Лечение: ID стабильны, undo восстанавливает те же ID (tldraw diff это делает естественно).
5. **Плагин пишет «производные» изменения в историю.** Кэш/пересчёт попадает в undo-stack. Лечение: `Origin::Derived`, `history: ignore`.
6. **Кросс-плагинные транзакции.** Плагин A вызывает B; непонятно, чей это шаг. Лечение: транзакция всегда принадлежит ядру, плагины только добавляют операции.
7. **Склейка по wall-clock.** Недетерминированно и по-разному на устройствах. Лечение: склейка по `gesture_id`/`tx_id`, а не по времени.

### 4.3 Рекомендуемый контракт

```rust
pub struct ChangeSet {
    pub tx_id: TxId,
    pub origin: Origin,          // User | Plugin(PluginId) | Remote(PeerId) | Replay | Derived
    pub gesture: Option<GestureId>,
    pub ops: Vec<Op>,
}

pub enum Op {
    Insert { id: RecordId, parent: RecordId, index: FractionalIndex, value: RecordValue },
    Update { id: RecordId, patch: Patch },
    Delete { id: RecordId },
    Move   { id: RecordId, parent: RecordId, index: FractionalIndex },
    Ext    { id: RecordId, ns: NsId, before: Option<Bytes>, after: Option<Bytes> },
}
```

```mermaid
sequenceDiagram
  participant P as Plugin
  participant C as Core
  participant H as History
  participant D as Document
  P->>C: propose(ChangeSet)
  C->>D: read before-state
  C->>C: validate (schema, bounds, permissions)
  C->>D: apply atomically
  C->>H: record diff(before, after), origin, gesture
  C-->>P: Result<TxId>
  Note over C,H: undo = reverse diff — plugin undo hook отсутствует
```

**Правила.**
- Плагин **предлагает**, ядро **коммитит**. Никаких прямых мутаций.
- Инверсия — всегда ядровая, из before/after.
- Один жест = один undo-step (`gesture_id`), а не таймаут.
- `Origin::Remote` никогда не попадает в локальный undo-stack (как `trackedOrigins` в Yjs и source `'remote'` в tldraw).
- `Origin::Derived` (кэш, пересчёт) не попадает в историю вообще.
- Для непрозрачных плагинных данных undo — это замена blob'а `before → after`; плагин не участвует.

**Почему это важно для «всё есть плагин».** Если кисть, ластик и выделение — плагины, их изменения всё равно должны быть обычными записями документа. Иначе undo становится набором частных случаев, а совместная работа — невозможной.

---

## 5. Совместная работа

### 5.1 OT vs CRDT vs version reconciliation

| Подход | Как работает | Плюсы | Минусы | Пример |
|---|---|---|---|---|
| OT | Трансформация операций относительно чужих | Компактный лог | Нужен центральный сервер; сложная трансформация | Google Docs |
| CRDT | Операции коммутативны/идемпотентны | P2P, offline, сходимость | Память, метаданные, сложный undo | Yjs, Automerge, Loro |
| Version reconciliation | У каждой записи `version` + `versionNonce`, применяется более новая | Просто, дёшево | Не полноценный CRDT; конфликты по полям | Excalidraw |

Excalidraw прямо описывает свою модель в типах: `version` — «sequentially incremented on each change ... to reconcile elements during collaboration or when saving to server»; `versionNonce` — «regenerated on each change ... in case the versions are identical» ([types.ts](https://github.com/excalidraw/excalidraw/blob/master/packages/element/src/types.ts)). Это LWW-на-элемент, не CRDT.

### 5.2 CRDT-библиотеки

| | Yjs | Automerge | Loro | yrs |
|---|---|---|---|---|
| Язык | JS/TS | Rust core + WASM/JS/C | Rust + WASM + Swift | Rust (порт Yjs) |
| Модель | `Y.Doc`, shared types (Map/Array/Text/Xml) | JSON-подобные документы, `change()` | `LoroDoc`: Map/List/MovableList/Text/Tree | совместим с Yjs |
| Undo | `UndoManager(scope, { trackedOrigins, captureTimeout })`, по умолчанию только локальные изменения без origin; `captureTimeout` 500 ms ([docs](https://docs.yjs.dev/api/undo-manager)) | Механика не подтверждена источниками — проверять | `UndoManager`, checkpoints, атомарный rollback ([design notes](https://github.com/loro-dev/loro/blob/main/context/undo-atomicity.md)) | `UndoManager` (как Yjs) |
| Память | Хорошая | Automerge 3: ~10× сокращение памяти ([README](https://github.com/automerge/automerge)) | Columnar encoding, shallow snapshot ([README](https://github.com/loro-dev/loro)) | Хорошая |
| Сильная сторона для FastForm | Зрелость, JS-экосистема | Документная модель, Rust | MovableList/Tree, Rust-first, time travel | Rust + совместимость |

**Важно.** Yjs `doc.gc = false` отключает сборку мусора, чтобы можно было восстанавливать старое содержимое ([Y.Doc](https://docs.yjs.dev/api/y.doc)). Для undo это часто необходимо, но память растёт.

### 5.3 CRDT + undo: почему это не бесплатно

- Yjs: undo скоупится по типам и origin'ам; по умолчанию трекаются только локальные изменения без origin, remote — нет ([docs](https://docs.yjs.dev/api/undo-manager)). Это работает, пока **все** изменения идут через транзакции с корректным origin.
- Loro: отдельные design-документы описывают, что undo применяет максимум один элемент, при ошибке откатывает инверсию, а remote-удаление может сделать инверсию no-op; no-op не должен «проваливать» историю ([undo-atomicity.md](https://github.com/loro-dev/loro/blob/main/context/undo-atomicity.md), [undo-history-boundaries.md](https://github.com/loro-dev/loro/blob/main/context/undo-history-boundaries.md)).
- Вывод **[В]**: undo в CRDT — это не «вызвать библиотеку», а согласованная семантика: что считать одним шагом, как вести себя при конфликте, что делать с no-op. Если плагины добавляют свои операции, эта семантика должна быть общей.

### 5.4 CRDT + плагины

Три несовместимости, которые надо решать заранее **[В]**:

1. **Схема.** tldraw sync требует, чтобы обе стороны зарегистрировали одинаковые типы, иначе connection fails schema validation ([sync docs](https://tldraw.dev/docs/sync)). В мире плагинов «одинаковые типы» недостижимы: у одного клиента плагин есть, у другого нет. Решение — unknown records как first-class: opaque payload + bounds + z-index, без валидации внутренней структуры.
2. **Детерминизм операций.** CRDT требует, чтобы применение операций было детерминированным. Если плагин при применении операции использует `rand()`/`now()`, сходимость ломается. Решение — операции содержат все параметры; плагин не вычисляет скрытых значений.
3. **Undo-семантика.** Плагин не должен владеть undo. Все inverse-операции — из ядра.

### 5.5 Нужно ли закладывать сейчас

**Рекомендация [В]:** нет — реализовывать, да — проектировать.

Что заложить в MVP, чтобы потом не переписывать:
- стабильные `RecordId` (ULID/UUIDv7), глобально уникальные;
- `FractionalIndex` для z-order (как Excalidraw/tldraw);
- per-record `version` + `version_nonce` (как Excalidraw) — дёшево и сразу помогает при импорте/конфликтах;
- append-only `ops.log` (опционально, можно выключить) с типизированными операциями;
- `doc_id` + `client_id` в документе;
- запрет плагинам генерировать ID/время/random самостоятельно — только через host.

Тогда добавление CRDT (Loro или yrs) — это транспорт и merge, а не смена модели.

**Отдельно про ink [В].** Не надо синхронизировать точки на 240 Hz. Завершённый штрих — иммутабельная запись; рисование в процессе — эфемерное presence-состояние (не документ). Это снимает 90% нагрузки и конфликтов. Исключение — совместное рисование «поверх» в реальном времени, но это можно делать через ephemeral-канал.

---

## 6. Эволюция схемы

### 6.1 Четыре стратегии

| Стратегия | Как | Плюсы | Минусы | Пример |
|---|---|---|---|---|
| Строгая схема + миграции | `sequenceId/version`, `up/down`, `dependsOn`, явные ошибки | Предсказуемость, качественные ошибки | Требует регистрации типов на всех клиентах | tldraw |
| Permissive normalize | Каждое поле с дефолтом, элемент в try/catch, починка ссылок | Живучесть, forward-compat | Скрытые потери данных, «тихая» деградация | Excalidraw |
| Versioned wrapper + цепочка конверсий | semver в конверте, `TryFrom` между версиями | Чёткие границы, тестируемо | Много кода на версию | Rnote |
| Строгий парсер | Отказ при неизвестном атрибуте | Простота | Нет forward-compat, старые клиенты не открывают новые файлы | Xournal++ |

**Факты.**
- tldraw: ID миграций `sequenceId/N`, номера строго +1, `scope: record|store`, `retroactive` по умолчанию true, `dependsOn` для кросс-последовательностей ([migrate.ts](https://github.com/tldraw/tldraw/blob/main/packages/store/src/lib/migrate.ts)).- tldraw: явные причины отказа — `UnknownType`, `IncompatibleSubtype`, `UnrecognizedSubtype`, `TargetVersionTooNew`, `TargetVersionTooOld`, `MigrationError` ([migrate.ts](https://github.com/tldraw/tldraw/blob/main/packages/store/src/lib/migrate.ts)).
- Rnote: semver-конверт + цепочка `TryFrom` между `Maj0Min5Patch8 → ... → Maj0Min15` ([rnoteformat/mod.rs](https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/fileformats/rnoteformat/mod.rs)).
- Excalidraw: `restoreElements` ловит ошибку на элементе, удаляет его и продолжает; чинит bindings/frame/container ([restore.ts](https://github.com/excalidraw/excalidraw/blob/master/packages/excalidraw/data/restore.ts)).
- Xournal++: «rejects unknown attributes or values» ([README](https://github.com/xournalpp/xournalpp/blob/master/README.md)).

**Сравнение форматов.**

| Формат | Контейнер | Схема | Версионирование | Неизвестные данные | Плагины |
|---|---|---|---|---|---|
| `.excalidraw` | Plain JSON | `elements[]`, `appState`, `files` | `version: number` + нормализация полей | `customData` сохраняется; неизвестный элемент может быть отброшен при restore | Нет runtime-плагинов; библиотеки как данные |
| tldraw snapshot | JSON (`document` + `session`) | Записи по `typeName`, `StoreSchema` | `sequenceId/N`, `up/down`, `retroactive` | Строгая схема; неизвестный тип — `UnknownType` при миграции и отказ загрузки в рантайме (`§2.9`) | SDK-плагины (код в приложении), не загружаемые |
| `.rnote` | gzip JSON | Wrapper `{version, data}` | semver + цепочка `TryFrom` по минорным версиям | Зависит от serde-структуры; неизвестные поля игнорируются по умолчанию | Нет |
| `.xopp` | gzip XML | XML-дерево страниц/слоёв | Нет явной версии; новые фичи = новый атрибут | **Отвергает** неизвестные атрибуты | Lua (UI-автоматизация) |
| `.kra` | ZIP | `maindoc.xml` + слои + ресурсы | Версия в `maindoc` | Частично; неизвестные ресурсы игнорируются | Python (UI/автоматизация), resource bundles |
| `.canvas` | JSON | JSON Canvas 1.0 | Не описано в спеке | Поля узлов фиксированы; расширения не предусмотрены | Плагины Obsidian (полный доступ к vault) |
| `.procreate` | ZIP | Не документирован | Не документирован | Неизвестно | Нет |
| `PKDrawing` | Opaque archive | `PKStroke`/`PKStrokePath` | Не документирован | Только через PencilKit | Нет |
| `.fig` | Закрытый | Дерево nodes | Внутренняя | Неизвестно | Plugin API + `pluginData` |

**Вывод [В].** Ни один из открытых форматов не решает задачу «данные неизвестного плагина» полностью: Excalidraw ближе всех (`customData`), tldraw — через `pluginData`-подобные `meta`, но требует регистрации типов. FastForm должен сделать `ext` обязательным элементом модели, а не опциональным расширением.

### 6.2 Правила для неизвестных данных плагинов

1. **Namespace + версия.** Ключ: `<plugin_id>/<field>@<major>`. Пример: `com.acme.ai/highlight@1`.
2. **Непрозрачность.** Ядро не парсит содержимое; хранит как `Bytes`/`JsonValue` и возвращает плагину без изменений.
3. **Сохранение при экспорте.** Даже если плагина нет, данные остаются в файле (иначе «открыл на iPad — потерял AI-разметку»).
4. **Ограничение размера.** Как Figma `pluginData` ≤ 100 kB на запись ([docs](https://developers.figma.com/docs/plugins/api/properties/nodes-setplugindata/)); большие данные — в assets.
5. **Bounds.** Ядро требует, чтобы запись имела валидные bounds, даже если плагин отсутствует; иначе нельзя ни отрисовать placeholder, ни выделить.
6. **Никаких side-channel ссылок.** Плагинные данные не должны ссылаться на записи, которые могут исчезнуть; ссылки — только на стабильные ID с обработкой «dangling».

### 6.3 Деградация при отсутствии плагина

| Сценарий | Поведение | Обоснование |
|---|---|---|
| Плагин не установлен | Placeholder по bounds + badge «плагин недоступен»; данные сохраняются | Как unknown element в Excalidraw, но без потери |
| Плагин старее документа | Попытка миграции; при неудаче — read-only для этих записей | tldraw `TargetVersionTooOld` |
| Плагин новее документа | Открыть, но не перезаписывать без миграции | tldraw `TargetVersionTooNew` |
| Неизвестный тип записи | Generic node: bounds, z-index, transform; рендер placeholder | Иначе документ не открывается |
| Битый плагинный blob | Сохранить как opaque, показать ошибку, не удалять | Потеря данных хуже, чем ошибка |
| Плагин удалён насовсем | Экспорт сохраняет `ext`; «vacuum» — только по явной команде | Пользователь может вернуть плагин |

### 6.4 Импорт/экспорт

| Направление | Что делать | Риски |
|---|---|---|
| Импорт Excalidraw JSON | Маппинг elements → records; `customData` → ext | Потеря `strokeOptions` при несовпадении кистей |
| Импорт JSON Canvas | nodes/edges → records | Нет z-order кроме порядка массива |
| Импорт PDF | Asset + page raster/vector background | Безопасность парсера |
| Импорт изображений | Asset по hash; сохранить оригинал | Decompression bomb |
| Экспорт PDF | Канонический растеризатор; unknown → raster fallback | Потеря редактируемости |
| Экспорт SVG | Вектор для известных; unknown → `<image>` fallback | Размер |
| Экспорт JSON | Полный документ с ext | Размер; версия формата |

**Правило [В].** Экспорт не должен «молча терять» неизвестные данные. Либо сохранить (JSON), либо явно предупредить (PDF/SVG).

---

## 7. Ассеты

### 7.1 Модель хранения

```mermaid
flowchart LR
  D[Document records] -->|asset_id| A[Asset store]
  A --> M[manifest: id, mime, size, hash, dims]
  A --> B[(blobs by sha256)]
  A --> T[thumbnails cache]
  B --> P[PDF page cache]
  B --> I[image decode cache]
```

- **Content-addressed.** ID = SHA-256 содержимого. Дедупликация бесплатна; одинаковые картинки в 10 местах = один blob.
- **Refcount/GC.** Mark-and-sweep по ссылкам из записей; удаление только при нуле ссылок и по явной команде.
- **Thumbnails** — производные, не в документе.
- **tldraw-подход:** asset records + `TLAssetStore.upload/resolve`; `resolve` получает scale/DPR и может вернуть resized variant ([assets docs](https://tldraw.dev/docs/assets)). Дедупликации у tldraw нет — это то, что FastForm должен добавить.

### 7.2 Размеры (типичные, для планирования)

| Тип | Размер | Где хранить |
|---|---|---|
| Geometry штриха | 1–6 kB | В документе (сжато) |
| PNG 2048×2048 | 1–8 MB | Asset store |
| PDF 50 страниц | 2–50 MB | Asset store, оригинал |
| PDF page raster @2x | 2–10 MB/стр. | Кэш, не документ |
| Thumbnail 256×256 | 10–30 kB | Кэш |

### 7.3 Безопасность

OWASP File Upload Cheat Sheet перечисляет: decompression bombs (ZIP/XML, «billion laughs»), подделку Content-Type, уязвимости парсеров изображений, XXE, path traversal, XSS через активный контент; рекомендует allowlist расширений, проверку сигнатур, перекодирование изображений, лимиты размера **после** декомпрессии, sandbox/AV, генерацию имён сервером ([OWASP](https://cheatsheetseries.owasp.org/cheatsheets/File_Upload_Cheat_Sheet.html)).

**Правила для FastForm [В].**
- PDF/изображения парсить только в sandbox (отдельный процесс / WASM-инстанс), с лимитами: max bytes, max pages, max pixels, timeout.
- Никакого исполнения JS из PDF; никаких внешних ссылок при рендере.
- SVG не рендерить как активный документ; либо растеризовать, либо санитизировать.
- Перекодировать изображения в канонический формат для рендера, оригинал хранить отдельно.
- Лимит на размер одного ассета и на суммарный размер документа; предупреждать пользователя.

**PDF-специфика.** PDF — это программа (PostScript-подобный язык) с шрифтами, цветовыми пространствами и JavaScript; парсер — большая поверхность атаки. PDF.js, например, «attempt to recover usable PDF data» из повреждённых файлов ([FAQ](https://github.com/mozilla/pdf.js/wiki/Frequently-Asked-Questions)), то есть он намеренно не строгий — это увеличивает поверхность. Для FastForm: хранить оригинал, рендерить в sandbox, кэшировать страницы как изображения.

---

## 8. Точки расширения: что реально нужно ink-приложению

| Точка | Что делает | Детерминизм | Форма API | iOS-реализуемость |
|---|---|---|---|---|
| Brush engine | points+params → outline/width | **Обязателен** | Pure function / DSL | Да (data/DSL; WASM interpreter) |
| Eraser | hit-test + split/delete | **Обязателен** | Pure function over records | Да |
| Selection / hit-test | bounds/path containment | **Обязателен** | Pure function | Да |
| Snapping / guides | candidate points | **Обязателен** | Pure function | Да |
| Import / export | conversion | Желателен | Sandboxed code | Да (WASM, без JIT) |
| AI | generate content | Нет (результат — records) | Async service + ChangeSet | Да |
| UI panels | controls | Нет | Declarative / webview | Да |
| Themes | tokens | Да | Data | Да |
| Fonts | metrics/glyphs | Да | Asset + hash | Да |
| Render effects | pixels | Нет (pixel) / да (semantic) | Shader/graph | Ограничено |
| Storage backend | blobs | Да | Interface | Да |
| Collaboration transport | sync | Да (op semantics) | Interface | Да |

**Классификация [В]:**

- **Pure / deterministic (ядро может доверять):** brush, eraser, selection, snapping, layout, geometry export. Это функции без побочных эффектов, с явными входами; их можно выполнять в любом порядке и на любой платформе.
- **Sandboxed arbitrary code:** import parsers, AI, UI. Могут делать что угодно, но только через capability API и только вне горячего пути.
- **Never plugin-controlled:** allocation of IDs, z-order tie-break, op ordering, undo stack, clock, RNG, permissions, document commit.

Это и есть ответ на «что должно быть детерминированным»: **всё, что влияет на геометрию и порядок, — детерминировано; всё, что влияет на пиксели/сеть/UI, — может быть произвольным, но изолированным.**

---

## 9. Что это значит для FastForm

### 9.1 Взять из прецедентов

1. **Нормализованные записи + индексы (tldraw).** Плоский адресуемый store, а не дерево объектов. Дерево — индекс по `parent`.
2. **Явные миграции с ID (tldraw) + semver-конверт (Rnote).** `sequenceId/N` для схемы, semver для файла; цепочка конверсий; явные причины отказа.
3. **Permissive restore (Excalidraw).** Один битый элемент не роняет документ; висячие ссылки чинятся.
4. **Diff-undo с марками (tldraw).** Ядро владеет инверсией; `bail`/`squash`; remote/derived не пишутся.
5. **ECS-кэши и R-tree (Rnote).** Производные компоненты не сериализуются; R-tree по bounds; viewport-кэш с margin.
6. **Параметризованные кисти (Procreate/Krita).** Brush = данные + чистый интерпретатор, а не произвольный код.
7. **pluginData namespace + лимит (Figma).** Чужие данные — непрозрачные, с лимитом и namespace.
8. **Coarse-grained host API (Miro).** Плагин не рисует сцену; он вызывает операции, хост владеет рендером/undo.
9. **Два уровня runtime (Figma).** UI-панель отдельно от доступа к документу.
10. **Content-addressed assets (общая практика).** SHA-256, дедуп, refcount.

### 9.2 Ошибки, которые нельзя повторять

| Ошибка | Кто это сделал | Последствие | Как избежать |
|---|---|---|---|
| Плагин получает копию документа | Figma v1 (iframe + `loadScene`) | 14 с на файл; мёртвая модель | Только операции/CRUD, не копия |
| Строгий парсер без forward-compat | Xournal++ | Новые файлы не открываются старыми | Unknown → opaque |
| Требование зарегистрировать все типы | tldraw sync | Плагин на одной платформе ломает sync | Unknown records first-class |
| Плагин владеет undo | классическая ошибка | Ломается при remote/replay | Ядро владеет инверсией |
| Плагин в per-point pipeline | — | Latency > бюджета | Плагин только на commit/gesture |
| Закрытый формат | Freeform, Procreate, GoodNotes | Нет экосистемы/интеропа | Открытый формат + JSON-схема |
| Bolt-on API поверх готового продукта | OneNote | Плагин не видит ink | API проектируется до продукта |
| CRDT «потом, без подготовки» | — | Переписывание документа | ID/index/op-log сразу |
| Пиксельный детерминизм как обещание | — | Невозможно на GPU | Семантический + render profile |
| Хранение только «готового bezier» | — | Потеря давления/tilt навсегда | Сэмплы + параметры |

### 9.3 Модель документа, совместимая с плагинами и кроссплатформенным детерминизмом

**Предложение (research-level, не финальный дизайн):**

```mermaid
flowchart TB
  subgraph DOC["Document (persisted)"]
    CORE["core records<br/>board, group, image, text, stroke"]
    EXT["extension records<br/>opaque payload + bounds + type"]
    GEO["geometry blobs<br/>quantized samples"]
    ASSET["asset refs<br/>sha256"]
  end
  subgraph DERIVED["Derived (never persisted as truth)"]
    B[ bounds ]
    O[ outline / tessellation ]
    T[ tiles / thumbnails ]
    RT[ R-tree ]
  end
  CORE --> DERIVED
  EXT --> DERIVED
  GEO --> DERIVED
  ASSET --> DERIVED
```

**Семь инвариантов:**

1. **Record = `{ id, type, parent, index, transform, bounds, props, ext }`.** Минимум, который понимает ядро. Всё остальное — плагин.
2. **`type` — namespaced строка** `vendor.plugin/type@major`. Ядро не знает, что это; знает только bounds и как отрисовать placeholder.
3. **`bounds` обязателен и валидируется ядром** (finite, разумный размер). Нужен для culling/selection без плагина.
4. **`ext` — map `ns → bytes`**, непрозрачный, с лимитом; сохраняется всегда.
5. **Geometry — отдельные blobs** (сжатые сэмплы), на которые ссылается запись. Позволяет lazy load и не раздувать JSON.
6. **Все мутации — через `ChangeSet`**, инверсия — ядровая, ID/clock/RNG — host.
7. **Render profile** — версия семантики рендера в документе; при несовпадении — предупреждение/пересчёт, не «тихое» изменение.

**Почему это лучше чистого ECS или чистого scene graph [В]:**
- ECS хорош для кэшей, но плох как публичный API (плагину пришлось бы знать компоненты).
- Scene graph хорош для вложенности, но плох для ссылок и partial load.
- Нормализованные записи дают и то, и другое: дерево — индекс, записи — адресуемость, ECS — внутренние кэши.

### 9.4 Эскиз формата (не финальный контракт)

```jsonc
{
  "format": "fastform.doc",
  "format_version": 1,
  "doc_id": "01J9Z6K3V8YQ2M4T7R1N5B0C6D",
  "client_id": "01J9Z6K3V8YQ2M4T7R1N5B0C6E",
  "render_profile": "ff-render/1",
  "scene": {
    "root": "board:main",
    "records": [
      {
        "id": "el:01J9Z6...",
        "type": "com.fastform.ink/stroke@1",
        "parent": "board:main",
        "index": "a3",
        "transform": [1.0, 0.0, 0.0, 1.0, 120.5, 340.0],
        "bounds": [0.0, 0.0, 240.0, 80.0],
        "props": {
          "brush": "com.fastform.brush/pencil@2",
          "color": "#111111",
          "width": 4.0,
          "opacity": 1.0
        },
        "geometry": "geo:01J9Z6...",
        "ext": {
          "com.acme.ai/highlight@1": { "reason": "key sentence", "score": 0.93 }
        }
      }
    ],
    "geometry": [
      {
        "id": "geo:01J9Z6...",
        "encoding": "samples_q16",
        "n": 240,
        "bytes": "<base64>"
      }
    ]
  },
  "assets": [
    { "id": "sha256:9f2c...", "mime": "image/png", "size": 184320, "w": 2048, "h": 1536 }
  ],
  "plugins": {
    "com.fastform.ink": "1.4.0",
    "com.acme.ai": "0.3.1"
  }
}
```

Замечания:
- `index` — fractional index (как Excalidraw/tldraw), стабильный z-order.
- `geometry` вынесена из записи — lazy load и компактность.
- `ext` — непрозрачный; ключ включает версию.
- `render_profile` — не «версия приложения», а версия семантики рендера.
- `plugins` — для диагностики и миграций; не является «источником истины» о том, что можно открыть.

### 9.5 Эскиз контракта плагина (для согласования с design-агентами)

```toml
[plugin]
id = "com.acme.brush"
version = "1.2.0"
api = "fastform-plugin/1"
kind = "deterministic"        # deterministic | sandboxed | ui
determinism = "pure"          # pure | seeded | none

[[provides]]
point = "brush_engine"
types = ["com.acme.brush/ink@1"]

[[requires]]
point = "geometry_api"
version = "1"

[permissions]
document_read  = ["stroke", "image"]
document_write = ["stroke"]
assets_read    = true
network        = []
ui             = false
```

Этот эскиз не финальный; его задача — показать, что **манифест должен объявлять детерминизм и permissions**, иначе хост не сможет решить, можно ли плагин вообще запускать на iOS.

### 9.6 Открытые вопросы (требуют проверки/решения)

1. **PencilKit vs собственный рендер.** PencilKit даёт latency и каналы, но непрозрачен; собственный Metal-рендер даёт контроль, но требует своей предсказательной модели. Какой из них становится «reference renderer» для детерминизма? **[открыто]**
2. **Формат geometry.** Квантование (q16) vs f32 vs delta+varint. Нужны замеры на реальных штрихах; сейчас есть только расчёты. **[открыто]**
3. **Пиксельный детерминизм.** Достаточно ли семантического + CPU-растеризатора для экспорта, или нужен «эталонный скриншот» для юридической воспроизводимости? **[открыто]**
4. **Границы pluginData.** 100 kB (Figma) — разумный дефолт, но для AI-разметки может не хватить; возможно, ext должен ссылаться на asset. **[открыто]**
5. **CRDT-выбор.** Loro (Rust-first, MovableList/Tree) vs yrs (совместимость с Yjs) vs собственный op-log. Решение отложить до появления реальной потребности в совместной работе. **[открыто]**
6. **iOS-стратегия плагинов.** Данные/DSL — точно; sandboxed WASM — только interpreter, без JIT; насколько это медленно для brush engine? Нужны бенчмарки. **[открыто]**
7. **Формат PDF-фона.** Растеризовать страницы при импорте (просто, дорого по месту) или рендерить на лету (дешевле, но нужен PDF-движок на каждой платформе). **[открыто]**

---

## 10. Ключевые источники

**Продукты и документация**
- Apple Freeform User Guide — https://support.apple.com/guide/freeform/welcome/mac
- App Store Review Guidelines (2.5.1, 2.5.2, 3.1.1, 4.7) — https://developer.apple.com/app-store/review/guidelines/
- PencilKit `PKDrawing` — https://developer.apple.com/documentation/pencilkit/pkdrawing
- PencilKit `PKStrokePoint` — https://developer.apple.com/documentation/pencilkit/pkstrokepoint
- WWDC19 «Introducing PencilKit» — https://developer.apple.com/videos/play/wwdc2019/221/
- iPad Pro (ProMotion 10–120 Hz) — https://www.apple.com/ipad-pro/
- Procreate Brush Studio — https://help.procreate.com/procreate/handbook/brushes/brush-studio-settings
- Concepts — https://concepts.app/en/
- GoodNotes — https://www.goodnotes.com/
- LiquidText — https://www.liquidtext.net/
- Muse/Allume — https://allume.com/
- OneNote Office Add-ins — https://learn.microsoft.com/en-us/office/dev/add-ins/onenote/onenote-add-ins-programming-overview
- Miro Web SDK — https://developers.miro.com/docs/web-sdk-reference
- Miro app manifest — https://developers.miro.com/docs/app-manifest
- Miro Marketplace — https://miro.com/marketplace/
- Figma: how plugins run — https://developers.figma.com/docs/plugins/how-plugins-run/
- Figma manifest — https://developers.figma.com/docs/plugins/manifest/
- Figma `setPluginData` — https://developers.figma.com/docs/plugins/api/properties/nodes-setplugindata/
- Figma plugin system (blog) — https://www.figma.com/blog/how-we-built-the-figma-plugin-system/
- Figma plugin security update — https://www.figma.com/blog/an-update-on-plugin-security/
- tldraw shapes — https://tldraw.dev/docs/shapes
- tldraw sync — https://tldraw.dev/docs/sync
- tldraw assets — https://tldraw.dev/docs/assets
- Obsidian Canvas — https://obsidian.md/help/plugins/canvas
- JSON Canvas 1.0 — https://jsoncanvas.org/spec/1.0/
- Obsidian plugin tutorial — https://docs.obsidian.md/Plugins/Getting+started/Build+a+plugin
- Obsidian Excalidraw plugin — https://github.com/zsviczian/obsidian-excalidraw-plugin
- Krita brush engines — https://docs.krita.org/en/reference_manual/brushes/brush_engines.html
- Krita resources — https://docs.krita.org/en/reference_manual/resource_management.html
- Krita Python plugins — https://docs.krita.org/en/user_manual/python_scripting/krita_python_plugin_howto.html
- Xournal++ README — https://github.com/xournalpp/xournalpp/blob/master/README.md
- Xournal++ plugins — https://xournalpp.github.io/guide/plugins/plugins/

**Код и спецификации**
- Excalidraw element types — https://github.com/excalidraw/excalidraw/blob/master/packages/element/src/types.ts
- Excalidraw restore — https://github.com/excalidraw/excalidraw/blob/master/packages/excalidraw/data/restore.ts
- Excalidraw JSON schema docs — https://plus.excalidraw.com/docs/sdk/codebase/json-schema
- tldraw migrations — https://github.com/tldraw/tldraw/blob/main/packages/store/src/lib/migrate.ts
- tldraw history docs — https://github.com/tldraw/tldraw/blob/main/apps/docs/content/sdk-features/history.mdx
- tldraw HistoryManager — https://github.com/tldraw/tldraw/blob/main/packages/editor/src/lib/editor/managers/HistoryManager/HistoryManager.ts
- Rnote — https://github.com/flxzt/rnote
- Rnote store — https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/mod.rs
- Rnote key tree — https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/keytree.rs
- Rnote render cache — https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/store/render_comp.rs
- Rnote brush stroke — https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/strokes/brushstroke.rs
- Rnote pen element — https://github.com/flxzt/rnote/blob/main/crates/rnote-compose/src/penpath/element.rs
- Rnote file format — https://github.com/flxzt/rnote/blob/main/crates/rnote-engine/src/fileformats/rnoteformat/mod.rs
- InkML — https://www.w3.org/TR/InkML/
- perfect-freehand — https://github.com/steveruizok/perfect-freehand
- Vello — https://github.com/linebender/vello
- Yjs UndoManager — https://docs.yjs.dev/api/undo-manager
- Yjs Y.Doc — https://docs.yjs.dev/api/y.doc
- Automerge — https://github.com/automerge/automerge
- Loro — https://github.com/loro-dev/loro
- Loro undo atomicity — https://github.com/loro-dev/loro/blob/main/context/undo-atomicity.md
- Loro undo boundaries — https://github.com/loro-dev/loro/blob/main/context/undo-history-boundaries.md

**Безопасность и алгоритмы**
- OWASP File Upload Cheat Sheet — https://cheatsheetseries.owasp.org/cheatsheets/File_Upload_Cheat_Sheet.html
- MDN `getPredictedEvents` — https://developer.mozilla.org/en-US/docs/Web/API/PointerEvent/getPredictedEvents
- MDN `OffscreenCanvas` — https://developer.mozilla.org/en-US/docs/Web/API/OffscreenCanvas
- R-tree — https://en.wikipedia.org/wiki/R-tree
- Ramer–Douglas–Peucker — https://en.wikipedia.org/wiki/Ramer%E2%80%93Douglas%E2%80%93Peucker_algorithm
