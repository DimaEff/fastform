# D-C. Proposal C: трёхуровневая гибридная модель + типизированная шина сообщений
> Проектное предложение команды FastForm. Дата: 2026-11-14.
> Опирается на `research/01`–`07` и `analysis/10`–`11`; ссылки на разделы — в тексте.
> Пометки: **[В]** — вывод из анализа, **[О]** — инженерная оценка, требующая замера.
> Варианты A и B разобраны без «соломенных чучел»: их сильные стороны в §13 определяют,
> когда C проигрывает.
## 1. Аннотация
Proposal C утверждает: FastForm не должен выбирать **один** механизм плагинов. Он должен выбрать
**один контракт** и **три транспорта** под него. Контракт — версионированная типизированная шина
сообщений (команды, события, запросы) плюс декларативные точки расширения. Транспорты — три тира:
T0 — статически слинкованные Rust-крейты на горячем пути; T1 — доверенный нативный код (`dylib`
на desktop или sidecar-процесс) для тяжёлых и платформенных задач; T2 — WASM/скриптовый sandbox
для сторонних плагинов и AI-расширений.

Ключевая ставка: **семантика плагина не зависит от тира, а тир выбирается по частоте данных и
модели доверия**. Один и тот же brush engine может быть T0-крейтом, T1-sidecar и T2-WASM-модулем;
логика обработки сообщений и схема состояния не переписываются, меняется только адаптер
транспорта. Это покупает одновременно нативную задержку на iPad и реальную песочницу для
сторонних — ценой трёх рантаймов, трёх путей жизненного цикла и кодогенерации. Документ доводит
идею до проверяемого MVP: контракт из 12–15 сообщений, три реализации brush
engine, store поколений с откатом и метрики, которые позволяют убить вариант через 4 недели,
если он не окупается.

**Для кого и когда C лучший.** C выбирают, если одновременно: (1) нужен нативный iPad
(Pencil/Metal, ≤ 20 мс) и открытость для сторонних плагинов на web/desktop; (2) команда готова
заплатить 12–20 тыс. строк инфраструктуры до первого пользователя (`analysis/10 §8.3`) и
поддерживать три рантайма; (3) есть AI-слой, которому нужны сеть, тяжёлые модели и async-задачи,
но который нельзя пускать в горячий путь; (4) документы живут долго и откат — часть поставки.
C **плох**, если плагины только свои, продукт web-only или команда меньше 2–3 человек без
внешних авторов: A или B дают тот же результат дешевле (§12–13).
## 2. Концепция и ключевая ставка
| Что покупаем | Механизм | Зачем FastForm |
|---|---|---|
| Нативная задержка | T0-вызов ~1–3 нс, нулевая граница | ≤ 16–20 мс, 120 Гц; на iPad без T0 не сходится (`research/07 §2.2`) |
| Реальная песочница | T2 WASM + capabilities | плагин не читает документ/ФС/сеть без прав (`research/06 §0`) |
| Тяжёлые/нативные задачи | T1 sidecar / native | PDF, OCR, ML, PencilKit-обёртки (`research/02 §6`) |
| Единая семантика | один IDL → Rust/Swift/TS | нет трёх API и дрейфа поведения |
| Смена тира без переписывания | адаптер транспорта, состояние в хосте | начать с T2, ускорить горячее до T0 (`research/02 §8.2`) |
| Откат и воспроизводимость | поколения + CAS + lock | Nix-подобная модель без языка Nix (`research/04 §2`) |

**Чем платим.** Три рантайма (отладка, память, краши), `ffc` 3–5 тыс. строк **[О]**, indirection
шины, матрица `platform × tier × artifact`, дисциплина версий, T1 — не граница; ошибка генератора
бьёт по всем тирам сразу.

**Три тезиса.**
1. **Контракт — схема и семантика, а не ABI.** Rust ABI нестабилен
   (<https://doc.rust-lang.org/reference/type-layout.html>), поэтому `dylib`-совместимость не
   контракт; контракт живёт в IDL.
2. **Тир — частота данных.** Per-sample (240 Гц) — T0 или T2 с батчем и p99; per-frame — T0/T2;
   per-command — T1/T2/сеть (`research/06 §2.1`).
3. **Состояние — в хосте, плагин — чистая функция.** Это делает hot reload, откат, детерминизм и
   смену тира почти бесплатными (`research/02 §8.2`).
## 3. Архитектура
```mermaid
flowchart TB
  subgraph Shell["Платформенные оболочки"]
    IOS["iOS: Swift + Metal wet layer"] & WEB["Web: TS + Canvas/WebGPU"] & DSK["Desktop shell"]
  end
  subgraph Host["Rust host (один на все платформы)"]
    BUS["Bus: envelope, router, correlation"] & REG["Registry + capabilities"]
    DOC["Document + ChangeSet/undo"] & SCHED["Scheduler + ring buffers"]
    JOBS["Job queue"] & STORE["Generation store"] & SEC["Policy engine"]
  end
  subgraph T0["T0: kernel (static Rust)"]
    BR0["Brush engines"] & ER0["Eraser / selection"] & CO0["Core codecs"]
  end
  subgraph T1["T1: trusted native"]
    DYL["dylib"] & SIDE["sidecar (PDF/OCR/AI)"]
  end
  subgraph T2["T2: untrusted WASM"]
    WBR["Brush/tools"] & WAI["AI orchestration"] & WIM["Parsers"] & WUI["UI logic"]
  end
  Shell -->|"InputBatch, 1/frame"| SCHED
  SCHED --> BUS
  BUS --> REG
  REG --> T0
  REG --> T1
  REG --> T2
  DOC --> BUS
  JOBS --> T1
  JOBS --> T2
  STORE --> REG
  SEC --> REG
  BUS --> Shell
```

| Слой | Владеет | Не делает |
|---|---|---|
| Оболочка | ввод, «мокрый» слой, системный UI, презентация | не мутирует документ, не вызывает плагины на точку |
| Host | документ, undo, планировщик, реестр, права, поколения | не содержит логики кистей/инструментов |
| T0 | геометрия, hit-test, кодеки, детерминированные алгоритмы | не владеет состоянием, не ходит в сеть/ФС |
| T1 | тяжёлые конвертеры, нативные API, ML | не на пути ввода (кроме shared-memory «certified») |
| T2 | сторонняя логика, AI-оркестрация, парсеры | не видит сырой документ, ФС, сокеты, другие плагины |

**Инвариант:** документ и его инверсия принадлежат только хосту. Любая мутация — `ChangeSet`,
предложенный плагином и закоммиченный хостом (`research/05 §4.3`). Без этого не работают undo,
replay, совместная работа и откат версии плагина.

**Один контракт — три транспорта.** `ffc` генерирует Rust traits, Swift protocols, TS types и
golden vectors; T0 вызывает trait, T1 идёт через C ABI/framed IPC, T2 — linear memory + call на
кадр. Одинаковы `MsgId`, payload, ошибки, `corr`, отмена, детерминизм и версия; различаются
транспорт, кодирование, жизненный цикл и принуждение прав:

| Аспект | T0 | T1 | T2 |
|---|---|---|---|
| Транспорт | прямой вызов trait | `extern "C"`/shm или framed IPC | linear memory + CBOR |
| Кодирование | нет, проверяет компилятор | POD + CBOR | POD + CBOR |
| Жизненный цикл | compile-time, enable/disable | spawn/dlopen, restart | instantiate, swap, drop |
| Права | compile-time + политика | политика + OS sandbox (sidecar) | runtime tokens + лимиты |
## 4. Что такое плагин
**Единица поставки** — артефакт + манифест + данные, а не «код в памяти». Артефакт иммутабелен и
адресуется хешем; манифест объявляет контракты, тир, права, лимиты и платформы; данные лежат в
namespace плагина и не входят в артефакт.

```toml
# plugin.toml — единый манифест для всех тиров
schema = 1
[plugin]
id = "com.acme.brush"
name = "Acme Brush"
version = "1.2.0"
api_level = 6
min_host = "0.9.0"
license = "MIT"
[contracts]
provides = { "fastform.brush" = "1.2", "fastform.ui.panel" = "1.0" }
requires = { "fastform.doc.read" = "1.0", "fastform.doc.write" = "1.0" }
capabilities = ["canvas.brush", "document.read.selection", "document.write", "storage.own"]
[permissions]
network = []                 # [] = no network; иначе allowlist домена
filesystem = ["$DATA"]       # только свой namespace
clipboard = "none"           # none | read | write | readwrite
ai = false
[limits]
memory_mb = 64
epoch_ms = 8
fuel_per_frame = 2_000_000
max_output_vertices = 65536
# Один плагин может иметь разные артефакты под платформы и тиры.
[platforms."wasm32-wasip2"]
tier = "wasm"
entry = "plugin.wasm"
artifact = "blake3:9f2c..."
[platforms."aarch64-apple-ios"]
tier = "kernel"
entry = "builtin:com.acme.brush"   # вшит в бандл
[platforms."x86_64-unknown-linux-gnu"]
tier = "native"
entry = "libacme_brush.so"
artifact = "blake3:4d71..."
[signature]
scheme = "minisign"
key_id = "A1B2C3D4E5F60718"
public_key = "RWQ...base64..."
```

| | T0 Kernel | T1 Trusted native | T2 Untrusted |
|---|---|---|---|
| Форма | Rust-крейт, статическая линковка | `dylib` или sidecar-процесс | WASM core module (позже component) |
| Кто попадает | FastForm + встроенные | проверенные авторы, desktop; sidecar — все ОС | сторонние, AI, парсеры |
| Изоляция | нет (полное доверие) | процесс (sidecar) или none (`dylib`) | линейная память + capabilities |
| Горячий путь | да, по определению | только sidecar+shm и «certified» | да, с батчем и измеренным p99 |
| Hot reload | нет: новая generation + restart | sidecar — да; dylib — нет | да, атомарная подмена instance |
| iOS | да | **нет** для сторонних; встроенный native — T0 | да, интерпретатор |
| Права | compile-time + политика | манифест + OS sandbox | манифест + runtime tokens |
| Крах | паника = крах процесса | sidecar падает — хост жив | trap = kill instance |
| Цена вызова | ~1 нс | ~5.5 мкс (UDS) / ~нс (dylib) | 20–100 нс JIT, 0.2–1 мкс интерпретатор |

**Права делятся на три группы.** Контрактные — какие интерфейсы плагин предоставляет/требует;
проверяются при активации поколения. Ресурсные — `document.read.selection`, `document.write`,
`storage.own`, `network:<host>`, `ai.budget`, `ui.panel`, `interop.<plugin_id>`; выдаются
capability-токенами. Лимиты — память, epoch, fuel, размер вывода, события/с; их нарушение ведёт
к quarantine, а не к отказу в активации. Capability-токен — `{ slot: u32, generation: u32 }`,
индекс в таблице хоста, а не сериализуемое значение (`research/06 §2.5`): плагин не может его
подделать, расширить или передать другому. На горячем пути проверка — один раз на кадр.

**Изоляция: что гарантируется.** T0 — ничего, это доверенный код. T1 sidecar — адресное
пространство, ФС и сеть через ОС; side channels остаются. T1 `dylib` — ничего, только политика и
подпись. T2 WASM — память, control-flow, отсутствие ambient authority; но не баги движка и не
timing side channels. WASM не отменяет доверия к рантайму: у wasmtime были критические
miscompilation/type confusion (`research/06 §2.3`), поэтому версия пинуется, а для T2 с сетью
предпочтителен sidecar как второй слой. **Тир — свойство артефакта, а не автора:** повышение
тира — новый артефакт и новая подпись, а не флаг в манифесте.
## 5. API
### 5.1 Контракт: IDL, кодогенерация, версии
Канонический IDL — подмножество WIT с аннотациями. WIT нейтрален и компилируется в разные языки,
но canonical ABI **не** берётся как транспорт горячего пути: он копирует `list` на каждом вызове
(`research/02 §4.3`). WIT здесь — язык схемы, а не ABI.

```wit
// contracts/tools.wit
package fastform:tools@1.2.0;
interface brush {
  record params { size: f32, color: u32, pressure-curve: list<f32>, seed: u64 }
  record sample { x: f32, y: f32, pressure: f32, tilt-x: f32, tilt-y: f32, t-micros: u64 }
  enum error { invalid-params, over-budget, determinism-violation, cancelled, internal }
  begin:  func(stroke: u64, p: params) -> result<_, error>;
  frame:  func(stroke: u64, samples: list<sample>) -> result<u32, error>;
  finish: func(stroke: u64) -> result<u32, error>;
  cancel: func(stroke: u64);
}
```

`ffc` (1) валидирует IDL: уникальные `MsgId`, аддитивность, отсутствие удалённых полей без
`@reserved`, размер интерфейса; (2) генерирует Rust traits + codecs, Swift protocols, TypeScript
types, JSON Schema для UI; (3) генерирует golden vectors — бинарные примеры каждого сообщения для
кросс-языковых тестов; (4) присваивает `MsgId = trunc32(blake3("fastform.brush.begin@1"))`;
коллизии проверяются в CI, ID не меняется никогда.

| Уровень | Что означает | Кто ломает |
|---|---|---|
| `version` плагина | semver артефакта | автор плагина |
| `api_level` хоста | монотонное целое, аддитивные изменения | FastForm |
| `contract@major.minor` | версия интерфейса; major — несовместимый | FastForm |
| `schema` манифеста | версия формата манифеста | FastForm |
| `data_schema` | версия данных плагина | автор плагина |

Хост-API использует не semver-диапазоны, а `api_level` + `since/deprecated_since` — модель
Neovim/Figma, доказавшая 10+ лет (`research/01 §7.1`). Semver остаётся только для зависимостей
между плагинами и только на этапе сборки поколения.
### 5.2 Конверт и кодеки
Control plane идёт в конверте; payload — canonical CBOR (RFC 8949 deterministic encoding). CBOR
есть во всех целевых языках, не требует общего Rust-типа, сохраняет неизвестные поля при
round-trip и детерминирован при каноническом порядке ключей. JSON запрещён на границе: не
сохраняет типы, не детерминирован по float и дорог. Data plane (точки, вершины) **не использует
конверт** — это `#[repr(C)]`-кадры фиксированной раскладки.

```rust
#[repr(C)] #[derive(Clone, Copy)]
pub struct Envelope {
    pub contract: u32,   // major << 16 | minor
    pub msg: u32,        // MsgId, стабильный навсегда
    pub kind: u8,        // 0 command, 1 query, 2 event, 3 reply, 4 error
    pub flags: u8,       // urgent | no_reply | idempotent | stream
    pub corr: u32,       // correlation id, 0 для event
    pub cap_slot: u32,   // capability, под которым отправлено
    pub cap_gen: u32,    // revocation generation
    pub payload_len: u32,
    pub _pad: u32,
}
#[repr(C)] #[derive(Clone, Copy)]
pub struct Sample { pub x: f32, pub y: f32, pub pressure: f32,
                    pub tilt_x: f32, pub tilt_y: f32, pub _pad: f32,
                    pub t_micros: u64 }   // 32 байта; 240 Гц → 64 байта/кадр при 120 Гц
```

Правило: **всё, что чаще 10 раз в секунду, не кодируется; всё, что реже — кодируется, и это
нормально** (`research/03 §9.3`).
### 5.3 Как не получить callback soup и god-interface
Callback soup — произвольные функции на произвольные события, порядок зависит от загрузки.
Лечение — декларативная маршрутизация. (1) Подписки объявляются в манифесте
(`subscribes = { "document.changed" = { filter = "types:stroke" } }`), таблица маршрутизации
строится при активации и иммутабельна. (2) События доставляются в порядке `(priority, plugin_id)`,
затем `MsgId`; приоритеты только `early/normal/late`. (3) Нет реентрантности: событие из
обработчика ставится в очередь, глубина ≤ 1. (4) У команды ровно один провайдер; два провайдера
`fastform.brush@1` — `AmbiguousProvider`, а не «кто первый». (5) Query идемпотентен и read-only;
политика слияния (`first`, `union`, `max-confidence`) объявлена, а не написана кодом. (6) Плагины
не вызывают друг друга напрямую: только через хост, с правом `interop.<plugin_id>` и явной
зависимостью. (7) Никаких строковых ключей и `Any`: только `MsgId` и сгенерированные типы;
`ext` — единственный opaque-канал и не участвует в маршрутизации.

God-interface — один `Host`/`PluginContext` со всеми методами. Лечение — разделение ролей:

| Интерфейс | Методов | Что даёт |
|---|---|---|
| `doc.read` | 4 | `get`, `query`, `bounds`, `read_ext` |
| `doc.write` | 2 | `propose(ChangeSet)`, `allocate_id` |
| `assets` | 3 | `put`, `get`, `stat` |
| `net` | 1 | `request(allowlisted)` |
| `jobs` | 3 | `spawn`, `progress`, `cancel` |
| `ui` | 3 | `panel`, `notify`, `clipboard` |
| `log` | 1 | `log(level, event)` |
| `clock/rng` | 2 | `now`, `random(seeded)` |

Каждый интерфейс ≤ 8 методов и ≤ 40 полей в sum-типах. `cargo xtask contract-lint` падает при
превышении, при > 6 параметрах метода или при `bool`-флаге вместо enum.
### 5.4 Сценарий (a): brush engine
**Объявление.** `provides = { "fastform.brush" = "1.2" }`, capability `canvas.brush`, лимит
`max_output_vertices`. Плагин не регистрируется в коде — хост находит провайдера по интерфейсу.

**Вызов.** На горячем пути — не сообщение на точку, а один вызов на кадр:

```rust
pub trait BrushProvider: Send {
    fn begin(&mut self, ctx: &mut BeginCtx<'_>, p: &BrushParams) -> Result<(), BrushError>;
    fn frame(&mut self, stroke: StrokeId, samples: &[Sample], out: &mut GeometryWriter<'_>)
        -> Result<FrameStats, BrushError>;
    fn finish(&mut self, stroke: StrokeId, out: &mut GeometryWriter<'_>) -> Result<(), BrushError>;
    fn cancel(&mut self, stroke: StrokeId);
}

impl BrushProvider for PencilBrush {
    fn frame(&mut self, _s: StrokeId, samples: &[Sample], out: &mut GeometryWriter<'_>)
        -> Result<FrameStats, BrushError> {
        let mut n = 0;
        for w in samples.windows(2) {
            let (a, b) = (w[0], w[1]);
            let width = self.width(a.pressure, a.tilt_x);   // f32, без libm/time/random
            out.push_segment(a.x, a.y, b.x, b.y, width)?;
            n += 1;
        }
        Ok(FrameStats { segments: n, vertices: out.len() })
    }
}
```

T2-адаптер генерируется; для плагина это тот же trait, но за границей — один `extern "C"`:

```rust
#[no_mangle]
pub extern "C" fn ff_brush_frame(stroke: u64, in_ptr: u32, in_len: u32,
                                 out_ptr: u32, out_cap: u32) -> u64 {
    let samples = unsafe { core::slice::from_raw_parts(in_ptr as *const Sample, in_len as usize / 32) };
    let mut out = GeometryWriter::new(unsafe {
        core::slice::from_raw_parts_mut(out_ptr as *mut Vertex, out_cap as usize) });
    match BRUSH.frame(StrokeId(stroke), samples, &mut out) {
        Ok(s) => (s.vertices as u64) << 32,   // (written << 32) | status; 0 = ok
        Err(e) => e.code() as u64,
    }
}
```

**Ошибки.** `InvalidParams`, `OverBudget` (превышен `max_output_vertices`), `DeterminismViolation`
(NaN/∞/нестабильный порядок), `Cancelled`, `Internal`. Ошибка кадра не убивает плагин, но три
подряд → quarantine.

**Отмена.** `brush.cancel@1` — событие без ответа; хост очищает output ring и инкрементирует
`stroke_epoch`; поздние кадры с другим epoch отбрасываются. Участие плагина не требуется, если он
не успел записать.

**Версия.** `fastform.brush@1.2`; все методы `since = 1.0`. Новое поле в `params` — minor;
изменение семантики `frame` (порядок вершин) — major.
### 5.5 Сценарий (b): ластик, включая частичное стирание
**Объявление.** `provides = { "fastform.eraser" = "1.0" }`, capabilities `canvas.eraser`,
`document.read.selection`, `document.write`. Ластик не мутирует документ — возвращает план.

```rust
pub trait EraserProvider: Send {
    fn hit_test(&self, q: &EraseQuery, scene: &dyn RecordIndex, out: &mut HitBuffer)
        -> Result<(), EraseError>;
    fn plan(&self, hits: &[Hit], mode: EraseMode) -> Result<EditPlan, EraseError>;
}
pub enum EraseMode { WholeStroke, Partial { radius: f32, min_fragment: f32 }, PixelMask { threshold: f32 } }
pub enum EraseOp {
    Delete { record: RecordId },
    Split  { record: RecordId, cuts: Vec<ParamAt> },   // arc-length normalized 0..1
    Mask   { record: RecordId, ranges: Vec<ParamRange> },
}
```

Частичное стирание: `Split` режет штрих по нормированной длине дуги, не по времени — время
недетерминировано между платформами. Хост материализует фрагменты: копирует `props`, `ext`,
`brush` и геометрию, **сам** выдаёт новые `RecordId`, применяет один `ChangeSet`:

```rust
let plan = eraser.plan(&hits, EraseMode::Partial { radius: 8.0, min_fragment: 2.0 })?;
let tx = doc.propose(ChangeSet::from_erase(plan, Origin::Plugin(plugin_id)))?;
// undo = обратная операция: удалить фрагменты, восстановить оригинал с теми же ID.
```

**Ошибки.** `NoHits`, `PlanTooLarge` (> `max_ops`), `InvalidRange`, `PermissionDenied`. Ошибка
плана не меняет документ. **Отмена.** План — чистая функция: если жест отменён, хост просто не
коммитит `ChangeSet`; долгий `hit_test` по 100k штрихов идёт в фоне с `deadline`, результат
отбрасывается по `corr`. **Undo.** Инверсия всегда ядровая, из before/after; плагин не
предоставляет `undo()` (`research/05 §4.2`). Один жест = один `gesture_id` = один шаг истории.
**Версия.** `fastform.eraser@1.0`; `PixelMask` — minor, старые хосты игнорируют неизвестный
вариант open enum.
### 5.6 Сценарий (c): инструмент выделения
**Объявление.** `provides = { "fastform.selection.tool" = "1.0" }`, capabilities
`document.read.selection`, `ui.overlay`. Инструмент не владеет выделением: это host-owned
ephemeral state (множество `RecordId`), которое не попадает в документ и не в undo.

```rust
pub trait SelectionTool: Send {
    fn begin(&mut self, g: GestureBegin, scene: &dyn RecordIndex, out: &mut SelectionDelta)
        -> Result<(), ToolError>;
    fn update(&mut self, g: GestureUpdate, out: &mut SelectionDelta) -> Result<(), ToolError>;
    fn finish(&mut self, g: GestureEnd, out: &mut SelectionDelta) -> Result<(), ToolError>;
    fn cancel(&mut self);
}
pub struct HitTest { pub shape: QueryShape, pub tolerance: f32,
                     pub filter: RecordFilter, pub limit: u32 }
```

**Вызов.** Хит-тест — query к провайдерам геометрии:
`selection.hit_test { shape: lasso, tolerance: 2.0, limit: 5000 } -> [Hit]`. Ответ сортируется
детерминированно: `(distance, record_id)`. Для lasso — containment по геометрии, не по bounds;
хост может спросить `fastform.hit@1` у brush-провайдера, но только через query и с бюджетом.

**Ошибки.** `TooManyHits` (предложить уточнить), `UnsupportedShape`, `Timeout`; превышение лимита
— сигнал UI «слишком много объектов», не ошибка пользователя. **Отмена.**
`selection.cancel@1` очищает delta; выделение остаётся прежним. **Undo.** Изменение выделения не
пишется в undo; трансформация — `EditPlan` → `ChangeSet` → один шаг. **Версия.**
`fastform.selection.tool@1.0`; новые фигуры запроса — open enum.
### 5.7 Сценарий (d): AI-действие над выделением/документом
**Объявление.** `provides = { "fastform.ai.action" = "1.0" }`, capabilities `ai.invoke`,
`document.read.selection`, `network:<host>` (если нужно), `ai.budget`. AI всегда async: даже
локальная модель не блокирует кадр.

```rust
pub trait AiAction: Send {
    fn estimate(&self, req: &AiRequest) -> Result<CostEstimate, AiError>;
    fn invoke(&mut self, req: AiRequest, job: JobCtx<'_>) -> Result<JobId, AiError>;
    fn cancel(&mut self, job: JobId) -> Result<(), AiError>;
}
pub struct AiRequest { pub action: ActionId, pub scope: AiScope, pub params: CborValue,
                       pub budget: Budget, pub idempotency_key: [u8; 16] }
pub enum AiResult { ChangeSet(EditPlan), Artifacts(Vec<AssetRef>), Text(String) }
```

Последовательность: `ai.invoke@1 -> {job_id}`; `ai.progress@1 <- {job_id, phase, percent,
preview?}`; `ai.completed@1 <- {job_id, result}`; `ai.failed@1 <- {job_id, code, message,
retryable}`; `ai.cancel@1 -> {ok}`.

**Стоимость.** `estimate` вызывается до `invoke` и возвращает `CostEstimate { usd, tokens,
confidence }`. Хост подтверждает, если `usd > user_threshold` или действие выходит в сеть.
`ai.budget` — жёсткий потолок, проверяемый на каждом `progress`; превышение — `BudgetExceeded` и
отмена. **Ошибки.** `ConsentRequired`, `BudgetExceeded`, `RateLimited`, `ContentPolicy`,
`Timeout`, `ProviderUnavailable`, `InvalidResult`. Все типизированы; UI показывает действие, а не
stack trace. **Отмена.** Кооперативная `JobCtx::cancelled()` + жёсткий `deadline_ms`; по истечении
хост отзывает capability и убивает job (T2 — trap, T1 — kill process). Результат отменённой job
никогда не коммитится; `idempotency_key` защищает от повторной оплаты. **Версия.**
`fastform.ai.action@1.0`; `AiResult` — open enum. Провайдер AI обязан объявить `read_scope`, и это
видно пользователю до подтверждения.
### 5.8 Сценарий (e): импорт/экспорт файла или изображения
**Объявление.** `provides = { "fastform.codec" = "1.0" }`, capabilities `assets.write`,
`document.write` (только через `ImportPlan`), `filesystem.read:$PICK` (файл, выбранный
пользователем). Кодек не получает путь — только поток байт.

```rust
pub trait Codec: Send {
    fn probe(&self, head: &[u8]) -> ProbeResult;            // confidence 0..100, mime, kind
    fn import(&self, src: &mut dyn ByteSource, sink: &mut ImportSink) -> Result<ImportStats, CodecError>;
    fn export(&self, doc: &dyn DocView, dst: &mut dyn ByteSink, opts: &ExportOptions)
        -> Result<ExportStats, CodecError>;
}
```

Импорт идёт чанками (1 МиБ) с `progress` и `cancel`; `ImportSink` принимает записи и ассеты в
staging. Хост проверяет лимиты: max pixels, max records, max decompressed bytes, глубина
вложенности, запрет DTD/XXE. Коммит — один `ChangeSet` или батчи с checkpoint; по умолчанию
all-or-nothing. **Ошибки.** `UnsupportedFormat`, `Corrupt { offset }`, `LimitExceeded { limit }`,
`Cancelled`, `PartialImport { imported, failed }` (только salvage с явным согласием). **Отмена.**
`codec.cancel@1`; staging очищается, документ не меняется; для экспорта удаляется частичный файл.
**Версия.** `fastform.codec@1.0`; `ProbeResult` расширяется аддитивно. Кодек может быть T2
(недоверенный парсер) или T1 (PDF/OCR); контракт один.
### 5.9 Сценарий (f): UI-панель/палитра инструментов
**Объявление.** `provides = { "fastform.ui.panel" = "1.0" }`, capability `ui.panel`. По умолчанию
панель **декларативная**: хост рисует нативные контролы, плагин не исполняет UI-код. Это снимает
класс атак «эксфильтрация через iframe» и сохраняет accessibility.

```json
{ "schema": "fastform.ui/panel@1", "id": "com.acme.brush/panel", "title": "Acme Brush",
  "location": "inspector", "when": "tool == 'com.acme.brush'",
  "controls": [
    { "type": "slider", "bind": "size", "min": 1, "max": 64, "step": 0.5 },
    { "type": "select", "bind": "mode", "options": ["pencil", "marker", "airbrush"] },
    { "type": "toggle", "bind": "pressure", "label": "Pressure" } ] }
```

**Вызов.** Изменение контрола — `event ui.event@1 <- { panel, bind: "size", value: 4.5 }`.
Плагин отвечает `ui.state@1` или `ChangeSet`, если изменение влияет на документ; панель не
вызывает команды напрямую и не имеет доступа к документу. **HTML-панель (P2)** — sandboxed iframe
с отдельным origin, CSP `default-src 'none'`, без `allow-same-origin`, сеть только через
host-proxy с allowlist; мост — типизированные `postMessage` с `MsgId`, не `eval`. **Ошибки.**
`InvalidPanelSchema`, `UnknownBind`, `PermissionDenied`: панель скрывается, инструмент работает с
дефолтами. **Отмена.** Не применима; закрытие — `ui.closed@1`. **Версия.**
`fastform.ui.panel@1.0`; новые контролы — minor, неизвестный тип даёт placeholder.
## 6. Жизненный цикл
```mermaid
stateDiagram-v2
  [*] --> Discovered: scan manifests
  Discovered --> Validated: schema + signature + platform
  Validated --> Resolved: contracts + deps + capabilities
  Resolved --> Materialized: CAS + generation dir
  Materialized --> Preflight: load in sandbox, self-test
  Preflight --> Active: health ok
  Preflight --> Quarantined: fail/timeout
  Active --> Draining: update/disable
  Draining --> Inactive: state flushed
  Active --> Crashed: trap/panic
  Crashed --> Quarantined: N crashes
  Quarantined --> SafeMode
  SafeMode --> Active: user re-enable
```

| Фаза | Что происходит | Таймаут |
|---|---|---|
| Discover | чтение `plugin.toml`, без исполнения кода | — |
| Validate | схема, подпись, платформа, тир, контракты, лимиты | 10 мс |
| Resolve | интерфейсы, опциональные зависимости, топосорт | 50 мс |
| Materialize | CAS → generation dir, проверка `tree_hash` | 2 с |
| Preflight | загрузка в sandbox, `init`, self-test | 250 мс/плагин |
| Activate | `ready`, регистрация провайдеров; иначе lazy | 50 мс |
| Update | blue-green / restart / generation | 2 с |
| Deactivate | drain, flush, revoke, unload | 100 мс |
| Crash | quarantine, rollback, safe mode | — |

**Порядок инициализации.** (1) Ядро и host-сервисы: документ, undo, планировщик, store, policy.
(2) T0 — топологически по `requires`, без циклов; T0 не зависит от T1/T2. (3) T1-sidecar —
параллельно, handshake `hello { api_level, contracts }`; `dylib` — по одному, с проверкой
ABI-версии и подписи. (4) T2 — параллельно, с импортом только объявленных интерфейсов.
(5) UI-панели — лениво, при первом показе. Зависимости только на интерфейсы, не на плагины:
`requires = { "fastform.doc.read" = "1.0" }`, `optional = { "fastform.ai.action" = "1.0" }`.
Если опциональный контракт не найден, плагин активируется в degraded-режиме и объявляет
`degraded = ["ai"]`; цикл зависимостей — ошибка поколения; транзитивные зависимости в MVP
запрещены (`research/04 §9.1`).

| Тир | Обновление | Состояние | Риск |
|---|---|---|---|
| T0 | новая generation + restart | host-owned, схема совместима | нельзя выгрузить код; откат = предыдущая generation |
| T1 dylib | `dlopen` нового файла, старый не выгружается | host-owned | UB при смене раскладки; **не делать** для сторонних |
| T1 sidecar | blue-green: новый процесс, drain, kill старого | host-owned + snapshot | потеря in-flight job; нужен retry |
| T2 WASM | новый instance, атомарная подмена `Arc` | export/import state через host | старый instance выбрасывается |

T2 hot reload почти бесплатен, потому что состояние живёт в хосте (`research/02 §8.2`). T0 hot
reload невозможен без перезапуска — честная цена скорости. T1 `dylib` не выгружается: живые
объекты после `dlclose` — висячие указатели, поэтому обновление = новый процесс или generation.

**Крах.** T0: паника → abort процесса (через `extern "C"` — safely abort), safe mode при
следующем старте. T1 sidecar: процесс умер, хост жив, UI «AI недоступен», retry/disable. T1
dylib: паника/segfault → крах хоста. T2: trap → instance killed, ошибка в панели, один перезапуск,
затем quarantine. T2-trap не роняет хост; T0-паника не ловится на горячем пути, поэтому T0 обязан
быть fuzz-протестирован и не иметь `unwrap` в горячем коде (`research/06 §8.1`).
## 7. Горячий путь
```mermaid
sequenceDiagram
  participant OS as Pencil / Pointer (240 Hz)
  participant Sh as Shell (Swift/TS)
  participant R as Input ring (SPSC)
  participant C as Core frame (120 Hz)
  participant P as Brush provider (T0/T2)
  participant G as Tessellator + GPU
  OS->>Sh: coalesced + predicted touches
  Sh->>Sh: normalize → Sample[32B]; wet preview (native)
  Sh->>R: write batch (no alloc)
  C->>R: drain 1×/frame
  C->>P: frame(stroke, samples, out) — 1 call
  P-->>C: vertices in output ring
  C->>G: tessellate delta, draw, present
```

| Стадия | Бюджет, мс | Источник |
|---|---:|---|
| Приём, coalesce, предикция | 0.3 | `research/07 §11.2` |
| Плагины (батч за кадр) | 0.5 | там же |
| Инкрементальный штрих + тесселяция | 0.25 | там же |
| Culling + scene update | 0.5 | там же |
| Encode + submit | 1.0 | там же |
| **CPU итого** | **≤ 2.55** | запас 5.78 мс до 8.33 |
| GPU ink + AA | ≤ 3.5 | там же |

При 240 Гц и 120 кадрах — 2 сэмпла на кадр, 64 байта. 10 мкс на точку — это 2.4 мс CPU в
**секунду** (0.24% ядра), то есть пропускная способность не проблема. Проблема — **худший
единичный вызов**: GC-пауза, синхронный I/O, аллокация, пробуждение потока (`research/02 §7.3`).

| Тир | Пересечение | Стоимость | Копии |
|---|---|---|---|
| T0 | прямой trait call, `&[Sample]` | ~1.12 нс (`research/07 §4.1`) | 0 |
| T2 JIT | wasm call `(ptr,len)` | 20–100 нс | 1 в linear memory |
| T2 интерпретатор | wasm call | 0.2–1 мкс | 1 |
| T1 sidecar | UDS RTT | 5.5 мкс | 2 (encode/decode) |
| T1 shm | ring + wakeup | 1–2 мкс | 0–1 |

T1 sidecar **не допускается** на путь пера: 5.5 мкс сами по себе малы, но пробуждение потока и
джиттер дают p99 в миллисекунды. T1 shm — только для «certified» встроенных модулей и только при
измеренном p99 ≤ 0.1 мс/кадр.

**Запрещено на горячем пути:** сообщение на точку/сэмпл (только батч на кадр); JSON/CBOR/serde/
строки (только POD); аллокации после прогрева (арены, `SmallVec`); блокировки (только SPSC ring +
atomics); syscalls кроме `present`, сеть, диск, логи; вызов плагина из input thread; динамическая
диспетчеризация по строке (`MsgId` резолвится в индекс при активации); GC-языки в кадре;
полная перетесселяция сцены (только O(delta)); плагин в «мокром» слое.

**Почему тир не влияет на первый пиксель.** «Мокрый» слой всегда host-owned: оболочка рисует
preview нативным кодом (Metal/Canvas) по декларативным параметрам кисти. Плагин не вызывается на
каждую точку и не рисует первый пиксель — он считает финальную геометрию при коммите или
инкрементально, но вне input thread. Следствия: задержка ≤ 20 мс не зависит от тира, T2-кисть на
iOS не добавляет latency в кадр; экзотическая кисть с кастомным preview обязана быть T0 или T1
shm — осознанное ограничение. «Мокрый» и «сухой» штрих могут различаться на один кадр — принятая
цена гибридного рендера (`research/03 §3.3`), компенсируется общей кривой и стилем. Это же
снимает конфликт «безопасность vs скорость»: в кадре нет плагина — нет и границы изоляции в кадре.
## 8. Данные документа
**Namespace.** Каждая запись имеет `ext: Map<NsKey, Bytes>`, где `NsKey =
"<plugin_id>/<type>@<major>"` (например, `com.acme.ai/highlight@1`). Ядро не парсит значение,
хранит, сохраняет при экспорте и возвращает плагину без изменений (`research/05 §6.2`).

| Параметр | По умолчанию | Комментарий |
|---|---|---|
| `ext` на запись | 64 КиБ | больше — в `assets` по хешу |
| `ext` на документ | 4 МиБ | квота на плагина |
| `ext` на плагин | 32 МиБ | настраивается |
| Размер записи | 1 МиБ | ядро валидирует |
| `bounds` | обязателен, finite | иначе placeholder нельзя |

Данные плагина (настройки, кэш, БД) — отдельно: `data/plugins/<plugin_id>/` с `meta.json`,
`db.sqlite`, `blobs/<hash>`. Плагин видит только свой namespace; `storage.own` есть всегда.

**Схема и миграции.** `[data] schema = 3`, `min_reader_schema = 2`, `migrations = ["m001_init.sql",
...]`. Порядок: snapshot → `BEGIN IMMEDIATE` → миграции → `PRAGMA user_version` → commit → fsync →
атомарное обновление `meta.json`. При失败 — restore snapshot, документ read-only для этого
плагина, ошибка видна пользователю (`research/04 §7.2`). Миграции выполняет плагин, но транзакцию
и snapshot держит хост: плагин знает схему, хост умеет откатываться.

**Forward-compatibility.** Неизвестный `ext` сохраняется всегда, даже если плагина нет.
Неизвестный тип записи → generic node с `bounds`, `z-index`, `transform`, placeholder. Плагин
новее документа → открыть, но не перезаписывать без миграции. Плагин старее → попытка миграции,
при неудаче read-only для этих записей. Битый blob → сохранить как opaque, показать ошибку, не
удалять. `render_profile` в документе; при несовпадении — предупреждение, не «тихое» изменение.

**Деградация без плагина.** Не установлен / отключён → placeholder по bounds + badge «плагин
недоступен», данные не удаляются. Удалён → `ext` остаётся, tombstone в store; purge только явно.
Другая платформа → read-only/placeholder, экспорт сохраняет `ext`. Упал при открытии → запись
read-only, остальной документ открыт. Правило: **потеря данных хуже ошибки**; документ никогда не
«чинится» удалением неизвестного.
## 9. Хранение и откат
```
~/.fastform/
├── fastform.toml / fastform.lock   # декларация / разрешение (не редактируется)
├── store/{blake3/<artifact_hash>/, tree/<tree_hash>/}
├── profiles/default/{generations/000042/, current -> 000042, last-good -> 000041}
├── data/{plugins/<id>/{meta.json,db.sqlite,blobs/}, snapshots/<id>/<ts>/}
├── state/{boot.json,quarantine.json}
└── cache/downloads/  logs/
```

Web: OPFS + IndexedDB; `current.json` пишется транзакцией IDB, потому что `createWritable` не
атомарен на всех браузерах. iOS: app container, указатель — файл + `rename`; плагины только
`builtin:`/T0.

**Манифест поколения** (сокращённо):

```json
{ "schema": 1, "generation": 42, "profile": "default",
  "created_at": "2026-11-14T09:30:00Z",
  "host": { "version": "0.9.0", "api_level": 6, "api_epoch": 2 },
  "config_hash": "blake3:6f1c...", "lock_hash": "blake3:8a2b...",
  "packages": [
    { "id": "com.acme.brush", "version": "1.2.0", "tier": "wasm",
      "tree_hash": "blake3:4d71...", "contracts": { "fastform.brush": "1.2" },
      "capabilities": ["canvas.brush", "document.read.selection"], "enabled": true },
    { "id": "com.fastform.ink", "version": "0.9.0", "tier": "kernel",
      "tree_hash": "builtin:core", "contracts": { "fastform.brush": "1.2" },
      "capabilities": ["*"], "enabled": true } ],
  "previous": 41, "status": "trial" }
```

Lock хранит **по артефакту на платформу**: `id`, `version`, `api_level`, затем `[[package.artifact]]`
с `platform`, `tier`, `hash`, `size`. Store — CAS с двумя хешами: `artifact_hash` (сжатый
артефакт, ключ загрузки) и `tree_hash` (распакованное дерево, ключ активации); это позволяет
дедуплицировать общие зависимости и проверять целостность после распаковки (`research/04 §3`).

**Активация поколения.**

```
1. resolve + plan: контракты, api_level, платформа, тир, подписи; CAS/artifact_hash/tree_hash.
2. materialize: tmp → verify tree_hash → rename; generation manifest + symlinks; fsync.
3. preflight: sandbox, init, self-test 2 с/плагин.
4. boot.json { generation: N, status: "trial" } — ДО swap.
5. atomic swap current -> N (symlink/rename/IDB tx).
6. health: startup, readiness, liveness 10 с; ok → good + GC; fail → last-good, attempt++,
   после 2 — safe mode.
```

Инвариант: **generation manifest и boot.json — источники истины; store — кеш, который можно
пересобрать**. Маркер trial пишется до переключения указателя, иначе краш между swap и записью
оставит неизвестное состояние (`research/04 §4.3`).

| Тир | Что откатывается | Как | Ограничение |
|---|---|---|---|
| T0 | enable-set + config | предыдущая generation + restart | код уже в бинаре; нельзя выгрузить |
| T1 dylib | артефакт | новая generation + restart | старый `dlclose` небезопасен |
| T1 sidecar | процесс + артефакт | kill + spawn предыдущего | in-flight jobs теряются |
| T2 | instance + артефакт | подмена `Arc`, без restart | состояние — из хоста |
| Данные | snapshot | restore с подтверждением | откат кода ≠ откат данных |

UX при откате: «Поколение 41 восстановлено. Данные плагинов — на момент миграции. Восстановить
снапшот? Будут потеряны изменения за 2 дня» — решение пользователя, а не сообщение об ошибке.

**Safe mode.** Входы: явный (`--safe-mode`, меню, `?safe=1`), жест (Shift при старте, двойной тап
по логотипу), автоматический (2 неудачных старта), recovery UI («Disable last plugin», «Rollback»,
«Open logs»). В safe mode — только `core.*` из `last-good`, сторонние отключены, сеть запрещена,
доступны экспорт, диагностика, rollback, disable, repair. Счётчик крашей — в `state/boot.json`,
**вне generation**, иначе откат обнулит счётчик и цикл «краш → откат → краш» будет вечным.

**GC.** Хранить `current`, `last-good`, 5 последних, pinned; остальное удалять без ссылок из
манифестов/данных. CAS даёт дедуп; GC — после активации и по команде, по достижимости, не по возрасту.

**Откат данных.** По умолчанию откат generation **не откатывает данные**. Checkpoint — только
перед миграцией (дёшево, покрывает 90% проблем). Если `data_schema > plugin.max_schema`: restore
snapshot с подтверждением, либо read-only, либо forward-compatible чтение. Destructive downgrade
без согласия запрещён (`research/04 §7.4`).

**CLI и UX.**

```bash
fastform plugin add com.acme.brush@^1.2   # resolve + lock + download
fastform build | try | switch | stage      # materialize / activate / current / next boot
fastform rollback | history | pin 42       # last-good / generations + diff / protect from GC
fastform gc --keep 5 --keep-last-good | doctor | fsck | run --safe-mode
```

UI: статус-бар «Gen 42 · 12 plugins · 3 tier», «История» с diff (`+ brush 1.2.0`, `- eraser
1.3.0`), «Здоровье» с последним crash, «Безопасный режим» в About.

**Матрица крашей.** До скачивания/во время — old current / `.part` retry. До rename — tmp tree;
до generation — tree без ссылок (GC). До boot marker — normal; до swap — trial N, сбросить; до
health — current N trial, rollback. После good — normal. Миграция — snapshot restore; GC —
manifests истина, пересчитать.
## 10. Безопасность
| Угроза | Вектор | Мера |
|---|---|---|
| Вредоносный плагин | T2-код | WASM sandbox, capabilities, нет сети по умолчанию |
| Supply chain | подмена артефакта/индекса/старая версия | подпись minisign + hash в lock + signed index + монотонные версии |
| Эксфильтрация через UI | iframe с сетью | декларативный UI, egress-proxy, CSP, без remote resources |
| DoS | бесконечный цикл/память | epoch 8–16 мс, `ResourceLimiter`, watchdog, quarantine |
| Кража документа | `document.read` | только selection по умолчанию, согласие, журнал |
| Prompt injection | AI-плагин | явный фрагмент, redaction, журнал, нет авто-действий |
| Плагин-в-плагине | interop | запрещён в T2; только через хост и явное право |
| Вредоносный документ | парсер | лимиты распаковки, запрет DTD/XXE, fuzz, sandbox |

**Capabilities:** `["canvas.brush", "document.read.selection", "document.write", "storage.own",
"network:api.acme.com", "ai.budget:0.05USD/action", "ui.panel"]`. Default-deny; проверка при
активации и на каждой границе; повышение прав — новая generation + подтверждение; отзыв
мгновенный (generation токена); передать токен другому плагину нельзя; сеть — allowlist, не `true`.

**Что плагин не может в принципе:** получить `&mut Document` или указатель на чужую память;
открыть файл по пути (только handle от пользователя); открыть сокет (только `net.request` через
прокси); запустить процесс, `dlopen`, `exec`; читать/писать другой плагин или его namespace;
генерировать `RecordId`, `TxId`, `GestureId`, `Clock`, `Rng`; владеть undo-стеком; рисовать в
«мокрый» слой или менять render pipeline; самообновляться (только store); расширять native API на
iOS (Guideline 4.7.2).

| Тир | Граница | Что реально защищает |
|---|---|---|
| T0 | нет | код-ревью, fuzzing, тесты; это часть приложения |
| T1 dylib | нет (в процессе) | подпись + политика + notarization; не защищает от вредоносного кода |
| T1 sidecar | процесс + OS sandbox | адресное пространство, ФС, сеть; side channels остаются |
| T2 WASM | линейная память + capabilities | память, CFI, нет ambient authority; баги движка — остаточный риск |

**T1 — «доверенный», а не «изолированный».** Недоверенный нативный код обязан быть sidecar.
**iOS:** T2 — WASM-интерпретатор (wasmtime Pulley/wasmi/wasm3), JIT запрещён, публичного
энтайтлмента нет
(<https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.allow-jit>);
T0 — только код в бандле; сторонний native невозможен; T1 sidecar ограничен (app extensions
статичны, нет fork/exec); сторонние плагины — только интерпретируемый код при 4.7.1–4.7.5;
скачивание native нарушает 2.5.2 (<https://developer.apple.com/app-store/review/guidelines/>).
Вывод: iOS-сборка не зависит от сторонних плагинов; store управляет конфигурацией/ассетами/
T0-enable-set, а не загрузкой кода.
## 11. Эволюция API
1. **Аддитивность внутри major.** Новые поля — с дефолтом; новые варианты enum — open; удаление —
   только через `@reserved` и следующую эпоху.
2. **`since` / `deprecated_since` / `replaced_by`** у каждого сообщения и поля. Хост поддерживает
   deprecated ≥ 2 эпохи.
3. **Параллельные major.** `fastform.brush@1` и `@2` сосуществуют; хост маршрутизирует по
   требованию плагина; адаптер `@1 → @2` генерируется, а не пишется руками.
4. **`api_level` хоста — монотонное целое.** Плагин объявляет уровень; хост отказывает, если
   уровень ниже минимального, и включает adapter, если выше текущего.
5. **Никаких семантических изменений под тем же ID.** Порядок вершин, режим отмены, единицы
   измерения — новый major, даже если поля те же.
6. **Контракт не зависит от версии приложения.** `min_host` — отдельное поле; приложение может
   быть новее, контракт тот же.

**Как не сломать экосистему.** Golden corpus: 100+ документов и сообщений на всех версиях хоста
и плагина в CI; расхождение — блокер релиза. Матрица совместимости: старый плагин × новый хост,
новый × старый (понятный отказ), два major одновременно. Runtime handshake
`hello { api_level, contracts, features }` — несовместимость видна до загрузки кода. Deprecation
telemetry: хост считает использование deprecated-сообщений, через 2 эпохи удаляет, авторы получают
предупреждение заранее. `ffc compat old.wit new.wit` — локальный анализ ломающих изменений,
обязательный шаг CI для PR, меняющего контракт. Удаление сообщения — только в новой `api_epoch`
(например, FastForm 2.0); внутри эпохи — только добавление. Это дороже semver, но предсказуемее
для авторов и дешевле в поддержке для маленькой команды (`research/01 §7.1`).
## 12. Честные минусы
1. **Три рантайма — три инфраструктуры.** T0 Rust, T1 FFI/sidecar, T2 WASM: разные профили,
   краши, инструменты. Это не «одна архитектура», а три с общим контрактом.
2. **Кодогенерация — отдельный продукт.** `ffc` на 3–5 тыс. строк нужно поддерживать, тестировать
   и версионировать; ошибка в генераторе ломает все три тира сразу.
3. **Шина добавляет indirection.** Даже на control plane — конверт, сериализация, correlation,
   проверка capability. На горячем пути её приходится обходить POD-кадрами, то есть «единая шина»
   имеет два режима.
4. **T1 native — не песочница.** `dylib` в процессе имеет полный доступ; «trusted» — политика, а
   не архитектурная граница. На iOS сторонний T1 невозможен.
5. **T2 на iOS медленный.** Интерпретатор в 2–10× медленнее нативного (`research/02 §4.8`; V8
   jitless — 40–80%, <https://v8.dev/blog/jitless>): для UI/AI нормально, для кисти — нет.
6. **Матрица поставки.** `platform × tier × artifact` — больше артефактов, подписей, CI-джобов;
   воспроизводимость per-platform, а не «один lock на всё».
7. **Store сложнее, чем в A.** Per-platform lock, выбор тира, quarantine по тиру, откат sidecar и
   T0, разные политики hot reload. Оценка — +30–50% к store из `research/04 §8.1`.
8. **Версионирование дорого.** Каждое изменение контракта — IDL, кодогенерация, goldens, тесты
   совместимости, deprecation. Для одного разработчика это заметная доля времени.
9. **Риск «трёх диалектов».** T0 захочет Rust-специфичные типы, T2 — ограничения WIT, T1 — C ABI.
   Без дисциплины контракт расползётся на три.
10. **Отладка через границу.** Нет stack trace через WASM/процесс; нужны correlation ID,
    трассировка, логирование, replay — время, не потраченное на фичи.
11. **Обещание «сменить тир без переписывания» частично.** Чистая логика переносится; код с
    нативными API, потоками, файлами или UI — нет; перенос требует тестов и профиля. T0 hot reload
    невозможен: обновление кисти = generation + restart.
12. **Сложность может не окупиться.** Если плагины только свои, C добавляет 12–20 тыс. строк
    инфраструктуры и три рантайма ради возможности, которая не используется.

**Когда C — плохой выбор:** нет внешних авторов (A даёт ту же скорость без шины и WASM); web-only
(B — одна песочница и артефакт); MVP с дедлайном 3 месяца; один разработчик без опыта WASM/FFI;
требование «всё в песочнице» (T0/T1 противоречат, честнее B).
## 13. Сценарии развития
**Когда C выигрывает.** iPad + web + desktop, нативный ink и сторонние плагины: T0 — latency,
T2 — экосистема, один контракт — одинаковое поведение. AI: T1/T2 async, capabilities, budget,
отмена, не в кадре. Долгая жизнь документа: поколения, safe mode, snapshots, lock. Постепенное
открытие: начать с T0/T2, добавить T1 sidecar позже. Разные платформы: один IDL, разные артефакты;
iOS — T0/T2, desktop — T1.

**Когда C проигрывает.** Только встроенные фичи без сторонних → A (ноль ABI/шины/WASM, максимум
скорости, проще отладка). Web-first, все плагины недоверенные → B (одна песочница, один артефакт,
проще store и аудит). Нет ресурсов на инфраструктуру → A или B (C требует 12–20 тыс. строк).
Жёсткий запрет на нативный код или нужен hot reload всего → B (T0 не перезагружается, dylib не
выгружается).

| Критерий (5 — лучший) | A | B | C | Обоснование |
|---|---:|---:|---:|---|
| Задержка / горячий путь | 5 | 3 | 4 | A — прямой вызов; B — интерпретатор на iOS и копии; C — T0 нативно, T2 с батчем, шина на control plane |
| Изоляция / безопасность | 1 | 5 | 4 | A — нет границы; B — единый sandbox; C — T2 сильный, T1 — политика, T0 — доверие |
| Расширяемость / охват | 1 | 4 | 5 | A — только свои; B — сторонние без нативных API; C — и нативные, и сторонние |
| Сложность / стоимость | 5 | 3 | 1 | A — один бинарник; B — один рантайм; C — три рантайма + кодогенерация + store-матрица |
| Портативность / App Store | 5 | 5 | 4 | A и B — один артефакт; C — per-platform артефакты, iOS-ограничения, T1 недоступен |
| Эволюция / откат | 2 | 4 | 4 | A — пересборка; B — версии WIT и hot reload; C — поколения + версии, но T0 требует restart |
| **Итого** | **19** | **24** | **22** | C не выигрывает по сумме; он выигрывает по **сочетанию** latency + reach |

Сумма — не приговор: веса зависят от продукта. При высоком весе «расширяемость» и «латентность»
C обгоняет; при высоком весе «простота» — A. **Условия пересмотра.** C → A, если за 6 месяцев
сторонних плагинов < 10 и нет внешних авторов, T0 покрывает > 90% сценариев, p99 T2 на iOS не
укладывается в бюджет даже с батчем. C → B, если T1 не используется (нет PDF/OCR/AI sidecar), все
целевые платформы поддерживают WASM JIT (нет iOS), безопасность важнее нативной задержки.
## 14. MVP: 4 недели
| Неделя | Задача | Артефакт | Критерий готовности |
|---|---|---|---|
| 1 | IDL + `ffc` для `brush.begin/frame/finish`, Rust/Swift/TS, envelope, CBOR, goldens | `contracts/`, `ffc` | 3 сообщения кодируются/декодируются во всех трёх языках; goldens совпадают |
| 1 | Capability-токены, policy, manifest | `fastform-policy` | плагин без `document.write` получает `PermissionDenied` |
| 2 | T0 brush + iOS wet/dry + ring buffer + latency trace | `fastform-core`, iOS shell | p50 ≤ 20 мс, p95 ≤ 33 мс по камере; CPU кадра p95 ≤ 6 мс |
| 2 | Store: CAS, generation, lock, atomic swap, `boot.json` | `fastform-store` | активация 30 плагинов ≤ 2 с; откат ≤ 200 мс |
| 3 | T2 brush в wasmtime (desktop) + wasmi (iOS-спайк), один call/кадр | `fastform-wasm` | геометрия совпадает с T0 (hash), p99 вызова ≤ 5 мкс desktop |
| 3 | Safe mode + quarantine + crash counter | `fastform-recovery` | 2 краша → safe mode; плагин отключён, документ открыт |
| 4 | Три плагина: brush, eraser (partial), AI-mock; UI-панель declarative | `examples/` | все шесть сценариев API проходят e2e |
| 4 | Метрики и отчёт: latency, память, активация, откат | `bench/`, отчёт | таблица pass/fail по §14.2 |

| # | Метрика | Метод | Порог |
|---|---|---|---|
| 1 | End-to-end latency, T0 brush | камера 240 fps + LED | p50 ≤ 20 мс, p95 ≤ 33 мс |
| 2 | Latency delta T0 vs T2 (iOS) | instrumented trace | ≤ 2 мс в кадре (T2 не в мокром слое) |
| 3 | Время кадра, CPU | `os_signpost`/Instruments | p95 ≤ 6 мс @120 Гц |
| 4 | Вызов T2, desktop | 1e6 вызовов | p99 ≤ 5 мкс |
| 5 | Вызов T2, iOS (wasmi) | 1e5 вызовов | p99 ≤ 20 мкс **[О]** |
| 6 | Активация 30 плагинов | холодный старт | ≤ 2 с |
| 7 | Откат generation | `fastform rollback` | ≤ 200 мс |
| 8 | Память T2 | RSS 10 инстансов | ≤ 10 МБ/инстанс |
| 9 | Детерминизм T0 vs T2 | один документ, hash геометрии | 100% совпадение |
| 10 | Zero alloc/frame | global allocator counter | 0 после прогрева |
| 11 | Безопасность | «злой плагин»: сеть, ФС, чужой namespace | все попытки → `Denied`, хост жив |
| 12 | Восстановление | kill sidecar / T2 trap | хост жив, плагин quarantined |

**Явно отложить:** T1 native `dylib` из store (T1 sidecar — только один встроенный пример
PDF/OCR); WASM Component Model/canonical ABI (только core WASM + offsets); hot reload T0
(blue-green только для T2); HTML-панели (только declarative UI); PubGrub и транзитивные
зависимости; chunked CAS, staged rollout, multi-profile, CRDT, шифрование at rest; AI-сеть
(AI-mock с локальной заглушкой и бюджетом); полную матрицу платформ (MVP — iOS + web + macOS).

**Kill criteria.** T0 latency p50 > 30 мс → проблема в рендере/оболочке, C не спасает. T2 iOS
p99 > 20 мкс на вызов при батче → T2 не годится для кистей на iOS, оставить T0-only hot path.
Геометрия T0 ≠ T2 → контракт/кодек недетерминированы, остановить расширение и чинить. Активация
> 5 с → store/кодогенерация слишком тяжёлые, упростить. «Злой плагин» получает сеть/ФС →
немедленно остановить, это блокер безопасности. Инфраструктура > 20 тыс. строк до первой фичи →
C не окупается, пересмотреть в пользу A/B.
## Приложение. Источники
**Внешние (проверены):** Rust layout <https://doc.rust-lang.org/reference/type-layout.html>; FFI
<https://doc.rust-lang.org/nomicon/ffi.html>; WIT <https://component-model.bytecodealliance.org/design/wit.html>;
Why Component Model <https://component-model.bytecodealliance.org/design/why-component-model.html>;
Wasmtime config <https://docs.wasmtime.dev/api/wasmtime/struct.Config.html>; platforms/Pulley
<https://docs.wasmtime.dev/stability-platform-support.html>; wasm3 <https://github.com/wasm3/wasm3>;
V8 jitless <https://v8.dev/blog/jitless>; App Store <https://developer.apple.com/app-store/review/guidelines/>;
JIT entitlement <https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.allow-jit>;
Android W^X <https://developer.android.com/about/versions/10/behavior-changes-10>; Google Play code
<https://support.google.com/googleplay/android-developer/answer/9888379>; Figma runtime
<https://developers.figma.com/docs/plugins/how-plugins-run/>; Figma manifest
<https://developers.figma.com/docs/plugins/manifest/>; VS Code host
<https://code.visualstudio.com/api/advanced-topics/extension-host>; Adobe UXP v5
<https://developer.adobe.com/photoshop/uxp/2022/guides/uxp_guide/uxp-misc/manifest-v5/>; Chrome MV3
<https://developer.chrome.com/docs/extensions/develop/migrate/improve-security>; Extism
<https://extism.org/docs/concepts/host-functions>; Zed <https://zed.dev/docs/extensions/developing-extensions>;
Nushell <https://www.nushell.sh/book/plugins.html>; CLAP <https://github.com/free-audio/clap>; Nix
profiles <https://nix.dev/manual/nix/stable/package-management/profiles>; Protobuf
<https://protobuf.dev/programming-guides/proto3/#updating>; Bevy
<https://bevy.org/learn/quick-start/getting-started/plugins/>; Erlang gen_server
<https://www.erlang.org/doc/system/gen_server_concepts.html>; Windows Ink wet/dry
<https://learn.microsoft.com/en-us/windows/apps/design/input/pen-and-stylus-interactions>.

**Внутренние:** `research/01 §1, §5, §7`; `research/02 §3–§8, §11`; `research/03 §3, §6, §8, §9`;
`research/04 §1–§8`; `research/05 §3, §4, §6, §8–§9`; `research/06 §2, §4, §8`; `research/07 §4,
§5, §11`; `analysis/10 §7–§8`; `analysis/11 §4`.

**Не подтверждено первоисточником в этой сессии:** точная стоимость `host→wasm` вызова на Apple
A-series для wasmi/Pulley; поведение `.cwasm` mmap на iOS; точные цифры деградации
T2-интерпретатора на brush-нагрузке. Эти числа обязаны дать замеры MVP (§14.2).
