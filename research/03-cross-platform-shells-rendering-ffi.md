# R3. Кроссплатформенные оболочки, рендеринг и FFI

> Исследовательский документ FastForm. Читать после `00-brief.md`.
> Дата: 2026-11-14. Автор: research-agent R3.

---

## 0. Как читать и оговорка о методе

**Оговорка.** В этой сессии инструмент `WebSearch` неработоспособен (возвращал нерелевантный
текст и попытки вызвать несуществующие инструменты). Поэтому все факты собраны **прямым
`WebFetch` первоисточников по известным URL**: документация Apple, спецификации W3C/MDN,
руководства UniFFI/wgpu/wasm-bindgen, README и issue-треды репозиториев. Это смещает выборку
в сторону того, что я знал, где искать; возможны пропущенные источники. Все URL — в §11.
Утверждения без URL помечены `[вывод из анализа]` или `[из памяти, требует проверки]`.

**Что здесь главное.** Раздел 9 — решение. Разделы 1–8 — доказательная база. Если читать
только одно, читайте §9 и §4.3.

**Смежные документы.** Измеренные на M4 числа по стоимости пересечения границ и покадровые
бюджеты — в `research/07-performance-model-and-budgets.md`; здесь они не дублируются, только
архитектурные выводы. Устройство плагинного рантайма и ABI — `research/02-rust-plugin-runtimes-and-abi.md`.

### 0.1. TL;DR (12 тезисов)

1. **Единый IDL на все платформы не спасёт.** UniFFI покрывает Swift/Kotlin/Python/Ruby, но
   WASM-биндинги — отдельные внешние генераторы и помечены unstable. Для web всё равно нужен
   `wasm-bindgen`. Значит: **два фасада, один Rust-core** — это норма, а не костыль.
2. **UniFFI годится для «холодного» API** (документ, плагины, undo, настройки): объектные
   хендлы = `u64` (`Arc::into_raw`), без сериализации на каждый вызов, ошибки → исключения,
   паника ловится `catch_unwind`. Он **не годится** для потока точек пера: каждая `sequence<T>`
   сериализуется в `RustBuffer` (alloc + copy + serde), а `async` не поддерживает отмену.
3. **Горячий путь — только batching + shared memory.** 240 Гц × N указателей × per-point вызов
   через любой FFI — это не про пропускную способность (её хватит), а про аллокации, GC-паузы
   на JS-стороне и потерю контроля над каденцией. Один вызов на кадр с плоским POD-массивом —
   минимум; ring buffer в разделяемой памяти — цель.
4. **Ни один Rust UI-фреймворк не годится как основа canvas-приложения.** egui — immediate mode
   и нет iOS в eframe; iced — «experimental», mobile не заявлен; slint — декларативный UI, не
   canvas, и GPL/коммерция; makepad — свой DSL, нет релизов; xilem/masonry — «experimental».
   Все они решают задачу «виджеты», а не «бесконечный холст с рукописным вводом».
5. **Владение рендерингом — гибрид, и это не компромисс, а отраслевой стандарт.** Windows Ink
   формализовала его как **wet ink / dry ink**: «мокрые» штрихи рисуются на
   низколатентном фоновом потоке и заменяются «сухими» при подъёме пера
   ([S21]). PencilKit устроен так же. Apple не даёт цифр, но архитектура публична.
6. **PencilKit — не рендерер для FastForm, а эталон задержки и, возможно, источник ввода.**
   `PKCanvasView` наследует `UIScrollView`, владеет своими трансформациями и рисует сам;
   вставить его слоем под свои фигуры можно, но нельзя заставить рисовать *вашу* геометрию.
   Альтернатива — сырые `UITouch` + свой Metal.
7. **Задержка на Apple: физика важнее кода.** 120 Гц = 8.33 мс на кадр. Один кадр конвейера
   презентации — уже 8.33 мс. Бюджет «≤ 16–20 мс от касания до пикселя» достижим только если
   (а) рисовать предикт, (б) не ждать `nextDrawable`, (в) презентовать как можно раньше
   (`present(_:)`, не `present(_:afterMinimumDuration:)`), (г) держать ≤ 3 кадра в полёте.
8. **`CAMetalDisplayLink` (iOS 17+) с `preferredFrameLatency` — единственный публичный рычаг,
   который Apple даёт именно под низкую задержку.** `CADisplayLink.preferredFrameRateRange` —
   про частоту, а не про фазу.
9. **Web догнал по API, но не по гарантиям.** `getCoalescedEvents`/`getPredictedEvents` — Safari
   18.2; `altitudeAngle`/`azimuthAngle` — Safari 18.2; WebGPU — Safari 26; OffscreenCanvas —
   Safari 16.4, WebGPU-контекст в нём — Safari 26. `pointerrawupdate` — «limited availability»,
   не Baseline. `SharedArrayBuffer` требует COOP/COEP.
10. **Пиксельный детерминизм между платформами недостижим и не нужен.** `f64::sin` в Rust
    официально «non-deterministic… varies by platform, Rust version, and can even differ within
    the same execution» ([S31]); NaN-пейлоад в wasm не определён ([S30]); AA, hinting, гамма и
    GPU-растеризация различаются. **Детерминировать надо документ и геометрию, а не пиксели.**
11. **Нужен эталонный CPU-растеризатор.** Он же — экспорт в PNG/PDF и golden-тесты. GPU-рендер
    на экране — «презентация» с допуском по перцептивной метрике (SSIM/pHash), а не по битам.
12. **Малая команда ≠ один рендерер.** Один общий Scene IR + один wgpu-рендерер для «сухого»
    слоя + тонкий нативный «мокрый» слой на каждой платформе. Это ~1.5 реализации вместо 2–3,
    и единственный вариант, который не нарушает инвариант «один документ выглядит одинаково».

---

## 1. Ландшафт: ядро на Rust + тонкая оболочка

### 1.1. Генераторы биндингов — сравнение

| Инструмент | Цели | Модель | Горячий путь | Async | Ошибки | Зрелость / риск |
|---|---|---|---|---|---|---|
| **UniFFI** | Kotlin, Swift, Python, Ruby (+ внешние: TS, Kotlin/WASM) | IDL (UDL) или proc-macro; генерит Rust-scaffolding + биндинги | `RustBuffer` (serialize+copy) для строк/коллекций/записей; `u64`-хендлы для объектов | Да, но **executor на чужой стороне**, отмены нет | `Result` → исключения; `catch_unwind` на каждом вызове | Прод (Mozilla/Firefox, [S1]); WASM — unstable |
| **swift-bridge** | Swift | `#[swift_bridge::bridge]` модуль → Swift + C glue | Заявлен «без сериализации, клонирования, синхронизации» | Да (`async` в Swift) | `Result` → Swift `throws`/`async throws` | Моложе; min Swift 6.0; часть типов (`&[T]`, `Box<T>`, `Arc<T>`, `[T; N]`) не реализована ([S2]) |
| **flutter_rust_bridge** | Dart/Flutter | Генератор из Rust-аннотаций | Не документирован zero-copy; «никто не жаловался на скорость» ([S3]) | 4 комбинации sync/async Rust×Dart | `Result` → Dart-исключения | Зрелый, но привязывает к Flutter |
| **cbindgen** | C/C++ | Генерит `.h` из публичного C API | Ручной, максимально Control | Нет | Ручные коды возврата | Эвристики «may randomly fail» ([S4]) |
| **wasm-bindgen** | JS/TS | `#[wasm_bindgen]` + JS-глю + `.d.ts` | Через JS-глю; rich types, closures, `&[f32]`-вьюхи | `wasm-bindgen-futures` | `Result` → JS-исключения | Де-факто стандарт; **единственный практичный путь в браузер** |
| **cxx** | C++ | `#[cxx::bridge]`, общий ABI | Zero-copy для `&[T]`, `UniquePtr` | Частично | `Result` | Прод (Chromium и др.) |
| **napi-rs** | Node | N-API | Zero-copy буферы | Да | Исключения | Прод, но Node-only |

**Вывод для FastForm.** Единого инструмента на все три цели нет. Реалистичная связка:
**UniFFI — Swift-фасад; wasm-bindgen — JS-фасад; общий Rust-core без `#[cfg(target_os)]`-форков.**
Дублирование фасада — это ~200–400 строк генерённого/тонкого кода на платформу, не более.
Попытка сделать «один IDL на всё» через UniFFI-WASM упирается в статус `wasm-unstable-single-threaded`:
фича «opts out of the `Send` and `Sync` checks» и «likely to change or go away completely» ([S5]).

### 1.2. Что реально происходит на границе (на примере UniFFI)

Механика вызова «иностранец → Rust» ([S6]):

1. Foreign-сторона **lower**-ит аргументы в FFI-представление.
2. Инициализирует `RustCallStatus{code=Success, error_buf=empty}` и передаёт указатель последним аргументом.
3. Сгенерённый `extern "C"` шим **lift**-ит аргументы, вызывает функцию внутри `catch_unwind`.
4. На `Err` — сериализует ошибку в `error_buf`, ставит статус, foreign-сторона десериализует и бросает исключение.

Стоимость по типам ([S7]):

| Категория | Примеры | Механика | Относительная цена |
|---|---|---|---|
| Скаляры | `i32`, `f32`, `bool` | cast | ~1 |
| `RustBuffer` | `String`, `Vec<T>`, `HashMap`, records, enums, `Option<T>` | alloc + serialize + copy + deserialize | 10²–10⁴ в зависимости от размера |
| Хендлы | `interface`, `callback interface`, traits | `u64` = `Arc::into_raw`; клонирование = `Arc::clone` + leak; free = `Arc::from_raw` + drop ([S8]) | ~1 + atomic inc/dec |

Отсюда практическое правило: **никаких `Vec<Point>` через `RustBuffer` на кадр.** Объекты —
`Send + Sync`, вызовы могут приходить с любого потока, поэтому внутри `Mutex`/`RwLock`/атомики
([S8]). Это же означает, что «один большой объект-документ с `Mutex`» — рецепт конкуренции за
лок на каждом кадре (см. §7).

**Ошибки и паника.** `catch_unwind` на каждом вызове — это не бесплатно, но это цена
безопасности: без него паника в Rust = UB в Swift. При `panic = "abort"` `catch_unwind` не
спасает ([S6]) — значит, `panic = "abort"` в core-крейте для мобильных сборок выбирать нельзя,
либо надо гарантировать отсутствие паник на границе.

**Async.** UniFFI конвертирует Rust `Future` в нативные (`async`/`await`, Kotlin `suspend`),
но «the foreign bindings supply the executor» и «no requirement for a Rust event loop» ([S9]).
Ключевое ограничение: **«We don't directly support cancellation in UniFFI even when the
underlying platforms do»** ([S9]). Для FastForm это значит: долгие операции (импорт PDF, AI-фича,
открытие большого документа) должны иметь собственный `cancel()`-флаг в API, а не полагаться
на отмену future.

**Версионирование интерфейса.** UniFFI не решает проблему ABI-совместимости: биндинги
генерируются из одной версии crate и линкуются статически. Практика — версионировать **не
интерфейс, а протокол**: держать на границе узкий стабильный набор примитивов (см. §9.3) и
эволюционировать его аддитивно. Показательный контрпример — **Bitwarden**: весь SDK общается с
языковыми обёртками через **JSON-команды** (`run_command`), схемы генерируются `schemars` и
QuickType ([S10]). Это медленно, зато любые биндинги пишутся за день и не ломаются при
изменении core. Для холодного API FastForm (плагины, настройки, миграции) это хороший образец.

### 1.3. Кто так делает — и что из этого следует

| Продукт | Ядро | Оболочки | Механика | Что важно для FastForm |
|---|---|---|---|---|
| **Firefox / application-services** | Rust | Kotlin (Android), Swift (iOS) | UniFFI (изначально и создан под это) | Мотивация UniFFI: «JavaScript for PCs, Kotlin for Android, and Swift for iOS», цель — «convenient, maintainable, and difficult to mess up» ([S11]) |
| **Signal / libsignal** | Rust | Java (JNI), Swift (C bridge), Node (N-API) | **Рукописные** мосты, не UniFFI | Даже при зрелом UniFFI крупный проект держит ручные мосты там, где важны контроль и производительность ([S12]) |
| **Bitwarden SDK** | Rust | C, Node-API, CLI, прочее | **JSON command API** + автоген схем | Дешёвая расширяемость ценой производительности ([S10]) |
| **Dropbox Nucleus** | Rust | Desktop | Не FFI, а один бинарь | «Almost all of our code runs on a single thread» — Control thread + futures; детерминизм → seeded simulation, «millions of scenarios every day» ([S13]) |
| **Lapce** | Rust | Desktop, web | Floem (UI) + wgpu; **плагины компилируются в WASI** | Прецедент WASI-плагинов в реальном редакторе ([S14]) |
| **Zed** | Rust | macOS/Linux/Windows | **Свой UI-фреймворк GPUI**, не FFI | Отказ от готовых UI-тулкитов в пользу «рендерить как игра»; текст — через нативные API ([S15]) |
| **Rnote** | Rust | GTK4 | Один процесс, без FFI | Векторный рукописный редактор целиком на Rust; формат `.rnote` = gzip(JSON) ([S16]) |

**Паттерн.** Все успешные «ядро + оболочка» проекты имеют **узкую границу** и **долгоживущие
объекты** на ней. Никто не гоняет через FFI высокочастотные потоки данных. Signal вообще не
взял UniFFI — что говорит о том, что генератор биндингов это удобство, а не архитектура.

---

## 2. Rust UI-фреймворки: почему ни один не подходит как основа

| Фреймворк | Модель | Рендер | Платформы | Canvas/ink | Вердикт |
|---|---|---|---|---|---|
| **egui** | Immediate mode, без колбэков, «no `unsafe`» ([S17]) | `epaint` → triangle mesh; `egui_glow` (GL) / `egui_wgpu` | Web, desktop, **Android**; **iOS в eframe отсутствует** ([S38]) | Есть 2D-paint API, но layout каждый кадр; большие scroll-области «can be slow» ([S17]) | Только для debug-оверлея / dev-инструментов |
| **iced** | Elm-архитектура (state/message/view/update) ([S18]) | wgpu или tiny-skia | Win/mac/Linux/Web; **mobile не заявлен** | Нет примитивов для кисти | Нет |
| **slint** | Декларативный DSL → машинный код | GPU/DMA2D/framebuffer/line-by-line | Embedded, desktop, mobile, web ([S19]) | Ориентирован на виджеты | Нет; плюс GPL/коммерческая лицензия |
| **makepad** | Свой DSL, live-reload, «studio» | GPU 2D/3D | wasm/GL, macOS/Metal, Win/DX11, Linux/GL, iOS/Android ([S20]) | Ближе всех к «creative software», но **нет релизов**, 157 открытых PR | Наблюдать, не строить |
| **xilem / masonry** | React/SwiftUI/Elm-подобное дерево вью | **Vello + wgpu** ([S22]) | winit; web-бэкенд | «experimental» прямым текстом | Нет |
| **GPUI (Zed)** | Retained, `Element::layout/paint` | Свои SDF-шейдеры: rects, shadows, glyph-atlas, images; инстансинг ([S15]) | macOS/Linux/Windows | Нет публичного API; не библиотека | Изучать как **эталон подхода**, не брать |

**Что читать из этой таблицы.** Zed отказался от «общего 2D-рендерера» в пользу **узкого набора
примитивов со своими шейдерами**: прямоугольник — SDF в фрагментном шейдере, текст — нативный
shaping (CoreText/DirectWrite), глифы растеризуются ОС и пакуются в атлас, до 16 субпиксельных
вариантов ([S15]). Это ровно противоположно тому, что нужно FastForm: у нас **один** сложный
примитив (штрих), а не тысячи простых.

**Вывод.** Rust UI-фреймворки решают «виджеты и текст», а FastForm — «холст и штрих». Пересечение
— только панели инструментов, и они на iOS/web всё равно должны быть нативными (HIG, доступность,
Scribble, клавиатуры). Брать фреймворк = тащить вторую UI-модель поверх нативной.

---

## 3. Кто владеет рендерингом: три варианта и гибрид

### 3.1. Вариант A — нативный рендерер на каждой платформе

iOS: Metal (или PencilKit). Web: Canvas2D / WebGL2 / WebGPU. Desktop позже: Metal/D3D12/Vulkan.

- **+** Максимальная задержка и качество текста «из коробки»; доступность (VoiceOver/AX) бесплатно;
  на iOS можно стартовать на PencilKit и получить эталонную задержку за дни.
- **+** Нет проблем с размером бинаря и сборкой Skia.
- **−** **Детерминизм невозможен**: две реализации штриха (Swift-шейдер и JS-функция) разойдутся
  в первый же день — разная AA, разная гамма, разный порядок операций.
- **−** Двойная работа на каждую фичу рендера: новая кисть = 2 реализации + 2 набора тестов.
- **−** Баги «рисуется по-разному» ловятся пользователями, а не CI.

### 3.2. Вариант B — портируемый рендерер на Rust

Кандидаты:

| Стек | Что даёт | Проблемы |
|---|---|---|
| **wgpu** + свой шейдер | Metal/Vulkan/D3D12/GL + WebGPU/WebGL2 из одного WGSL; «safe and portable graphics library… based on the WebGPU API» ([S23][S24]) | WGSL ещё draft; на iOS Metal first-class, на web — WebGPU (Safari 26) или WebGL2 (best-effort, WGSL→GLSL через Naga); валидация имеет цену `[вывод]` |
| **wgpu + lyon** | Тесселяция путей в треугольники, backend-agnostic ([S25]) | «no built-in support for antialiasing in the tessellators» ([S25]) — AA делать самому (MSAA/TAA) |
| **wgpu + vello** | Sparse Strips; `vello_gpu` (wgpu/WebGL2 без compute), `vello_cpu` (SIMD, включая **WASM SIMD**), оригинальный compute-рендерер — experimental ([S26][S39]) | Молодой; текст через `glifo`; API меняется; compute-вариант требует compute-шейдеров |
| **femtovg** | Небольшой 2D на GL/GLES | Web только через WebGL; меньше возможностей |
| **skia-safe** | Полный Skia: текст, пути, бленды, PDF | Сборка: prebuilt-бинари или сборка из исходников (LLVM, Python 3, Ninja); wasm только **emscripten**; Linux glibc ≥ 2.31 ([S27]) |

- **+** Один код = один вид (по крайней мере, один набор шейдеров и одна геометрия).
- **+** Тестируемо: один эталонный растеризатор, golden-тесты.
- **−** Текст: свой shaping (HarfRust), свой hinting, свой fallback. `cosmic-text` даёт shaping +
  layout + fallback, но «Full features are supported on Linux, macOS, and Windows» ([S28]);
  `parley` даёт layout, но «Shaping is not implemented internally; it delegates to HarfRust» ([S29]).
  То есть **текст — это отдельный проект**, а не галочка.
- **−** Доступность: свой рендер = свой accessibility-мост. На iOS нужно вручную строить
  `UIAccessibilityElement`-дерево. `[вывод из анализа]`
- **−** Задержка: на iOS `wgpu` — это Metal, но с прослойкой. Реалистично +0.2–1 мс `[из памяти,
  требует проверки; замерить в P1]`.

### 3.3. Вариант C — гибрид: нативный «мокрый» слой + Rust «сухой»

Формализовано в Windows Ink ([S21]):

> «By default, ink input is processed on a low-latency background thread and rendered in-progress,
> or "wet", as it is drawn. When the stroke is completed… the stroke is processed on the UI thread
> and rendered "dry" to the InkCanvas layer (above the application content and replacing the wet ink).»

То есть: **пока перо на экране — рисует быстрый нативный слой, который ничего не знает о
документе; при подъёме пера — та же геометрия коммитится в общий документ и перерисовывается
«правильным» рендерером.**

- **+** Задержка = задержка нативного пути, без FFI на точку.
- **+** Детерминизм: в документ попадает геометрия, а «сухой» слой общий.
- **+** Дешёвый старт: «мокрый» слой — это один шейдер/функция на платформу, а не весь рендерер.
- **−** Два визуальных представления одного штриха могут различаться на один кадр (заметно на
  толстых кистях с текстурой). Лечится: «мокрый» слой рисует **ту же** кривую тем же стилем,
  только упрощённо (без дорогих эффектов).
- **−** Нужна аккуратность при отмене штриха/ластике/undo: «мокрый» слой должен уметь
  откатываться без участия документа.

### 3.4. Сравнение

| Критерий | A. Нативный ×N | B. Портируемый Rust | C. Гибрид |
|---|---|---|---|
| Задержка на iPad | ★★★★★ (PencilKit — эталон) | ★★★☆☆ | ★★★★★ |
| Задержка в web | ★★★★☆ (Canvas2D) | ★★★☆☆ (WebGPU) | ★★★★☆ |
| Детерминизм документа | ✗ | ✓ | ✓ |
| Детерминизм пикселей | ✗ | ~ (разные GPU) | ~ |
| Качество текста | ★★★★★ (системный) | ★★☆☆☆ (свой shaping) | ★★★★★ для UI, ★★ для canvas-текста |
| Доступность | ★★★★★ | ★☆☆☆☆ | ★★★★★ (UI нативный) |
| Стоимость новой кисти | 2 реализации | 1 реализация | 1 (сухая) + 1 упрощённая (мокрая) |
| Стоимость старта | Низкая | Высокая | Средняя |
| Риск «разъедется» | **Высокий** | Средний | Низкий |
| Размер бинаря | Мал | Средний (Skia — большой) | Средний |

**Вывод из анализа.** A нарушает инвариант №4 брифа («один документ выглядит одинаково»)
не теоретически, а гарантированно. B нарушает инвариант №8 (малая команда) на тексте и
доступности. C — единственный вариант, который держит оба инварианта, ценой одного лишнего
упрощённого рендера на платформу.

---

## 4. Инженерия задержки на Apple

### 4.1. Бюджет кадра

При 120 Гц период = **8.33 мс**; при 60 Гц — **16.67 мс**. Apple формулирует это прямо:
«each 120 FPS frame leaves 8.33 ms for state updates, layout, and framebuffer writes» ([S15]).

Задержка «касание → фотон» раскладывается так `[вывод из анализа; порядок величин — оценка]`:

```mermaid
flowchart LR
    A["Дигитайзер<br/>~240 Гц сэмплинг"] --> B["Доставка в app<br/>1 кадр"]
    B --> C["Обработка ввода<br/>+ геометрия"]
    C --> D["Кодирование GPU"]
    D --> E["GPU render"]
    E --> F["Композитор / scanout"]
    F --> G["Пиксель на экране"]
```

| Этап | Оценка | Что можно сделать |
|---|---|---|
| Дигитайзер → буфер ОС | 2–4 мс `[оценка]` | Ничего; компенсируется предсказанием |
| Доставка события | до 8.33 мс (один кадр) | `coalescedTouches` отдают всё, что накопилось; `predictedTouches` — вперёд |
| Симуляция/геометрия в core | бюджет ≤ 1–2 мс на кадр | Только инкрементально; никаких полных перестроек |
| Кодирование + GPU | 1–3 мс | Один draw call на все «мокрые» штрихи, инстансинг |
| Презентация | 0–8.33 мс | `present(_:)` как можно раньше; `preferredFrameLatency` |

**Целевой бюджет (p50/p95), который стоит закладывать в контракт:**

| Метрика | p50 | p95 | Как мерить |
|---|---|---|---|
| input → submit GPU (CPU) | ≤ 4 мс | ≤ 8 мс | `os_signpost` вокруг обработчика касания |
| submit → present | ≤ 8.33 мс | ≤ 16.7 мс | Metal System Trace |
| input → photon (end-to-end) | ≤ 20 мс | ≤ 33 мс | высокоскоростная камера 240 fps по методике «pen tap + LED» |
| dropped frames при рисовании | 0 | ≤ 1% | Instruments / Xcode GPU counters |

Цифры end-to-end — **оценка, требует замера**; публичных подтверждённых Apple цифр по Pencil
я не нашёл.

### 4.2. Коалесцированные и предсказанные касания

Apple прямо говорит: «Some devices gather touch data at rates up to **240 Hz**, which is normally
higher than the rate that touches are delivered to your app» ([S33]). `UIEvent.coalescedTouches(for:)`
возвращает **все** сэмплы с прошлой доставки, последний = сам touch. Предупреждение:
«Use this method if you want coalesced touches or use the set of touches passed to your responder
methods, but **do not mix the two sets**» ([S33]).

`predictedTouches(for:)` — «the system's estimation of where the user's touch input will be, based
on the user's past input»; **горизонт не документирован**; использовать «temporarily» и
«discard… as soon as you receive a new event» ([S34]).

**Практика:** реальные точки — авторитетны и идут в документ; предсказанные — только в «мокрый»
слой, никогда в модель, никогда в undo, никогда в сеть.

### 4.3. CAMetalLayer: drawables, презентация, тройная буферизация

Факты из документации:

- `CAMetalLayer` держит **пул** `CAMetalDrawable`; `nextDrawable()` **блокирует**, пока drawable
  не освободится; если держать drawable слишком долго — пул исчерпывается и `nextDrawable()`
  возвращает `nil` ([S35]).
- Apple: «Acquire a drawable **as late as possible**… Hold one **as briefly as possible**»;
  использовать `[commandBuffer presentDrawable:]`, а не `[drawable present]`; не ждать
  завершения GPU перед регистрацией презентации — это «considerable CPU stall» ([S36]).
- Тройная буферизация: 3 динамических буфера + `dispatch_semaphore` с count=3; «Adding a third
  dynamic data buffer is the ideal solution when considering processor idle time, memory overhead,
  and frame latency»; больше — растёт память и latency; «Avoid creating new buffers per frame» ([S37]).
- Варианты презентации: `present(_:)` — «as early as possible»; `present(_:atTime:)` — в конкретный
  момент; `present(_:afterMinimumDuration:)` — «after the system presents the previous drawable for
  an amount of time» ([S40]).

**Для FastForm это значит:**

```
НЕЛЬЗЯ:  nextDrawable() в начале кадра → рисовать → present
НУЖНО:   обработать ввод → посчитать геометрию → nextDrawable() → закодировать → present(_:) сразу → commit
```

Плюс: `maximumDrawableCount = 3`, `framebufferOnly = true`, `displaySyncEnabled = true`,
`allowsNextDrawableTimeout` — понимать, что при таймауте придёт `nil` и кадр надо пропустить,
а не блокироваться.

**`presentsWithTransaction`** — включать только если нужно синхронизировать с Core Animation
транзакцией (например, встроить Metal-слой в анимацию UIKit). Для canvas — `false`, иначе
теряется контроль над моментом презентации.

### 4.4. CAMetalDisplayLink и preferredFrameLatency

`CAMetalDisplayLink` (iOS 17+) — «a Metal-specific alternative to `CADisplayLink` for variable-rate
displays, giving you more control over the timing window and rendering delay» ([S41]).
Ключевое свойство: **`preferredFrameLatency` — «The amount of time, in frames, your app requests to
render a frame»**. Плюс `preferredFrameRateRange` и делегат
`metalDisplayLink(_:needsUpdate:)`.

`CADisplayLink` даёт `timestamp` (прошлый кадр) и `targetTimestamp` (следующий), `preferredFrameRateRange`;
важно: «Actual frame rates are always factors of the display's maximum refresh rate» и
«a slower but consistent rate appears smoother than an app that skips frames» ([S42]).

**Вывод:** для «мокрого» слоя на iPad — `CAMetalDisplayLink` с `preferredFrameRateRange(60…120, preferred: 120)`
и `preferredFrameLatency = 1.0`; для анимаций UI — `CADisplayLink`. Смешивать не нужно.

### 4.5. Apple Pencil Pro и новые входы

| Возможность | API | Доступность | Что даёт FastForm |
|---|---|---|---|
| Squeeze | `UIPencilInteraction.Squeeze` (`phase`, `hoverPose`, `timestamp`) + `preferredSqueezeAction` | iOS/iPadOS **17.5+** ([S43]) | Контекстная палитра у кончика пера; не обязательный жест |
| Barrel roll | `UITouch.rollAngle`, `UIPencilHoverPose.rollAngle` | iOS/iPadOS **17.5+** ([S44][S45]); для не поддерживающих — `0` | Поворот кисти (каллиграфия, маркер) |
| Hover | `UIHoverGestureRecognizer.pencilHoverPose`: `location`, `zOffset`, `azimuthAngle`, `altitudeAngle`, `rollAngle` | iOS/iPadOS **17.5+** ([S45]) | Превью кисти, «прицеливание» ластика |
| Double tap | `UIPencilInteractionDelegate` | iOS 12.1+ | Переключение инструмента |
| Scribble | `UIScribbleInteraction` / `UIIndirectScribbleInteraction` | — | Ввод текста пером в текстовые поля |

**Важно для архитектуры:** все эти события — **редкие** (единицы в секунду). Их можно гонять
через обычный FFI без всякой оптимизации. Оптимизировать надо только поток точек.

### 4.6. PencilKit vs кастомный Metal

| Критерий | PencilKit | Свой Metal |
|---|---|---|
| Задержка | Эталонная (системная) | Достижима, но нужно строить |
| Предикция | Встроена | `predictedTouches` + свой предиктор |
| Контроль над видом штриха | Только `PKInk`-типы (pen, pencil, marker, monoline, fountainPen, watercolor, crayon, reed) ([S46]) | Любой |
| Композиция с фигурами/текстом | Плохая: `PKCanvasView` — это `UIScrollView`, владеет трансформом и содержимым ([S32]) | Полная |
| Формат | `PKDrawing.dataRepresentation()` — проприетарный, но версионируемый (`PKContentVersion` v1…v5) ([S46][S47]) | Свой |
| Детерминизм между платформами | Нет (iOS-only) | Да, если писать самому |
| Стоимость | Низкая | Высокая |

Интересная деталь: `PKStroke` хранит **`randomSeed: UInt32`** ([S48]). То есть даже Apple
фиксирует seed на штрих, чтобы «случайная» текстура кисти была воспроизводима при повторном
рендере. Это прямой аргумент за `seed` в модели штриха FastForm.

**Стратегия:** PencilKit — как **референс для замеров** и, при необходимости, как временный
«мокрый» слой на самом раннем прототипе. Целевой вариант — сырые `UITouch` + Metal, потому что
иначе нельзя ни композиция, ни детерминизм, ни свои кисти.

### 4.7. Что публично известно про Procreate / GoodNotes / Notability

Честно: **публичных технических деталей мало**. Проверяемые факты:

- Procreate заявляет собственный движок; для анимации (Procreate Dreams) публично назван движок
  «Valkyrie» `[из памяти, требует проверки — не нашёл первоисточник в этой сессии]`.
- GoodNotes и Notability не публикуют архитектуру. `[неизвестно]`
- Общие техники, которые видны по поведению продуктов (не подтверждены первоисточниками):
  «мокрый» предпросмотр + коммит, тайловый кэш, предсказание штриха, отрисовка «в обход»
  композитора на время рисования. `[вывод из анализа, требует проверки]`

**Не строить архитектуру на слухах.** Единственный надёжный публичный источник по техникам —
документация Apple (coalesced/predicted, display link, drawable management) и Windows Ink
(wet/dry). Их достаточно.

---

## 5. Web: Pointer Events, WebGPU, worker-рендеринг

### 5.1. Pointer Events — что есть и с какой версии

| API | Что даёт | Chrome | Safari | Firefox |
|---|---|---|---|---|
| `getCoalescedEvents()` | Все промежуточные сэмплы, слитые в `pointermove` | 58 | **18.2** | 59 (Android — всегда пустой массив) |
| `getPredictedEvents()` | Оценка будущих позиций | 77 | **18.2** | 89 |
| `altitudeAngle` / `azimuthAngle` | Наклон пера | 86 | **18.2** | 131 |
| `twist` | Поворот | 57 | 13 | 59 |
| `tangentialPressure` | Давление «сбоку» | 57 | 13 | 59 |
| `pointerrawupdate` | Событие «как только» | ограниченная доступность | — | — |

Источник: MDN BCD ([S49]). `pointerrawupdate` помечен «Limited availability», «not Baseline»;
спецификация требует: «the user agent MUST dispatch the `pointerrawupdate` event before the
corresponding `pointermove`» и «should be sent as quickly and frequently as JavaScript can process
it» ([S50][S51]). То есть на него **нельзя** опираться как на единственный путь — нужен fallback
на `pointermove` + coalesced.

Давление: `pressure` 0…1; при отсутствии поддержки — `0.5` при нажатых кнопках и `0` иначе;
`tiltX`/`tiltY` в градусах −90…90, `0` если недоступно; `twist` 0…359 ([S50]). **Нормализация
обязательна**: у Apple Pencil `force` нормируется на `maximumPossibleForce`, у weba `pressure`
уже 0…1, у мыши — 0.5/0. Это классический источник «кисть ведёт себя по-разному».

### 5.2. Платформенные возможности Safari

| Возможность | Safari | Заметки |
|---|---|---|
| WebGPU (`navigator.gpu`) | **26** | MDN BCD: Chrome 144 (полная; 113–143 — частичная), Safari 26, Firefox 141 (частично) ([S52]) |
| OffscreenCanvas | **16.4** | Baseline widely available с марта 2023 ([S53]) |
| WebGPU-контекст в OffscreenCanvas | **26** | ([S54]) |
| SharedArrayBuffer | Baseline с дек. 2021, но **только при COOP/COEP** | Иначе конструктор скрыт, `postMessage` бросает ([S55]) |
| `crossOriginIsolated` | — | Проверка изоляции перед выбором пути |

**Следствия:**

1. **WebGPU есть, но не у всех.** Safari 26 — это 2025 год; iPadOS 18 и старше — без WebGPU.
   Значит, **нужен WebGL2/Canvas2D fallback** (или требование «Safari 26+» как системное).
2. **Worker-рендеринг доступен** (`transferControlToOffscreen` + `OffscreenCanvas` в worker,
   `requestAnimationFrame` работает и в worker) ([S53]).
3. **SharedArrayBuffer — опция, а не база.** COOP/COEP ломает встраивание сторонних iframe и
   часть аналитики; для публичного web-приложения это осознанный трейд-офф. Без изоляции —
   только `postMessage` с `ArrayBuffer` (копирование).
4. **`WebAssembly.Memory.grow()` «detaches the previous `buffer`»** ([S56]). Любая zero-copy
   вьюха (`Float32Array` поверх wasm-памяти) инвалидируется после роста памяти. Значит: либо
   фиксировать `maximum` и не расти в горячем пути, либо пересоздавать вьюхи, либо использовать
   ring buffer в **отдельном** `SharedArrayBuffer`, не в wasm-памяти.

### 5.3. Как устроены Excalidraw и tldraw — и что они не решают

**Excalidraw:** Canvas 2D, рендерер разбит на `staticScene.ts` и `interactiveScene.ts`
(+ `renderNewElementScene.ts`, `renderSnaps.ts`, `staticSvgScene.ts`) ([S57]). То есть тот же
принцип «статическое/динамическое», что и wet/dry. Свободное рисование — на `perfect-freehand`.
**tldraw:** «DOM canvas», реактивный store записей (shapes, bindings, pages, assets), signals,
транзакции, tools как state machine ([S58]). Рендер — DOM/SVG-элементы, а не canvas.

**perfect-freehand** (используется обоими): `getStroke()` → `getStrokePoints()` → `getStrokeOutlinePoints()`;
давление либо реальное, либо **симулируется из скорости** (`simulatePressure: true` по умолчанию);
`thinning` управляет зависимостью ширины от давления; на выходе — **полигон**, который может
самопересекаться, и его нужно чистить `polygon-clipping` ([S59]).

**Что они не решают:**

- Ни один не даёт детерминизма между браузером и iPad — это документ-редакторы, а не кросс-платформенные движки.
- perfect-freehand работает на CPU в JS, по одной точке; на 240 Гц с несколькими указателями
  это дорого, и результат не совпадёт с Rust-реализацией побитово.
- tldraw с DOM-рендером не масштабируется на десятки тысяч штрихов без виртуализации; Excalidraw
  с Canvas2D упирается в full-redraw при каждом изменении сцены `[вывод из анализа]`.
- Ни один не решает **два рендерера → один документ**: у них один целевой рантайм.

**Полезный вывод:** паттерн «static scene + interactive scene» — правильный и подтверждён
промышленно. Его и надо взять, но заменить JS-per-point на Rust-batch.

---

## 6. Модель потоков и планирования

### 6.1. Целевая схема

```mermaid
flowchart TB
    subgraph UI["UI / input thread (main)"]
        T["UITouch / PointerEvent"] --> N["Нормализация в InputPoint<br/>(x, y, t, pressure, tilt, twist, seed)"]
        N --> W["Wet-layer: preview stroke<br/>(нативный, без FFI на точку)"]
        N --> RB["Запись батча в ring buffer<br/>(POD, без аллокаций)"]
    end

    subgraph CORE["Core thread (Rust)"]
        RB --> Q["Дренаж ring buffer<br/>1 раз на кадр"]
        Q --> SM["Document / tool state<br/>(single-writer)"]
        SM --> SC["Scene IR diff<br/>(что изменилось)"]
    end

    subgraph R["Render thread"]
        SC --> EN["Кодирование draw calls"]
        EN --> GPU["GPU submit"]
    end

    W --> PRES["Present"]
    GPU --> PRES
```

**Принципы `[вывод из анализа, подкреплённый S13/S37]`:**

1. **Single-writer для документа.** Один поток владеет `&mut Document`. Это то, что сделал Dropbox
   в Nucleus: «Almost all of our code runs on a single thread» → детерминизм → seeded simulation
   ([S13]). Для FastForm это даёт воспроизводимые баги и тесты.
2. **Никаких блокировок в горячем пути.** Не `Mutex<Document>` на каждый вызов из Swift, а
   очередь сообщений + один владелец.
3. **Input thread никогда не ждёт core.** Если core занят — «мокрый» слой всё равно рисует
   предпросмотр по локальным данным.
4. **Render thread не читает документ напрямую.** Он получает иммутабельный snapshot/diff сцены.
5. **Frame pacing:** тик рендера — от `CAMetalDisplayLink` / `requestAnimationFrame` /
   `CADisplayLink`, а не от таймера. Apple: «a slower but consistent rate appears smoother than
   an app that skips frames» ([S42]).

### 6.2. ECS: брать или нет

`bevy_ecs` — самостоятельный крейт, «can easily be used as a standalone crate in other projects»;
архетипное хранение, таблицы (быстрая итерация) vs sparse sets (быстрое добавление/удаление),
schedules с параллельным исполнителем ([S60]).

**Оценка для FastForm:** ECS оправдан, когда сущностей десятки тысяч и они гетерогенны
(игра, симуляция). Документ холста — это, как правило, **несколько тысяч объектов с иерархией
и z-order**, где важнее стабильный порядок и детерминизм, чем cache-friendly итерация.
Плюс ECS усложняет плагинный контракт: плагин должен знать про архетипы и системы.
**Решение: не тащить ECS в MVP.** Взять плоские арены (`Vec<Shape>` + generational indices)
и явный порядок обхода — это проще детерминировать и сериализовать. Пересмотреть, если
появятся сотни тысяч объектов.

### 6.3. Dropped frames и телеметрия

Минимальный набор счётчиков (обязателен с первого дня, иначе оптимизировать нечего):

| Счётчик | Где | Порог тревоги |
|---|---|---|
| `frame_cpu_ms` | вокруг всего кадра | p95 > 6 мс при 120 Гц |
| `input_to_submit_ms` | от timestamp касания до `commit()` | p95 > 8 мс |
| `points_per_frame` | ring buffer | > 400 → проверить |
| `dropped_frames` | `nil` от `nextDrawable` / пропуск rAF | > 1% |
| `wet_to_dry_ms` | от `touchesEnded` до коммита в документ | p95 > 16 мс |

---

## 7. Детерминизм рендера между платформами

### 7.1. Источники расхождения

| Источник | Что именно | Подтверждение | Мера |
|---|---|---|---|
| **libm-функции** | `sin`, `cos`, `tan`, `exp`, `ln`, `powf`, `cbrt`, `hypot` — «precision… is non-deterministic… varies by platform, Rust version, and can even differ within the same execution from one invocation to the next» | Rust std docs ([S31]) | **Запретить в core.** Свои полиномиальные аппроксимации или фиксированная таблица; `sqrt`, `mul_add`, `floor/ceil/round/trunc` — разрешены (гарантированы IEEE) |
| **NaN-пейлоад** | «nondeterminism in determining the specific bits of the NaN», знак результата при отсутствии NaN на входе | WebAssembly design ([S30]) | Не допускать NaN в геометрию; валидировать на входе |
| **relaxed SIMD** | «relaxed SIMD instructions have nondeterministic results» | ([S30]) | Не использовать `relaxed-simd` в рендер-пути |
| **Порядок операций** | `(a+b)+c ≠ a+(b+c)`; FMA vs отдельные mul+add | `[вывод из анализа]` | Фиксировать порядок в коде; запретить `fast-math`; использовать `mul_add` осознанно и одинаково |
| **f32 vs f64** | Kurbo: «using `f64` for everything» ([S61]) | ([S61]) | Выбрать **одну** точность для геометрии документа. Рекомендация: f32 для сцены (память/GPU), f64 для булевых операций и hit-testing `[вывод]` |
| **Шрифты: shaping** | HarfBuzz/HarfRust vs CoreText дают разный результат на сложных скриптах | `[вывод из анализа]` | **Один** shaping-стек в core (HarfRust через `parley`/`cosmic-text`) |
| **Шрифты: растеризация** | hinting, субпиксельное позиционирование, гамма | GPUI: ОС растеризует глифы, «up to 16 subpixel variants» ([S15]) | Для canvas-текста — свой растеризатор в эталонном CPU-рендере; для UI — системный |
| **Антиалиасинг** | SDF vs analytic AA vs MSAA vs TAA | lyon: «no built-in support for antialiasing» ([S25]) | Один алгоритм AA во всех бэкендах; **эталон — CPU** |
| **GPU-растеризация** | Metal vs WebGPU(Dawn) vs WebGL2: разные правила сэмплирования, разные драйверы | `[вывод из анализа]` | Пиксельный допуск в тестах, а не побитовое равенство |
| **Цвет/гамма** | sRGB vs linear, `wantsExtendedDynamicRangeContent`, цветовое пространство слоя | CAMetalLayer: `wantsExtendedDynamicRangeContent`, `colorspace` ([S35]) | Зафиксировать: linear-light композитинг, sRGB output, EDR off |

### 7.2. Что должно быть в контракте детерминизма

Формулировка, которую можно проверить в CI:

> **D1. Document determinism.** Для любого документа `D` и любой последовательности операций `O`
> итоговое состояние `apply(D, O)` побитово идентично на всех платформах.
> Проверка: сериализовать состояние в канонический вид (отсортированные ключи, фиксированный
> float-формат), сравнить хеш.
>
> **D2. Geometry determinism.** Для любого штриха `S` набор сгенерированных вершин (позиции,
> нормали, параметры) побитово идентичен.
> Проверка: golden-файлы вершин.
>
> **D3. Reference raster determinism.** Эталонный CPU-растеризатор даёт побитово идентичный
> PNG на всех платформах (x86_64, aarch64, wasm32).
> Проверка: golden-PNG, `sha256`.
>
> **D4. Presentation equivalence.** Экранный растеризатор даёт изображение, перцептивно близкое
> к эталону: SSIM ≥ 0.995, максимальное отклонение ≤ 2/255 на 99.9% пикселей.
> Проверка: скриншот-тесты на устройстве/в браузере.

**D1–D3 — обязательны. D4 — «best effort» с явным допуском.** Требовать побитового совпадения
пикселей между Metal и WebGPU — значит гарантированно провалить CI.

### 7.3. Практические правила для плагинов

Плагины — главный риск детерминизма (см. R1/R2). Минимальный набор ограничений на API:

1. Запрещены `f32::sin/cos/exp/ln/powf` — только `fastform::math` (детерминированные аппроксимации).
2. Запрещены `HashMap`/`HashSet` в сериализуемом состоянии — только `BTreeMap`/отсортированные `Vec`.
3. Запрещён `rand` — только `fastform::rng::seed_from(stroke_id, plugin_id)`.
4. Запрещена итерация по неупорядоченным коллекциям в рендер-пути.
5. Версия рендер-контракта (`scene_format_version`) в манифесте плагина.

`[вывод из анализа]` — но это ровно то, что делает PencilKit с `randomSeed` ([S48]) и Dropbox с
детерминированным Control thread ([S13]).

---

## 8. Граница FFI для высокочастотных событий

### 8.1. Почему per-point вызовы — плохо (арифметика)

Дано: 240 Гц сэмплирование, 120 Гц кадры, до 2 указателей (перо + палец), 1 штрих = 2 точки/кадр
в среднем, но пачки при быстром движении.

| Схема | Вызовов/с | Накладные расходы | Риск |
|---|---|---|---|
| Per-point через UniFFI (`record`-аргумент) | до 480 | ~0.5–2 мкс каждый (alloc `RustBuffer` + serde) → 0.24–0.96 мс/с | Терпимо по времени, **плохо** по аллокациям и GC |
| Per-point через wasm-bindgen | до 480 | ~50–200 нс `[из памяти, замерить]` | Терпимо, но каждое событие = JS-объект → GC-давление |
| **Batch 1 вызов/кадр** | 120 | 1 вызов + копия N×32 байт | Дёшево и предсказуемо |
| **Ring buffer, 0 копий** | 120 (только «дренаж») | атомарные счётчики | Минимум, но сложнее |

Важно: дело не в пропускной способности — 480 вызовов в секунду любой FFI переживёт. Дело в
**аллокациях** (каждый `RustBuffer`/JS-объект — это мусор), в **непредсказуемости** (GC-пауза
в неудачный момент) и в **потере батчинга** (нельзя отсортировать/сгладить до обработки).

### 8.2. Схема для Swift ↔ Rust

**Уровень 1 (MVP): один вызов на кадр с POD-массивом.**

```rust
// core/src/ffi/hot.rs  — НЕ через UniFFI, ручной C ABI
#[repr(C)]
pub struct FfiInputPoint {
    pub x: f32, pub y: f32,
    pub t_ns: u64,
    pub pressure: f32,
    pub tilt_x: f32, pub tilt_y: f32,
    pub twist: f32,
    pub pointer_id: u32,
    pub phase: u8,       // began/moved/ended/cancelled
    pub _pad: [u8; 3],
}

#[no_mangle]
pub unsafe extern "C" fn ff_input_batch(
    core: *mut Core,
    ptr: *const FfiInputPoint,
    len: usize,
) -> u32;  // кол-во принятых; 0 = ошибка
```

Swift:

```swift
points.withUnsafeBufferPointer { buf in
    _ = ff_input_batch(core, buf.baseAddress, buf.count)
}
```

Стоимость: одна граница на кадр + `memcpy` N×32 байт. При 400 точках — 12.8 КБ, ~1 мкс.

**Уровень 2 (если замеры покажут): SPSC ring buffer в разделяемой памяти.**

```rust
// Producer: Swift пишет в MTLBuffer/heap-блок, consumer: Rust читает
pub struct RingHeader {
    head: AtomicU32,   // пишет Swift (release)
    tail: AtomicU32,   // пишет Rust (release)
    capacity: u32,
    dropped: AtomicU32,
}
```

Правила:
- capacity — степень двойки; индексы маскируются.
- Swift: `OSAtomic`/`stdatomic` через небольшой C-шим, либо `Atomic` из Swift 6 (`Synchronization`).
- Rust: `AtomicU32::load(Acquire)` / `store(Release)`.
- **Никаких указателей внутри записей** — только `f32`/`u32`/`u64`; иначе GC/владение.
- Переполнение → инкремент `dropped`, не блокировка. Потеря точки лучше потери кадра.

### 8.3. Схема для JS ↔ WASM

**Без COOP/COEP (базовый путь):**

```rust
#[wasm_bindgen]
pub fn input_batch(core: &mut Core, ptr: *const f32, len: usize) { /* ... */ }
```

```js
// Плоский Float32Array, 8 значений на точку: x,y,t,pressure,tiltX,tiltY,twist,phase
const buf = new Float32Array(MAX_POINTS * 8);
wasm.input_batch(buf.byteOffset, buf.length);
```

Ключевое: **не передавать массив объектов**. `postMessage` со структурой = structured clone =
копия + аллокации.

**С COOP/COEP (целевой путь):**

```
main thread:  collect events → write into SharedArrayBuffer ring
worker:       Rust/WASM reads ring → sim → render (OffscreenCanvas/WebGPU)
```

- `SharedArrayBuffer` требует `Cross-Origin-Opener-Policy: same-origin` и
  `Cross-Origin-Embedder-Policy: require-corp` ([S55]).
- `WebAssembly.Memory({shared:true})` даёт `SharedArrayBuffer`-буфер, но `grow()` **detaches**
  старый `buffer` ([S56]).
- Потоки в Rust/WASM: `wasm-bindgen-rayon` требует nightly + `-Z build-std`, `+atomics`,
  `shared` memory, экспорт TLS-символов; «Thread support is not first-class in Rust's standard
  Wasm target» ([S62]). **Вывод: не строить MVP на wasm-потоках.**

**Практический вывод для web:** один вызов на кадр через `Float32Array`-вьюху в wasm-память.
Это даёт ~0 накладных на точку после первого байта. Worker + SharedArrayBuffer — оптимизация
второй волны, требующая COOP/COEP.

### 8.4. Rust ↔ GPU

| Механизм | Что | Правило |
|---|---|---|
| Uniform buffer | мелкие параметры (матрица, цвет) | тройной ring, 3 слота ([S37]) |
| Storage buffer | массив вершин/инстансов штриха | персистентный, `write_buffer` раз в кадр; не создавать per-frame |
| Vertex buffer | «сухие» закоммиченные меши | тайловый кэш; обновлять только грязные тайлы |
| Texture atlas | глифы, текстуры кистей | загрузка вне кадра |

**Правило Apple:** «Avoid creating new buffers per frame» ([S37]). Для FastForm: пул буферов
по размерам (степени двойки), `wgpu::Buffer` с `COPY_DST | VERTEX`, переиспользование.

---

## 9. Что это значит для FastForm

### 9.1. Решение

**Владение рендерингом — вариант C (гибрид), с общим Scene IR и одним портируемым
растеризатором для «сухого» слоя.**

```
┌──────────────────────────────────────────────────────────────┐
│ Rust core (один на все платформы)                            │
│  • Document model, tools, undo, плагины                      │
│  • Geometry: stroke → vertices (детерминированно)            │
│  • Scene IR: плоский список примитивов + z-order + dirty     │
│  • Reference CPU rasterizer (vello_cpu / tiny-skia / свой)   │
└───────────────┬──────────────────────────┬───────────────────┘
                │ FFI: холодный (uniffi)   │ FFI: горячий (C ABI / wasm)
                │ + горячий batch          │
┌───────────────▼──────────────┐  ┌────────▼────────────────────┐
│ iOS shell (Swift)            │  │ Web shell (TS)              │
│  • UITouch → InputPoint      │  │  • PointerEvent → InputPoint│
│  • Wet layer: Metal          │  │  • Wet layer: Canvas2D/GPU  │
│  • Dry layer: wgpu/Metal     │  │  • Dry layer: wgpu/WebGPU   │
│  • UI: SwiftUI/UIKit         │  │  • UI: DOM                  │
└──────────────────────────────┘  └─────────────────────────────┘
```

**Почему так, а не иначе:**

- **Почему не A (нативный ×2).** Гарантированно разъедется визуально; каждая новая кисть — две
  реализации. Инвариант №4 брифа нарушается.
- **Почему не B (portble всё).** «Мокрый» слой всё равно должен быть нативным (Metal напрямую,
  без wgpu-прослойки), иначе теряются 1–3 мс, которые нечем вернуть. Плюс текст/доступность
  требуют нативного UI.
- **Почему один растеризатор для «сухого».** Это единственный способ, чтобы документ выглядел
  одинаково: одна геометрия, один набор шейдеров (WGSL), один набор правил AA/блендинга.
- **Почему wgpu, а не Skia.** Skia: wasm только emscripten, сборка требует LLVM/Ninja, prebuilt'ы
  под glibc ≥ 2.31 ([S27]) — это тяжёлый build-риск для команды из одного человека. wgpu:
  Metal first-class на iOS, WebGPU на web, WGSL один ([S23][S24]). Цена — зрелость и
  производительность `[замерить]`.
- **Почему не vello как основной.** Три рендерера с разной зрелостью; compute-вариант
  experimental; `vello_gpu` «intended to become the primary renderer… as it matures» ([S26]).
  Но **`vello_cpu` — отличный кандидат в эталонный растеризатор** (SIMD, включая WASM SIMD,
  f32-пайплайн для точных снапшотов) ([S39]).

### 9.2. Эталонный растеризатор — обязательный компонент, не «потом»

Он решает три задачи сразу:

1. **Экспорт** (PNG/PDF/SVG) без участия GPU и без различий между платформами.
2. **Golden-тесты** (D3) — побитовое сравнение.
3. **Fallback** для устройств/браузеров без нужного GPU-пути.

Кандидаты: `vello_cpu` (SIMD, Rust, has stroke/glyph) или `tiny-skia` (зрелее, но без GPU-паритета).
Решение — по прототипу P3.

### 9.3. Граница API: что где

| Что | Механизм | Почему |
|---|---|---|
| Открыть/сохранить документ, список плагинов, настройки | **UniFFI** (Swift) / **wasm-bindgen** (JS), JSON-подобные DTO | Редко, допустима сериализация |
| Команды (создать фигуру, undo, изменить свойство) | UniFFI-методы на объекте `Document` | Средняя частота, нужны типы и ошибки |
| **Поток точек пера** | **Ручной C ABI**, batch 1×/кадр | 240 Гц, никакой сериализации |
| **Сцена на рендер** | Разделяемая память / `Float32Array`-вьюха, или GPU-буфер напрямую | Максимальный объём, минимум копий |
| События UI (squeeze, hover, tool change) | UniFFI | Редко |
| Долгие задачи (импорт PDF, AI) | UniFFI async + **явный `cancel()`** | UniFFI не умеет отмену ([S9]) |

**Правило проектирования:** всё, что вызывается чаще 10 раз в секунду, не идёт через
сериализующий FFI. Всё, что реже — идёт, и это нормально.

### 9.4. Что прототипировать первым (в этом порядке)

| # | Прототип | Вопрос, на который отвечает | Критерий успеха | Время |
|---|---|---|---|---|
| **P1** | iPad: `UITouch` (coalesced+predicted) → Metal, один шейдер штриха, `CAMetalDisplayLink`, 3 drawable | Достижима ли задержка ≤ 20 мс p50 без PencilKit? | p50 ≤ 20 мс, p95 ≤ 33 мс по камере; CPU кадра p95 ≤ 6 мс | 1–2 нед |
| **P2** | FFI-бенч: 3 схемы (per-point uniffi / batch C ABI / ring) × 240 Гц × 120 кадров | Где реально болит граница? | batch ≤ 0.1 мс/кадр; ring ≤ 0.05 мс/кадр | 3–5 дней |
| **P3** | Детерминизм: один Scene IR → wgpu-Metal + wgpu-WebGPU + vello_cpu → SSIM/hash | Достаточно ли D1–D3? Каков реальный разрыв D4? | D1–D3 побитово; D4 SSIM ≥ 0.995 | 1 нед |
| **P4** | Текст: `parley`+`swash` vs системный рендер на 5 языках (вкл. арабский, деванагари) | Приемлемо ли качество своего текста? | Визуальная приёмка; метрики переноса строк | 3–5 дней |
| **P5** | Web: `getCoalescedEvents`+`getPredictedEvents` → Canvas2D vs WebGPU, замер rAF-каденса | Достижима ли задержка в браузере? | ≤ 1 dropped frame / 10 с рисования | 3–5 дней |

**P1 и P3 — блокирующие.** Если P1 не даёт задержку — вся архитектура под вопросом (возможно,
придётся оставить PencilKit как «мокрый» слой на iOS). Если P3 показывает SSIM < 0.99 —
придётся либо ужесточать ограничения (запрет градиентов/блендов в MVP), либо делать два
растеризатора осознанно.

### 9.5. Замеры: что и чем мерить

| Что | Инструмент | Метрика | Целевое |
|---|---|---|---|
| End-to-end задержка | Высокоскоростная камера (240 fps) + светодиод/тап | мс от контакта до изменения пикселя | p50 ≤ 20 мс |
| CPU-кадр | `os_signpost` + Instruments | мс | p95 ≤ 6 мс @120 Гц |
| GPU | Metal System Trace / Xcode GPU counters | мс, утилизация | ≤ 4 мс |
| Пропуски кадров | `nextDrawable() == nil`, rAF-дельта | % | ≤ 1% |
| FFI | `criterion` (Rust) + `CFAbsoluteTime` (Swift) | нс/вызов, мс/батч | batch ≤ 0.1 мс |
| Web-каденс | `performance.now()` + `PerformanceObserver('long-animation-frame')` | мс | ≤ 1 long frame / 10 с |
| Детерминизм | Свой harness: scene → 3 бэкенда → SSIM/hash | SSIM, sha256 | D1–D3 exact |
| Размер/сборка | `cargo bloat`, время CI | МБ, мин | ≤ 15 МБ, ≤ 10 мин |

### 9.6. Условия отказа (kill criteria)

| Если… | То… |
|---|---|
| P1: p50 > 30 мс с кастомным Metal | Использовать PencilKit как «мокрый» слой на iOS, отложить свой рендер |
| P3: SSIM < 0.99 между Metal и WebGPU | Ограничить MVP: без градиентных кистей, без blend-режимов; зафиксировать список примитивов |
| wgpu на iOS даёт > 1.5 мс overhead на кадр | Два «сухих» рендерера (Metal + WebGPU) с общим Scene IR и общими golden-тестами геометрии |
| P4: текст неприемлем | Canvas-текст — только через системный рендер с фиксацией версии ОС; в экспорте — свой |
| Плагины требуют доступа к GPU-пайплайну | Пересмотреть: плагины отдают только геометрию/материалы, не шейдеры (см. R2) |

### 9.7. MVP / позже / никогда

**MVP (сейчас):**
- Один Rust core, детерминированная геометрия штриха (f32, без libm).
- Scene IR + один wgpu-рендерер («сухой» слой).
- Нативный «мокрый» слой: Metal на iOS, Canvas2D на web.
- Batch-FFI (C ABI + wasm-вьюха). Никаких per-point вызовов.
- Эталонный CPU-растеризатор для экспорта и golden-тестов.
- Один шрифтовой стек в core (HarfRust через parley/cosmic-text), системный — только для UI.

**Позже:**
- Ring buffer в разделяемой памяти (iOS) и SharedArrayBuffer + worker (web, при COOP/COEP).
- Тайловый кэш «сухого» слоя.
- GPU-тайлы для очень больших документов.
- Опционально: vello_gpu вместо своего шейдера, если созреет.

**Никогда:**
- Rust UI-фреймворк как основа приложения.
- Per-point FFI.
- Побитовое равенство пикселей между платформами как критерий приёмки.
- `sin/cos/powf` из std в геометрии.
- Сборка Skia из исходников в CI малой команды.

---

## 10. Открытые вопросы

1. **Реальная цена wgpu на iOS.** Нужен P1/P3. Публичных бенчмарков Metal-vs-wgpu для 2D не нашёл.
2. **`pointerrawupdate` в Safari.** BCD не дал версии; нужно проверить на живом Safari 26.
3. **Горизонт предсказания `predictedTouches`.** Apple не документирует; измерить эмпирически
   (P1) — от этого зависит, сколько «хвоста» рисовать в «мокром» слое.
4. **Задержка WebGPU в Safari 26 vs Canvas2D.** Не измерена; P5.
5. **Детерминизм `vello_cpu` между x86_64 и wasm32.** README не гарантирует; проверить хешами.
6. **App Store и WASM-плагины.** Гайдлайн 2.5.2 запрещает скачивание исполняемого кода;
   4.7 разрешает «HTML5 and JavaScript mini apps… and plug-ins» с ограничениями (4.7.1–4.7.5,
   в т.ч. 4.7.2: «may not extend or expose native platform APIs… without prior permission») ([S63]).
   Это тема R2/R4, но она напрямую влияет на то, **какой рантайм плагинов** сможет работать
   в iOS-оболочке.
7. **Правовые ограничения на «похожесть» кистей.** Не исследовалось.

---

## 11. Источники

Все проверены прямым fetch в сессии 2026-11-14, кроме помеченных.

| # | URL | Что взято |
|---|---|---|
| S1 | https://mozilla.github.io/uniffi-rs/latest/ | Назначение, целевые языки, генерация |
| S2 | https://github.com/chinedufn/swift-bridge | Модель, «no serialization», min Swift 6.0, неподдержанные типы |
| S3 | https://cjycode.com/flutter_rust_bridge/guides/performance | Единственное заявление о производительности |
| S4 | https://github.com/eqrion/cbindgen | Генерация заголовков, «may randomly fail» |
| S5 | https://mozilla.github.io/uniffi-rs/latest/wasm/configuration.html | WASM: unstable, single-threaded, внешние генераторы |
| S6 | https://mozilla.github.io/uniffi-rs/latest/internals/rust_calls.html | Механика вызова, `catch_unwind`, `RustCallStatus` |
| S7 | https://mozilla.github.io/uniffi-rs/latest/internals/lifting_and_lowering.html | `RustBuffer`, копирование, хендлы |
| S8 | https://mozilla.github.io/uniffi-rs/latest/internals/object_references.html | `Arc::into_raw`, `u64`, `Send+Sync`, `Arc<Arc<dyn Trait>>` |
| S9 | https://mozilla.github.io/uniffi-rs/latest/futures.html | Async, foreign executor, отсутствие отмены |
| S10 | https://github.com/bitwarden/sdk | JSON command API, schemars + QuickType |
| S11 | https://mozilla.github.io/uniffi-rs/latest/Motivation.html | Мотивация UniFFI |
| S12 | https://github.com/signalapp/libsignal | JNI / C / Node-API, ручные мосты |
| S13 | https://dropbox.tech/infrastructure/rewriting-the-heart-of-our-sync-engine | Single-thread control, детерминизм, seeded simulation |
| S14 | https://github.com/lapce/lapce | Floem + wgpu, WASI-плагины |
| S15 | https://zed.dev/blog/videogame | GPUI: SDF-шейдеры, атлас глифов, 8.33 мс, нативный shaping |
| S16 | https://github.com/flxzt/rnote | Rust + GTK4, `.rnote` = gzip(JSON) |
| S17 | https://github.com/emilk/egui | Immediate mode, цели, ограничения |
| S18 | https://github.com/iced-rs/iced | Elm-архитектура, wgpu/tiny-skia, «experimental» |
| S19 | https://slint.dev/ | Платформы, рендереры, лицензии |
| S20 | https://github.com/makepad/makepad | Платформы, отсутствие релизов |
| S21 | https://learn.microsoft.com/en-us/windows/apps/design/input/pen-and-stylus-interactions | **wet ink / dry ink**, low-latency background thread |
| S22 | https://github.com/linebender/xilem | Xilem/Masonry, Vello+wgpu, experimental |
| S23 | https://wgpu.rs/ | Бэкенды, WebGPU-совместимость |
| S24 | https://github.com/gfx-rs/wgpu | Платформы, WGSL/Naga, best-effort GL |
| S25 | https://github.com/nical/lyon | Тесселяция, нет встроенного AA |
| S26 | https://github.com/linebender/vello | Три рендерера, Sparse Strips, статус |
| S27 | https://github.com/rust-skia/rust-skia | Сборка, prebuilt, emscripten-only wasm |
| S28 | https://github.com/pop-os/cosmic-text | Shaping/layout/рендер, платформы |
| S29 | https://github.com/linebender/parley | Layout, HarfRust, Skrifa |
| S30 | https://github.com/WebAssembly/design/blob/main/Nondeterminism.md | NaN, relaxed SIMD, threads |
| S31 | https://doc.rust-lang.org/std/primitive.f64.html | «Unspecified precision» для sin/cos/exp/ln/powf; гарантии sqrt/mul_add |
| S32 | https://developer.apple.com/tutorials/data/documentation/pencilkit/pkcanvasview.json | `PKCanvasView` : `UIScrollView`, `drawingPolicy`, `PKToolPickerObserver` |
| S33 | https://developer.apple.com/tutorials/data/documentation/uikit/uievent/coalescedtouches(for:).json | 240 Гц, «do not mix the two sets» |
| S34 | https://developer.apple.com/tutorials/data/documentation/uikit/uievent/predictedtouches(for:).json | Предикция, «temporary», горизонт не документирован |
| S35 | https://developer.apple.com/tutorials/data/documentation/quartzcore/cametallayer.json | Пул drawable, `nextDrawable` блокирует, свойства |
| S36 | https://developer.apple.com/library/archive/documentation/3DDrawing/Conceptual/MTLBestPracticesGuide/Drawables.html | «as late as possible», `presentDrawable:`, CPU stall |
| S37 | https://developer.apple.com/library/archive/documentation/3DDrawing/Conceptual/MTLBestPracticesGuide/TripleBuffering.html | 3 буфера + семафор, «ideal solution» |
| S38 | https://github.com/emilk/egui/blob/master/crates/eframe/README.md | eframe: Linux/macOS/Windows/Android + web; **iOS нет** |
| S39 | https://github.com/linebender/vello/blob/main/vello_cpu/README.md | SIMD (вкл. WASM), f32-пайплайн для снапшотов |
| S40 | https://developer.apple.com/tutorials/data/documentation/metal/mtlcommandbuffer.json | `present(_:)`, `present(_:atTime:)`, `present(_:afterMinimumDuration:)` |
| S41 | https://developer.apple.com/tutorials/data/documentation/quartzcore/cametaldisplaylink.json | `preferredFrameLatency`, iOS 17+ |
| S42 | https://developer.apple.com/tutorials/data/documentation/quartzcore/cadisplaylink.json | `targetTimestamp`, «factors of max refresh», консистентность |
| S43 | https://developer.apple.com/tutorials/data/documentation/uikit/uipencilinteraction/squeeze.json | Squeeze: phase/hoverPose/timestamp, iOS 17.5 |
| S44 | https://developer.apple.com/tutorials/data/documentation/uikit/uitouch/rollangle.json | Barrel roll, iOS 17.5, 0 при отсутствии |
| S45 | https://developer.apple.com/tutorials/data/documentation/uikit/uipencilhoverpose.json | Hover pose: location, zOffset, azimuth, altitude, roll |
| S46 | https://developer.apple.com/tutorials/data/documentation/pencilkit/pkcontentversion.json | Версии контента v1…v5 |
| S47 | https://developer.apple.com/tutorials/data/documentation/pencilkit/pkdrawing-swift.struct.json | `strokes`, `bounds`, `dataRepresentation`, `image(from:scale:)` |
| S48 | https://developer.apple.com/tutorials/data/documentation/pencilkit/pkstroke-swift.struct.json | `path`, `ink`, `transform`, `mask`, `randomSeed` |
| S49 | https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/PointerEvent.json | Версии coalesced/predicted/altitude/azimuth/twist |
| S50 | https://w3c.github.io/pointerevents/ | `pointerrawupdate` до `pointermove`, pressure/tilt/twist |
| S51 | https://developer.mozilla.org/en-US/docs/Web/API/Element/pointerrawupdate_event | «Limited availability», coalescing |
| S52 | https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/GPU.json | WebGPU: Chrome 144, Safari 26, Firefox 141 (partial) |
| S53 | https://developer.mozilla.org/en-US/docs/Web/API/OffscreenCanvas | Worker-рендер, `transferControlToOffscreen`, rAF в worker |
| S54 | https://raw.githubusercontent.com/mdn/browser-compat-data/main/api/OffscreenCanvas.json | Safari 16.4; WebGPU-контекст Safari 26 |
| S55 | https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/SharedArrayBuffer | COOP/COEP, `crossOriginIsolated` |
| S56 | https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/WebAssembly/Memory | `grow()` **detaches** `buffer`; `shared: true` |
| S57 | https://github.com/excalidraw/excalidraw/tree/master/packages/excalidraw/renderer | `staticScene.ts` / `interactiveScene.ts` |
| S58 | https://tldraw.dev/docs/editor | Store записей, signals, транзакции, DOM canvas |
| S59 | https://github.com/steveruizok/perfect-freehand | `getStroke`, `simulatePressure`, `thinning`, самопересечения |
| S60 | https://docs.rs/bevy_ecs/latest/bevy_ecs/ | Standalone ECS, архетипы, schedules |
| S61 | https://github.com/linebender/kurbo | «using `f64` for everything» |
| S62 | https://github.com/RReverser/wasm-bindgen-rayon | Nightly, `-Z build-std`, COOP/COEP, ограничения |
| S63 | https://developer.apple.com/app-store/review/guidelines/ | 2.5.2 (скачиваемый код), 4.7 / 4.7.2 (плагины) |

---

## 12. Приложение: сводная диаграмма решения

```mermaid
flowchart TB
    subgraph Input["Ввод (нативно, на платформе)"]
        I1["UITouch: coalesced + predicted<br/>pressure, altitude, azimuth, roll"]
        I2["PointerEvent: getCoalescedEvents<br/>getPredictedEvents, pressure, tilt"]
    end

    subgraph Hot["Горячий путь (без сериализации)"]
        B1["Batch 1×/кадр<br/>POD-массив"]
        B2["Float32Array-вьюха<br/>в wasm-память"]
    end

    subgraph Core["Rust core (single-writer)"]
        G["Геометрия штриха<br/>f32, без libm, seed на штрих"]
        D["Document + undo"]
        S["Scene IR"]
        REF["Reference CPU rasterizer"]
    end

    subgraph Wet["Wet layer (нативный)"]
        W1["Metal: 1 шейдер, инстансинг"]
        W2["Canvas2D / WebGPU"]
    end

    subgraph Dry["Dry layer (общий)"]
        R1["wgpu → Metal"]
        R2["wgpu → WebGPU"]
    end

    I1 --> B1 --> G
    I2 --> B2 --> G
    I1 --> W1
    I2 --> W2
    G --> D --> S
    S --> R1
    S --> R2
    D --> REF
    W1 -. "commit on pen-up" .-> D
    W2 -. "commit on pen-up" .-> D
```
