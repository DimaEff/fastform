# 12. Figma и Obsidian: две истории, которые часто пересказывают неточно

> Исследование для FastForm. Разбирает два прецедента, на которые чаще всего ссылаются в
> разговоре о безопасности плагинов: эволюцию песочницы Figma (iframe → Realms → QuickJS в WASM)
> и модель безопасности Obsidian (Restricted Mode, ревью, автоматическое сканирование).
>
> Задача не «пересказать известное», а восстановить хронологию по первоисточникам и отделить
> факт от легенды: что именно произошло, почему, что об этом писали, и что из этого переносимо
> на FastForm с его iOS-ограничениями.
>
> **Легенда пометок:**
> - `[Ф]` — факт, подтверждённый первоисточником; рядом ID источника из §10.
> - `[В]` — вывод из анализа, а не цитата источника.
> - `[?]` — не проверено или проверить не удалось.
> - `[П]` — по памяти, первоисточник не найден.
>
> Все утверждения проверены **2026-11-15**. Полные URL и даты — в таблице источников §10.
> Связанные файлы: `research/01 §3.2–3.3` (обзор архитектур), `research/02 §5.4` (QuickJS/rquickjs),
> `research/06 §0, §2.3` (изоляция и Realms), `design/41` (контракт плагинов), `FINAL.md §8–9`.

---

## 0. TL;DR — 14 тезисов

1. **Хронология Figma в общих чертах верна:** iframe-прототип → Realms в продакшене → QuickJS,
   скомпилированный в WASM. Но причины переходов разные, и их постоянно смешивают.
2. **От iframe отказались не из-за безопасности.** Причина — 14 секунд на сериализацию большого
   документа и неудобная асинхронная API на `async/await` [Ф: F1].
3. **Realms выбрали именно за скорость и отладку:** тот же JIT браузера, работающие devtools,
   маленькая аудируемая поверхность [Ф: F1].
4. **От Realms ушли из-за уязвимостей, а не из-за производительности.** Figma прямо пишет:
   Realms быстрее, но VM «intrinsically more secure» [Ф: F2].
5. **Уязвимость реальна и публична:** один GitHub issue и приватные advisory; два критических
   GHSA. CVE для инцидента 2019 года нет; CVE-2021-23543/23594 — отдельные более поздние истории
   [Ф: F13, F14, F15, F17].
6. **Замена заняла 11 дней** (14 сентября — disclosure, 25 сентября — релиз QuickJS), потому что
   API Figma был построен через membrane поверх низкоуровневого интерфейса VM (~500 строк),
   а не поверх конкретной песочницы [Ф: F1, F2].
7. **QuickJS в WASM — не процесс и не origin.** Это отдельная куча и отдельное представление
   объектов внутри того же процесса; main thread остаётся main thread [Ф: F2].
8. **Цена QuickJS:** медленнее JIT, браузерные devtools не работают без специального Developer VM,
   WASM-бинарь надо скомпилировать, а главный поток по-прежнему можно повесить [Ф: F2, F7, F8].
9. **iframe никуда не исчез:** он остался вторым контекстом для UI и браузерных API; логика
   плагина живёт в песочнице, UI — в iframe [Ф: F1, F3].
10. **У Obsidian изоляции нет.** Документация прямо говорит, что Obsidian «cannot reliably restrict
    plugins to specific permissions or access levels», поэтому плагины наследуют доступ приложения
    [Ф: O1].
11. **Restricted Mode — рубильник, а не песочница.** Он включён по умолчанию, отключает загрузку
    всех плагинов, но не даёт выборочных прав; плагины остаются в хранилище и просто игнорируются
    [Ф: O1].
12. **«Obsidian сканирует каждую версию» — правда только с 12 мая 2026 года.** До этого вручную
    ревьюилась лишь первая подача; последующие версии не проверялись [Ф: O4].
13. **PhantomPulse RAT (14 апреля 2026) — реальный инцидент, но не «вредоносный плагин из
    каталога».** Злоумышленники использовали легитимные Shell Commands и Hider в чужом
    синхронизируемом хранилище и социальную инженерию; список плагинов по sync по умолчанию
    не передаётся, жертва сама включает синхронизацию плагинов [Ф: O16].
14. **Для FastForm на iOS переносится архитектурный приём, а не стек:** membrane и сменный
    рантайм — да; iframe и JIT — нет; UI — декларативный, логика — WASM-интерпретатор,
    горячий путь — только статический T0 [В; ср. design/41, research/06].

---

## 1. Как проверялось и что здесь считается фактом

**Метод.** Использованы только первоисточники и официальная документация: блоги Figma и Obsidian,
docs.figma.com, docs.obsidian.md, GitHub Security Advisories, NVD, живые страницы каталога
плагинов Obsidian. WebSearch в этой сессии не использовался; HTML забирался через `curl` и
`WebFetch`, для Obsidian Publish — напрямую через `publish-01.obsidian.md` (Markdown-исходники),
для GitHub — через API и HTML-страницы.

**Что означает `[Ф]`.** Не «источник не врёт», а «в источнике написано именно это, на такой-то
странице, проверено 2026-11-15». Если источник сам является маркетинговым или корпоративным
блогом, это указано.

**Ограничения.**
- Текущая страница Figma «How plugins run» не называет движок песочницы: там сказано только
  «minimal JavaScript environment» [Ф: F3]. Последнее публичное указание на QuickJS — пост
  2019 года [Ф: F2]. Сохранился ли QuickJS в 2026-м, по публичным документам не доказано `[?]`;
  ниже это помечено отдельно.
- Статья The Hacker News о PhantomPulse отдаёт 403 при машинном чтении; её заголовок и дата
  видны в поисковой выдаче, но тело не проверено `[?]`. Основной источник — Elastic Security Labs
  [Ф: O16]; он же первичен по отношению к перепечаткам.
- Поведение Obsidian при удалении плагина (удаляется ли `data.json`) не документировано явно.
  В §3.5 это разобрано как `[В]` с указанием, что именно подтверждено, а что нет.

---

## 2. Figma: iframe → Realms → QuickJS

### 2.1. 2019 год: три попытки, а не одна

Пост Figma от 22 августа 2019 года «How to build a plugin system on the web and also sleep well
at night» описывает не готовую архитектуру, а **путь из трёх попыток**. Это важно: в пересказах
часто остаётся только последняя ступень, и создаётся впечатление, что Figma сразу строила
QuickJS-песочницу. На самом деле в момент публикации продакшен был на Realms, а QuickJS
упоминался лишь как необязательный запасной вариант [Ф: F1].

| Попытка | Механизм | Что уже было сделано | Почему не стала финальной |
|---|---|---|---|
| **#1. iframe** | Null-origin `<iframe>`, plugin code внутри, обмен только `postMessage`; `loadScene()`/`updateScene()` копируют документ | «We went with this approach and built it for about a month. We even invited some alpha testers» [Ф: F1] | Две проблемы: `async/await` заражает весь API; копирование сцены стоит секунд на больших файлах [Ф: F1] |
| **#2. Duktape в WASM** | Интерпретатор JS, скомпилированный в WebAssembly; `eval` внутри VM; никаких браузерных API | Прототип прошёл test262 на ES5 (кроме нескольких неважных тестов); консоль для отладки сделали за день [Ф: F1] | Не выбран: медленнее JIT, нужна компиляция «medium-size WASM binary», devtools не работают; **оставлен как backup** [Ф: F1] |
| **#3. Realms shim** | Тот же JS-движок, но с подменой глобалов через `with` + `Proxy`; копии глобалов берутся из same-origin iframe | Реализован и выбран для продакшена; API построен через membrane (~500 строк) [Ф: F1] | Уязвимости в shim; после инцидента 2019 года заменён на QuickJS [Ф: F2] |
| **UI-iframe** | Отдельный null-origin iframe для HTML/JS панели; обмен сообщениями с песочницей | Возвращён как второй контекст плагина [Ф: F1, F3] | Не замена песочнице: у iframe есть браузерные API, но нет доступа к сцене |

Ключевая цитата про iframe:

> «It turns out that people can create very, very large documents in Figma to the point of hitting
> memory limits. For example, on Microsoft's design systems file … it took 14 seconds just to
> serialize the document and send it to the plugin, before the plugin could even run» [Ф: F1].

И про цену сообщений:

> «Message-passing has overhead on the order of 0.1ms per round-trip, which would only allow for
> ~1000 messages per second» [Ф: F1].

Из этого следуют два вывода, которые важны для FastForm:
- **Копировать документ через границу на каждое действие нельзя.** 14 секунд — это не «медленно»,
  это «плагин не запустится» на реальном файле дизайн-системы.
- **0.1 мс на round-trip** при бюджете кадра 4.17 мс (240 Гц) — это 2.4% бюджета на одно
  сообщение. Для горячего пути это неприемлемо; для командного — нормально. Это тот же вывод,
  что в `research/06 §2.3` и `design/41 §5`.

Второй вывод Figma: раз копирование не работает, плагин должен работать **на главном потоке** и
трогать настоящий документ. Они сознательно приняли три следствия:

> «Plugins can hang, and there is no way to interrupt a plugin… Plugins can make network requests
> as figma.com… Plugins can access and modify global state» [Ф: F1].

От требования «не вешать UI» отказались: плагин запускается только явным действием пользователя,
замирание приписывается плагину, «it is not possible for a plugin to "break" a document»
[Ф: F1]. Это важное отличие от FastForm: там, где Figma разрешает плагину повесить редактор,
FastForm не должен — см. `research/06 §1.9` и `design/41 §8`.

### 2.2. Почему iframe проиграл именно как песочница логики

Причины в посте перечислены в порядке, обратном тому, как их обычно пересказывают:

1. **Эргономика API.** `loadScene()` и `updateScene()` асинхронны; любая сложная операция
   (например, изменение размера фрейма с пересчётом constraints у детей) требует нескольких
   циклов загрузки/выгрузки. Для дизайнеров без формального CS-образования это слишком сложно
   [Ф: F1].
2. **Стоимость копирования.** Сериализация большой сцены — 14 секунд; инкрементальная загрузка
   потребовала бы «months of re-architecting the core product» и сделала бы асинхронным любой
   API, который ждёт данных [Ф: F1].
3. **Безопасность iframe при этом была сильной.** Null-origin iframe — настоящая граница,
   гарантируемая браузером; Figma это признаёт и позже возвращает iframe для UI [Ф: F1].
   Значит, тезис «Figma отказалась от iframe, потому что он небезопасен» — неверен.

Формула: **iframe проиграл не безопасности, а latency и эргономике.** Безопасность у него как раз
лучшая из трёх вариантов, но область применения — UI, а не доступ к сцене.

### 2.3. Realms: почему выбрали и что он дал

Realms shim от Agoric — это не отдельный движок, а библиотека, которая создаёт «realm» внутри
того же JS-движка. В упрощённом виде она использует `with (proxy) { eval(code) }`, чтобы
перехватывать разрешение имён, и same-origin iframe, чтобы получить копии встроенных объектов
(`Object.prototype` и т.д.) [Ф: F1].

Что это дало по сравнению с интерпретатором:

| Свойство | Realms | Duktape/QuickJS в WASM |
|---|---|---|
| Скорость исполнения | JIT браузера, «just as fast as normal JavaScript» [Ф: F2] | Интерпретатор; медленнее JIT [Ф: F1] |
| Отладка | Браузерные devtools работают [Ф: F1, F2] | Devtools не работают по умолчанию; нужен отдельный console/Developer VM [Ф: F1, F7] |
| Граница | Тот же VM; whitelist глобалов, но объекты снаружи и внутри можно перепутать [Ф: F2] | Отдельная куча/представление объектов; перепутать нельзя [Ф: F2] |
| Размер | Маленький shim | «Medium-size WASM binary» + компиляция [Ф: F1] |

Но Realms — только песочница; API к документу всё равно надо было строить безопасно. Figma
сделала это через **membrane pattern**: низкоуровневый интерфейс `LowLevelJavascriptVm`
(`getNumber`, `getString`, `newObject`, `getProp`, `setProp`, `callFunction`, `evalCode`,
opaque `VmHandle`), ~500 строк, которые один раз аудируются. Дальше API строится поверх этого
интерфейса и не требует аудита каждого нового свойства [Ф: F1].

Именно эта прослойка позволила потом заменить Realms на QuickJS, **не переписывая API и не ломая
плагины**. Figma прямо называет это причиной, по которой «backup plan» сработал быстро [Ф: F2].
Это главный архитектурный урок для FastForm, и он уже частично зафиксирован в `design/41 §7`
(`ChangeSet`, CBOR, WIT, `api_level`).

### 2.4. Инцидент 2019 года и переход на QuickJS

#### Что случилось

Пост «An update on plugin security» от 2 октября 2019 года, автор Evan Wallace (в тексте поста
должность не указана; со-основатель и CTO Figma — по памяти `[П]`), описывает инцидент так:

> «A little over two weeks ago, several independent vulnerabilities were recently discovered with
> the Realms shim that could have allowed code inside the sandbox to escape» [Ф: F2].

> «There were two rounds of vulnerability disclosures, one published as a public GitHub issue and
> the rest published as a private GitHub security advisory» [Ф: F2].

Хронология из самого поста [Ф: F2]:

| Дата (2019) | Событие |
|---|---|
| Сб, 14 сентября | Первая уязвимость раскрыта в GitHub issue; Figma перестала одобрять новые плагины |
| Пн, 16 сентября | Figma начала работу над новым WebAssembly-рантаймом; открыт приватный advisory-тред с остальными уязвимостями |
| Вт, 17 сентября | Задеплоен патч для первой уязвимости |
| Ср, 18 сентября | Отключена публикация обновлений существующих плагинов |
| Ср, 25 сентября | Отгружен новый WebAssembly-рантайм; публикация плагинов включена; аудит опубликованных плагинов не нашёл следов эксплуатации |
| Ср, 2 октября | Agoric сделала все уязвимости публичными; опубликован пост |

#### Что это были за уязвимости

Публичный issue — `Agoric/realms-shim#51` «sandbox breach: host objects, evaluator mode switch,
Reflect.construct», создан 16 сентября 2019 года [Ф: F15]. Приватная часть — GitHub Security
Advisory **GHSA-6jg8-7333-554w**, опубликован 2 октября 2019 года, severity **critical**:

> «Several bugs were found in `realms-shim`, which allow the confined code to escape the sandbox
> and compromise the "primal realm" (the one which created the sandbox). This generally leads to a
> full compromise of the application…» [Ф: F13].

Уязвимые версии: `realms-shim <= 1.1.2`, `SES <= 0.6.2`; исправлено в `realms-shim 1.2.0` и
`SES 0.6.3` [Ф: F13].

Вторая волна: `Agoric/realms-shim#70` «sandbox breach: rewrite transforms», создан 16 октября
2019 года; в описании сказано, что **GHSA-7cg8-pq9v-x98q** раскрывает breach, исправленный в
`1.2.1` [Ф: F16]. Сам advisory датирован 16 октября 2019 года, severity **critical**
[Ф: F14]. Это интересная деталь: Figma в таймлайне пишет, что 2 октября «Agoric made all
vulnerabilities public», но вторая волна появилась в публичном виде позже. Возможные объяснения:
разные процессы публикации advisory и issue, либо ещё одна находка после поста `[?]`. Для
FastForm важен сам факт: **у одной песочницы может быть не одна, а серия уязвимостей, и вторая
волна приходит после «финального» отчёта.**

#### Почему перешли на QuickJS

Цитата, которая снимает вопрос о причине:

> «The biggest change we made while responding to this incident was to change the way we run
> JavaScript code in plugins. We no longer use the Realms shim at all. We now use QuickJS, a
> JavaScript VM written in C and cross-compiled to WebAssembly» [Ф: F2].

> «This specific class of issues involve the Realms shim confusing an object from outside the
> sandbox with an object from inside the sandbox or vice versa. This is possible because the
> Realms shim uses the same JavaScript VM for all code both inside and outside the sandbox. Now
> that we're using a JavaScript VM compiled to WebAssembly, it's not possible to confuse objects
> from outside with objects from inside because the object representations are too different»
> [Ф: F2].

И объяснение, почему не вернулись обратно, хотя все дыры закрыли:

> «It is disruptive to us, and more importantly, disruptive to our developers. For now, it feels
> like the right call is to stick with the VM-based approach, which is somewhat slower for certain
> plugins, but intrinsically more secure» [Ф: F2].

#### Поправка к формулировке «после уязвимости в библиотеке Realms»

Утверждение из задания **в основе верное**, но требует трёх уточнений:

1. Это была не одна уязвимость, а **несколько независимых**, в два раунда [Ф: F2].
2. Это была уязвимость **в Realms shim**, а не в спецификации Realms и не в «Realms API» как
   таковой; пострадавшие — пользователи `realms-shim` и `SES` [Ф: F13].
3. **CVE для инцидента 2019 года нет.** Поиск NVD по `realms-shim` даёт только
   `CVE-2021-23543` и `CVE-2021-23594` (опубликованы 10 января 2022 года), и это отдельные
   более поздние «Sandbox Bypass via Prototype Pollution» [Ф: F17]. В 2019-м были GHSA, а не CVE.
   Поэтому фраза «после CVE в Realms» неточна: правильно «после раскрытия уязвимостей
   (GHSA-6jg8-7333-554w и GHSA-7cg8-pq9v-x98q)».

#### Поправка к слову «type confusion»

В `research/06 §0` и `§2.3` переход описан как «type-confusion escape». Это наша
интерпретация. В первоисточнике Figma говорит о **confusing an object from outside the sandbox
with an object from inside** — то есть о путанице происхождения объектов (object provenance),
а не обязательно о классическом type confusion из CWE-843 [Ф: F2]. Для инженерного вывода
разница небольшая (same-VM sandbox ломается), но если ссылаться на «type confusion» как на
термин из advisory, это будет неточно: в тексте GHSA такой формулировки нет [Ф: F13].

#### Текущий статус

Страница «How plugins run» в 2026 году не называет движок; она говорит только «the sandbox is a
minimal JavaScript environment and does not expose browser APIs» [Ф: F3]. Публичного поста
«мы ушли с QuickJS» не найдено. Вероятный вывод: архитектура 2019 года сохранилась `[В]`, но
утверждать «в 2026 году там точно QuickJS» без первоисточника нельзя `[?]`. Для FastForm это
значит, что **переносить надо модель (отдельная VM/куча + membrane), а не имя движка**.

### 2.5. Что даёт каждая ступень: изоляция, скорость, размер, отладка

| Ступень | Изоляция | Скорость | Размер и старт | Отладка | Эргономика API |
|---|---|---|---|---|---|
| **iframe (null origin)** | Сильная: origin-граница, гарантии браузера; обмен только сообщениями [Ф: F1] | Плохая на больших файлах: 14 с на сериализацию; 0.1 мс/round-trip [Ф: F1] | Нет своего движка; iframe грузится отдельно [Ф: F1] | Полные devtools браузера [Ф: F1] | Асинхронная; `loadScene`/`updateScene`; сложные операции требуют циклов [Ф: F1] |
| **Realms shim** | Средняя: whitelist глобалов, но тот же VM; объекты снаружи/внутри можно перепутать [Ф: F2] | JIT браузера, «just as fast as normal JavaScript» [Ф: F2] | Маленький shim; same-origin iframe для копий глобалов [Ф: F1] | Devtools работают [Ф: F1, F2] | Синхронная, прямой доступ к сцене [Ф: F1] |
| **QuickJS в WASM** | Сильная для object confusion: отдельная куча/представление; но тот же процесс [Ф: F2] | Интерпретатор; «somewhat slower for certain plugins» [Ф: F2] | WASM-бинарь + компиляция; native hello world QuickJS — 367 KiB x86 [Ф: F18] | Браузерные devtools не работают; console + Developer VM [Ф: F7] | Синхронная; API через membrane [Ф: F1] |
| **UI iframe (с 2019)** | Null-origin для UI; браузерные API, но нет сцены [Ф: F1, F3] | Обычный браузерный JS; обмен с песочницей сообщениями [Ф: F3] | Отдельный HTML/JS [Ф: F3] | Devtools внутри iframe [Ф: F3] | `postMessage`; тема, drag-and-drop, фокус — отдельные проблемы [Ф: F3, F5] |

Главное, что нужно удержать: **это не три смены одной и той же песочницы, а три разные точки
равновесия.** iframe максимизирует изоляцию и минимизирует скорость доступа к документу;
Realms максимизирует скорость и отладку, жертвуя границей; QuickJS возвращает границу, платя
скоростью и отладкой. Figma выбрала QuickJS, потому что для платформы с чужим кодом граница
важнее скорости, а потери согласилась терпеть.

### 2.6. Цена QuickJS: производительность, ошибки, размер бандла

**Производительность.**
- Figma: «somewhat slower for certain plugins» [Ф: F2]. Публичных цифр «во сколько раз» Figma не
  приводит `[?]`.
- QuickJS — интерпретатор, не JIT; на десктопе это обычно заметно медленнее V8/JSC `[В]`.
- На iOS, где WASM исполняется интерпретатором (JIT запрещён), QuickJS-в-WASM даёт
  **интерпретатор поверх интерпретатора** `[В]`. Это не измерено на Apple silicon; в `FINAL.md`
  и `analysis/12 §E2` уже зафиксирована вилка 2–5× против 5–30× и отсутствие замеров.
- Для FastForm это означает: язык на VM допустим для командного/холодного пути, но не для
  per-sample и не для per-frame.

**Качество ошибок и отладка.**
- В нормальной песочнице браузерные devtools не работают. Figma сделала console ещё в прототипе
  на Duktape («we spent a day implementing a console») [Ф: F1].
- Сейчас у Figma есть **Developer VM**: «When the option is enabled, these plugins will run in the
  browser's JavaScript engine, so that developer tools can be used» [Ф: F7]. Но тут же
  предупреждение: «running a plugin in the Developer VM will have different performance
  characteristics… can give unrealistic results» [Ф: F7].
- То есть цена QuickJS — **два режима**: в продакшен-песочнице ограниченная отладка, в
  Developer VM — нормальная отладка, но нерелевантная производительность.
- Качество стектрейсов и source maps в песочнице публично не описано `[?]`. Не стоит утверждать
  «ошибки хуже» без замера; можно утверждать «отладка требует отдельного режима».

**Размер и старт.**
- QuickJS официально: «367 KiB of x86 code for a simple hello world program»; «complete life cycle
  of a runtime instance completes in less than 300 microseconds» (native, не WASM) [Ф: F18].
- Figma про Duktape: «It requires the browser to compile a medium-size WASM binary, which has some
  cost» [Ф: F1]. Для QuickJS в WASM добавляются размер движка и стоимость компиляции/инстанцирования
  `[В]`.
- Конкретный размер бандла Figma не публикует `[?]`.

**Главный поток.**
- QuickJS не решает проблему DoS: плагин всё ещё на main thread. Документация Figma «Frozen
  Plugins» прямо говорит: «You will be unable to click the "Cancel" button because the editor tab
  will be hung waiting for your plugin to end»; «it's one of the tradeoffs we had to make… we can't
  prevent plugins from freezing the UI» [Ф: F8].
- Для FastForm это категорическое «нет»: ни один плагин не должен исполняться на потоке ввода
  или рендера (`research/06 §1.9`).

### 2.7. Ограничения plugin API и проблемы iframe

#### Логика плагина

Страница «How plugins run» перечисляет доступное и недоступное [Ф: F3]:

- Доступно: ES2020+, классы с private fields, generators/async generators, async/await,
  optional chaining, nullish coalescing, BigInt, `Array`, `Object`, `Map`, `Set`, `WeakMap`,
  `WeakSet`, `WeakRef`, `FinalizationRegistry`, `Proxy`, `Reflect`, `Symbol`, `JSON`, `Math`,
  `Date`, `RegExp`, `structuredClone`, `Promise`, `console` (минимальный).
- Недоступно: `XMLHttpRequest`, `fetch`, `setTimeout`, DOM.
- Сеть — только через `networkAccess.allowedDomains`; при нарушении Figma возвращает CSP-ошибку
  [Ф: F3, F4].

Это важная асимметрия: **в песочнице есть `Proxy` и `Reflect`** (нужны для membrane и для
библиотек), но нет таймеров и ввода-вывода. Плагин не может сам себе устроить event loop;
время и сеть приходят от хоста.

#### UI в iframe

`figma.showUI(html, options)` создаёт **модальный диалог** с `<iframe>` [Ф: F6]. Опции:
`visible`, `width` (минимум 70), `height` (минимум 0), `title`, `position`, `themeColors`.
`themeColors` добавляет CSS-переменные для светлой и тёмной темы; документация «strongly
recommend» использовать их [Ф: F5, F6].

Проблемы, которые видны в документации:

| Проблема | Что говорит документация | Как решают |
|---|---|---|
| **Тема** | Нужно включить `themeColors`, иначе панель не следует теме редактора [Ф: F5, F6] | CSS-переменные от хоста; ручная поддержка двух тем |
| **Drag-and-drop** | Null-origin iframe «prevents the Figma canvas from receiving drop events natively» [Ф: F5] | UI ловит `dragend` и отправляет `parent.postMessage({ pluginDrop: … }, '*')`; хост пересчитывает координаты [Ф: F5] |
| **Свой origin** | Можно навигировать iframe на `https://…`; тогда сообщения должны содержать `pluginId`, иначе другая панель может их перехватить [Ф: F5] | `pluginId` + `targetOrigin` `https://www.figma.com` [Ф: F5] |
| **Разные браузеры** | Для non-null origin iframe десктоп получает нативные drop-события, а веб — нет; рекомендуют всё равно `postMessage` [Ф: F5] | Единый путь через `pluginDrop` |
| **Фокус и клавиатура** | В docs нет отдельного раздела; поведение модального iframe не описано `[?]` | Не утверждать; проверить в прототипе FastForm, если понадобится HTML-панель |
| **Сеть** | `networkAccess` ограничивает запросы плагина, но **не** ресурсы, которые грузит отрендеренный сайт: «Network access limits do not affect resources needed by that website» [Ф: F3, F4] | Allowlist не спасает от утечки через сторонний сайт в iframe; для этого нужен отдельный контроль |

Последний пункт — важная дыра в модели «allowlist = безопасно». Если плагину разрешён
`example.com`, а `example.com` грузит скрипты с `cdn.evil.com`, allowlist это не остановит
[Ф: F3]. Figma признаёт ограничение; для FastForm это аргумент против HTML-панелей с
произвольным сетевым содержимым.

#### Данные плагина

| Механизм | Где хранится | Лимит | Кто читает | Синхронизация |
|---|---|---|---|---|
| `setPluginData`/`getPluginData` | В документе, на узле/стиле | 100 kB на запись `(pluginId, key, value)` [Ф: F9] | Только этот плагин [Ф: F9] | Вместе с документом между пользователями |
| `setSharedPluginData` | В документе, на узле/стиле | 100 kB на запись [Ф: F10] | **Любой плагин** [Ф: F10] | Вместе с документом |
| `figma.clientStorage` | Локально у пользователя | 5 MB на плагин [Ф: F11] | Только плагин с этим ID [Ф: F11] | Не синхронизируется; может быть очищен очисткой кэша [Ф: F11] |

Это уже готовая модель для FastForm, но с двумя оговорками:
- `sharedPluginData` — это **канал межплагинного обмена**, который по умолчанию читается всеми.
  Для FastForm его нельзя включать в MVP без capability `interop.other_plugin` (см.
  `design/41 §8.1`, I11).
- Данные в документе — это часть документа. Если плагин исчез, данные остаются и могут быть
  прочитаны другим плагином (shared) или стать мусором (private). Это ровно тот же класс
  проблемы, что `data.json` у Obsidian, только внутри файла.

#### Версия API и ревью

- `api` в манифесте — версия API; Figma **не** автообновляет её: «we don't auto-upgrade the api
  version of plugins to give you the chance to test your plugin against the new version»
  [Ф: F4]. Это монотонная «эпоха», а не semver; ср. `design/41 §9.1`.
- `documentAccess` для новых плагинов обязателен и равен `dynamic-page`; без него при запуске
  грузится весь файл и показывается «Loading n pages for plugin…» [Ф: F4]. Это прямое следствие
  урока про 14 секунд: доступ к документу сделан ленивым.
- `networkAccess` — allowlist; `["none"]` запрещает сеть, `["*"]` требует `reasoning`,
  `devAllowedDomains` — для локальной разработки [Ф: F4].
- Ревью в Community — про UX, а не про безопасность: «our manual review process is about plugin
  user experience. We do not rely on human reviews to audit newly-published plugins for security
  as audits can produce false negatives. We instead use a sandbox to enforce a security boundary»
  [Ф: F2]. Это один из самых полезных тезисов для FastForm: **ревью не заменяет границу.**

### 2.8. Применимо ли это к FastForm на iOS

Короткий ответ: **архитектурный приём — да, конкретный стек — нет.**

Что переносится:

1. **Membrane и сменный рантайм.** API плагина строится поверх узкого интерфейса с opaque
   handles; конкретная VM (QuickJS, wasmtime, что угодно) скрыта. Это позволило Figma заменить
   песочницу за 11 дней без изменения API [Ф: F2]. В `design/41` это уже есть в виде
   `ChangeSet` + CBOR + WIT; стоит явно записать «рантайм сменный, контракт стабильный».
2. **Разделение «логика» и «UI».** У Figma два контекста: sandbox со сценой и iframe с
   браузерными API [Ф: F3]. У FastForm аналог: WASM-компонент с host-импортами и декларативная
   панель. Соблазн «дадим плагину HTML» на iOS возвращает все проблемы iframe (тема, фокус,
   drag-and-drop, сеть) без преимуществ origin-изоляции.
3. **Явное действие пользователя.** Плагин запускается только по команде; это позволяет
   принять часть риска DoS. FastForm может быть строже: watchdog и epoch-прерывание всё равно
   нужны, потому что документ пользователя важнее удобства.
4. **Монотонный `api_level` и отказ от автоапгрейда.** Figma `api` — прямой прецедент
   [Ф: F4]; в `design/41 §9.1` уже принято.
5. **Allowlist сети, а не булево «можно/нельзя».** `networkAccess.allowedDomains` — хороший
   шаблон, но с оговоркой про ресурсы iframe [Ф: F3, F4]. Для FastForm: сеть только у T2/T3,
   только по объявленным доменам, с журналом.

Что **не** переносится:

1. **iframe как песочница логики.** В нативном iOS-приложении нет браузерного origin-примитива
   для доступа к сцене; `WKWebView` — это UI-поверхность с браузерными API и сетью, а не
   sandbox с доступом к документу. Использовать его для логики — значит вернуть 0.1 мс/сообщение
   и все проблемы drag-and-drop/темы, но без guarantees, которые даёт null-origin iframe в
   браузере `[В]`.
2. **JIT.** На iOS стороннее приложение не может исполнять JIT-код; WASM идёт через
   интерпретатор `[В; ср. research/06 §0, research/02 §9.3]`. Поэтому «QuickJS, как у Figma» на
   iOS — это интерпретатор JS поверх интерпретатора WASM. Для горячего пути это заведомо
   непроходимо; для командного — возможно, но требует замера.
3. **Главный поток.** Figma сознательно разрешает плагину повесить UI [Ф: F1, F8]. FastForm
   этого делать не может: ввод и рендер не должны ждать плагин. Это уже зафиксировано в
   `research/06 §1.9`, `research/07 §11`.
4. **Живой код плагина.** У Figma обновление плагина мгновенно распространяется на всех
   клиентов; поэтому при инциденте пришлось остановить публикацию обновлений [Ф: F2]. FastForm
   с его store/поколениями/подписями должен проектироваться так, чтобы откат был нормой, а не
   аварией (`research/04 §4.5–4.7`).

**Конкретное противоречие в наших документах.** `design/41` (раздел про UI-панели, строка ~777)
допускает `ui.panel = "sandboxed-iframe"` для T1/T3: «отдельный origin, `allow-scripts` без
`allow-same-origin`». На iOS этого примитива нет. В MVP он не реализуется, но в спецификации
нужен явный per-platform запрет: `sandboxed-iframe` — только web/desktop, на iOS — `declarative`
или нативный рендер `[В]`. Иначе получим ещё одну «Figma-историю», которую нельзя выполнить на
устройстве.

**Про утверждение из `research/02 §9.3`.** Там сказано, что в iOS-приложении Figma плагины — это
JS в QuickJS-в-WASM. Первоисточника на это я не нашёл: посты 2019 года описывают браузерный
продукт, а текущие docs не называют движок `[?]`. Формулировку стоит ослабить до «вероятно, та же
модель; публично не подтверждено».

---

## 3. Obsidian: модель безопасности без песочницы

### 3.1. Что такое плагин Obsidian

Плагин — папка в `.obsidian/plugins/<id>/` с `manifest.json` и скомпилированным `main.js`;
класс наследует `Plugin`, точка входа `onload()` [Ф: O1, O2]. Манифест содержит `id`, `version`,
`minAppVersion`, `isDesktopOnly` и др. [Ф: O20]. Плагины исполняются **в том же процессе**, что
и приложение, без отдельной VM.

На desktop плагин может использовать Node.js и Electron API; если использует — обязан поставить
`isDesktopOnly: true` [Ф: O10]. На мобильном Node/Electron нет, но остаются файлы, сеть и
clipboard через API Obsidian `[В]`.

Масштаб: на 2026-11-15 каталог показывает **10 429 плагинов и 1 032 темы** [Ф: O3]; в мае 2026
Obsidian писала о «more than 4,000 plugins and themes» и «120 million total downloads» [Ф: O4].
Расхождение объясняется тем, что 4,000 — это, вероятно, только плагины/темы с релизами на тот
момент, а 10,429 — все записи каталога; точную методику не проверял `[?]`.

### 3.2. Restricted Mode: что это технически

Официальная страница «Plugin security»:

> «By default, Obsidian runs in Restricted Mode to prevent third-party code execution. Only disable
> Restricted mode if you trust the authors of the plugins that you install» [Ф: O1].

> «Installed plugins remain in your vault even if you turn on Restricted mode, but are ignored by
> Obsidian» [Ф: O1].

Что это значит практически:

| Вопрос | Ответ |
|---|---|
| Где включается | Settings → Community plugins → Turn on/off [Ф: O1] |
| По умолчанию | Включён [Ф: O1] |
| Что отключает | Загрузку и исполнение всех community plugins; плагины остаются файлами в vault [Ф: O1] |
| Можно ли включить выборочно | Нет: это общий рубильник. Можно отдельно включать/выключать конкретные плагины, но нельзя дать плагину «часть прав» [В; O1] |
| Даёт ли права | Нет. Это не sandbox и не permission model; при выключенном Restricted Mode плагин наследует доступ приложения [Ф: O1] |
| Прежнее название | Safe Mode `[П]`; в текущей документации — Restricted Mode |

Главная цитата, которая объясняет, почему это не песочница:

> «Due to technical limitations, Obsidian cannot reliably restrict plugins to specific permissions
> or access levels. This means that plugins will inherit Obsidian's access levels» [Ф: O1].

И примеры возможностей плагина из той же страницы: доступ к файлам на компьютере, подключение к
интернету, установка дополнительных программ [Ф: O1]. Это не гипотетические угрозы, а
задокументированное поведение.

Для FastForm: **Restricted Mode — аналог safe mode, а не аналог capability-модели.** Его можно
взять как UX-паттерн («старт без сторонних плагинов»), но нельзя выдавать за изоляцию. В
`research/04 §4.2` уже есть safe mode с четырьмя входами; Obsidian подтверждает, что такой
рубильник нужен и что одного его недостаточно.

### 3.3. Ревью и сканирование: что именно проверяется и с какого времени

Это место, где легенда сильнее всего расходится с фактами.

#### До 12 мая 2026 года

Официальный пост Obsidian «The future of Obsidian plugins» (12 мая 2026) прямо пишет:

> «Until today, initial submissions were manually reviewed and approved by our small team to
> ensure they follow the Developer Policies. However, as Obsidian has grown in popularity we
> struggled to keep pace with submissions, and subsequent versions were not reviewed» [Ф: O4].

То есть **до мая 2026 года обновления плагинов не ревьюились вообще**. Проверялась только
первая подача. Это ключевая поправка к тезису «Obsidian всегда сканирует каждую версию».

#### С 12 мая 2026 года

> «With this transition we are introducing automated reviews for all community projects. The new
> automated review system scans every version for security and code quality, not just the initial
> submission» [Ф: O4].

> «Automated scans. Every version is now automatically checked for code quality and security
> vulnerabilities. This includes malware scanning to detect potentially malicious additions to
> plugins» [Ф: O4].

> «Scorecards. Users and developers can see the status of automated checks with scorecards on
> every project» [Ф: O4].

Что дополнительно сказано:
- Ручные ревью продолжаются для popular, featured и flagged плагинов [Ф: O4].
- Все существующие плагины и темы были «re-reviewed» новой системой; старые, не проходящие
  новые правила, получили временное исключение; дедлайна нет [Ф: O4].
- Новая версия, не прошедшая ревью, удаляется из поиска в течение 24 часов; ранее одобренные
  плагины пока остаются доступными [Ф: O4].
- Закрытый исходный код для новых плагинов не принимается (пока) [Ф: O4].
- Scorecards могут содержать ошибки: «You may find false positives and false negatives» [Ф: O4].

#### Что именно проверяет сканер

По документации каталога, после каждого релиза сканируются `manifest.json`, release assets и
исходный код; отдельно проверяется, что сборка соответствует закоммиченному [Ф: O8]. Результаты
группируются в четыре секции: **Manifest**, **Releases**, **Source code**, **Build verification**;
каждый пункт — Error, Warning, Recommendation или Pass [Ф: O9].

Примеры проверок, видимые в живых карточках (2026-11-15):

| Проверка | Что означает | Пример |
|---|---|---|
| Vault Read / Vault Write | Использует ли плагин `vault.read`, `vault.modify`, `vault.create` и т.п. | Pass у Templater, Excalidraw, Dataview [Ф: O13, O14, O15] |
| Vault Enumeration | Перечисляет ли все файлы vault (`getFiles`, `getMarkdownFiles`) — доступ ко всем путям | Info-дисклозер [Ф: O13] |
| Local Storage | Пишет ли в `localStorage`/`sessionStorage` вместо plugin data API | Info-дисклозер [Ф: O13] |
| Dynamic Code Execution | Использует ли `eval()` или `new Function()` — мешает статическому анализу | Info-дисклозер [Ф: O13] |
| Network requests | Сколько сетевых вызовов и куда | Info; у многих «scan not available» [Ф: O13, O14, O15] |
| Obfuscation | Есть ли обфускация кода | Pass/Info; у части «scan not available» [Ф: O13, O15] |
| Vulnerable dependencies | Есть ли известные уязвимые зависимости | Pass/Info; у Dataview «not available» [Ф: O13] |
| Malware scan | Есть ли признаки вредоносного кода | **У Dataview, Templater, Excalidraw, Shell Commands — «Malware scan not available»** [Ф: O13, O14, O15] |
| Artifact attestations | Проверены ли GitHub artifact attestations для release assets | Pass у Templater и Excalidraw; у Dataview — «Missing GitHub artifact attestations» [Ф: O13, O14, O15] |
| Build verification | Воспроизводится ли `main.js` из исходников байт-в-байт | Pass у Dataview: «Build reproduced the release main.js byte-for-byte» [Ф: O13] |

Живые примеры на 2026-11-15:
- **Dataview 0.5.68** (последнее обновление 7 апреля 2025): «386 issues found by automated scans
  of the latest release»; Pass — Vault Read, Vault Write, build reproduced; Info — malware,
  vulnerable dependencies, obfuscation, network scans «not available» [Ф: O13].
- **Templater 2.27.0** (обновлён 6 дней назад): 8 issues; Pass — attestations для `main.js` и
  `styles.css`, Vault Read, Vault Write; malware и network scans «not available» [Ф: O14].
- **Excalidraw 2.29.2** (обновлён на прошлой неделе): 2 issues; Pass — attestations, Vault Read,
  Vault Write; malware, obfuscation, network scans «not available» [Ф: O15].
- **Shell Commands 0.23.0**: malware, vulnerable dependencies, obfuscation, network scans — все
  «not available» [Ф: O23; этот плагин используется в атаке O16].

Вывод: **политика «каждая версия сканируется» существует, но карточка не гарантирует, что все
проверки реально выполнены.** Как минимум для четырёх популярных плагинов malware-скан в момент
проверки был недоступен. Это может быть особенность старых релизов, ограничение инфраструктуры
или ошибка каталога; публичного объяснения не найдено `[?]`. Для FastForm урок простой: **не
строить заявления о безопасности на наличии scorecard; строить на границе возможностей.**

#### Ревью — детекция, а не изоляция

Даже когда все проверки прошли, плагин при включении получает доступ приложения. Obsidian это
не скрывает: «cannot reliably restrict plugins to specific permissions» [Ф: O1]. Поэтому
автоматическое сканирование — это фильтр поставки, а не песочница. Это тот же вывод, что в
`research/06 §2.8`: «ревью — фильтр, а не граница».

Дополнительно: Obsidian не требует подписи артефактов; проверка GitHub artifact attestations —
один из пунктов scorecard, но не обязательное условие для всех старых плагинов [Ф: O4, O13].
Плагины не обновляются автоматически: «For security purposes, community plugins don't update
automatically» [Ф: O2]. Это противоположность Figma с её live-кодом.

### 3.4. Инцидент PhantomPulse RAT: что подтвердилось

14 апреля 2026 года Elastic Security Labs опубликовала разбор кампании **REF6598**:

> «Elastic Security Labs has identified a novel social engineering campaign that abuses the popular
> note-taking application, Obsidian, as an initial access vector… The threat actors abuse Obsidian's
> legitimate community plugin ecosystem, specifically the Shell Commands and Hider plugins, to
> silently execute code when a victim opens a shared cloud vault» [Ф: O16].

Детали, которые важны для отделения факта от легенды:

| Вопрос | Что установлено |
|---|---|
| Это был вредоносный плагин из каталога? | **Нет.** Использованы легитимные Shell Commands и Hider; Shell Commands умеет выполнять shell-команды по триггерам (старт, закрытие, каждые N секунд), а `data.json` содержит атакующую конфигурацию [Ф: O16] |
| Как доставляли? | Социальная инженерия: LinkedIn → Telegram, «венчурная фирма», «management database»; жертве дают учётные данные от облачного vault, который контролирует атакующий [Ф: O16] |
| Что должна была сделать жертва? | Открыть vault в Obsidian и **включить синхронизацию community plugins** [Ф: O16] |
| Плагины синхронизируются по умолчанию? | **Нет.** «Active community plugin list» и «Installed community plugins» — две отдельные настройки Sync, обе выключены по умолчанию; `.obsidian/plugins` и `community-plugins.json` не передаются [Ф: O16] |
| Можно ли навязать плагин только через sync? | Нет: «an attacker cannot remotely force the installation or enablement of a community plugin via vault sync alone. The victim must manually enable the community plugin sync on their device» [Ф: O16] |
| Что исполнялось? | Windows: PowerShell/BitsTransfer → `syncobs.exe` → in-memory loader PHANTOMPULL → RAT PHANTOMPULSE с C2 через Ethereum-транзакции; macOS: обфусцированный AppleScript dropper с Telegram fallback [Ф: O16] |
| Поймали? | В наблюдаемом инциденте Elastic Defend заблокировал атаку на ранней стадии [Ф: O16] |
| Почему это работает? | Payload живёт в JSON-конфигурации, а исполнение запускает подписанное приложение Obsidian; parent-process detection — критичный слой [Ф: O16] |

Правильная формулировка: **инцидент с RAT через социальную инженерию и синхронизацию плагинов
подтверждён**. Неправильная: «в каталоге Obsidian был вредоносный плагин» или «Obsidian сам
устанавливает плагины из vault». Ни того, ни другого в отчёте нет.

Урок для FastForm шире, чем «проверять плагины»: **конфигурация плагина — это исполняемая
программа, если плагин умеет исполнять команды.** Даже полностью доверенный плагин с мощной
функцией (shell, eval, шаблоны, AI-инструменты) превращает `data.json` в вектор. Значит:
- импорт документа/хранилища не должен автоматически включать плагины;
- настройки, приехавшие с документом, нельзя применять без подтверждения;
- плагин не должен получать возможность исполнять произвольные команды по данным из документа
  без отдельного capability и явного действия пользователя.

Obsidian отреагировала на этот класс 12 ноября 2026 года в версии 1.15.1:

> «Community plugins: Installing a plugin no longer picks up settings that came with the vault
> before it was installed. They're kept as data.json.bak instead» [Ф: O6].

Это прямое признание: `data.json`, приехавший вместе с vault, — небезопасен. Для FastForm это
готовый паттерн: **карантин конфигурации** (`*.bak`, `quarantine/`) и явное подтверждение при
первом запуске.

### 3.5. Хранение данных плагинов и риск «заметка читается только в Obsidian»

#### Где лежат данные

Официальные типы API:

> «Load settings data from disk. Data is stored in `data.json` in the plugin folder» [Ф: O11].

> «Write settings data to disk. Data is stored in `data.json` in the plugin folder» [Ф: O11].

`loadData()`/`saveData()` появились в API с версии 0.9.7 [Ф: O11]. Путь — `.obsidian/plugins/<id>/data.json`
[Ф: O12, O17]. Это обычный файл внутри vault, а не в системном профиле приложения.

Следствия:
- `data.json` **путешествует вместе с vault**: при копировании, бэкапе, переносе на другое
  устройство, синхронизации (если включена синхронизация плагинов) [В; O16].
- `data.json` может **приехать до установки плагина**: именно это и починили в 1.15.1, переименовывая
  такие настройки в `data.json.bak` [Ф: O6].
- Плагин читает `data.json` при `onload()` и доверяет ему; это конфигурация, а не код, но она
  управляет тем, что плагин сделает [В; O16].

#### Переживают ли данные удаление плагина

Здесь нужна аккуратность. Документация говорит про uninstall: «Remove the plugin from your vault»
[Ф: O2]. Формально это удаление папки плагина из vault; `data.json` лежит внутри папки, значит,
при штатном uninstall он удаляется вместе с ней `[В]`. Но это **не документировано явно**, и
некоторые плагины могут хранить данные вне `data.json` (в собственных файлах vault, в
`localStorage`, в IndexedDB) `[?]`.

Что точно переживает что:

| Событие | Код плагина | `data.json` | Файлы, созданные плагином в vault | Семантика заметки |
|---|---|---|---|---|
| Disable (без uninstall) | остаётся | остаётся | остаются | зависит от плагина |
| Uninstall через UI | удаляется | вероятно удаляется вместе с папкой `[В]` | остаются | может сломаться |
| Переустановка из sync/backup | возвращается | возвращается, если была копия | остаются | может восстановиться |
| Перенос vault на другое устройство | остаётся | остаётся | остаются | сохраняется |
| Удаление плагина, но заметки остались | нет | нет | остаются | текст читается, плагинные конструкции — нет |

Поэтому утверждение «данные переживают удаление плагина» **в буквальном смысле неверно**.
Переживают:
1. отключение (disable) — да;
2. файлы, которые плагин создал в vault как обычные заметки/ассеты — да;
3. копия `data.json` в синхронизации/бэкапе — да, и может вернуться;
4. настройки, приехавшие с vault до установки, — до 1.15.1 подхватывались, теперь `data.json.bak`.

Если же имеется в виду «данные плагина лежат в vault и потому не исчезают вместе с приложением» —
это верно: vault — обычная папка, её можно открыть без Obsidian, а `data.json` — прочитать
текстовым редактором `[В]`.

#### Риск «заметка читается только в Obsidian»

Obsidian сознательно строит ядро на открытых форматах: Markdown `.md` для заметок и JSON Canvas
для канваса. В анонсе JSON Canvas (11 марта 2024):

> «Your Obsidian data should always be stored locally, accessible offline, completely in your
> control, in open file formats that are easy to retrieve and read. For notes we achieve this by
> using plain text .md files… infinite canvas data does not yet have a similarly established
> format» [Ф: O18].

То есть **базовый текст и канвас переносимы**. Но плагины добавляют слой, который переносимым не
является:
- code blocks вида ` ```dataview `, ` ```templater `, ` ```tasks ` — без плагина это просто
  текст, а не таблица/запрос;
- frontmatter-ключи, которые понимает только плагин;
- кастомные view/панели, которые живут в плагине, а не в заметке;
- `data.json` с настройками, который не имеет смысла вне плагина.

Поэтому правильная формулировка риска: **не «заметка читается только в Obsidian», а «заметка
читается как текст, но её плагинная семантика теряется»**. Для FastForm это прямой аргумент:
базовые объекты документа (штрихи, фигуры, текст, изображения, PDF, канвас) должны быть
понятны ядру без плагинов; плагин может добавлять типы, но обязан объявлять fallback-представление
и экспорт.

Это же подтверждает и RAT-история: `data.json` — не «данные в заметке», а **конфигурация,
которая управляет исполнением**. Если FastForm позволит плагинам хранить в документе
«настройки, которые что-то исполняют», мы получим тот же класс уязвимости, только в канвасе.

### 3.6. Obsidian как контрпример, а не шаблон

Сравнение трёх моделей:

| Свойство | Figma | Obsidian | FastForm (цель по `design/41`) |
|---|---|---|---|
| Изоляция | QuickJS в WASM + UI iframe [Ф: F2, F3] | Нет; in-process, права приложения [Ф: O1] | WASM T1/T2/T3 + capability; T0 только свой [В] |
| Права | `networkAccess`, `permissions`, `documentAccess` [Ф: F4] | Нет гранулярных; Restricted Mode — рубильник [Ф: O1] | `CapToken`, deny-by-default, `check()` на каждой границе [В] |
| Обновления | Live: код обновляется мгновенно [Ф: F2] | Вручную, без автообновления [Ф: O2] | Store: подпись, поколения, trial, safe mode [В] |
| Ревью | UX-ревью, не security-аудит [Ф: F2] | Автоскан с 12.05.2026 + ручное для популярных [Ф: O4] | Автоскан + подпись + capability, но не вместо границы [В] |
| UI | iframe с браузерными API [Ф: F3] | Собственный UI плагина в процессе [В] | Декларативная панель; iframe только web/desktop [В] |
| Данные плагина | В документе (100 kB private/shared) + local 5 MB [Ф: F9, F10, F11] | `data.json` в vault [Ф: O11] | Namespace в CAS, лимиты, экспорт [В] |
| Главный риск | Плагин вешает UI [Ф: F8] | Плагин = приложение; конфиг исполняется [Ф: O1, O16] | Плагин не на input/render; конфиг не исполняется [В] |

Вывод: Obsidian — **лучший контрпример к тезису «манифест = права»**. Он честно признаёт
ограничение и компенсирует его UX-мерами (Restricted Mode, ручное обновление, сканирование,
scorecard). Для FastForm это означает: если мы обещаем сторонние плагины, изоляция должна быть
архитектурной (WASM + capability), а не «мы внимательно смотрим».

---

## 4. Что взять в FastForm: 8 пунктов

1. **Membrane и сменный рантайм.** Построить API плагина поверх узкого интерфейса с opaque
   handles, как `LowLevelJavascriptVm` у Figma, чтобы замена VM не ломала плагины. В `design/41`
   это `ChangeSet` + CBOR + WIT; добавить явный пункт «рантайм сменный, контракт стабильный»
   [Ф: F1, F2; В].
2. **UI — данные, а не HTML.** Панель — декларативное дерево (≤32 КБ, ≤200 узлов, глубина ≤8),
   без произвольного кода. `sandboxed-iframe` — только web/desktop; на iOS — `declarative` или
   нативный рендер. Иначе возвращаем проблемы Figma (тема, drag-and-drop, сеть) без его
   origin-изоляции [Ф: F3, F5; В; design/41 §6].
3. **Никаких плагинов на горячем пути.** T0 — статический Rust в бандле; T1/T2 — WASM на
   командном/холодном пути. Figma расплачивается зависанием UI; FastForm не должен [Ф: F1, F8;
   research/06 §1.9].
4. **Данные плагина — private by default.** Аналог `setPluginData` (100 kB) с namespace по
   `plugin_id`; shared-канал — только через capability `interop.other_plugin`. Данные — в CAS,
   версионированы, экспортируемы; документ не должен ломаться без плагина [Ф: F9, F10; В].
5. **Конфигурация — данные, но не исполняемая программа.** Импорт документа/архива не должен
   автоматически включать плагины и применять приехавшие настройки. Карантин (`data.json.bak`),
   явное подтверждение, журнал. PhantomPulse — прямое доказательство [Ф: O6, O16; В].
6. **Обновления через store, а не live.** Подпись артефакта и индекса, поколения, trial-маркер,
   два краха → safe mode. Figma при инциденте останавливала публикацию; FastForm должен уметь
   откатывать без остановки мира [Ф: F2; research/04 §4.5–4.7; В].
7. **Монотонный `api_level`, без автоапгрейда.** Как `api` у Figma: плагин собран под версию,
   хост не поднимает её молча; несовпадение — явная ошибка `api-mismatch` [Ф: F4; design/41 §9].
8. **Сканирование и scorecard — детекция, не гарантия.** Автоскан каждой версии, артефакт-аттестации,
   дисклозеры (сеть, файлы, clipboard), но в UI и документации не писать «плагин безопасен,
   потому что прошёл ревью». Ревью — фильтр; граница — capability [Ф: F2, O4, O13; В].

---

## 5. Что подтвердилось

1. **Figma действительно прошла путь iframe → Realms → QuickJS в WASM**; даты и механизмы
   подтверждаются постами 2019 года [Ф: F1, F2].
2. **Причина отказа от iframe — производительность и эргономика, а не безопасность.** 14 секунд
   на сериализацию и `async/await` названы прямо [Ф: F1].
3. **Причина отказа от Realms — уязвимости.** Несколько независимых, два раунда; Figma прямо
   говорит «no longer use the Realms shim at all» [Ф: F2].
4. **Уязвимости Realms реальны и критичны:** GHSA-6jg8-7333-554w (critical, 2019-10-02),
   GHSA-7cg8-pq9v-x98q (critical, 2019-10-16) [Ф: F13, F14].
5. **CVE для инцидента 2019 года нет**; CVE-2021-23543/23594 — другие, более поздние
   prototype-pollution истории [Ф: F17].
6. **QuickJS в WASM даёт отдельное представление объектов**, поэтому object confusion между
   снаружи и внутри невозможен; это и было целью замены [Ф: F2].
7. **Цена QuickJS реальна:** медленнее JIT, devtools только через Developer VM, WASM-компиляция,
   main thread всё ещё можно повесить [Ф: F2, F7, F8, F18].
8. **Obsidian не имеет permission-модели:** плагины наследуют доступ приложения; help говорит
   это прямо [Ф: O1].
9. **Restricted Mode включён по умолчанию, отключает все плагины и не даёт выборочных прав**
   [Ф: O1].
10. **Obsidian сканирует каждую версию только с 12 мая 2026 года**; до этого проверялась лишь
    первая подача [Ф: O4].
11. **Scorecard — это детекция:** у Dataview, Templater, Excalidraw, Shell Commands malware-скан
    «not available» на 2026-11-15 [Ф: O13, O14, O15].
12. **PhantomPulse RAT — реальный инцидент 14.04.2026**, но через легитимные Shell Commands и
    Hider, чужой vault и социальную инженерию, а не через вредоносный плагин каталога [Ф: O16].
13. **`data.json` — это файл в vault**, который путешествует с хранилищем и может приехать до
    установки плагина; в 1.15.1 Obsidian начала отправлять такие настройки в `data.json.bak`
    [Ф: O6, O11].

---

## 6. Что оказалось легендой

1. **«Figma перешла на WASM после CVE в Realms».** CVE не было; были GitHub Security Advisories
   и публичный issue. «CVE» и «GHSA» — не одно и то же [Ф: F13, F14, F17].
2. **«Figma ушла с Realms, потому что он был медленным».** Наоборот: Realms был быстрее и удобнее
   для отладки; ушли из-за безопасности, согласившись на «somewhat slower» [Ф: F2].
3. **«Figma отказалась от iframe, потому что iframe небезопасен».** iframe — самая сильная
   граница из трёх; его отвергли из-за latency и API. Позже iframe вернулся как UI-контекст
   [Ф: F1, F3].
4. **«Figma сразу строила QuickJS-песочницу».** В августе 2019 продакшен был на Realms, QuickJS
   не использовался; переход случился после инцидента в сентябре [Ф: F1, F2].
5. **«Obsidian всегда сканировал каждую версию плагина».** До 12 мая 2026 года обновления не
   ревьюились; проверялась только первая подача [Ф: O4].
6. **«Если у плагина хороший scorecard, он безопасен».** Scorecard — набор автоматических
   проверок, часть из них «not available»; Obsidian сама предупреждает о false positives/negatives
   [Ф: O4, O13].
7. **«RAT распространялся через каталог плагинов Obsidian».** Нет: легитимные Shell Commands и
   Hider, конфигурация в `data.json`, чужой синхронизируемый vault, социальная инженерия; список
   плагинов по sync по умолчанию не передаётся [Ф: O16].
8. **«Данные плагина переживают удаление плагина».** В буквальном смысле нет: uninstall удаляет
   плагин из vault; переживают disable, копии в sync/backup, файлы, созданные плагином, и
   настройки, приехавшие с vault (до 1.15.1 — подхватывались, теперь `data.json.bak`)
   [Ф: O2, O6; В].
9. **«Restricted Mode — это песочница, можно включить выборочно».** Это общий рубильник; при
   выключении плагин получает доступ приложения; выборочных permissions нет [Ф: O1; В].
10. **«Архитектуру Figma можно повторить на iOS».** iframe и JIT на iOS в нативном приложении
    недоступны; остаётся WASM-интерпретатор и декларативный UI. Копировать надо membrane и
    сменный рантайм, а не стек [В].

---

## 7. Поправки к заданию и к существующим файлам

1. **«После уязвимости в библиотеке Realms Figma перешла на JS-движок в WASM».** В основе верно.
   Уточнение: уязвимостей было несколько и в два раунда; CVE для инцидента 2019 года нет; корректная
   ссылка — GHSA-6jg8-7333-554w и GHSA-7cg8-pq9v-x98q, а не CVE [Ф: F2, F13, F14, F17].
2. **«Причина — уязвимость или производительность?»** Причина перехода Realms → QuickJS —
   безопасность. Производительность была причиной выбора Realms и причиной отказа от iframe
   [Ф: F1, F2].
3. **`research/06 §0, §2.3`: «type-confusion escape».** В первоисточнике — «confusing an object
   from outside the sandbox with an object from inside», то есть object provenance confusion.
   Термин «type confusion» — наша интерпретация, не цитата advisory [Ф: F2, F13].
4. **`research/01 §3.2`: «Ограничения сети реализованы через CSP».** Уточнение: CSP-ошибка
   возвращается при попытке плагина; но лимиты **не** распространяются на ресурсы, которые грузит
   сайт в iframe [Ф: F3, F4]. Это не отменяет вывод, но меняет область действия allowlist.
5. **`research/02 §9.3`: «Figma (iOS-приложение): плагины — JS в QuickJS-в-WASM».** Публичного
   первоисточника на iOS-рантайм нет; посты 2019 года описывают браузер. Пометить как `[?]`, а
   не как факт [Ф: F1, F2, F3].
6. **«Obsidian автоматически сканирует каждую версию и показывает карточку безопасности».** Верно
   только с 12 мая 2026 года; до этого — только первая подача. Карточка существует, но malware-скан
   у ряда популярных плагинов «not available» [Ф: O4, O13, O14, O15].
7. **«Инцидент с RAT через социальную инженерию и синхронизацию плагинов».** Подтверждён
   (Elastic, 14.04.2026), но это не вредоносный плагин каталога, а легитимные Shell Commands/Hider
   и конфигурация в чужом vault; плагины по sync по умолчанию не передаются [Ф: O16].
8. **«Данные переживают удаление плагина».** Неточно. Переживают disable, sync/backup-копии,
   файлы, созданные плагином, и (до 1.15.1) настройки, приехавшие с vault. Штатный uninstall
   удаляет плагин из vault; `data.json` лежит в папке плагина [Ф: O2, O6, O11; В].
9. **`design/41` допускает `sandboxed-iframe` для T1/T3.** На iOS этого примитива нет; нужен
   явный per-platform запрет и замена на `declarative`/нативный рендер [В].

---

## 8. Открытые вопросы

1. **Какой движок у Figma в 2026 году?** Текущие docs не называют; последнее публичное
   утверждение — QuickJS (2019). Нужен либо пост, либо тест поведения `Proxy`/`Reflect`/GC,
   либо страница security. `[?]`
2. **Почему вторая волна Realms-уязвимостей (GHSA-7cg8) датирована 16.10.2019, если Figma
   пишет, что все уязвимости опубликованы 2 октября?** Возможны разные процессы раскрытия;
   для вывода это не критично, но таймлайн стоит уточнить. `[?]`
3. **Удаляет ли Obsidian `data.json` при uninstall?** Документация говорит «Remove the plugin
   from your vault», но не описывает файлы. Нужен эксперимент или ответ разработчиков. `[?]`
4. **Почему malware-скан «not available» у Dataview, Templater, Excalidraw и Shell Commands?**
   Это ограничение старых релизов, инфраструктуры или ошибка каталога? `[?]`
5. **Сканирует ли Obsidian приватные исходники так же, как публичные?** Документация говорит,
   что GitHub App даёт read access и проверяется соответствие сборки; глубина анализа не описана.
   `[?]`
6. **Стоимость QuickJS-в-WASM на Apple silicon.** Публичных замеров нет; в `FINAL.md` уже
   зафиксирована вилка 2–5× / 5–30×. Нужен W3-замер. `[?]`
7. **Фокус и клавиатура в iframe Figma.** Документация молчит; если FastForm будет делать
   HTML-панели на web/desktop, это надо проверить отдельно. `[?]`
8. **Есть ли у Figma лимит размера бандла плагина?** В manifest docs лимита не нашёл; в
   publishing docs советуют проверять output size, но числа нет. `[?]`

---

## 9. Итог в одном абзаце

Обе истории полезны, но не в том виде, в каком они обычно цитируются. Figma — пример не
«идеальной песочницы», а **инженерной эволюции под давлением latency и инцидента**: iframe
проиграл по скорости, Realms — по безопасности, QuickJS вернул границу ценой производительности
и отладки. Главный переносимый актив — membrane и сменный рантайм, а не конкретная VM. Obsidian —
пример **честного признания отсутствия изоляции**: Restricted Mode, ручные обновления и
автоматическое сканирование (только с мая 2026) снижают риск, но не дают прав; PhantomPulse
показывает, что конфигурация плагина — такой же вектор, как код. Для FastForm это подтверждает
выбранную линию: горячий путь — только статический T0, стороннее — только WASM с capability,
UI — декларативный, конфигурация — данные, которые не исполняются.

---

## 10. Источники

Все страницы проверены **2026-11-15**. Для Figma blog указана дата публикации из
`datePublished`; для docs — дата проверки; для GitHub — дата публикации advisory/issue.

| ID | URL | Что подтверждает | Дата |
|---|---|---|---|
| F1 | https://www.figma.com/blog/how-we-built-the-figma-plugin-system/ | Три попытки, iframe, Duktape, Realms, membrane, 14 с, 0.1 мс, 500 LOC | 2019-08-22 |
| F2 | https://www.figma.com/blog/an-update-on-plugin-security/ | Инцидент, Realms → QuickJS, object confusion, «intrinsically more secure», таймлайн, live-код, ревью = UX | 2019-10-02 |
| F3 | https://developers.figma.com/docs/plugins/how-plugins-run/ | Нет DOM/fetch/setTimeout/XHR; ES2020+; UI в iframe; message passing; CSP; network limits не покрывают ресурсы сайта | проверено 2026-11-15 |
| F4 | https://developers.figma.com/docs/plugins/manifest/ | `api`, `documentAccess`, `networkAccess.allowedDomains`, `["none"]`, `["*"]`, `reasoning`, `devAllowedDomains`, отсутствие автоапгрейда | проверено 2026-11-15 |
| F5 | https://developers.figma.com/docs/plugins/creating-ui/ | `showUI`, iframe, themeColors, drag-and-drop через `pluginDrop`, non-null origin, `pluginId` | проверено 2026-11-15 |
| F6 | https://developers.figma.com/docs/plugins/api/properties/figma-showui/ | Модальный диалог, опции width/height/position/themeColors | проверено 2026-11-15 |
| F7 | https://developers.figma.com/docs/plugins/debugging/ | Developer VM, devtools, «unrealistic results» | проверено 2026-11-15 |
| F8 | https://developers.figma.com/docs/plugins/frozen-plugins/ | Нельзя прервать плагин; закрыть вкладку; «can't prevent plugins from freezing the UI» | проверено 2026-11-15 |
| F9 | https://developers.figma.com/docs/plugins/api/properties/nodes-setplugindata/ | `setPluginData`, 100 kB, private | проверено 2026-11-15 |
| F10 | https://developers.figma.com/docs/plugins/api/properties/nodes-setsharedplugindata/ | `setSharedPluginData`, 100 kB, читает любой плагин | проверено 2026-11-15 |
| F11 | https://developers.figma.com/docs/plugins/api/figma-clientStorage/ | 5 MB, локально, не синхронизируется, может быть очищен | проверено 2026-11-15 |
| F12 | https://developers.figma.com/docs/plugins/publishing/ | Чек-лист публикации, размер бандла, большие документы | проверено 2026-11-15 |
| F13 | https://github.com/Agoric/realms-shim/security/advisories/GHSA-6jg8-7333-554w | Critical; realms-shim <=1.1.2, SES <=0.6.2; patched 1.2.0/0.6.3; escape из sandbox | 2019-10-02 |
| F14 | https://github.com/Agoric/realms-shim/security/advisories/GHSA-7cg8-pq9v-x98q | Critical; sandbox breach via rewrite transformer | 2019-10-16 |
| F15 | https://github.com/Agoric/realms-shim/issues/51 | Публичный issue: host objects, evaluator mode switch, Reflect.construct | 2019-09-16 |
| F16 | https://github.com/Agoric/realms-shim/issues/70 | Вторая волна, fixed in 1.2.1, GHSA-7cg8 | 2019-10-16 |
| F17 | https://nvd.nist.gov/vuln/detail/CVE-2021-23543 ; https://nvd.nist.gov/vuln/detail/CVE-2021-23594 | Более поздние CVE realms-shim (prototype pollution), не инцидент 2019 | 2022-01-10 |
| F18 | https://bellard.org/quickjs/ | QuickJS: ES2025, 367 KiB x86 hello world, startup <300 мкс, ref-counting GC | проверено 2026-11-15 |
| F19 | https://www.figma.com/blog/how-figma-manages-sandboxes-at-scale/ | Серверные sandbox'ы Nimbus (не плагины); контраст: allowlist, credential swapping | 2026-11-04 |
| O1 | https://obsidian.md/help/plugin-security | Restricted Mode по умолчанию; «cannot reliably restrict plugins to specific permissions»; автоскан каждой версии; scorecard | проверено 2026-11-15 |
| O2 | https://obsidian.md/help/community-plugins | Установка, обновление вручную, uninstall «Remove the plugin from your vault» | проверено 2026-11-15 |
| O3 | https://community.obsidian.md/ | 10 429 плагинов, 1 032 темы | проверено 2026-11-15 |
| O4 | https://obsidian.md/blog/future-of-plugins/ | Авторевью каждой версии с 12.05.2026; до этого только первая подача; scorecards; false positives/negatives; closed source | 2026-05-12 |
| O5 | https://obsidian.md/blog/less-is-safer/ | Политика зависимостей Obsidian (не плагинов): пиннинг, lockfile, без postinstall | дата на странице не указана; проверено 2026-11-15 |
| O6 | https://obsidian.md/changelog/ | 1.15.1: установка плагина больше не подхватывает настройки из vault, `data.json.bak` | 2026-11-12 |
| O7 | https://docs.obsidian.md/community-directory | Каталог, правила, подстраницы | проверено 2026-11-15 |
| O8 | https://docs.obsidian.md/community-directory/manage-entry | Сканирование manifest/release/source, build verification, preview scan | проверено 2026-11-15 |
| O9 | https://docs.obsidian.md/community-directory/faq | Секции ревью, build-команда, false positives, closed source, приватные репозитории | проверено 2026-11-15 |
| O10 | https://docs.obsidian.md/community-directory/submission-requirements-for-plugins | `isDesktopOnly`, Node/Electron только desktop, `minAppVersion` | проверено 2026-11-15 |
| O11 | https://docs.obsidian.md/Reference/TypeScript+API/Plugin/loadData | `loadData`/`saveData`, `data.json` в папке плагина, since 0.9.7 | проверено 2026-11-15 |
| O12 | https://docs.obsidian.md/Plugins/User+interface/Settings | Настройки, `loadData`/`saveData`, `data.json` | проверено 2026-11-15 |
| O13 | https://community.obsidian.md/plugins/dataview | Dataview 0.5.68; 386 issues; malware/vuln/obfuscation/network «not available»; build byte-for-byte | проверено 2026-11-15 |
| O14 | https://community.obsidian.md/plugins/templater-obsidian | Templater 2.27.0; 8 issues; attestations Pass; malware/network «not available» | проверено 2026-11-15 |
| O15 | https://community.obsidian.md/plugins/obsidian-excalidraw-plugin | Excalidraw 2.29.2; 2 issues; attestations Pass; malware/obfuscation/network «not available» | проверено 2026-11-15 |
| O16 | https://www.elastic.co/security-labs/threat-command/phantom-in-the-vault | REF6598, Shell Commands + Hider, social engineering, sync toggles, PHANTOMPULSE | 2026-04-14 |
| O17 | https://forum.obsidian.md/t/community-plugin-settings-file-data-json-files-should-be-in-external-folder/48515 | Подтверждение пути `.obsidian/plugins/<id>/data.json` (вторичный источник) | 2022-11-28 |
| O18 | https://obsidian.md/blog/json-canvas/ | JSON Canvas, открытый формат, Markdown, локальные данные | 2024-03-11 |
| O19 | https://alternativeto.net/news/2026/5/obsidian-launches-community-hub-with-automated-plugin-reviews-and-enhanced-safety/ | Вторичное подтверждение запуска 13.05.2026: automated reviews для каждой версии, scorecards | 2026-05-13 |
| O20 | https://docs.obsidian.md/Reference/Manifest | Поля манифеста Obsidian | проверено 2026-11-15 |
| O21 | https://obsidian.md/help/community-directory | Scorecard: hygiene, maintenance, responsiveness, adoption; passed checks, disclosures, notes | проверено 2026-11-15 |
| O22 | https://docs.obsidian.md/Developer+policies | Запрет обфускации, client-side telemetry, self-update; дисклозеры сети/файлов | проверено 2026-11-15 |
| O23 | https://community.obsidian.md/plugins/obsidian-shellcommands | Shell Commands 0.23.0; malware/vuln/obfuscation/network scans «not available» | проверено 2026-11-15 |

