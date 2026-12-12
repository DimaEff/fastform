# 46. M2: ядро документа, рендер и кисть

Статус: проект технического дизайна M2, 2026-12-12. Опирается на `design/41`
(контракт), `design/42` (границы и проверки), `design/43` (объём M2),
`design/44` (скелет плагина, бенчмарки), `design/45` (формы API v0) и
`plan/56-m1-contract.md` (что уже сделано в M1). Документ фиксирует решения,
а не исследует варианты: там, где выбор был, он сделан и обоснован ценой
ошибки. Формы `Sample`, `Vertex`, `ObjId`, `ChangeSet`, `OrderKey`,
`EmbeddedPayload`, canonical CBOR не повторяются — ссылки на `design/45 §2–8`.

Соглашения: имена типов/полей/файлов — английские, пояснения — русские;
размеры — байты; время — микросекунды, если не сказано иное; координаты —
points (pt) в пространстве документа, ось Y вниз; `size_of` проверяется
тестом, а не комментарием.

## 0. Объём и не-цели M2

Обещано (`design/43 §3`, строка M2):

- `fastform-core`: дерево, z-order, надгробия, R-tree, `apply`/инверсия,
  undo/redo;
- `fastform-render`: меши, `DrawBatch`, сборка кадра, без GPU-типов;
- `plugins/brush-pencil`: T0-кисть, один вызов на батч;
- T0-путь без WASM и числа `push`;
- golden-геометрия побайтово на `x86_64`, `aarch64`, `wasm32-wasip1`;
- демо штриха на iPad/симуляторе и CSV с числами.

Не-цели M2: ластик, выделение, панорамирование/зум, палитра, сохранение
файла, импорт, WASM-рантайм, текстуры, AA в геометрии, предикция пера,
несколько документов, панели. Всё это — M4/M6. Если реализация тянет
не-цель, она отклоняется, а не «делается попутно».

Зависимости: M2 начинается после задач 1–5 и 8 `plan/56` (`math`, `api`,
`core::apply`, `ffi`). Если `fastform-core` из M1 не реализует `pre`, M2
добавляет его первым шагом — undo без предусловий невозможен.

## 1. Ядро: документ, индекс, история

### 1.1 Состояние

`Document` — единственный владелец документа. Никакого I/O, часов,
случайности, GPU и плагинов (`design/42 §2.5`). Внутри — только
`BTreeMap`/`Vec`; `HashMap`/`HashSet` запрещены clippy.

```rust
pub struct Document {
    header: DocumentHeader,                       // design/45 §4.1
    objects: BTreeMap<ObjId, ObjectRecord>,
    children: BTreeMap<ObjId, Vec<ObjId>>,        // ROOT всегда присутствует
    tombstones: BTreeMap<ObjId, ObjStamp>,
    ext: BTreeMap<(ObjId, NsId), Vec<u8>>,        // design/45 §5, Op::Ext
    history: History,
    local_actor: ActorId,
    next_seq: u64,
    next_op: u64,
    lamport: u64,
    index: BoundsIndex,
    poisoned: bool,
}
```

`next_seq`/`next_op` — из sidecar реплики (`design/45 §2.1`), в документ не
пишутся. `Document::new(header, actor, next_seq, next_op)` получает их от
хоста; ядро не читает часы и не генерирует случайность.

```rust
pub struct StrokeCommit<'a> {
    pub brush: PluginRef,
    pub seed: u64,
    pub samples: &'a [Sample],
    pub style: &'a StrokeStyle,
    pub bounds: Rect,
}
```

```rust
impl Document {
    pub fn new(header: DocumentHeader, actor: ActorId,
               next_seq: u64, next_op: u64) -> Result<Self, ApplyError>;

    pub fn apply(&mut self, cs: &ChangeSet) -> Result<ChangeSet, ApplyError>;
    pub fn undo(&mut self) -> Result<Option<TxId>, ApplyError>;
    pub fn redo(&mut self) -> Result<Option<TxId>, ApplyError>;

    pub fn query_into(&mut self, rect: Rect, out: &mut Vec<ObjId>);
    pub fn query(&mut self, rect: Rect) -> Vec<ObjId>;

    pub fn alloc_id(&mut self) -> Result<ObjId, ApplyError>;
    pub fn next_pos_after(&self, parent: ObjId) -> Result<OrderKey, ApplyError>;
    pub fn build_stroke_change(&mut self, commit: &StrokeCommit<'_>)
        -> Result<ChangeSet, ApplyError>;

    pub fn local_actor(&self) -> ActorId;
    pub fn debug_check(&self) -> Result<(), InvariantError>;
}
```

`build_stroke_change` — единственное место, где хост получает `ObjId`,
`pos`, `tx`, `lamport` и `pre` для штриха. Плагин к этому не допускается
(I3, `design/45 §7`). Возвращённый набор применяется обычным `apply`, то
есть мутация документа всегда идёт одним путём.

`DocView` реализуется на `Document`: `children` возвращает `&[ObjId]` (не
`Vec`), `object` — `&ObjectRecord`, `resources` — пустой `ResourceView`
(ресурсы появляются в M3). Аллокаций в `children`/`object` нет.

### 1.2 Порядок сиблингов и `OrderKey`

Порядок — `(pos, actor, counter)`, лексикографически по ASCII-байтам
(`design/45 §4.3`). `children[parent]` поддерживается отсортированным:
вставка — бинарный поиск по ключу, удаление — сдвиг. Сравнение `OrderKey`
не зависит от порядка вставки, поэтому golden и undo детерминированы.

`OrderKey` уже объявлен в `api` (`design/45 §2.3`), алгоритм генерации —
часть контракта, потому что он влияет на D3 и будущее слияние. Он живёт в
`fastform-api::order`.

Алфавит base-62 фиксирован и совпадает с ASCII-порядком:
`0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz`.

```
append_after(a)            = increment_last_non_max(a)  // см. ниже
between(a, None)           = append_after(a)
between(None, b)           = между "" и b
between(a, Some(b))        = дробная вставка:
  если a >= b: вернуть Err(InvalidOrder)
  i = длина общего префикса a и b
  если i == len(a):                                  // a — префикс b
      если i < len(b) и b[i] > '0': вернуть a + digit(idx(b[i]) / 2)
      иначе если i + 1 == len(b): вернуть Err(Exhausted) // b == a+"0": места нет
      иначе:                      вернуть a + '0'         // a < a0 < b0…
  иначе:                                             // a[i] < b[i]
      если idx(b[i]) - idx(a[i]) >= 2:
          вернуть prefix + digit((idx(a[i]) + idx(b[i])) / 2)
      иначе:
          вернуть prefix + a[i] + between(a[i+1..], None)
  если результат > 64 байт: Err(Exhausted)

increment_last_non_max(a):
  если a пуст: вернуть "V"
  идти с конца: если символ < 'z', увеличить его и отбросить хвост
  если все символы 'z': вернуть a + 'V'
```

`append_after` не дописывает `'V'` каждый раз: иначе 64 штриха в одной
позиции упрутся в лимит длины. Инкремент последнего не-`'z'` символа даёт
ключ, больший всех существующих (потому что `a` — максимум), и растёт
только на границе `'z'`.

Инварианты (property-тест): `a < between(a,b) < b`; нет места —
`OrderKeyError::Exhausted` (отображается в `LimitExceeded`), не равный
ключ; `a >= b` — `OrderKeyError::InvalidOrder`; длина ≤ 64, превышение —
`Exhausted`;
символы только из алфавита. M2 использует `append_after` для `Add` и
`between` для `Move`/`FieldPatch::Pos`.

### 1.3 Надгробия и `Remove`

`Remove` не стирает историю идентификатора: запись уходит из `objects`, из
`children[parent]`, а в `tombstones` появляется `{ id, at }` с `at` из
набора (`design/45 §4.3`). `Add` того же `id` разрешён только для
`Origin::Undo`/`Redo` и несёт исходный `ObjectRecord` из истории: его `at` —
последнее изменение до удаления, а `at` надгробия (момент удаления) при
этом не сравнивается. Любой другой `Add` поверх надгробия — `Conflict`.

`Remove` родителя не каскадит неявно: `Op::Remove` с живыми детьми —
`Conflict` (`design/45 §5`). Хост, удаляя группу, разворачивает её в явные
операции post-order (сначала потомки в порядке `(pos, actor, counter)`,
затем сам объект) в одном наборе; каждая операция видит уже мёртвых детей.
Инверсия — `Add` в обратном порядке, то есть родитель раньше потомка:
иначе `Add` ребёнка упрётся в мёртвого родителя.

Глубина дерева ≤ 64; цикл, `parent == id`, отсутствующий родитель,
`parent` в надгробиях — `Conflict`. `ROOT` нельзя удалить, переместить или
сделать ребёнком.

### 1.4 R-tree: контракт и политика перестройки

Индекс — производная структура, не сериализуется и не входит в undo
(`research/05 §3.4`). Своя реализация, без `rstar`: нужна детерминированная
перестройка и полный контроль порядка обхода; зависимость дала бы скорость,
которой в M2 нечего оправдать.

```rust
struct BoundsIndex {
    revision: u64,          // generation, для которой построен
    nodes: Vec<Node>,        // арена, корень = 0
    entries: Vec<Entry>,     // листовые записи
    root: Option<usize>,
}
struct Entry { id: ObjId, aabb: [f32; 4] }   // мировой AABB
struct Node { aabb: [f32; 4], range: Range<u32>, leaf: bool }
```

- Ёмкость листа — 16 записей, внутреннего узла — 16 детей.
- Перестройка — STR (sort-tile-recursive): записи сортируются по
  `(bits(center_x), bits(center_y), id)` (побитовый total order f32, все
  значения конечны), режутся на
  `ceil(n/16)` вертикальных полос, каждая — на горизонтальные листья;
  внутренние уровни — тем же правилом. Полностью детерминировано.
- AABB — мировой: `Rect` объекта преобразуется композицией `Mat2x3` от
  `ROOT` (глубина ≤ 64), берутся min/max четырёх углов.
- Перестройка ленивая: `apply` только помечает `revision = 0`; первый
  `query` перестраивает. Никаких инкрементальных вставок в M2: документ
  меняется на жест, а не на кадр, и перестройка 10k объектов укладывается в
  бюджет (проверяется advisory-бенчмарком, §4).
- `query_into(rect)`: обход сверху вниз в порядке детей; листья
  фильтруются точным пересечением AABB; результат сортируется по `ObjId`.
  Порядок результата не зависит от формы дерева и от порядка вставки.
- `query` возвращает только живые объекты; надгробия в индекс не попадают.
- Инвариант: `query(rect)` равен линейному скану по `objects` (property-тест).
- Контракт индекса в M2 ровно четыре метода: `mark_dirty()` (зовёт `apply`),
  `rebuild(&state)` (лениво из `query`), `query_into(rect, out)`,
  `len()`. `insert`/`remove`/`update` не экспонируются: изменение любого
  объекта означает полную перестройку. Это осознанно узкий контракт —
  инкрементальные операции появятся в M3 вместе с измеренной болью, а не
  «на будущее».

`Bound`-политика для будущего: при 100k объектов и построчной правке
инкрементальный R-tree станет необходимостью; это M3, не M2.

### 1.5 `apply`: атомарность, инверсия, предусловия

```rust
pub enum ApplyError {
    Denied, InvalidArgument, Unsupported, LimitExceeded { limit: &'static str },
    Internal, Cancelled, Poisoned, NotFound, Conflict, Malformed, BufferFull,
}
```

Варианты — ровно коды `design/45 §11.2`, маппинг 1:1 в `FfStatus`; строк в
ошибках нет (I12).

Порядок `apply`:

1. `poisoned` → `Poisoned`. `cs.schema != 1` → `Unsupported`.
   `cs.doc != header.document_id` → `Conflict`. `cs.ops.len() > 4096`,
   `cs` > 1 МиБ → `LimitExceeded`. `cs.tx.seq`/`start_op`
   не совпадают с ожидаемыми для локального актора → `Conflict`.
2. Для `Origin::{User, Plugin, Undo, Redo, Derived}` `base.rev` обязан
   равняться `generation`; иначе `Conflict`. Для `Replay`/`Remote` — M2 не
   принимает их извне (`Unsupported`), сеть появится позже.
3. Все `pre` проверяются по текущему состоянию до операций; невыполнение —
   `Conflict`, инверсия не строится (`design/45 §5`).
4. Операции применяются к оверлею `Txn` (дельты `objects`, `children`,
   `tombstones`, `ext`), а не к документу. Это даёт атомарность без клона
   всего документа: при ошибке оверлей выбрасывается, состояние не
   меняется.
5. Инверсия собирается из before-значений оверлея: `Modify` — старые поля;
   `Remove` — `Add` записей; `Move` — старый `parent`/`pos`; `Add` —
   `Remove`; `Ext` — обратный `before`/`after`.
6. Коммит: дельты применяются к документу; `generation += 1`;
   `lamport = max(lamport, cs.lamport)`; `next_seq += 1`;
   `next_op = start_op + ops.len()`; индекс помечается грязным.
7. История: для `Origin::{User, Plugin}` запись кладётся в undo,
   redo очищается. `Undo`, `Redo`, `Replay`, `Remote` историю не трогают.

Проверки операций:

| Op | Условия | Инверсия |
|---|---|---|
| `Add` | `id` валиден, актор известен, `counter < next_counter`; нет живого объекта; надгробие допустимо только при совпадении `at`; `parent` жив; глубина ≤ 64; `pos` валиден; `bounds` конечны и `w,h ≥ 0`; `transform` конечен; payload в лимитах | `Remove { id }` |
| `Remove` | `id` жив, не `ROOT`; каскад потомков | `Add` каждой записи в обратном порядке |
| `Modify` | `id` жив; поля — только объявленные; `FieldPatch::Pos` переупорядочивает внутри текущего родителя | обратные `FieldPatch` со старыми значениями |
| `Move` | `id` и `parent` живы; `parent` не потомок `id`; `pos` валиден | `Move` со старыми `parent`/`pos` |
| `Ext` | `id` жив; `after` ≤ 1 МиБ | `Ext` с обратными `before`/`after` |

`PayloadPatch::StrokeSamples` трактуется как полная замена (флага «хвост»
в форме нет, §8.1). Патч `Pos` и `Move` обновляют `children` бинарной
вставкой; `Modify(Transform|Bounds)` и `Move` помечают индекс грязным.

### 1.6 История: жест, лимит, что делает undo

```rust
struct History { undo: Vec<HistoryEntry>, redo: Vec<HistoryEntry> }
struct HistoryEntry {
    applied: ChangeSet,     // шаблон: ops + метаданные исходного набора
    inverse: Vec<Op>,       // шаблон инверсии, без tx/lamport/base
    group: TxId,            // cs.gesture.unwrap_or(cs.tx)
    of: TxId,               // tx исходного набора
}
const HISTORY_LIMIT: usize = 256;
```

- Группа жеста: записи с одинаковым `group` — одна единица undo. Жест
  может состоять из нескольких `ChangeSet` (штрих из батчей); M2 коммитит
  штрих одним набором, но правило действует уже сейчас.
- `undo()`: снимает с вершины все записи одной группы; собирает **один**
  `ChangeSet` из их инверсий в обратном порядке (суммарно ≤ 4096 ops;
  иначе `LimitExceeded`), дополняет `tx = (actor, next_seq)`,
  `base.rev = generation`, `pre = [DocRev { rev: generation }]`,
  `lamport = lamport + 1`, `origin = Undo { of: of первой записи }`,
  `gesture = Some(group)` и применяет. Инверсия применяется атомарно: группа либо отменена целиком,
  либо нет.
- `redo()`: собирает исходные `ops` записей группы в исходном порядке в
  один набор с `Origin::Redo { of }`; `pre` и `base.rev` строятся заново по
  текущему `generation`, старые не переиспользуются. Инверсия, возвращённая
  `apply`, снова кладётся в undo; повторный redo невозможен без нового
  undo.
- `Origin::Undo`/`Redo` никогда не порождают запись истории и не очищают
  redo — иначе redo исчезал бы при каждом undo.
- `generation` растёт и на undo/redo: это настоящее изменение документа,
  а не откат ревизии (`design/45 §5`). Наблюдаемое состояние после
  `apply ∘ undo` совпадает с исходным по объектам, порядку и надгробиям;
  `generation` — нет, и это правильно.
- Лимит: 256 наборов; при переполнении удаляется самый старый. Каждый
  набор ≤ 1 МиБ; превышение — `LimitExceeded` на `apply`, запись не
  создаётся.
- Undo чужого/устаревшего состояния: `base.rev` в шаблоне не хранится —
  он подставляется в момент undo. Если документ изменился (в M2 —
  невозможно, один актор), `pre`/`base.rev` дадут `Conflict` и история не
  сдвинется.

### 1.7 Инварианты

`debug_check()` (только тесты и debug-сборка):

1. `children` отсортированы по `(pos, actor, counter)`, без дублей.
2. Каждый ребёнок жив, его `parent` — ключ, и он встречается ровно в одном
   списке.
3. `ROOT` есть в `children`, не является объектом и не имеет надгробия.
4. `objects ∩ tombstones = ∅`; каждый `tombstone.at` — валидная метка.
5. Нет циклов, глубина ≤ 64, каждый `parent` жив.
6. `header.generation == generation`; `lamport` не меньше меток объектов.
7. `index.revision == generation` после `query`, иначе индекс грязный.
8. `bounds` конечны, `w,h ≥ 0`; `transform` конечен; `samples.len() ≤
   1 МиБ / 32`; `_reserved == 0.0` в каждом `Sample`.

### 1.8 Property- и model-based тесты

- `apply ∘ inverse = identity` по каноническому состоянию (объекты,
  порядок детей, надгробия) — 1000 случайных наборов.
- 1000 случайных undo/redo против эталонной модели на `BTreeMap`:
  последовательность случайных `Add/Remove/Modify/Move/Ext` и
  `undo/redo`, сравнение канонического состояния после каждого шага
  (`design/43`, приёмка M2).
- Порядок детей не зависит от порядка вставки: перемешать `Add` с теми же
  ключами — тот же результат.
- `query == линейный скан` на случайных прямоугольниках.
- Атомарность: падающая операция в каждой позиции набора не меняет
  состояние, `generation`, историю и индекс.
- Предусловия fail-closed: каждое `Precondition` ложно → `Conflict`, ноль
  изменений.
- Лимит истории: 257-й набор вытесняет первый; новый `apply` очищает redo.
- Надгробия: `Remove → undo` возвращает тот же `id`, `pos`, `at`; повторный
  `Remove` — `NotFound`.
- `Move` сохраняет поддерево и порядок; `Remove` каскаден и обратим.

## 2. Рендер: данные, меши, порядок

### 2.1 Границы

`fastform-render` зависит только от `api` и `math` (`design/42 §2.3`). GPU,
Metal, WebGPU, `CAMetalLayer`, окна и `core` в нём нет. `GeometryBuf`
живёт в `api` (см. §8.1), потому что он входит в трейт кисти, а плагин не
может зависеть от `render`.

### 2.2 Типы

```rust
pub struct Mesh {
    pub vertices: Vec<Vertex>,   // api::Vertex, 24 Б (см. §8.3)
    pub indices: Vec<u32>,
    pub bounds: Rect,
}

pub struct MeshBuilder { vertices: Vec<Vertex>, indices: Vec<u32> }
impl MeshBuilder {
    pub fn with_capacity(vertices: usize, indices: usize) -> Self;
    pub fn clear(&mut self);
    pub fn append_geometry(&mut self, g: &GeometryBuf<'_>) -> Result<(), MeshFull>;
    pub fn mesh(&self) -> &Mesh;
}

pub enum PipelineKind { Solid }

pub struct DrawBatch {
    pub pipeline: PipelineKind,
    pub texture: Option<ResourceId>,   // None в M2
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub index_start: u32,
    pub index_count: u32,
    pub z: u32,
}

pub struct Frame {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub batches: Vec<DrawBatch>,
    pub bounds: Rect,
}
pub const FRAME_VERTICES: usize = 262_144;
pub const FRAME_INDICES: usize = 393_216;
pub const FRAME_BATCHES: usize = 4_096;

pub trait MeshSource { fn mesh(&self, id: ObjId) -> Option<&Mesh>; }

pub fn build(frame: &mut Frame, doc: &dyn DocView, meshes: &dyn MeshSource,
             visible: &[ObjId]) -> Result<(), FrameFull>;
```

`Frame` переиспользуется между кадрами: `build` очищает и заполняет, не
аллоцируя, если ёмкости хватает; иначе `FrameFull` (без паники). Кадр
строится не каждый кадр, а при смене `doc.generation()` или viewport, и
кэшируется хостом (§4).

### 2.3 Порядок, батчи, z-order

- `visible` — отсортированный по `ObjId` список кандидатов от ядра
  (`query`). `build` обходит дерево от `ROOT` depth-first, дети — в
  порядке `children` (то есть `(pos, actor, counter)`), и включает объект,
  если он есть в `visible` (бинарный поиск). Родитель рисуется раньше
  детей.
- Трансформации запекаются в позиции вершин при построении меша: мировая
  матрица — это композиция `transform` по цепочке родителей от `ROOT`, и
  кэш-ключ включает именно её. Identity-путь не трогает байты кисти.
  Поэтому `DrawBatch` не несёт матрицы и батчи склеиваются.
- Соседние по z-order объекты с одинаковыми `pipeline` и `texture`
  сливаются в один `DrawBatch`; `z` — индекс первого объекта в порядке
  обхода. `batches` упорядочены по `z`, Metal рисует их в этом порядке.
- Никакого `HashMap`: кэш мешей — `BTreeMap<ObjId, CacheEntry>`, обход —
  порядок дерева.
- Кэш: `CacheEntry { key: MeshKey, mesh: Mesh, last_used: u64 }`,
  `MeshKey = { transform: [u32; 6], style: StyleKey, sample_count: u32,
  extra_hash: u64 }`, `StyleKey = { size_bits: u32, color: u32,
  opacity_bits: u32 }`; `extra_hash` — FNV-1a по `StrokeStyle.extra`
  (≤ 4 КиБ, один раз на перестройку). Вытеснение — LRU по `last_used`,
  бюджет 64 МиБ, порядок вытеснения детерминирован (`BTreeMap`).
  Инвалидация — сравнение `MeshKey`; при смене `generation` кэш не
  сбрасывается целиком, а сверяется по объектам.
- Кэш живёт в `render`, но наполняется хостом через замыкание: `render`
  не знает про кисти. `MeshCache::get_or_build(id, key, |g| ...)`.

### 2.4 Детерминизм рендера

Запрещены: `HashMap` с обходом, случайность, часы, порядок, зависящий от
адресов, накопление float между объектами. Вершины каждого меша считаются
независимо; порядок треугольников внутри меша — порядок вывода кисти.
Батчи и z-order — от дерева, не от индекса. `Frame` сравнивается тестом
побайтово для фиксированного документа (D3 — порядок объектов; D2 —
вершины).

## 3. Кисть `brush-pencil`

### 3.1 Параметры

`BrushParams.common` — из `design/45 §6`; `extra` — CBOR-карта схемы
кисти. Ядро её не читает. Поля (все с значениями по умолчанию, лишние
ключи игнорируются, неизвестный тип — `BadParams`):

| Ключ | Тип | По умолчанию | Смысл |
|---|---|---|---|
| `w_min_ratio` | f32 | 0.15 | минимальная ширина при `pressure = 0` |
| `spacing_ratio` | f32 | 0.10 | шаг точек = `width * ratio` |
| `min_spacing` | f32 | 0.75 | нижняя граница шага, pt |
| `smooth_min` | f32 | 0.35 | alpha фильтра на нулевой скорости |
| `smooth_max` | f32 | 0.90 | alpha на максимальной скорости |
| `smooth_speed` | f32 | 4000.0 | скорость (pt/s), где alpha = `smooth_max` |
| `taper_in` | f32 | 2.0 | длина входной фаски в `size` |
| `taper_out` | f32 | 2.0 | длина выходной фаски в `size` |
| `max_width` | f32 | 4096.0 | верхний клэмп ширины, pt |
| `tilt_gain` | f32 | 0.0 | наклон; в M2 не используется |
| `cap_segments` | u32 | 8 | сегментов полукруглой шапки |

Валидация параметров при `create`: `size > 0`, `opacity ∈ [0, 1]`,
`w_min_ratio ∈ [0, 1]`, `spacing_ratio > 0`, `min_spacing > 0`,
`smooth_speed > 0`, `smooth_min/max ∈ (0, 1]`, `taper_in/out ≥ 0`,
`max_width ≥ MIN_WIDTH`, `cap_segments ∈ [2, 8]` (таблица `CAP_UNIT` имеет
8 сегментов; больше не поддерживается без `sin/cos`). Иначе `BadParams`:
деление на ноль в `spacing`/`taper` не должно доходить до `push`.

`size`, `color`, `opacity` берутся из `StrokeStyle` (`design/45 §4.2`).
`seed` сохраняется в payload и в M2 не влияет на геометрию (детерминизм
важнее «натуральности»); текстура появится позже.

`BrushEngine::id()` возвращает `PluginIdRef("com.fastform.brush.pencil")`;
`info()` — `name = "Pencil"`, `icon = &[]` (иконка 128×128 — M4),
`params_schema` — статическую JSON-схему полей таблицы выше. `info`/`id`
не аллоцируют и не читают часы.

### 3.2 Состояние и константы

```rust
const MAX_STROKE_SAMPLES: usize = 16_384;   // 512 КиБ samples
const MAX_POINTS: usize = 32_758;           // 2 * points + 2 cap fans <= MAX_VERTICES
const MAX_VERTICES: usize = 65_536;
const MAX_INDICES: usize = 196_656;
const MIN_WIDTH: f32 = 0.25;
```

`GeometryBuf` — хост-владеемый: на активный штрих выделяется ровно
`MAX_VERTICES` вершин и `MAX_INDICES` индексов (1.5 МиБ + 0.75 МиБ), буфер
переиспользуется между штрихами через `clear()`. Плагин пишет только
префикс, не растёт и не освобождает; переполнение — `BufferFull`, не
паника.

`create` (холодный путь) аллоцирует все буферы один раз:
`raw: Vec<Sample>` (для `BrushResult`), `points: Vec<EmittedPoint>` (позиция,
`d`, ширина, индексы вершин), `path: Vec<Vec2>` (сглаженные точки). `push`
не аллоцирует: при переполнении — `LimitExceeded`, а не рост. Это
проверяется тестом со счётчиком аллокаций (I4, `design/41 §6.1`).

```rust
struct EmittedPoint { p: Vec2, normal: Vec2, d: f64, width: f32, left: u32, right: u32 }
```

### 3.3 Алгоритм `push`

Вход — батч `&[Sample]` (2–16 точек при 120/240 Гц, до 480 в бенчмарке).
Геометрия обязана быть **инвариантна к разбиению на батчи**: разбиение
потока на 1/7/32/все точки даёт те же байты (property-тест). Поэтому всё
состояние переносится между вызовами, а «хвост» выводится только на
flush.

```
state: pending: Option<(Vec2, f32)>, path: Vec<Vec2>, carry: f32,
       d_prev: f64, total_d: f64, p_prev: f32, last_w: f32,
       prev_t: u64, prev_raw: Sample

push(samples, out):
  if samples.is_empty(): return flush(out)          // конец ввода

  for s in samples:
      validate: все поля конечны, s._reserved == 0.0
      if t_micros < prev_t: BadParams
      p = clamp(s.pressure, 0, 1)

      если это первый сэмпл:
          smooth = (s.x, s.y); path = [smooth]
          pending = Some((smooth, p))                // направление ещё неизвестно
          prev_t = s.t_micros; prev_raw = s; continue

      dt = (s.t_micros - prev_t) as f32 / 1e6
      v  = distance(s, prev_raw) / dt                // dt == 0 -> a не меняется
      a  = smooth_min + (smooth_max - smooth_min) * min(v / smooth_speed, 1)
      smooth += a * ((s.x, s.y) - smooth)

      если pending == Some((p0, p0p)):
          dir = smooth - p0
          если length(dir) < 1e-6:                   // штрих-точка, ждём
              prev_t = s.t_micros; prev_raw = s; continue
          path.push(smooth)
          w0 = width(p0p, 0)
          emit_point(p0, 0, w0, dir, out)            // первая точка + входная шапка
          d_prev = 0; total_d = 0; p_prev = p0p; last_w = w0; carry = 0
          pending = None
      иначе:
          path.push(smooth)

      seg_start = path[-2]; seg_end = path[-1]; p_start = p_prev
      spacing = max(min_spacing, last_w * spacing_ratio)   // фиксирован на отрезок

      loop:
          seg_vec = seg_end - seg_start          // укорачивается после каждой точки
          L = length(seg_vec)
          need = spacing - carry
          если L < 1e-6 или need > L: carry += L; break
          t = need / L
          q = seg_start + seg_vec * t
          p_q = p_start + (p - p_start) * t
          d_q = d_prev + spacing
          w = width(p_q, d_q)
          emit_point(q, d_q, w, seg_vec, out)
          d_prev = d_q; total_d = d_q; p_prev = p_q; last_w = w
          carry = 0; seg_start = q; p_start = p_q

      prev_t = s.t_micros; prev_raw = s

  return FrameStats { vertices_appended, cpu_micros: 0 }   // время ставит хост
```

`width(p, d)`:

```
w = size * (w_min_ratio + (1 - w_min_ratio) * sqrt(p))
если taper_in > 0:
    w = w * smoothstep(clamp(d / (taper_in * size), 0, 1))
w = clamp(w, MIN_WIDTH, max_width)
```

`smoothstep(t) = t * t * (3 - 2 * t)` — только умножения и сложения.

`spacing(width) = max(min_spacing, width * spacing_ratio)`.

`emit_point(q, d, w, out)`:

1. `t = normalize(dir)`; `dir` — направление текущего отрезка
   (`seg_end - seg_start`), поэтому касательная известна без lookahead.
2. `n = (-t.y, t.x)`; `L = q + n * w/2`, `R = q - n * w/2`.
3. Дописать `L`, `R` в `out` (`Vertex { pos, width: w, uv: [d, 0|1],
   color }`); `color = (style.color & 0x00FF_FFFF) | (a << 24)`, где
   `a = (clamp(opacity, 0, 1) * 255.0 + 0.5) as u32` — байт A `Color`
   (`design/45 §3`); см. §8.3 о поле `alpha`. Запомнить индексы и `n` в
   `points`.
4. Если есть предыдущая точка — 6 индексов: `(L0,R0,L1)`, `(R0,L1,R1)`.
5. Первая точка — только 2 вершины и входная шапка (ниже).
6. `-0.0` нормализуется в `+0.0` при записи вершины; `debug_assert` на
   конечность.

Шапки: полукруглый веер из `cap_segments` треугольников. Таблица
`CAP_UNIT: [(f32, f32); 9]` — константы единичной полуокружности в
исходнике (без `sin/cos`); поворот — умножения/сложения. Входная шапка
пишется при первой точке, выходная — на flush, радиус = ширина последней
точки.

`flush(out)` (вызывается хостом как `push(&[])` **до** `finish`):

1. Если `pending` не сброшен — нарисовать круг (см. ниже) и закончить.
2. Если `taper_out > 0`: для всех точек с
   `d > total_d - taper_out * size` ширина умножается на
   `smoothstep((total_d - d) / (taper_out * size))`; позиции `L`/`R` и
   поле `width` перезаписываются через `out.vertices_mut()` по
   сохранённым индексам (`L = p + n * w/2`, `R = p - n * w/2`).
3. Выходная шапка по последней нормали; радиус — уже утончённая ширина
   последней точки.
4. `flushed = true`; вернуть `FrameStats`.

Штрих из одной точки: `pending` не сброшен, flush рисует полный круг —
веер из `2 * cap_segments` треугольников вокруг точки с радиусом
`max(width(p, 0)/2, MIN_WIDTH/2)` (центр + `2*cap_segments` вершин).
Пустой штрих (ноль сэмплов) flush ничего не пишет и возвращает
`vertex_count == 0`.

`finish`:

- без `flush` → `BrushError::Internal { code: 1 }` (хост обязан позвать
  `push(&[])`);
- иначе `BrushResult { bounds, sample_count, vertex_count }`.
- `bounds` — AABB всех вершин, посчитанный при эмиссии (не по сэмплам).

`restyle` в M2 не реализуется (default — `Unsupported`).

### 3.4 Числа, порядок операций, детерминизм

- Все вычисления — `f32`; накопление длины `d` — `f64` (иначе десятки
  тысяч точек теряют точность). Оба формата IEEE-754 детерминированы для `+ - * /`.
- Только `+ - * /` и `math::sqrt` (`libm::sqrtf` с
  `default-features = false`, без фичи `arch`). `sin/cos/pow/exp`,
  `mul_add`, `to_radians` запрещены: clippy `disallowed-methods` +
  golden-канарейка на контракцию FMA (§5).
- Порядок операций фиксирован формулами выше; компилятор не имеет права
  менять ассоциативность. `target-cpu=native` и `target-feature` не
  используются (`design/42 §2.5 п.5`).
- Нормализация: `-0.0 → +0.0` при записи `Vertex`; `NaN`/`Inf` не могут
  попасть в геометрию, потому что вход провалидирован, а все делители
  защищены (`L == 0`, `dt == 0`).
- Батч-инвариантность: состояние (`pending`, `path`, `carry`, `d_prev`,
  `total_d`, `last_w`, `prev_t`, `prev_raw`) переносится между `push`;
  никакого lookahead за пределы батча нет.

### 3.5 Отказы

| Ситуация | Ответ |
|---|---|
| `NaN`/`Inf` в `Sample`, `_reserved != 0` | `BadParams` |
| `t_micros` убывает | `BadParams` |
| > `MAX_STROKE_SAMPLES` | `LimitExceeded { limit: "stroke_samples" }` |
| > `MAX_POINTS` | `LimitExceeded { limit: "stroke_length" }` |
| переполнение `GeometryBuf` | `BufferFull` (частичная геометрия; хост её выбрасывает) |
| `finish` без flush | `Internal { code: 1 }` |
| `abort` | освобождение состояния, `out` не трогается |
| повторный `finish` | невозможно: `finish(self: Box<Self>)` |

После `BadParams`/`LimitExceeded`/`BufferFull` штрих считается
испорченным: хост вызывает `abort` и не коммитит `ChangeSet`.

### 3.6 `CostHint` и `FrameStats`

```rust
#[repr(C)] pub struct FrameStats { pub vertices_appended: u32, pub cpu_micros: u32 } // 8
#[repr(C)] pub struct CostHint {
    pub ns_per_sample: u32, pub max_samples_per_call: u32,
    pub restyle_is_cheap: bool, pub allocates_in_push: bool,
} // 12
```

`cpu_micros` заполняет **хост**: плагин не читает часы (I3), поэтому
кисть всегда возвращает 0, а `fastform-ffi` измеряет `push` и
перезаписывает поле. `size_of` обоих типов проверяется тестом.
`cost_hint` кисти: `ns_per_sample = 250`, `max_samples_per_call = 480`,
`restyle_is_cheap = false`, `allocates_in_push = false`.

## 4. T0-путь и измерения

### 4.1 Путь вызова

```
UITouch/coalesced ──► Swift: [FfSample] ──► ff_stroke_push (один вызов на событие)
                                              │
                                              ├─ BrushStroke::push (прямой вызов трейта, без WASM)
                                              ├─ Instant::now вокруг вызова (ffi)
                                              └─ GeometryBuf → FfGeometryView (borrowed)
```

- Никакого WASM в M2: `wasmi` не инстанцируется, T2/T3 появятся в M6.
- Один вызов `push` на батч; per-point вызовов нет (I1). Батч — все
  coalesced touches с прошлого события; на 120 Гц это 2 точки, на 240 Гц —
  до 4, худший случай бенчмарка — 480.
- `ff_stroke_push` копирует `FfSample` (32 Б) в `Sample` (одна `memcpy`-
  совместимая структура) и вызывает трейт. Никаких аллокаций на точку.
- `ff_stroke_geometry` отдаёт заимствованный вид на вершины/индексы
  активного штриха; действителен до следующего `push`/`finish`/`free`.
  Swift не освобождает память.
- `ff_stroke_finish` возвращает canonical-CBOR `ChangeSet` (один `Add`);
  Swift применяет его через `ff_doc_apply`. Это единственный путь мутации
  документа и единственный способ получить undo. Если `finish` вернул
  `vertex_count == 0` (пустой штрих), хост не коммитит набор.

### 4.2 Бюджет

| Метрика | Порог | Где | Уровень |
|---|---|---|---|
| `push`, 480 сэмплов | p99 ≤ 0.8 мс | устройство, CSV демо | L5, гейт M2 |
| `push`, 480 сэмплов | p50/p95/p99, без гейта | `aarch64-apple-darwin`, `xtask bench` | L4, advisory |
| сборка кадра, 1k штрихов | p99 ≤ 2 мс | хост, advisory | L4, калибровка |
| перестройка R-tree, 10k объектов | p99 ≤ 5 мс | `core` bench, advisory | L4, калибровка |
| e2e перо → стекло | p95 ≤ 20 мс, p99 ≤ 33 мс | устройство, Instruments | M5, не M2 |

Порог `0.8 мс` — из `plan/50 §4` и `design/41 §2`; остальные числа —
гипотезы калибровки M2, они не гейтят merge и уточняются по первому CSV.

### 4.3 Что и как измеряется

`xtask bench push` (новый подкомандой, `xtask/src/bench.rs`):

- синтетический поток: 100 штрихов × 100 `push` × 480 сэмплов, прогрев
  10 штрихов, `Instant` вокруг каждого `push`, N = 10 000 замеров;
- CSV: `run,target,stroke,push,samples,duration_ns` в
  `reports/bench/push_<target>.csv`;
- сводка: p50/p95/p99, min/max, число замеров; сравнение с
  `bench/baseline.toml` (по `design/44 §10`), расхождение — advisory;
- измеряется **только CPU внутри `push`**: без FFI-копии, без Metal, без
  композитора. Это ответ на «CPU push vs end-to-end»: бюджет M2 — CPU
  push; e2e измеряется отдельно и гейтится в M5.

Устройство: `fastform-ffi` пишет длительность каждого `push` в
`FfStroke`; Swift забирает её через `ff_stroke_last_push_ns` и пишет
`push.csv` в контейнер приложения (колонки те же). Рядом — `os_signpost`
interval вокруг `ff_stroke_push`, чтобы Instruments показывал тот же
интервал. E2E — `os_signpost` от `t_micros` сэмпла до `present`.

Воспроизведение без устройства: тот же Rust-код собирается под
`aarch64-apple-darwin` и гоняется на Mac (та же ISA, другой кэш/частота).
Это прокси, а не замена устройству: числа хоста пишутся в отчёт с
пометкой «proxy», гейт M2 — только устройство. `x86_64` и `wasm32` для
бюджета не используются (другая ISA/интерпретация).

## 5. Golden-геометрия

### 5.1 Что хешируется

```
geometry_digest = BLAKE3(
    "fastform/geometry/v1" ||
    u32le(vertex_count) || vertices_le ||
    u32le(index_count)  || indices_le
)
```

`vertices_le` — по 24 байта на вершину в порядке полей `Vertex`
(`pos.x, pos.y, width, uv.x, uv.y` — f32 LE; `color` — u32 LE), без
padding. `indices_le` — u32 LE. Явная сериализация, а не `memcpy`
`repr(C)`: байты не зависят от выравнивания и будущих полей. `-0.0`
нормализуется до хеша; `NaN` в геометрии невозможен (§3.4).

Сравниваются **полные массивы** вершин и индексов, а не только хеш: при
расхождении тест печатает первое отличие (индекс вершины, поле, биты) —
иначе отладка кросс-таргетного дрейфа невозможна.

### 5.2 Формат фикстуры `.ffgeom` v1

```
magic             [8]   = "FFGEOM" 0x00 0x01
name_len          u32le, name bytes (UTF-8)      // сценарий, не brush id
brush_id_len      u32le, brush_id bytes (UTF-8)
brush_version     u16le × 3 (major, minor, patch)
style.size        f32le                          // StrokeStyle целиком:
style.color       u32le                          // без него replay
style.opacity     f32le                          // неоднозначен
extra_len         u32le, extra bytes              // StrokeStyle.extra
params_len        u32le, params CBOR bytes        // BrushParams.extra
batch_size        u32le                 // как резать samples при прогоне
sample_count      u32le, samples[32]    // 6 × f32le + u64le, без padding
vertex_count      u32le, vertices[24]   // 5 × f32le + u32le, без padding
index_count       u32le, indices[u32le]
digest            [32]                  // BLAKE3 по §5.1
```

`name` и полный `StrokeStyle` — часть v1: сценарий нужен для диагностики, а
без стиля `replay` не может восстановить кисть. Это зафиксировано здесь,
чтобы байты, которые подпишет человек, совпадали с описанием. `Sample` и
`Vertex` пишутся полями, а не `memcpy` `repr(C)`, поэтому padding в формат не
попадает.

Все целые — LE на любой платформе. Фикстуры лежат в
`golden/inputs/geometry/*.ffgeom`, вкомпилированы через `include_bytes!`
(wasm-тест не читает ФС), покрыты `golden/manifest.blake3`. Добавление
фикстуры требует `xtask golden bless` и подписи человека — как любая
golden-данные (`design/42 §4.3`).

Сценарии (минимум):

1. `pressure_ramp` — 480 сэмплов, давление 0→1, один батч.
2. `batch_split` — тот же вход, батчи 1/7/32/весь; геометрия совпадает с
   (1) побайтово (property-тест, не отдельная фикстура).
3. `taper_both` — входная и выходная фаски на коротком штрихе.
4. `sharp_turn` — угол 150°, документированный залом ленты (без miter).
5. `degenerate` — повторяющиеся точки, нулевая длина, штрих-точка.
6. `width_clamp` — давление 1 и `size`, упирающийся в `max_width`.
7. `long_stroke` — 10 000 сэмплов, проверка `MAX_POINTS` и `f64`-длины.
8. `fma_canary` — значения, различимые при контракции `a*b+c`; ловит
   `mul_add`/FMA-дрейф между x86_64 и aarch64.

### 5.3 Кросс-таргетная матрица

Golden-тест — интеграционный тест `fastform-conformance`
(`tests/golden_geometry.rs`), dev-зависимости на `core`, `render`,
`plugins/brush-pencil`; это не нарушает правило «conformance → всё только
dev-dependencies» (`design/42 §2.3`).

| Target | Сборка | Запуск | Что доказывает |
|---|---|---|---|
| `aarch64-apple-darwin` | `cargo test -p fastform-conformance --test golden_geometry` | нативно | базовая линия, целевая ISA |
| `x86_64-apple-darwin` | то же с `--target x86_64-apple-darwin` | Rosetta 2 | вторая ISA, другой FPU-контекст |
| `wasm32-wasip1` | то же с `--target wasm32-wasip1` | `wasmtime` как runner | переносимость в WASM-семантику |

`wasm32-wasip1` — std-таргет; `.cargo/config.toml` получает
`[target.wasm32-wasip1] runner = "wasmtime"`, версия `wasmtime` пинится в
`.config/tool-versions.toml` и проверяется `xtask doctor`. `x86_64-apple-darwin` добавляется в `rust-toolchain.toml`
(защищённый путь; изменение — часть M2, не ослабление гейта). Rosetta
ставится человеком (`softwareupdate --install-rosetta`), если её нет.

Тест печатает по строке на фикстуру:
`GEOMETRY target=<t> fixture=<name> digest=<hex>`. Задача
`xtask golden-cross` запускает три команды, парсит строки и требует
совпадения дайджестов; расхождение — ошибка с указанием target/fixture.
Один и тот же `.ffgeom` — эталон для всех трёх целей.

### 5.4 NaN/Inf и float-политика

- Вход: `NaN`/`Inf` в `Sample` → `BadParams` на границе (FFI/`push`),
  канонизация не нужна, потому что значение отвергается
  (`design/42 §10`, решение 10).
- Выход: геометрия обязана быть конечной; `debug_assert` + golden.
- `-0.0` нормализуется при записи вершины; denormals сохраняются (тест с
  субнормальной шириной в `width_clamp` ловит flush-to-zero).
- Контракция FMA: Rust не включает её по умолчанию; `fma_canary` падает,
  если она появилась. `mul_add` запрещён clippy в `math`/`core`/`api`/
  `plugins`.
- `libm` собирается без фичи `arch` (`default-features = false`), поэтому
  `sqrtf` — один и тот же софтверный путь на всех целях. Это проверяется
  golden-матрицей, а не доверием к crate.

## 6. Демо на iPad

### 6.1 Архитектура оболочки

```
FastFormApp (SwiftUI)
 └─ CanvasScreen
     ├─ MetalCanvasView: UIView + CAMetalLayer
     │    ├─ CAMetalDisplayLink (iOS 17+), preferred 60…120, preferred 120
     │    ├─ Renderer (Metal): один pipeline Solid, MSAA 4x, blending
     │    └─ StrokeInput: touchesBegan/Moved/Ended/Cancelled + coalescedTouches
     ├─ DocBridge: обёртка FFI (ff_doc_new/apply/undo/redo/scene/stroke)
     └─ PushLog: CSV длительностей push + os_signpost
```

- SwiftUI — только оболочка и тулбар (Undo, Redo, Export CSV); канва —
  `UIViewRepresentable` поверх `MetalCanvasView` (`design/43 U8`).
- Metal: `CAMetalLayer`, 3 буфера в полёте, семафор; `CAMetalDisplayLink`
  с `preferredFrameRateRange(minimum: 60, maximum: 120, preferred: 120)`;
  если `CAMetalDisplayLink` недоступен (старый симулятор), fallback —
  `CADisplayLink` на 60 Гц.
- Pipeline: vertex stride 24, атрибуты `pos float2 @0`, `width float @8`,
  `uv float2 @12`, `color uchar4 @20 normalized`;
  `cullMode = .none`; blending `srcAlpha / oneMinusSrcAlpha`; MSAA 4x с
  resolve в drawable. Шейдер: `p_view = m * p_doc`,
  `p_ndc = (p_view / viewport) * 2 - 1`, `p_ndc.y = -p_ndc.y`.
- Никаких GPU-типов в Rust: Metal видит только `FfVertex`/`FfDrawBatch`
  из C-заголовка.

### 6.2 Ввод и координаты

- `touchesMoved` → `event.coalescedTouches(for:)`; predicted touches в M2
  **не** используются (решение: измеряются отдельно, включаются в M5).
- `Sample.x/y` — в пространстве документа (pt, Y вниз). M2: камера
  фиксирована, страница 1024×1366 pt центрирована; экран→документ —
  обратная той же `Mat2x3`, что у рендера. Панорамирования/зума нет.
- `pressure = touch.force / touch.maximumPossibleForce` для пера; `1.0`
  для пальца и симулятора.
- `tilt_x = sin(altitudeAngle) * cos(azimuthAngle)`,
  `tilt_y = sin(altitudeAngle) * sin(azimuthAngle)` — в радианах; кисть
  M2 их не использует (`tilt_gain = 0`), но они пишутся в `Sample`.
  `sin/cos` считает Swift, не Rust.
- `t_micros = (touch.timestamp - t0) * 1e6`, `u64`; строго неубывающее:
  если `<= prev`, используется `prev + 1`.
- `_reserved = 0.0` всегда; `FfSample` и `Sample` совпадают по layout,
  проверяется `MemoryLayout<FfSample>.stride == 32` при старте и
  `_Static_assert` в C-заголовке.

### 6.3 Поток кадра

1. Касание → батч `FfSample` → `ff_stroke_push` (main thread, ≤ 0.8 мс).
2. `ff_stroke_geometry` → заимствованные вершины активного штриха →
   отдельный vertex/index buffer → draw последним (поверх документа).
3. `touchesEnded` → `ff_stroke_flush` → `ff_stroke_finish` → ChangeSet
   CBOR → `ff_doc_apply` → `ff_scene_build` (перестройка кэша) →
   активный буфер очищается.
4. Undo/Redo → `ff_doc_undo`/`ff_doc_redo` → `ff_scene_build`.
5. Коммит пересобирает меш штриха из сохранённых сэмплов (повторный
   `create`+`push`+flush) — это холодный путь; передача уже готового
   активного меша в кэш — оптимизация M3, не требование M2.
6. `ff_scene_build` вызывается только при смене `generation` или размера
   viewport, не каждый кадр.

### 6.4 Приёмка демо

| Критерий | Как проверяется | Кто |
|---|---|---|
| Сборка симулятора без предупреждений | `mise run ios-build --sdk simulator` (`xtask ios` → `xcodebuild`) | агент |
| Штрих рисуется, Undo убирает, Redo возвращает | 20 штрихов, 20 undo, 20 redo; скриншоты в отчёт | агент (симулятор) |
| 5 минут рисования без падений и утечек | Instruments Allocations, скриншот | агент |
| `push` p99 ≤ 0.8 мс на 480 сэмплах | `push.csv` с устройства, p99 по всем замерам | человек |
| 60 с рисования без пропущенных кадров | Metal System Trace, `os_signpost` | человек |
| Сборка и запуск на устройстве | Personal Team, профиль 7 дней | человек |

Не-цели демо: панорамирование, зум, ластик, палитра, сохранение файла,
PencilKit, предикция, текстуры, AA, несколько документов, фон приложения
(background), поворот экрана.

## 7. Карта файлов и границы

### 7.1 Крейты и рёбра

Добавляются рёбра, разрешённые `design/42 §2.3`:

```
core      → api, math          (уже есть)
render    → api, math          (новый крейт)
plugins/brush-pencil → api, math
ffi       → api, core, render, compose   (compose даёт реестр кистей)
conformance (dev-deps) → core, render, plugins/brush-pencil
```

`plugins` убирается из `exclude` корневого `Cargo.toml` и входит в
`members`; `compose` получает зависимость на `fastform-plugin-brush-pencil`
и отдаёт `brush_engine(id) -> Option<&'static dyn BrushEngine>`. Прямого
ребра `ffi → plugins` нет: реестр — в `compose`.

Запрещено: `render → core/compose/plugins/ffi`; `plugins → core/render/
compose/ffi`; `core → render/plugins`; `api → render/core`; GPU-крейты в
любом месте; `cfg(target_*)` в `api/math/core/render/compose/plugins`
(`design/42 §2.5 п.4`). Адаптер (кэш мешей, сцена, коммит штриха) живёт в
`fastform-ffi` и только секвенирует вызовы: `compose::brush_engine` →
`create` → `push` → `finish` → `MeshBuilder` → `render::build`. Если
адаптер превысит ~300 строк логики, он выделяется в `fastform-host` в M3,
а не размазывается по `ffi`.

### 7.2 Файлы

```
crates/fastform-api/src/
  brush.rs            # BrushEngine/BrushStroke/BrushParams/FrameStats/CostHint/GeometryBuf
  order.rs            # OrderKey::append_after/between, алфавит base-62
crates/fastform-core/src/
  document.rs         # Document, DocView, инварианты
  index.rs            # BoundsIndex, STR, query
  history.rs          # History, undo/redo, группировка
  apply.rs            # Txn, проверки, инверсия (расширение M1)
crates/fastform-render/src/
  lib.rs
  mesh.rs             # Mesh, MeshBuilder, Frame, DrawBatch
  cache.rs            # MeshCache, MeshKey, LRU
  scene.rs            # build: обход дерева, батчи, z-order
crates/fastform-ffi/src/
  stroke.rs           # FfStroke, begin/push/flush/finish/geometry/abort/free
  scene.rs            # ff_scene_build, FfGeometryView, активный штрих
  query.rs            # ff_doc_query, ff_doc_new, маппинг ошибок
crates/fastform-conformance/src/
  geometry.rs         # .ffgeom, digest, replay
  bench.rs            # синтетический push-поток, CSV
crates/fastform-conformance/tests/
  golden_geometry.rs  # кросс-таргетный golden
  push_bench.rs       # #[ignore], xtask bench
  z_order.rs          # D3: порядок объектов и батчей
plugins/brush-pencil/
  plugin.toml         # id com.fastform.brush.pencil, api_level 1, tier core
  layout.toml         # слои для xtask plugin check
  src/lib.rs          # сборка слоёв
  src/contract.rs     # impl BrushEngine/BrushStroke, разбор params CBOR
  src/domain/mod.rs
  src/domain/params.rs
  src/domain/filter.rs    # сглаживание и передискретизация
  src/domain/taper.rs
  src/domain/tess.rs      # лента, шапки, индексы
  src/domain/stroke.rs    # состояние и буферы (не персистентное)
  src/domain/tests.rs
  tests/contract.rs
  tests/integration.rs
apps/ios/project.yml
apps/ios/Sources/App/FastFormApp.swift
apps/ios/Sources/Canvas/CanvasScreen.swift
apps/ios/Sources/Canvas/MetalCanvasView.swift
apps/ios/Sources/Canvas/Renderer.swift
apps/ios/Sources/Canvas/StrokeInput.swift
apps/ios/Sources/Bridge/FastForm.swift
apps/ios/Sources/Bridge/SampleMapping.swift
apps/ios/Sources/Diag/PushLog.swift
apps/ios/Bridging/FastForm-Bridging-Header.h
contracts/ffi/fastform.h          # генерируется cbindgen, коммитится
golden/inputs/geometry/*.ffgeom
bench/baseline.toml
reports/bench/                    # CSV, не golden
xtask/src/bench.rs                # push/compare
xtask/src/ios.rs                  # ios build/run
```

`apps/ios` — вне Cargo; сборка Rust-библиотеки — `mise run ios-build` →
`xtask ios build`, который вызывает `cargo build -p fastform-ffi
--target aarch64-apple-ios-sim|aarch64-apple-ios --release` и копирует
`.a` в проект. Прямой `cargo` из Xcode-скрипта запрещён правилом
`AGENTS.md`.

### 7.3 C ABI, добавляемый в M2

Правила `design/45 §10` не меняются: владение, коды, потоки, паника.
Добавляются только функции; существующие сигнатуры не трогаются.

```c
typedef struct FfStroke FfStroke;
typedef struct FfBrushParams { float size, opacity; uint32_t color, reserved; } FfBrushParams; // 16
typedef struct FfVertex { float x, y, width, u, v; uint32_t color; } FfVertex; // 24
typedef struct FfSample { float x, y, pressure, tilt_x, tilt_y, reserved; uint64_t t_micros; } FfSample; // 32
typedef struct FfDrawBatch { uint32_t index_start, index_count, z, pipeline; } FfDrawBatch;
typedef struct FfGeometryView {
    const FfVertex* vertices; size_t vertex_count;
    const uint32_t* indices;  size_t index_count;
    const FfDrawBatch* batches; size_t batch_count;
    float bounds_xywh[4];
} FfGeometryView;

FfStatus ff_doc_new(const uint8_t document_id[16], uint64_t actor,
                    uint64_t next_seq, uint64_t next_op, FfDoc** out);

FfStatus ff_stroke_begin(const FfBrushParams* params, const uint8_t* extra,
                         size_t extra_len, uint64_t seed, FfStroke** out);
FfStatus ff_stroke_push(FfStroke*, const FfSample* samples, size_t count);
FfStatus ff_stroke_flush(FfStroke*);                 /* push(&[]) */
FfStatus ff_stroke_geometry(const FfStroke*, FfGeometryView* out); /* borrowed */
uint64_t ff_stroke_last_push_ns(const FfStroke*);
FfStatus ff_stroke_finish(FfDoc*, FfStroke*, uint8_t* cs_buf, size_t cap,
                          size_t* written);
void     ff_stroke_abort(FfStroke*);
void     ff_stroke_free(FfStroke*);

FfStatus ff_scene_build(FfDoc*, const float view_xywh[4], FfGeometryView* out);
void     ff_scene_invalidate(FfDoc*);

FfStatus ff_doc_query(FfDoc*, const float rect_xywh[4], FfObjId* out,
                      size_t cap, size_t* count);
```

`FfSample`/`FfVertex`/`FfObjId` — это `api::Sample`/`api::Vertex`/`api::ObjId`,
экспортированные cbindgen с префиксом `Ff` (`[export] prefix = "Ff"`), а не
дублирующие структуры: расхождение layout ловится `_Static_assert` в
заголовке и тестом `size_of` в `api`.

`ff_stroke_begin` получает общие параметры (`size`, `opacity`, `color`) и
CBOR `extra`; `FfStroke` владеет копией `Sample` (предвыделенные
`MAX_STROKE_SAMPLES`), поэтому `push` не аллоцирует. `ff_stroke_finish`
принимает документ явно: хендл не хранит указатель на `FfDoc`, чтобы
освобождение документа не оставляло висячий указатель.

`ff_doc_new` — единственный способ создать документ в M2: `document_id`,
`actor`, `next_seq`, `next_op` приходят от хоста, ядро не читает часы и не
генерирует случайность. `ff_stroke_finish` пишет `ChangeSet` в буфер
вызывающего; при нехватке — `BufferFull` и требуемый размер в `written`,
ничего не записав (`design/45 §10`). `ff_scene_build` отдаёт
заимствованный вид, действительный до следующей мутации документа или
`ff_scene_build`; вызывающий не освобождает. Заголовок генерируется
cbindgen, `codegen --check` обязателен; C-smoke расширяется созданием
документа, штрихом, сценой, undo.

### 7.4 Что не протекает в `api`

GPU/Metal/WebGPU/`CAMetalLayer`, `DrawBatch`, `Mesh`, `Frame`, кэш,
`FfStroke`, `ObjId`-генерация для плагинов (её нет), парсинг `extra`
ядром, CBOR-схема кисти, координаты экрана. `GeometryBuf` — протекает
осознанно: он часть трейта кисти и не содержит GPU-типов.

## 8. Противоречия, риски, вопросы

### 8.1 Противоречия в существующих документах

| Где | Что | Решение M2 |
|---|---|---|
| `design/45 §3` (стр. 190–196) и `design/41 §6.1`: `Vertex` объявлен 24 Б, но поля `pos[2] + width + alpha + uv[2] + color` дают 8+4+4+8+4 = **28 Б** | `size_of::<Vertex>() == 24` из C1 (`design/45 §13`) невыполним; ABI, golden и Metal-layout зависят от размера | Рекомендация: убрать `alpha` (opacity живёт в байте A `Color`, который уже RGBA8) и оставить 24 Б: `pos[2] + width + uv[2] + color`. Это правка поля до подписи C1; альтернатива — зафиксировать 28 Б и переписать C1/ABI. Вопрос человеку (§8.3 п. 1) |
| `design/45 §1` (стр. 41) и `design/42 §2.2` (стр. 96): `GeometryBuf` в `render`; `design/45 §6` (стр. 539) и `design/41 §6.1` используют его в трейте кисти | Плагин не может зависеть от `render` (`design/42 §2.3`) | `GeometryBuf` живёт в `api`; `render` владеет `Mesh`/`DrawBatch`/кадром |
| `design/45 §2.1`: счётчики начинаются с 2; `§4.1`: `next_counter` начинается с 1 | Внутреннее противоречие 45 | Счётчики с 2; `NONE.counter = 1` |
| `design/45 §8.1`: «z-order задаёт `index`» | Поля `index` в формате нет; z-order — `pos` (`§4.3`) | `pos` — единственный источник порядка; текст §8.1 устарел |
| `design/45 §5`: `StrokeSamples` «хвост или полная замена — объявлено флагом» | Флага в `PayloadPatch::StrokeSamples(Vec<Sample>)` нет | M2: всегда полная замена |
| `design/45 §5`: `Op::Ext` хранит данные плагина | В документе (`§8.1`) нет места для `ext` | M2: `ext` в памяти и undo; в формат добавляется аддитивная карта `ext` до M6 (ADR) |
| `design/41 §7.1`: `ChangeSet { base_gen, Op::Reorder { index } }` | Противоречит замороженному v1 `design/45 §5` | Действует `design/45`; §7.1 — история |
| `design/41 §7.3`: `ObjId` — `u64`, поколение в старших битах | Противоречит `design/45 §2.1` (128 бит) | Действует `design/45` |
| `plan/56` Task 2: `ActorId` 0..=0xFFFE, счётчик < 2^48 | Противоречит `design/45 §2.1` (ActorId u64, счётчик ≥ 2) | Дефект M1-плана; действует `design/45`, тест M1 нужно исправить |
| `plan/56` Task 5: `Document::children -> Vec<ObjId>` | Контракт `DocView::children -> &[ObjId]`; аллокация на вызов | `&[ObjId]`; отдельного `Vec`-метода нет |
| `design/41 §6.1`: `FrameStats.cpu_micros` возвращает плагин | I3 запрещает плагину читать часы | Поле заполняет хост; кисть возвращает 0 |
| `design/42 §2.2`: `members = ["crates/*", "plugins/*", "xtask"]` | Корневой `Cargo.toml` M0 исключает `plugins` | M2 добавляет `plugins/*` в `members`, убирает из `exclude` |
| `design/44 §3`: скелет плагина включает `host.rs`, `ui.rs`, `state.rs` | У T0-кисти нет хоста, панели и персистентного состояния | Слои `contract`/`domain`; `stroke.rs` вместо `state.rs`; отклонение по `design/44 §13` |
| `design/45 §6`: `finish` не пишет геометрию | Хвост выходной фаски некуда вывести | Хост зовёт `push(&[], out)` перед `finish`; `finish` без flush — `Internal` |
| `design/45 §10`: ABI знает только документ | Демо требует штрих и сцену | Функции добавляются по правилам §10; сигнатуры M1 не меняются |
| `design/42 §2.3`: `conformance` зависит от всего только в dev | Кросс-таргетному golden нужен исполняемый бинарь | Golden — интеграционный тест `conformance/tests`, dev-deps; bin нет |
| `design/43 §3`: M2 включает golden на `x86_64` | `rust-toolchain.toml` M0 не содержит `x86_64-apple-darwin`, `mise` — `wasmtime` | M2 добавляет target и пин `wasmtime = 50.0.1` в `.config/tool-versions.toml`, который сверяет `xtask doctor`; это не ослабление гейтов |
| `design/46 §5.2` (ранняя редакция): формат без `name` и `StrokeStyle` | `replay` неоднозначен без стиля, а сценарий не идентифицируется | v1 пишет `name` и полный `StrokeStyle` перед `params`; §5.2 обновлён, байты фиксируются по нему |

### 8.2 Решения, принятые здесь

- `Vertex` — 24 Б: `alpha` уходит в байт A `Color` (см. §8.3 п. 1).
- `GeometryBuf` — в `api`; `Mesh`/`DrawBatch`/`Frame` — в `render`.
- Свой STR R-tree с полной перестройкой и мировыми AABB; без `rstar`.
- `Remove` каскаден; `Add` поверх надгробия разрешён только при
  совпадении `at`.
- История: шаблоны инверсий, до 256 наборов, группа жеста — одна единица
  undo, один суммарный `ChangeSet` на undo/redo; undo/redo не пишут
  историю и не очищают redo.
- `OrderKey` генерируется в `api` алгоритмом дробной вставки; алфавит
  base-62 фиксирован.
- Кисть: лента с причинной передискретизацией, сглаживание одной
  скоростно-зависимой alpha, полукруглые шапки, входная/выходная фаски;
  только `+ - * /` и `sqrt`; никаких аллокаций в `push`; лимиты
  `16 384` сэмплов и `32 758` точек.
- `push(&[])` — конец ввода и вывод хвоста; `finish` без flush — ошибка.
- `FrameStats.cpu_micros` заполняет хост.
- Golden: `.ffgeom` с полными массивами вершин/индексов и BLAKE3;
  кросс-таргетный прогон — `cargo test` на трёх целях, `wasmtime` как
  runner; `x86_64` — через Rosetta.
- Бенчмарк: CPU `push` только; устройство — гейт, хост — прокси/advisory;
  CSV и baseline.
- Адаптер штриха/сцены — в `ffi`, реестр кистей — в `compose`; новый
  крейт не вводится.
- ABI расширяется `ff_doc_new`, `ff_stroke_*`, `ff_scene_*`,
  `ff_doc_query` по правилам `design/45 §10`.

### 8.3 Вопросы к человеку

1. **`Vertex`: решено 24 байта.** `alpha` убран из `Vertex`; прозрачность
   живёт в байте A `Color` (`RGBA8`). C1, stride Metal, `.ffgeom` и
   C-заголовок — 24 байта. Отдельного вопроса человеку больше нет.
2. **Rosetta 2 для `x86_64` golden.** Если на машине её нет, нужен
   `softwareupdate --install-rosetta` (действие пользователя, меняет
   систему). Без неё строка `x86_64` матрицы не выполняется; альтернатива
   — Linux-раннер, которого пока нет.
3. **Подпись golden.** Новые `.ffgeom` благословляет только человек
   (`xtask golden bless`, `GOLDEN_BLESS=human`). Без этого M2 не
   закрывается.
4. **Подпись C1 и границы M1.** `plan/56` не создаёт трейты `§6`
   (`BrushEngine`/`BrushStroke`/`GeometryBuf`), хотя `design/45 §6` уже
   объявляет их частью поверхности. Нужно решить: добавить их в M1 до
   подписи C1 или явно зафиксировать, что C1 подписывается без кисти и
   кисть входит в M2.
5. **Две семантики, которые уточняют `design/41`/`45`** и потому требуют
   явного согласия при заморозке: `push(&[])` как flush и
   `FrameStats.cpu_micros`, заполняемый хостом. Обе не меняют сигнатуры,
   но меняют контракт поведения.
6. **Лимиты M2:** 16 384 сэмплов на штрих, 256 наборов истории,
   `max_width = 4096` pt. Это продуктовые константы; они калибруются на
   первом реальном использовании и не должны попасть в формат документа.
7. **Устройство и подпись.** Сборка на iPad требует Personal Team и
   профиля на 7 дней; прогон и CSV — действие человека.

### 8.4 Риски

| Риск | Что ломается | Смягчение |
|---|---|---|
| FMA-контракция или `libm` с фичей `arch` | golden расходится на x86_64/aarch64 | `fma_canary`, `default-features = false`, три цели в гейте |
| Rosetta не установлена | нет строки `x86_64` в матрице | вопрос 2; до установки M2 не закрыт |
| `wasmtime` не запинен | wasm-прогон невоспроизводим | пин в `mise.lock`, версия в отчёте |
| Батч-инвариантность нарушена | геометрия зависит от частоты событий | property-тест 1/7/32/все; состояние только между `push` |
| Хост не зовёт `push(&[])` | нет хвоста, штрих выглядит обрезанным | `finish` → `Internal`; контрактный тест |
| R-tree перестраивается на каждый кадр | frame p99 растёт | перестройка только при `generation`/viewport; бенчмарк |
| Кэш мешей с слабым ключом | старые вершины после правки стиля | `MeshKey` включает transform/style/extra; тест инвалидации |
| Адаптер в `ffi` разрастается | «тонкий ffi» перестаёт быть правдой | предел ~300 строк; иначе `fastform-host` в M3 |
| `CAMetalDisplayLink` недоступен в симуляторе | демо не запускается | fallback `CADisplayLink` 60 Гц |
| Утечка/рост памяти на длинном штрихе | падение на устройстве | лимиты сэмплов/точек, `BufferFull`, Instruments |
| `x86_64` target в protected-файле | гейт целостности политики ругается | изменение — отдельным `infra`-коммитом, не ослабление |
| Штрих с острым углом «ломается» | визуальный дефект | документированный залом ленты; miter — M3 |
| `ff_doc_new` без sidecar | после перезапуска другой актор | M2 демо живёт один сеанс; sidecar — M3 store |

## 9. Приёмка M2 (машинная и человеческая)

| Проверка | Команда/артефакт | Кто |
|---|---|---|
| Инварианты и undo/redo | `cargo nextest run -p fastform-core` (1000 undo/redo) | агент |
| Golden-геометрия, 3 цели | `mise run golden-cross` (aarch64, x86_64, wasm32) | агент |
| D3: порядок и батчи | `cargo nextest run -p fastform-conformance --test z_order` | агент |
| `push` p99, прокси | `mise run bench-push` → `reports/bench/push_*.csv` | агент |
| Границы и линты | `mise run verify-l2` | агент |
| Сборка симулятора | `mise run ios-build --sdk simulator` | агент |
| Демо на симуляторе | скриншоты 20/20 undo/redo, 5 минут | агент |
| Демо на устройстве | `push.csv`, Metal System Trace, скриншоты | человек |
| Подпись golden | `xtask golden bless`, `GOLDEN_BLESS=human` | человек |

Числа в отчёт M2 идут только из CSV: «порог / факт / вердикт» и ссылка на
файл (`design/43 §5`). Пересказ чисел без артефакта не принимается.
