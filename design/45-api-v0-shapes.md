# 45. API v0: формы данных и границы

Статус: проект контракта M1. Пять решений помечены **[Н]** (необратимые) и
требуют подписи человека в конце M1: C1, C2, C5, C6, C7 (`design/43 §2.2`).
Документ фиксирует **формы**, не реализацию: код, который их доказывает,
появляется в M1 по `plan/56-m1-contract.md`.

Соглашения: имена полей, типов и файлов — английские; пояснения — русские.
Время — микросекунды, если не указано иное. Все размеры — байты, все
`size_of`/`align_of` проверяются тестами, а не комментариями.

## 0. Зачем этот документ

`design/41` задаёт рекомендованный контракт, но оставляет формы, от которых
зависит документ, ABI и будущая коллаборация: `ObjId`, `ObjectRecord`,
`Patch`, `DocView`, `BrushParams`, `ChangeSet`, формат CBOR. Если их выберет
исполнитель M1 по ходу кода, получится пять разных несовместимых решений,
и первое же изменение документа станет миграцией.

Здесь каждое такое решение выбрано один раз. Критерии выбора, в порядке
приоритета:

1. **Не ломается будущим.** PDF/3D-вьюеры как вложенные документы,
   коллаборация людей, вторая платформа.
2. **Проверяется машиной.** Форма, которую нельзя проверить `size_of`,
   roundtrip-тестом или компилятором, не попадает в контракт.
3. **Проста для чтения.** Один способ сделать вещь; никаких «на будущее»
   полей без конкретного потребителя.

Не-цели M1: реализация документа, рендера, кистей, WASM-рантайма, UI,
сетевого протокола коллаборации. M1 доказывает формы и совместимость, а не
поведение продукта.

## 1. Границы и владение

| Крейт | Владеет | Не знает |
|---|---|---|
| `fastform-math` | `Vec2`, `Rect`, `Mat2x3`, детерминированные `sqrt/sin/cos/pow` | ничего выше |
| `Color` | живёт в `fastform-api` (используется `StrokeStyle`, ABI) | — |
| `fastform-api` | `ObjId`, `ObjectRecord`, `Patch`, `ChangeSet`, `DocView`, `Sample`, `Vertex`, `CapToken`, коды ошибок | `core`, `store`, `render`, `compose`, плагины |
| `fastform-core` | скелет в M1 (apply/инверсия), полный документ/z-order/undo в M2 | GPU, файлы, плагины |
| `fastform-compose` (M1) | манифест, конфиг, lock, генерация схем | core, render |
| `fastform-conformance` | общий harness golden/сценариев | продуктовые типы |
| `fastform-render` (M2) | `DrawBatch`, `Mesh`, сборка кадра | `core` |
| `GeometryBuf` | живёт в `api` (часть трейта кисти); плагин не зависит от `render` | — |
| `fastform-ffi` (M1) | C ABI, маршалинг, `catch_unwind` | логику продукта |

Правила, которые держат границу:

- `api` — `no_std` + `alloc` для `Vec`/`BTreeMap` в `ChangeSet`,
  `ObjectRecord`, payload-ах, `OrderKey` и `Unknown`; `math` — без `alloc`.
  `SmallVec` в v0 не используется (нет зависимости).
- Плагин получает `DocView`, а не `&mut Doc` (`design/42 §2.5`).
- `DocView` живёт в `api`, поэтому `render` не зависит от `core`.
- Никаких `cfg(target_*)` в `api`, `math`, `core`, `render`, `compose`,
  `plugins/*` (`design/42 §2.5 п.4`).

## 2. Идентификаторы

### 2.1 `ObjId` — 128 бит, актор + счётчик **[Н]**

```rust
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjId {
    actor: ActorId,          // 64 бита, приватное
    counter: u64,            // 64 бита, приватное
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActorId(u64);     // случайный, выдаёт хост; 0 не выдаётся

impl ActorId {
    /// Принимает любое значение, кроме 0 (0 — зарезервирован под ROOT/NONE).
    pub const fn new(value: u64) -> Option<Self>;
    pub const fn get(self) -> u64;
}

impl ObjId {
    pub const ROOT: Self = Self { actor: ActorId(0), counter: 0 };
    /// Счётчики начинаются с 2; 0/1 заняты ROOT/NONE.
    pub const NONE: Self = Self { actor: ActorId(0), counter: 1 };
    /// actor != 0, counter >= 2.
    pub const fn new(actor: ActorId, counter: u64) -> Option<Self>;
    pub const fn actor(self) -> ActorId;
    pub const fn counter(self) -> u64;
}
```

Почему 128 бит, а не `u64` из `design/41 §7.3`:

- Коллаборация без сервера требует, чтобы каждый экземпляр документа выдавал
  id, которые не столкнутся. 16-битный префикс актора сталкивается по
  birthday bound уже на сотнях случайных акторов; 64-битный — нет.
- `(actor, counter)` — стандарт Automerge/Loro/diamond-types; 16 байт на
  объект — приемлемая цена за отсутствие миграции документа в будущем.
- `generation` больше не живёт в id: счётчик актора монотонен и сохраняется
  в документе, повторное использование id запрещено. Поколение документа —
  `DocumentHeader::generation`.

Это осознанное уточнение `design/41 §7.3` до заморозки C1: «generation
документа в старших битах» защищала от коллизий между поколениями одного
документа, но не между устройствами. Менять это после первого документа —
миграция всех документов и ABI.

Сортировка по `(actor, counter)` детерминирована и не зависит от порядка
вставки — это упрощает golden и порядок операций.

`ROOT` — родитель объектов верхнего уровня. `NONE` — «нет ссылки». Оба
зарезервированы: `ActorId(0)` не выдаётся, счётчики начинаются с 2.
Актор выдаётся хостом на `(установка, документ)` и хранится в sidecar
`replica.json` вместе с `next_seq`/`next_op`; потеря sidecar даёт нового
актора, старые id остаются валидными.

Кодирование в CBOR — `bstr` фиксированной длины 16:
`actor.to_be_bytes() || counter.to_be_bytes()`.

Инварианты счётчиков:

- `ActorRecord.next_counter` — следующий свободный счётчик этого актора,
  стартует с 2; после выдачи id увеличивается ровно на 1; сохраняется в
  документе.
- Новый объект в локальном наборе имеет `id.actor == cs.tx.actor`; чужой
  актор в `Add` — `Denied` (удалённый набор сохраняет автора как есть).
- `id.counter < next_counter` актора и `counter >= 2`.
- Повторное использование id запрещено: `Add` существующего id — `Conflict`,
  если id не в надгробии; `Add` поверх надгробия — восстановление (undo).

### 2.2 Остальные идентификаторы

| Тип | Форма | Где используется |
|---|---|---|
| `DocumentId` | `[u8; 16]`, UUIDv7-совместимый | заголовок документа, имена файлов |
| `ActorId` | `u64`, случайный, выдаёт хост | `ObjId`, `ChangeSet`, история |
| `PluginId` | `String`, reverse-DNS, ≤ 96 | манифест, `PluginRef` |
| `StrokeId` | `ObjId` | штрих — объект, отдельного id нет |
| `ResourceId` | `[u8; 32]` (BLAKE3 содержимого) | вложенные PDF/3D/изображения |
| `TxId` | `{ actor: ActorId, seq: u64 }` | один `ChangeSet` |
| `OpId` | `{ actor: ActorId, counter: u64 }` | одна операция; counter = `start_op + i` |
| `OrderKey` | ASCII base-62, 1..64 байта | z-order сиблингов |

### 2.3 Составные ссылки

```rust
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginId(String);                 // [a-z0-9.-], ≤ 96, reverse-DNS

pub struct PrefixVersion {                   // semver-подмножество v0: без prerelease/build
    pub major: u16, pub minor: u16, pub patch: u16,
}

pub struct PluginRef {
    pub id: PluginId,
    pub version: PrefixVersion,
}

pub struct InterfaceName(String);            // "namespace:name", оба сегмента [a-z0-9.-]

pub struct InterfaceRef {                    // "fastform:brush@1"
    pub name: InterfaceName,
    pub version: u16,
}

pub struct PluginIdRef<'a>(pub &'a str);     // для трейтов: без аллокации

pub struct MediaType(String);                // "type/subtype", ≤ 64, lowercase

pub enum Sampling { Nearest = 0, Linear = 1, Mipmap = 2 }

pub struct StrokeStyle {
    pub size: f32, pub color: Color, pub opacity: f32,
    pub extra: Vec<u8>,                      // CBOR параметров кисти, ≤ 4 КиБ
}

#[repr(transparent)]
pub struct OrderKey(Vec<u8>);                 // ASCII base-62, 1..64 байта

pub enum OrderKeyError { InvalidOrder, Exhausted }  // Exhausted → LimitExceeded

impl OrderKey {
    pub fn between(prev: Option<&OrderKey>, next: Option<&OrderKey>)
        -> Result<OrderKey, OrderKeyError>;
    pub fn append_after(prev: Option<&OrderKey>) -> Result<OrderKey, OrderKeyError>;
    pub fn parse(bytes: &[u8]) -> Option<OrderKey>;
    pub const MAX_LEN: usize = 64;
    pub fn as_bytes(&self) -> &[u8];
}
```

Все строковые типы валидируются при разборе и не содержат управляющих
символов. `PluginId` сравнивается побайтово, без Unicode-нормализации.
`PrefixVersion` не парсит диапазоны: плагин объявляет точную версию, хост
сверяет совместимость по `api_level`.

`DocumentId` — UUIDv7: время в старших битах, случайность в младших. Он не
входит в golden-геометрию и не влияет на детерминизм D1–D3; тесты
подставляют фиксированный id.

## 3. Геометрия и цвета

```rust
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Vec2 { pub x: f32, pub y: f32 }          // 8, align 4

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }  // 16

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Mat2x3 { pub m: [f32; 6] }               // 24; [a b tx; c d ty]

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u32);                           // RGBA8, little-endian байты R,G,B,A

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Sample {
    pub x: f32, pub y: f32,
    pub pressure: f32, pub tilt_x: f32, pub tilt_y: f32,
    pub _reserved: f32,      // ОБЯЗАН быть 0.0
    pub t_micros: u64,
}                                                      // 32, align 8

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Vertex {
    pub pos: [f32; 2], pub width: f32,
    pub uv: [f32; 2], pub color: u32,   // RGBA8; A = opacity
}                                                      // 24, align 4
```

Инварианты, проверяемые тестами:

- `size_of::<Sample>() == 32`, `align_of::<Sample>() == 8`;
  `Sample::_reserved` читается как `0.0`, запись ненулевого — `BadParams`.
- `size_of::<Vertex>() == 24` (8 + 4 + 8 + 4); отдельного `alpha` нет —
  прозрачность живёт в байте A `Color`. `Color` — ровно 4 байта;
  `Mat2x3` — 24.
- NaN в `Sample`/`Vertex` канонизируется на границе (`design/42 §2.5 п.6`):
  один бит-паттерн, сравнение golden по маске.
- `Rect::w`/`Rect::h` неотрицательны; пустой прямоугольник — `w == 0 || h == 0`.

`fastform-math` даёт `sqrt/sin/cos/pow` с фиксированным поведением; прямой
`f32::sin` в `api`/`math`/`core` запрещён clippy (`design/41 §7.3`).

## 4. Модель документа

### 4.1 Заголовок

```rust
pub struct DocumentHeader {
    pub format_version: u16,        // 1 в M1; меняется только миграцией
    pub data_schema: u16,           // схема данных плагинов; независима от format_version
    pub document_id: DocumentId,
    pub generation: u64,            // +1 на каждый успешно применённый ChangeSet
    pub lamport: u64,               // max(lamport) всех применённых наборов
    pub frontier: Vec<ChangeRef>,   // листья причинной истории; в линейном режиме — один
    pub actors: Vec<ActorRecord>,   // ровно один на актора; monoactor — один
    pub produced_by: Vec<PluginRef>, // кто создал документ; для диагностики
    pub requires: Vec<InterfaceRef>, // минимальные интерфейсы для полного чтения
    pub unknown: Unknown,           // неизвестные поля, raw CBOR values
}

/// Пары «ключ → закодированное значение CBOR», переэмитируемые как есть.
pub type Unknown = Vec<(String, Vec<u8>)>;
```

`ActorRecord { id: ActorId, name: Option<String>, color: Option<Color>, next_counter: u64 }`.
`next_counter` — следующий свободный счётчик актора; начинается с 2, потому
что 0 и 1 зарезервированы за `ROOT` и `NONE`. Он сохраняется в документе и
монотонен: после загрузки id не переиспользуются, даже если объект удалён.

`DocumentId` создаёт хост и передаёт в `Document::new`: ядро не читает
часы и не генерирует случайность (`design/41 §7.3`). Это же правило
действует для `ActorId` при создании документа.
Имя и цвет — метаданные для будущего UI коллаборации, не участвуют в
детерминизме.

`generation` — локальная монотонная версия документа. В коллаборации
рядом появится вектор версий/frontier, но `generation` остаётся локальной
ревизией: одиночный режим не платит за вектор. Для локальных наборов
`base.rev == generation`.

`lamport` и `frontier` — персистентные причинные часы. Правила записи:

- новый локальный набор: `base.deps = frontier`,
  `cs.lamport = 1 + max(deps.lamport)`, где `max` пустого `deps` — 0, поэтому
  первый набор имеет `lamport = 1`;
- `apply` проверяет `cs.lamport == 1 + max(cs.base.deps.lamport)`, обновляет
  `lamport = max(lamport, cs.lamport)` и заменяет `frontier` на
  `[{ tx: cs.tx, lamport: cs.lamport }]` в линейном режиме; при слиянии
  нескольких листьев frontier растёт;
- после загрузки документа следующий набор берёт часы и frontier из
  заголовка, а не из памяти процесса. Без этих полей `lamport` всегда
  начинался бы с 1, а `RecordAt` не мог бы отличить старую запись от новой.

### 4.2 Объект

```rust
pub struct ObjectRecord {
    pub id: ObjId,
    pub parent: ObjId,           // ROOT для верхнего уровня
    pub pos: OrderKey,           // z-order среди сиблингов
    pub at: ObjStamp,            // lamport + actor последнего изменения
    pub transform: Mat2x3,
    pub bounds: Rect,            // в координатах родителя
    pub payload: Payload,
    pub ext: BTreeMap<PluginId, Vec<u8>>, // данные плагинов, ns = PluginId
    pub unknown: Unknown,        // неизвестные поля object-уровня
}

pub struct ObjStamp { pub lamport: u64, pub actor: ActorId }

pub struct Tombstone { pub id: ObjId, pub at: ObjStamp }

pub enum Payload {
    Stroke(StrokePayload),
    Image(ImagePayload),
    Group(GroupPayload),         // маркер: дети задаются деревом
    Embedded(EmbeddedPayload),   // PDF, 3D, будущие вложенные документы
    Plugin(PluginPayload),       // тип и данные плагина; ядро их не читает
    Unavailable(UnavailablePayload), // I19: тип неизвестен или провайдер недоступен
}
```

Общие поля вынесены наружу: hit-test, выделение, z-order и undo работают с
`ObjectRecord`, не зная типа. Это то, что делает `Unavailable` возможным:
объект с неизвестным payload всё равно имеет id, родителя, границы и место
в дереве.

```rust
pub struct StrokePayload {
    pub brush: PluginRef,        // id + version
    pub seed: u64,
    pub samples: Vec<Sample>,    // исходные сэмплы, не геометрия
    pub style: StrokeStyle,      // size, color, opacity, extra (CBOR params)
    pub unknown: Unknown,
}

pub struct ImagePayload {
    pub resource: ResourceId,    // BLAKE3 содержимого
    pub natural: [u32; 2],       // ширина, высота в пикселях
    pub sampling: Sampling,      // nearest | linear | mipmap
    pub unknown: Unknown,
}

pub struct GroupPayload { pub unknown: Unknown }  // детей задаёт дерево

pub struct EmbeddedPayload {
    pub media_type: MediaType,       // application/pdf, model/gltf-binary, ...
    pub provider: Option<PluginRef>, // кто умеет показывать; None = неизвестен
    pub resource: ResourceId,        // иммутабельные байты
    pub natural: [u32; 2],           // логический размер для начального placement
    pub poster: Option<ResourceId>,  // сохранённое превью для «провайдера нет»
    pub settings: Vec<u8>,           // ≤ 4 КиБ, synced, opaque; схема у плагина
    pub unknown: Unknown,
}

pub struct PluginTypeId {
    pub plugin: PluginId,
    pub name: String,            // [a-z0-9._-], 1..=64
}

pub struct PluginPayload {
    pub type_id: PluginTypeId,
    pub schema: u16,             // >= 1
    pub provider: Option<PluginRef>, // кто рендерит/редактирует; None = неизвестен
    pub data: Vec<u8>,           // непрозрачный canonical CBOR; <= 1 МиБ
    pub unknown: Unknown,
}

pub struct UnavailablePayload {
    pub original_type: String,   // type id, который мы не знаем
    pub original_bytes: Vec<u8>, // payload целиком, чтобы не потерять
    pub reason: UnavailableReason, // unknown-type | provider-missing | schema-mismatch
    pub unknown: Unknown,
}

pub enum UnavailableReason { UnknownType, ProviderMissing, SchemaMismatch }

pub enum ResourceError { Missing, OutOfRange, Io }

pub struct ResourceMeta {
    pub id: ResourceId, pub media_type: MediaType, pub size: u64,
    pub unknown: Unknown,
}
```

Правила:

- Штрих хранит **сэмплы**, а не вершины. Вершины — производная геометрия;
  их пересчитывает кисть при `restyle`. Иначе документ зависит от версии
  кисти, а не от данных пользователя.
- `EmbeddedPayload` не даёт ядру интерпретировать PDF/3D. Ядро знает
  `media_type`, ресурс, `poster` и synced `settings`; рендер и поведение —
  у плагина. 3D-вьюер полностью вне системы FastForm.
- **View state — не документ.** Страница, scroll, zoom, камера — локальные
  для пользователя и устройства. Они хранятся в sidecar
  `$APP_DATA/view_state/<doc_id>/<obj_id>.cbor` (≤ 4 КиБ, ключ —
  `content_hash`), не входят в undo, не синхронизируются и сбрасываются
  при смене ресурса. Поэтому `EmbeddedPayload` не содержит `view`; иначе
  каждый скролл PDF стал бы изменением документа и попадал в историю.
  `settings` — наоборот, часть документа: это договорённость о показе,
  которую видят все (например, «показывать разворот»), а не текущий скролл.
- **Poster.** `poster` — сохранённое превью (PNG/WebP ≤ 1 МиБ) в blob
  table, а не кэш: без него участник без плагина увидит пустоту. Он
  пересчитывается плагином при изменении содержимого и сохраняется.
  `provider = None` — содержимое импортировано без установленного вьюера;
  показывается `poster` или placeholder, объект остаётся `Embedded`, а не
  теряется.
- **Граница v0 для вложенных вьюеров.** Контракт v0 не даёт плагину
  собственной GPU-поверхности или DOM-узла (I18, `design/44 §3`). Поэтому:
  документ v0 хранит байты, `poster` и `settings`; интерактивный просмотр
  (перелистывание PDF, камера 3D) требует surface/portal API и относится к
  M6, к первому viewer-плагину. До этого плагин показывает `poster`;
  `poster` — сохраняемое поле, а не кэш, поэтому участник без плагина видит
  изображение, а не пустоту. Это осознанное ограничение, а не забытое поле:
  иначе плагин получил бы произвольный GPU-доступ и граница «UI принадлежит
  ядру» исчезла бы.

  Отдельный вопрос — backend рендера PDF/3D (PDFKit/PDFium, Metal/WebGPU).
  Он живёт в платформенном крейте вида `fastform-viewer-native`, а не в
  `fastform-api`; в M1 такого крейта нет. Закрытое приложение может
  использовать PDFKit или PDFium; MuPDF (AGPL) и Poppler (GPL) требуют
  GPL-совместимого продукта и в v0 не рассматриваются.
- `UnavailablePayload` обязателен (I19). Потеря объекта при открытии
  документа без плагина недопустима; объект остаётся в дереве и экспорте.
- `original_bytes` — канонический CBOR payload. Границы: ≤ 1 МиБ на объект;
  больше — `LimitExceeded` при сохранении, а не тихая потеря.
- **`PluginPayload` — расширение до подписи.** Плагин может объявить свой
  тип объекта, не добавляя варианта в ядро. Ядро знает только `type_id`,
  общие `bounds`/`transform`, `provider` и непрозрачный `data`; `data` оно
  не интерпретирует. `schema >= 1` и `type_id.name` из `[a-z0-9._-]`,
  1..=64 байт; `data` входит в общий бюджет payload ≤ 1 МиБ — валидаторы
  резервируют 1 КиБ на фрейминг карты и учитывают `unknown`, поэтому
  максимум `data` — 1 МиБ − 1 КиБ при пустом `unknown`. `provider = None`
  или отсутствующий плагин
  оставляет объект `Plugin` с placeholder-состоянием, а не теряет его.
- **Операции не меняются.** Плагинный объект создаётся и правится теми же
  `Add`/`Remove`/`Modify`/`Move`/`Ext`; новых видов `Op` нет. Слияние
  коллаборации — на уровне объекта: `data` непрозрачен, поэтому
  плагин-специфичное слияние идёт через `ext` или собственную схему плагина.
- Старый хост, не знающий `"kind": "plugin"`, сохраняет payload целиком как
  `Unavailable` с `original_bytes` (штатный путь неизвестного `kind`).

`MediaType` — обёртка над строкой с валидацией `type/subtype`; известные
значения не перечисляются enum'ом, иначе новый формат требует новой версии
ядра. `settings` — непрозрачные байты ≤ 4 КиБ; их схему определяет
провайдер, ядро не читает и не интерпретирует.

### 4.3 Дерево и z-order

- Один родитель, без циклов; `ROOT` — единственный корень.
- Порядок сиблингов — `pos: OrderKey`, лексикографическая строка ASCII
  base-62. При равных `pos` tie-break — `(actor, counter)`. Это дробная
  вставка без перенумерации: новый объект получает ключ между соседями, и
  два актора не переписывают индексы друг друга.
- `DocView::children` возвращает сиблингов, отсортированных по
  `(pos, actor, counter)`; порядок детерминирован и не зависит от порядка
  вставки. Отдельного `children` в payload нет: список детей — производная
  от `parent` + `pos`, иначе появился бы второй источник истины.
- **Генерация `OrderKey`** — часть контракта, а не деталь ядра. Алфавит
  base-62 в ASCII-порядке:
  `0..9 A..Z a..z`. `between(None, b)`, `between(a, None)` и
  `between(a, b)` возвращают ключ строго между соседями; `append_after(a)`
  увеличивает последний не-`z` символ и отбрасывает хвост (`a` пустой или
  все `z` → `a + "V"`). Инварианты: `a < between(a,b) < b`, только
  алфавит, длина ≤ 64; нет места — `LimitExceeded`, а не равный ключ.
  Точный алгоритм — `design/46 §1.2`.
- **Надгробия.** `Op::Remove` не стирает id: документ хранит
  `tombstones: [* { id, at }]`, а объект из `DocView` исчезает; `children`
  надгробия пуст. Это нужно для будущего слияния (удаление должно пережить
  merge) и для undo: восстановление возвращает тот же `id` и **исходный**
  `at` записи (before-value из истории), а надгробие с его `at` удаления
  отбрасывается. `Add` поверх надгробия разрешён только для `Undo`/`Redo`
  и только с исходным `ObjectRecord`; обычный `Add` того же id —
  `Conflict`. GC надгробий — по causal stability, позже.
- **Удаление контейнера.** `Remove` объекта с живыми детьми — `Conflict`.
  Каскад или перенос детей — явные `Remove`/`Move` операции в том же
  наборе, в порядке «дети → родитель». Инвариант: у каждого живого объекта
  родитель существует и жив (или `ROOT`).
- **`at` — последнее изменение, а не создание.** `at` обновляется на каждом
  `Modify`/`Move`/`Ext` (и ставится при `Add`) в `(cs.lamport, cs.tx.actor)`.
  Надгробие несёт `at` удаления. Так `Precondition::RecordAt { lamport,
  actor }` может проверить «запись не менялась с этой метки», а LWW —
  отличить stale-запись. Поле не участвует в z-order (там `pos`).
- Глубина дерева ≤ 64; больше — `LimitExceeded`.

### 4.4 `DocView`

```rust
pub trait DocView {
    fn header(&self) -> &DocumentHeader;
    fn root(&self) -> ObjId;
    fn object(&self, id: ObjId) -> Option<&ObjectRecord>;
    fn children(&self, parent: ObjId) -> &[ObjId];
    fn parent(&self, id: ObjId) -> Option<ObjId>;
    fn generation(&self) -> u64;
    fn resources(&self) -> &dyn ResourceView;
}

pub trait ResourceView {
    fn len(&self, id: ResourceId) -> Option<u64>;
    fn read(&self, id: ResourceId, offset: u64, dst: &mut [u8]) -> Result<usize, ResourceError>;
}
```

Только чтение. Никаких `&mut`, итераторов, аллокаций в горячем пути:
`children` возвращает срез, `object` — ссылку. Ресурсы читаются чанками:
PDF на 1 ГБ нельзя поднять в память (`design/41 §6.5`).

`DocView` реализуется `core`, но живёт в `api`; `render` и плагины видят
только трейт. Это единственная точка, через которую плагин читает документ,
и единственная, где проверяется `document.read`.

## 5. `ChangeSet` **[Н]**

```rust
pub struct ChangeSet {
    pub schema: u16,            // 1; версия конверта
    pub doc: DocumentId,        // запрет replay в другой документ
    pub tx: TxId,               // actor + seq
    pub lamport: u64,           // 1 + max(deps.lamport); у первого = 1
    pub base: Base,             // локальная ревизия + причинные родители
    pub start_op: u64,          // counter первой операции в этом наборе
    pub origin: Origin,         // кто и зачем
    pub gesture: Option<TxId>,  // первый набор жеста; None = отдельный шаг
    pub pre: Vec<Precondition>, // M1: пусто; проверяется до применения
    pub ops: Vec<Op>,           // 0..=4096; пустой набор — no-op
    pub unknown: Unknown,       // неизвестные поля конверта, не применяются
}

pub struct TxId { pub actor: ActorId, pub seq: u64 }
pub struct ChangeRef { pub tx: TxId, pub lamport: u64 }
pub struct Base { pub rev: u64, pub deps: Vec<ChangeRef> }

pub enum Origin {
    User,
    Plugin(PluginId),
    Remote(ActorId),
    Replay,
    Derived,
    Undo { of: TxId },
    Redo { of: TxId },
}

pub enum Precondition {
    DocRev { rev: u64 },
    Exists { id: ObjId },
    Absent { id: ObjId },
    RecordAt { id: ObjId, lamport: u64, actor: ActorId },
    Parent { id: ObjId, parent: ObjId },
}

pub enum Op {
    Add    { object: ObjectRecord },   // parent/pos уже внутри object
    Remove { id: ObjId },
    Modify { id: ObjId, patch: Patch },
    Move   { id: ObjId, parent: ObjId, pos: OrderKey },
    /// Данные плагина в его namespace. `before` заполняет хост, плагин
    /// присылает только `after`; чужая namespace — `Denied`.
    Ext    { id: ObjId, ns: PluginId, before: Option<Vec<u8>>, after: Option<Vec<u8>> },
}

pub struct Patch {
    pub fields: Vec<FieldPatch>,   // ≤ 16; только объявленные поля
}

pub enum FieldPatch {
    Transform(Mat2x3),
    Bounds(Rect),
    Pos(OrderKey),                 // переупорядочить внутри текущего родителя
    StrokeStyle(StrokeStyle),
    Payload(PayloadPatch),         // точечно, не «замени объект»
}

pub enum PayloadPatch {
    StrokeSamples { samples: Vec<Sample>, mode: SampleMode }, // Append | Replace
    ImageSampling(Sampling),
    EmbeddedSettings(Vec<u8>),     // ≤ 4 КиБ; view state сюда не входит
}

pub enum SampleMode { Append, Replace }
```

Правила:

- **Атомарность.** Набор применяется целиком или никак. Полуприменённый
  набор — повреждённый документ.
- **Версия конверта.** `schema` — версия `ChangeSet` (1 в M1). Неизвестная
  версия — `Unsupported`, без частичного применения; новое поле без роста
  `schema` не добавляется.
- **Согласованность `Add`.** `object.parent` и `object.pos` — истина;
  отдельного `parent`/`pos` в `Add` нет, чтобы они не могли разойтись.
  `object.id` не может быть `ROOT`/`NONE` и не может уже существовать.
  Актор id зависит от origin: локальные `User`/`Plugin` — только
  `id.actor == tx.actor`; `Remote` — `id.actor == remote actor`;
  `Undo`/`Redo` восстанавливают исходный `id.actor`, иначе undo удаления
  чужого объекта был бы невозможен.
- **Перемещение.** `Op::Move` меняет родителя и позицию одной операцией;
  `FieldPatch::Pos` — только переупорядочивание в текущем родителе.
  Отдельного «смени родителя, позиция потом» нет: это дало бы
  недетерминированный порядок.
- **`base.rev`.** Для локальных наборов (`User`/`Plugin`/`Replay`) хост
  отвергает устаревшую ревизию (`Conflict`). Для `Remote` авторитетны
  `deps`, а `rev` — подсказка: у двух реплик ревизии не сравнимы.
- **`lamport`** монотонен: `1 + max(base.deps.lamport)`, у первого набора 1.
  Он упорядочивает независимые наборы без общих часов.
- **`start_op`** задаёт идентичность операций: `OpId = (tx.actor,
  start_op + i)`. Пропуск или повтор `seq`/`start_op` у актора —
  `Protocol`.
- **`origin`** нужен уже сейчас: undo/redo — это новые наборы с `Origin::
  Undo { of }`, а не откат истории; политика истории и аудит читают это поле.
- **`gesture`** группирует наборы одного жеста (штрих из нескольких батчей)
  в одну единицу undo без опоры на время.
- **`pre`** проверяются до применения, при невыполнении — `Conflict` и
  инверсия не строится. M1 не создаёт предусловий, но применяет их.
- **Пустой набор.** `ops = []` — валидный no-op: применяется без изменения
  состояния, `generation` не растёт, инверсия пустая. Это нужно C-smoke и
  проверке идемпотентности.
- **Идемпотентность.** Повторный `apply` набора с уже применённым
  `(actor, seq)` возвращает `AlreadyApplied` и не меняет документ;
  property-тест «применить дважды = один раз».
- **Лимиты.** ≤ 4096 операций, ≤ 16 патчей на объект, ≤ 1 МиБ CBOR на
  набор. Превышение — `LimitExceeded`, не частичное применение.
- **Неизвестное поле в CBOR** конверта `ChangeSet` сохраняется в `unknown`
  и не влияет на применение (forward compatibility); неизвестный вариант
  `Op`/`FieldPatch`/`Precondition`/`PayloadPatch` — отказ. `Patch` —
  закрытая карта: только перечисленные ключи, любой другой — `Malformed`.
  В памяти `Patch.fields: Vec<FieldPatch>` сериализуется в карту; повтор
  одного варианта в `Vec` — `Malformed`, порядок `Vec` не семантичен.
- **Инверсия у ядра** (I2). Плагин не присылает undo-поля; ядро снимает
  before-значения при применении и строит обратный набор. Undo —
  новый `ChangeSet` с `Origin::Undo { of }`, а не откат `rev`.

Чего в `ChangeSet` нет:

- `timestamp` — часы недоступны, порядок задают `(lamport, tx)`;
- `undo_of` на верхнем уровне — это `origin`;
- `id` набора — `(actor, seq)` уже уникален;
- `version_vector` — появится как необязательное поле `base.deps` с
  несколькими листьями; сейчас `deps` пуст или содержит одного родителя.

## 6. Кисть и геометрия

```rust
pub struct BrushParams<'a> {
    pub common: CommonBrushParams,  // size, color, opacity
    pub extra: &'a [u8],            // CBOR по схеме кисти; ядро не читает
}

#[repr(C)]
pub struct CommonBrushParams {
    pub size: f32, pub opacity: f32, pub color: u32, pub _reserved: u32,
}                                   // 16

pub struct BrushInfo<'a> {
    pub name: &'a str,
    pub icon: &'a [u8],             // PNG 128×128
    pub params_schema: &'a str,     // JSON Schema
}

pub struct BrushResult {
    pub bounds: Rect,
    pub sample_count: u32,
    pub vertex_count: u32,
}

pub trait BrushEngine: Send + Sync + 'static {
    fn id(&self) -> PluginIdRef;
    fn info(&self) -> BrushInfo<'_>;
    fn cost_hint(&self) -> CostHint;
    fn create(&self, params: &BrushParams<'_>, seed: u64) -> Result<Box<dyn BrushStroke>, BrushError>;
}

pub trait BrushStroke: Send {
    fn push(&mut self, samples: &[Sample], out: &mut GeometryBuf<'_>) -> Result<FrameStats, BrushError>;
    fn restyle(&mut self, out: &mut GeometryBuf<'_>) -> Result<(), BrushError>;
    fn finish(self: Box<Self>) -> Result<BrushResult, BrushError>;
    fn abort(&mut self);
}

pub struct GeometryBuf<'a> { /* хост-владеемый; поле приватное */ }

impl<'a> GeometryBuf<'a> {
    pub fn push_vertex(&mut self, v: Vertex) -> Result<(), BufferFull>;
    pub fn push_index(&mut self, i: u32) -> Result<(), BufferFull>;
    pub fn vertices_mut(&mut self) -> &mut [Vertex];
    pub fn capacity(&self) -> usize;
    pub fn used(&self) -> usize;
}

pub struct FrameStats { pub vertices_appended: u32, pub cpu_micros: u32 }

pub struct CostHint {
    pub ns_per_sample: u32,
    pub max_samples_per_call: u32,
    pub restyle_is_cheap: bool,
    pub allocates_in_push: bool,
}

pub enum BrushError {
    Unsupported,
    BufferFull(u32),
    LimitExceeded { limit: &'static str },
    BadParams(&'static str),
    Internal(u32),
}
```

- `push` вызывается батчем, никогда на точку (I1). `out` уже содержит
  предыдущую геометрию штриха; плагин дописывает.
- `finish` не возвращает геометрию: последняя порция пишется в `out`
  последнего `push`. Хост обязан вызвать `push(&[])` (flush) перед
  `finish`; иначе `Internal`. `BrushResult` — метаданные для истории и
  hit-test.
- `GeometryBuf` — хост-владеемый, только запись; `BufferFull` вместо паники.
- `FrameStats.cpu_micros` заполняет **хост** после возврата `push`; плагин
  обязан вернуть 0 и не читает часы (I3). Иначе время штриха становится
  данными плагина и ломает замер.
- `extra` не парсится ядром; схема — у кисти. Это позволяет добавлять
  параметры без версии ядра, но на CBOR-границе T2/T3 `extra` уже
  типизирован WIT-схемой.

## 7. Коллаборация: что закладываем сейчас, что позже

M1 не реализует сеть, OT/CRDT и слияние. Он обязан не сделать их
невозможными. Закладывается:

1. **Идентичность актора в каждом объекте.** `ObjId` содержит `ActorId`;
   объект, созданный на другом устройстве, не конфликтует с локальным.
2. **Идентичность и порядок набора.** `ChangeSet { actor, seq }` даёт
   будущему протоколу стабильную ссылку и монотонный порядок.
3. **Патчи по полям, не замена объекта.** Два актора, меняющие разные
   поля одного объекта, не затирают друг друга **на уровне полей**. Но
   `at` — запись-уровневая: если оба меняют один объект, LWW выбирает
   запись целиком, и правка одного поля может проиграть. Per-field stamp —
   возможное расширение; M1 этого не обещает. Для структурных изменений
   (`Remove`/`Move`) это осознанно: они конфликтуют, а не сливаются.
4. **Сохранение неизвестного.** `UnavailablePayload` и игнорирование
   неизвестных CBOR-полей позволяют старой версии открыть документ новой
   версии без потери данных.
5. **История как наборы, не как «до/после».** Инверсия считается ядром
   против состояния; undo одного актора не отменяет чужие изменения.

Граница плагина — не `ChangeSet`, а **`ChangeProposal`**: временные id,
`Place::Index/After/Before` вместо `pos`, без `tx`/`lamport`/`origin`.
Хост разрешает предложение в канонический `ChangeSet`, сам выдаёт id,
`pos`, `tx`, `lamport` и предусловия. Это не добавляет тип в M1 (плагинов
ещё нет), но фиксирует правило: плагин не может выбрать актора, порядок
или время. Реализация предложения — M6, вместе с WASM-рантаймом.

Откладывается до отдельного ADR (`design/43`, коллаборация):

- протокол транспорта (WebSocket/WebRTC/локальная сеть);
- выбор CRDT/OT и вектор версий;
- разрешение конфликтов z-order и текста;
- присутствие, курсоры, права участников;
- слияние офлайн-веток.

Форма `ChangeSet` выбрана так, чтобы добавить `version_vector` и `deps` как
необязательные поля без миграции документа. Если ADR выберет CRDT с другим
представлением операций, `ChangeSet` останется границей плагина, а
внутренний журнал ядра будет переведён отдельно.

## 8. Формат документа (C5) **[Н]**

Документ — один файл `.fastform`, а не каталог: iOS-документ перемещают и
открывают как файл, а каталог ломает Files/Share и частичную запись.

Формат разделён на два независимых слоя:

- **логический документ** — один canonical-CBOR элемент;
- **контейнер FFRM v1** — чанки с ресурсами, версия читается до CBOR.

Решение 1. **Canonical CBOR (RFC 8949 §4.2.1).** Обязательно:

- карты сортируются побайтово-лексикографически по закодированному ключу
  (§4.2.1), не по длине;
- indefinite-length запрещён; аргументы — кратчайшая форма;
- float — кратчайшая форма, сохраняющая значение (f16 → f32 → f64); целые
  значения в полях-float кодируются как float (§4.2.2, правило 2);
- в документе `NaN` и `Inf` **запрещены**; `-0.0` нормализуется в `+0.0`;
  denormals сохраняются. `NaN` канонизируется только на границе WASM
  (`design/42 §2.5 п.6`), до записи в документ.

Решение 2. **Текстовые ключи карт.** `"header"`, `"objects"`, `"id"` —
читаемость и диагностика важнее нескольких байт; canonical-сортировка от
типа ключа не зависит.

Решение 3. **Ресурсы адресуются хешем.** `ResourceId = BLAKE3(несжатых
байт)`; одинаковые PDF хранятся один раз; смена кодека контейнера не меняет
`ResourceId` и логический документ.

Решение 4. **Неизвестные поля сохраняются.** На каждом открытом уровне
(документ, header, object, payload, resource) есть карта `unknown`; читатель
переносит туда незнакомые поля и пишет обратно. В памяти — `Unknown =
Vec<(String, Vec<u8>)>`; писатель сортирует по закодированному ключу,
отвергает дубликаты, а value-байты вставляет как есть (не как bstr).
Закрытые enum (`op`, `patch`) `unknown` не получают: неизвестный вариант —
`Malformed`.

Решение 5. **Три независимые оси версий.**

| Ось | Поле | Что меняет |
|---|---|---|
| контейнер | `container_version` (u16 LE, первые 6 байт файла) | формат чанков |
| документ | `format_version` (в header) | логический CBOR |
| плагин | `data_schema` (в header), `api_level` (манифест) | payload плагинов, ABI |

`container_version` читается до разбора CBOR; неизвестная — `FormatTooNew`,
без частичного чтения.

### 8.1 Логический документ

```cddl
document = {
  "header": header,
  "objects": [* object],          ; отсортированы по (actor, counter)
  "tombstones": [* tombstone],    ; отсортированы по id
  "resources": [* resource],      ; отсортированы по id (bstr)
  ? "unknown": { * tstr => any }
}

tombstone = { "id": bstr .size 16, "at": stamp }
stamp = { "lamport": uint, "actor": uint }

header = {
  "format_version": uint,         ; 1 в M1
  "data_schema": uint,
  "document_id": bstr .size 16,   ; UUIDv7
  "generation": uint,             ; 0 в новом документе
  "lamport": uint,                ; max(lamport) применённых наборов; 0 в новом
  "frontier": [* change_ref],     ; листья истории; 0 или 1 в линейном режиме
  "actors": [* actor],            ; ровно один на актора; monoactor — один
  "produced_by": [* plugin-ref],  ; отсортированы, уникальны
  "requires": [* interface-ref],  ; отсортированы, уникальны
  ? "unknown": { * tstr => any }
}

actor = { "id": uint, ? "name": tstr, ? "color": uint, "next_counter": uint }
plugin-ref = tstr                 ; "com.example.brush@1.2.3"
interface-ref = tstr              ; "fastform:brush@1", отдельная грамматика

object = {
  "id": bstr .size 16,            ; actor.to_be || counter.to_be
  "parent": bstr .size 16,        ; ObjId::ROOT для верхнего уровня
  "pos": tstr,                    ; OrderKey, ASCII base-62, 1..64
  "at": stamp,                    ; lamport + actor последнего изменения
  "transform": bstr .size 24,     ; 6 * f32 LE: [a,b,tx,c,d,ty]
  "bounds": bstr .size 16,        ; 4 * f32 LE: [x,y,w,h], w,h >= 0
  "payload": payload,
  ? "ext": { * tstr => bstr },    ; ns = plugin id; ≤ 4 KiB на ns
  ? "unknown": { * tstr => any }
}

payload = stroke / image / group / embedded / plugin / unavailable
; дискриминатор payload — "kind"; у enum-значений внутри (origin,
; precondition, payload-patch) — "k". Это правило, а не вкусовщина:
; payload читается по "kind" до выбора варианта.

stroke = { "kind": "stroke", "brush": plugin-ref, "seed": uint,
           "samples": bstr,       ; len % 32 == 0; см. 8.2
           "style": stroke-style, ? "unknown": unknown-map }
stroke-style = { "size": float32, "color": uint, "opacity": float32,
                 "extra": bstr }
image = { "kind": "image", "resource": bstr .size 32, "natural": [2*2 uint],
          "sampling": "nearest" / "linear" / "mipmap",
          ? "unknown": unknown-map }
group = { "kind": "group", ? "unknown": unknown-map }  ; дети = parent + pos
embedded = { "kind": "embedded", "media_type": tstr, ? "provider": plugin-ref,
             "resource": bstr .size 32, "natural": [2*2 uint],
             ? "poster": bstr .size 32, "settings": bstr,
             ? "unknown": unknown-map }  ; settings <= 4 KiB
plugin = { "kind": "plugin", "type_id": plugin-type-id, "schema": uint,
           ? "provider": plugin-ref, "data": bstr,
           ? "unknown": unknown-map }  ; schema >= 1, data <= 1 MiB
plugin-type-id = { "plugin": tstr, "name": tstr }  ; name: [a-z0-9._-], 1..=64
unknown-map = { * tstr => any }
unavailable = { "kind": "unavailable", "original_type": tstr,
                "original_bytes": bstr,
                "reason": "unknown-type" / "provider-missing" / "schema-mismatch",
                ? "unknown": unknown-map }

resource = { "id": bstr .size 32, "media_type": tstr, "size": uint,
             ? "unknown": unknown-map }

changeset = {
  "schema": 1,
  "doc": bstr .size 16,
  "tx": bstr .size 16,            ; actor.to_be || seq.to_be
  "lamport": uint,
  "base": { "rev": uint, "deps": [* change_ref] },
  "start_op": uint,
  "origin": origin,
  ? "gesture": bstr .size 16,
  "pre": [* precondition],
  "ops": [* op],                   ; 0..4096; пустой = no-op
  ? "unknown": unknown-map,
}
change_ref = [bstr .size 16, uint] ; [tx, lamport]
origin = { "k": "user" } / { "k": "plugin", "id": tstr } /
         { "k": "remote", "actor": uint } / { "k": "replay" } /
         { "k": "derived" } / { "k": "undo", "of": bstr .size 16 } /
         { "k": "redo", "of": bstr .size 16 }
precondition = { "k": "doc_rev", "rev": uint } /
               { "k": "exists", "id": bstr .size 16 } /
               { "k": "absent", "id": bstr .size 16 } /
               { "k": "record_at", "id": bstr .size 16, "lamport": uint,
                 "actor": uint } /
               { "k": "parent", "id": bstr .size 16, "parent": bstr .size 16 }
op = add / remove / modify / move / ext
add = { "k": "add", "object": object }
remove = { "k": "remove", "id": bstr .size 16 }
modify = { "k": "modify", "id": bstr .size 16, "patch": patch }
move = { "k": "move", "id": bstr .size 16, "parent": bstr .size 16, "pos": tstr }
ext = { "k": "ext", "id": bstr .size 16, "ns": tstr,
        ? "before": bstr, ? "after": bstr }
patch = {
  ? "transform": bstr .size 24,
  ? "bounds": bstr .size 16,
  ? "pos": tstr,
  ? "stroke_style": stroke-style,
  ? "payload": payload-patch,
}
payload-patch = { "k": "stroke-samples", "mode": "append"/"replace",
                  "samples": bstr } /
                { "k": "image-sampling", "sampling": "nearest"/"linear"/"mipmap" } /
                { "k": "embedded-settings", "settings": bstr }
```

Правила:

- `objects` сортируются побайтово по `id` (`actor.to_be || counter.to_be`);
  порядок в массиве не семантичен, z-order задаёт `pos`. Это делает байты
  стабильными независимо от порядка вставки.
- `produced_by`/`requires` — множества: писатель сортирует и удаляет
  дубликаты, читатель проверяет сортировку.
- Неизвестный `kind` payload → `unavailable` с `original_bytes`, равными
  закодированному payload; объект не теряется. Это же правило покрывает
  `"kind": "plugin"` в старом хосте: payload сохраняется целиком, включая
  `type_id`, `schema`, `provider` и `data`.
- `plugin.data` — непрозрачный для ядра canonical CBOR в бюджете payload
  ≤ 1 МиБ (валидатор резервирует 1 КиБ фрейминга, как для stroke, и
  включает `unknown`); `type_id`
  и `provider` — обычные `plugin-ref`/`PluginId`. Ядро проверяет только
  грамматику `type_id.name`, `schema >= 1` и размер `data`, но не читает
  `data`. `provider` отсутствует или `None` — объект остаётся `Plugin`.
- `unavailable.original_bytes` > 1 МиБ: документ открывается, сохранение
  отказывает `LimitExceeded`; усечения нет.
- `unknown`-карта входит в бюджет payload: валидаторы оценивают её
  консервативно (ключ + значение + 8 байт на запись) и складывают с
  фреймингом; иначе приняли бы объект, который энкодер обязан отвергнуть.
- Значения: объект ≤ 1 МиБ payload, объектов ≤ 1 000 000, один ресурс
  ≤ 2 ГиБ, ресурсов ≤ 4096, документ ≤ 8 ГиБ. Числа — константы v1,
  калибруются на первом реальном документе.

### 8.2 `samples` — bstr из 32-байтовых записей

```text
sample (32 bytes, little-endian, как repr(C) Sample):
  x f32, y f32, pressure f32, tilt_x f32, tilt_y f32,
  reserved f32 = 0.0, t_micros u64
```

Почему bstr, а не массив чисел: 32-байтовый контракт `Sample` уже заморожен;
bstr сохраняет его один-в-один и допускает zero-copy на LE-платформах
(x86_64, aarch64, wasm32). Массив из семи CBOR-чисел в 2–3 раза больше.

Внутри bstr действует отдельное правило, проверяемое тестом на длину
(`len % 32 == 0`) и биты: f32 по IEEE 754, `NaN`/`Inf` запрещены,
`-0.0 → +0.0`, `reserved = 0`. Endianness — всегда LE, даже на BE-хосте. `transform` и `bounds` кодируются
так же — bstr из f32 LE, а не CBOR-float: иначе кратчайшая форма (`f16` vs
`f32`) и разные реализации дают разные байты, и D1 ломается между языками.

### 8.3 Контейнер `.fastform` (container v1)

```text
File header (16 bytes):
  magic             [4] = "FFRM"
  container_version u16 LE = 1
  flags             u16 LE = 0
  file_length       u64 LE

Chunk (56-byte header, payload padded to 8):
  chunk_type        u16 LE   ; 1 = document, 2 = resource
  codec             u8       ; 0 = store, 1 = zstd
  reserved          u8       ; 0
  chunk_id          [32]     ; 0 для document, ResourceId для resource
  reserved2         u32 LE   ; 0; выравнивает u64-поля
  uncompressed_len  u64 LE
  stored_len        u64 LE
  payload           [stored_len]
  padding           до 8-байтовой границы, нули
```

Правила:

- Ровно один `document`-чанк, первым, без сжатия. Его payload — один
  canonical-CBOR элемент из §8.1.
- Resource-чанки отсортированы по `chunk_id`, дубликаты запрещены;
  читатель проверяет `BLAKE3` после распаковки.
- `codec = store` в M1; `zstd` объявлен, но включается измерением в M2.
- Нет timestamps, путей, uid/gid и extra-полей; `flags = 0`; trailing bytes
  запрещены. Частичная запись — container v2.
- Запись — temp + atomic rename, не in-place.

### 8.4 Дайджесты D1

- `document_digest = BLAKE3("fastform/document/v1" || document_cbor)`.
- `container_digest = BLAKE3(file_bytes)` для `store`-контейнера.
- Golden хранит оба; при `zstd` сравниваются логический дайджест и
  распакованные байты, а не сжатые.

### 8.5 Миграции

`format_version` старее — явная миграция с backup; новее — `FormatTooNew`.
`container_version` старее — миграция контейнера без разбора payload; новее —
отказ. `data_schema` не влияет на открытие: объект с чужой схемой читается
как `unavailable`, а не теряется.

## 9. Схемы `plugin.toml`, `config.toml`, `fastform.lock` (C4)

Схемы — JSON Schema 2020-12, генерируются из Rust-типов `schemars` и
проверяются `xtask codegen --check`. Источник истины — Rust-тип; JSON —
артефакт. Поля и правила манифеста — `design/41 §2–3`; здесь фиксируются
только формы, которых там нет:

- `plugin.toml` получает `[capabilities] embedded = []` — список media type,
  которые плагин умеет показывать (PDF, glTF). Без него `EmbeddedPayload`
  некому рендерить, а `Unavailable` становится нормой.
- Роль `viewer` объявляется через `[activation] on_media_type = [...]`:
  это декларативный триггер, а не новый вид кода. Surface-права в v0 не
  добавляются; они появятся вместе с M6 ADR.
- Чтение вложенного ресурса — это поверхность документа, а не доступ к ФС:
  `[capabilities] document.resources = "none" | "read"`. `permissions.
  filesystem` остаётся только про внешний мир (`none|data-dir|scoped`).
  Смешивать их нельзя: PDF-вьюеру нужен ресурс документа, а не каталог.
- `config.toml` не получает полей коллаборации в M1. Акторы — в документе,
  не в конфиге.
- `fastform.lock` не меняется по форме: `interfaces` уже перечисляет
  контракты, `capabilities` — права. Уточнения детерминизма:
  `config_hash = BLAKE3(canonical_cbor(ResolvedConfig))`, а не хеш байтов
  TOML; `generated_by` — диагностика и не входит в сравнение
  воспроизводимости; массивы сортируются (`package` по `(id, version)`,
  `channel` по `url`); boot никогда не перезаписывает lock.
- Манифест строгий: добавление поля — bump `schema`, а не «мелкое
  улучшение». Иначе старый хост молча проигнорирует новую защиту.
- TOML integer — i64: все размеры/счётчики в схемах имеют
  `maximum: 9223372036854775807`; `u64`-значения выше в TOML не
  выражаются.
- Раскладка: `contracts/schema/v1/{plugin,config,lock}.schema.json`
  (generated), `document.cddl`, `changeset.cddl` (рукописный оракул),
  `generated.json` (версии и SHA-256), `contracts/examples/v1/…`
  (positive/negative TOML). JSON Schema описывает TOML, CDDL — CBOR;
  Rust-типы — источник истины.

## 10. C ABI (C2) **[Н]**

Минимальная поверхность M1 — только то, что доказывает владение, коды и
версию. Рендер, кисти и плагины добавляются в M2 и позже, не меняя правил.

```c
typedef struct FfDoc FfDoc;              /* непрозрачный */
typedef int32_t FfStatus;                /* 0 = OK; положительные — коды */

uint32_t    ff_api_version(void);        /* 1 в M1 */
const char* ff_status_key(FfStatus);     /* статическая NUL-строка, не free */

FfStatus ff_doc_create(const uint8_t* bytes, size_t len, FfDoc** out);
FfStatus ff_doc_save  (const FfDoc* doc, uint8_t* buf, size_t cap,
                       size_t* written); /* buf=NULL,cap=0 → размер */
void     ff_doc_free  (FfDoc* doc);

uint64_t ff_doc_generation(const FfDoc*);
uint64_t ff_doc_object_count(const FfDoc*);
FfStatus ff_doc_bounds(const FfDoc*, float out_xywh[4]);

FfStatus ff_doc_apply(FfDoc*, const uint8_t* cbor, size_t len);
FfStatus ff_doc_undo (FfDoc*);
FfStatus ff_doc_redo (FfDoc*);
```

Правила:

1. **Владение.** `ff_doc_create` копирует вход; вызывающий может освободить
   буфер сразу после возврата. `ff_doc_save` пишет в буфер вызывающего;
   при нехватке места возвращает `BufferFull` и требуемый размер в
   `*written`, ничего не записав. Строка из `ff_status_key` статична и
   живёт всё время процесса; вызывающий её не освобождает. Ядро никогда не
   сохраняет входной указатель после возврата.
2. **Ошибки — коды.** `FfStatus` — `int32_t`; 0 — успех, положительные —
   стабильные коды (§11.2), отрицательные зарезервированы под будущие
   системные. Строк в ABI нет.
3. **Паника.** Каждая `extern "C"` функция обёрнута в `catch_unwind`;
   паника → `Poisoned`, документ доступен только на чтение и сохранение.
4. **Потоки.** Документ не `Send` и не `Sync`; вызовы одного документа —
   строго последовательные с одного потока. Разные документы могут жить в
   разных потоках, но глобального состояния нет. `ff_doc_free` вызывается
   после последнего использования.
5. **Версия.** `ff_api_version() == 1`; все символы с префиксом `ff_`;
   заголовок генерирует cbindgen в `contracts/ffi/fastform.h`. Расхождение
   заголовка и библиотеки — ошибка сборки.
6. **Никаких Rust-типов в ABI.** Только `#[repr(C)]` POD и непрозрачные
   указатели; `bool` — `u8`, enum — `int32_t` с явными значениями.
7. **Нет колбэков в v0.** Вызовы только хост → библиотека; это снимает
   вопрос о повторном входе и потоках до M4.
8. **Мост core ↔ wire.** CBOR-кодек живёт в `api`; `core` не дублирует его:
   `Document::from_decoded(DecodedDocument, Vec<ResourceBytes>)` и
   `Document::to_decoded() -> (DecodedDocument, Vec<ResourceBytes>)`
   (см. `plan/56` Task 5). Ресурсные байты не теряются: они идут рядом с
   логическим документом. FFI вызывает `decode_container` → `from_decoded`
   для `ff_doc_create` и `to_decoded` → `encode_container` для
   `ff_doc_save`. Никаких вторых DTO на границе.

## 11. Права и ошибки (C7, C8)

### 11.1 `CapToken`

```rust
#[repr(C)]
pub struct CapToken { pub slot: u32, pub generation: u32 }   // 8 байт
```

Три свойства (`design/41 §8.2`): неподделываемый (слот в таблице хоста),
сужаемый, отзываемый (смена `generation`). Право выдаётся только при
совпадении манифеста и пользовательского гранта. Негативный тест на каждое
право — обязателен.

```rust
pub enum Cap {
    DocumentReadSelection, DocumentReadPage, DocumentReadAll,
    DocumentWriteOwnLayer, DocumentWriteScene,
    DocumentResourcesRead,          // design/45 §9: новый
    StorageOwn, Network, ClipboardRead, AiInvoke,
    InteropOtherPlugin, EmbeddedMedia, // embedded: показ media type
}
```

Матрица «тир × право» — `design/41 §8.3` плюс две строки: T0/T1
`document.resources = read` да, T2 — только `selection`-объекты, T3 — да
(scratch); `embedded` — T0/T1 да, T2 да только объявленные media type, T3
да. Остальные клетки не меняются.

### 11.2 Коды ошибок

| Код | Имя | i18n-ключ |
|---|---|---|
| 0 | `Ok` | — |
| 1 | `Denied` | `error.denied` |
| 2 | `InvalidArgument` | `error.invalid_argument` |
| 3 | `Unsupported` | `error.unsupported` |
| 4 | `LimitExceeded` | `error.limit` |
| 5 | `Internal` | `error.internal` |
| 6 | `Cancelled` | `error.cancelled` |
| 7 | `Poisoned` | `error.poisoned` |
| 8 | `NotFound` | `error.not_found` |
| 9 | `Conflict` | `error.conflict` |
| 10 | `Malformed` | `error.malformed` |
| 11 | `BufferFull` | `error.buffer_full` |
| 12 | `FormatTooNew` | `error.format_too_new` |
| 13 | `Protocol` | `error.protocol` |
| 14 | `AlreadyApplied` | `error.already_applied` |

Коды стабильны навсегда: удалить или переиспользовать номер нельзя; новый
код — только новый номер. `exhaustive match` в Rust и тест «каждому коду —
ключ, каждому ключу — код».

Модульные ошибки (`CborError`, `ContainerError`, `ChangeSetError`,
`ApplyError`, `ResourceError`, `BrushError`) обязаны отображаться в
`ErrorCode` одной
функцией `code()`; собственные номера они не вводят. `BadParams` →
`InvalidArgument`, `LimitExceeded { limit }` → `LimitExceeded` (ключ
`error.limit` несёт имя лимита), `Stale` → `Conflict`, повторный
`(actor, seq)` → `AlreadyApplied` (no-op, не ошибка применения).

## 12. Совместимость и версии

| Версия | Что означает | Меняется |
|---|---|---|
| `container_version` | физическая обёртка FFRM (первые 6 байт) | миграцией контейнера |
| `format_version` | логический документ и header | миграцией файла |
| `data_schema` | схема payload плагинов | плагином и миграцией данных |
| `api_level` | ABI плагина и хоста | major-версией контракта |

Правила:

- Хост читает `container_version` до разбора CBOR, затем `format_version`:
  новее — `FormatTooNew`, без частичного чтения.
- Неизвестные поля CBOR сохраняются; неизвестные варианты enum — отказ.
- Понижение `api_level` запрещено; `min_host` проверяется до инстанцирования.
- `data_schema` не влияет на открытие документа: объект с чужой схемой
  читается как `Unavailable`, а не теряется.
- `Payload::Plugin` — pre-signature расширение C5: новый `kind` не меняет
  `ChangeSet`/`Op`, `data` остаётся непрозрачным, а хост без этого варианта
  сохраняет его как `Unavailable`. Поэтому добавление не требует
  `format_version` bump; несовместимое изменение `data` — забота схемы
  плагина, а не ядра.

Внутренний формат `test-manifest` (C11) меняется в M1: запись получает
`red_status = "commit" | "not-applicable"`. Контрактный тест формы не может
быть красным на родителе, где типа ещё нет; `not-applicable` разрешён только
для `api`/`math`, требует непустого `reason` и не отменяет
`test-diff-guard`. Это внутренний формат, а не внешний контракт; гейт не
ослабляется для поведенческих тестов.

Узость исключения проверяется, а не декларируется: `not-applicable`
разрешён только с `reason`, начинающимся `greenfield:`, и только если
выполняется одно из двух:

- файл в базовом коммите M1 (`5281b19`, принятый M0-head) не существовал
  или не содержал тестовых маркеров (`#[test]`, `#[cfg(test)]`), **и** путь
  лежит в `crates/fastform-api/` или `crates/fastform-math/`;
- крейт-каталог файла (`crates/<crate>/`) в `5281b19` отсутствовал **и**
  имя крейта входит в явный список M1: `fastform-core`,
  `fastform-compose`, `fastform-ffi`. Любой другой новый крейт — отказ,
  даже если его не было на базе.

База — именно M0-head `5281b19`, а не `4ac577a`: на `4ac577a` workspace ещё
не существует, и тогда «новым» оказался бы любой крейт.

- третий, отдельный случай: тесты самого контура (`xtask/tests/**`) и
  harness-крейта (`crates/fastform-conformance/tests/**`) помечаются
  `not-applicable` с `reason`, начинающимся `tooling:`. Это не продуктовое
  поведение: у них нет родительской версии продукта, а их изменение
  защищает `test_diff_guard`/`policy_digest`. Любой другой путь — отказ.

`check` читает blob и дерево через `git show`/`git cat-file`. После M1 все
эти файлы и крейты существуют, поэтому пометить новый тест так нельзя:
исключение — одноразовый bootstrap контракта, а не постоянная дыра.
Поведенческий тест поверх существующего кода обязан иметь красное
доказательство. В greenfield-файле/крейте exemption покрывает и
поведенческие тесты: они не могли быть красными до появления типов; для
M1-контракта их дополнительно проверяют V2, мутации и ревью.

## 13. Необратимые решения M1

| ID | Решение | Почему необратимо | Где проверяется |
|---|---|---|---|
| C1 | `Sample` 32 Б, `Vertex` 24 Б, `ObjId` 128 Б, `ActorId` 64 Б | документ, ABI, плагины | `size_of`-тесты, `no_std` |
| C2 | C ABI: владение, коды, потоки, паника | оболочки и сторонние вызывающие | C-smoke, cbindgen-diff |
| C5 | Формат документа: canonical CBOR, ресурсы по хешу | все сохранённые документы | roundtrip, fuzz, golden |
| C6 | `ChangeSet`: ops, инверсия, `actor/seq` | undo, коллаборация, миграции | property-тесты инверсии |
| C7 | `CapToken` 8 Б и матрица прав | безопасность плагинов | негативные тесты |

C3 (WIT) и C4 (схемы) меняются через ADR и `api_level`; они объявлены в M1,
но не входят в список «подписать навсегда». C8: **набор** кодов может
расти через ADR, но **нумерация** необратима — номер никогда не удаляется и
не переиспользуется, иначе старая оболочка прочитает новый смысл как
старый.

## 14. Открытые вопросы

| Вопрос | Почему открыт | Когда решать |
|---|---|---|
| Контейнер: голый CBOR или CBOR + zstd-чанки | зависит от размера документов и частичной записи | M2, по первому документу > 50 МБ |
| Нужен ли `version_vector` в `ChangeSet` до коллаборации | форма добавится как необязательное поле | ADR коллаборации |
| Алгоритм генерации `OrderKey` при исчерпании 64 байт | решено: fractional `OrderKey` в C5; открыт только редкий случай исчерпания | M2 |
| Нужен ли `Text` payload в v0 | текст — не-цель MVP (`design/43 P7`) | M4 |
| Формат превью для 3D | зависит от первого 3D-плагина | M6 |
| `ContentAnchor` (привязка аннотаций к странице/модели) | аддитивное поле; нужно только при аннотациях | M6, до текста/аннотаций |
| Surface API для интерактивных вьюеров | отдельный жёсткий шов, нужен ADR | M6 |

## 15. Источники решений

Проверены первоисточники (не пересказы):

- Canonical CBOR: RFC 8949 §4.2.1 (preferred serialization, definite lengths,
  bytewise key order), §4.2.2 (float shortest form, NaN `0xf97e00`),
  §4.2.3 (length-first — другой профиль) — https://www.rfc-editor.org/rfc/rfc8949.html
- `cbor2` (MIT, canonical + `RawValue`) — https://docs.rs/cbor2
- Protobuf не каноничен по спецификации —
  https://protobuf.dev/programming-guides/serialization-not-canonical/
- MessagePack не требует кратчайших форм и порядка ключей —
  https://github.com/msgpack/msgpack/blob/master/spec.md
- `schemars`: структура схемы не считается стабильной между версиями —
  https://docs.rs/schemars
- `serde_json` без `preserve_order` сортирует ключи —
  https://docs.rs/serde_json/latest/serde_json/struct.Map.html
- `jsonschema` 0.66: draft 2020-12, `format` включается
  `should_validate_formats(true)` — https://docs.rs/jsonschema
- TOML integer — 64-bit signed — https://toml.io/en/v1.0.0
- CDDL — RFC 8610 — https://www.rfc-editor.org/rfc/rfc8610.html
- Прецеденты встраивания/миграций: tldraw persistence
  (https://tldraw.dev/sdk-features/persistence), Excalidraw JSON schema
  (https://plus.excalidraw.com/docs/sdk/codebase/json-schema), Rnote format
  (https://github.com/flxzt/rnote), PSD version gate
  (https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/), GLB
  container (https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html),
  OCI digest (https://github.com/opencontainers/image-spec/blob/main/descriptor.md).
- Манифесты: VS Code extension manifest
  (https://code.visualstudio.com/api/references/extension-manifest), Figma
  manifest (https://developers.figma.com/docs/plugins/manifest/), Obsidian
  manifest (https://docs.obsidian.md/Reference/Manifest).
- Коллаборация: Yjs (https://github.com/yjs/yjs), Yrs
  (https://docs.rs/yrs), Automerge (https://automerge.org).
- Встраиваемые вьюеры: Figma «How Plugins Run»
  (https://developers.figma.com/docs/plugins/how-plugins-run/), VS Code
  Webview API (https://code.visualstudio.com/api/extension-guides/webview),
  WASI 0.2 (https://bytecodealliance.org/articles/WASI-0.2), WIT
  (https://github.com/WebAssembly/component-model/blob/main/design/mvp/WIT.md).
- PDF-движки и лицензии: PDFKit
  (https://developer.apple.com/documentation/pdfkit), PDFium BSD-3-Clause
  (https://raw.githubusercontent.com/chromium/pdfium/main/LICENSE), MuPDF
  AGPL/commercial (https://mupdf.readthedocs.io/en/1.27.0/license.html),
  Poppler GPL (https://gitlab.freedesktop.org/poppler/poppler/-/raw/master/README.md).
  Вывод: закрытое приложение может использовать PDFKit или PDFium; MuPDF и
  Poppler требуют GPL-совместимой лицензии продукта.
- GPU-поверхности: IOSurface
  (https://developer.apple.com/documentation/iosurface), WebGPU
  (https://www.w3.org/TR/webgpu/), glTF 2.0
  (https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html).

Подробный разбор с вариантами и отвергнутыми альтернативами —
`.superpowers/sdd/56-m1-contract/research/format-schemas.md`.

## 16. Что дальше

`plan/56-m1-contract.md` разбивает этот документ на задачи: типы и
`size_of`-тесты, CBOR roundtrip, `ChangeSet` и инверсия, схемы и
`codegen --check`, C-заголовок и C-smoke, WIT-валидация, `CapToken` и
негативные тесты, коды ошибок. Каждая задача следует
`superpowers:subagent-driven-development` и закрывается ревью.
