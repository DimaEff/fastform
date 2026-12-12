# M2: документ, рендер и кисть — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development
> (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use
> checkbox (`- [ ]`) syntax for tracking.

**Goal:** Реализовать объём M2 из `design/43 §3`: документ с деревом, z-order, надгробиями,
R-tree, `apply`/инверсией и undo/redo; `fastform-render` с мешами и `DrawBatch` без GPU-типов;
T0-кисть `brush-pencil`; T0-путь в `fastform-ffi`; golden-геометрию на `x86_64`/`aarch64`/
`wasm32`; бенчмарк `push` с CSV; демо штриха на iPad/симуляторе.

**Architecture:** `fastform-core` владеет документом и историей; `fastform-render` — только
производная геометрия кадра (`api` + `math`, без `core`); `plugins/brush-pencil` — чистая
математика кисти (`api` + `math`); `fastform-ffi` — единственный `unsafe`-адаптер, который
секвенирует `compose::brush_engine` → `create` → `push` → `flush` → `finish` →
`MeshBuilder` → `render::build`; `apps/ios` — SwiftUI-оболочка и Metal-канва. Мутация
документа всегда идёт одним путём: `ff_stroke_finish` → canonical-CBOR `ChangeSet` →
`ff_doc_apply`.

**Tech Stack:** Rust 1.100.0, edition 2024, resolver 3; `proptest` (256 кейсов на PR, 1024
ночью); `blake3`; `cbor2 =1.2` (alloc, `default-features = false`); `libm` без фичи `arch`;
`wasmtime` (пин в `mise.toml`/`mise.lock`); `xcodegen`; Xcode с iOS 17+ SDK. `apps/ios` вне
Cargo.

**Spec:** `design/46-m2-core-render-brush.md` — обязателен к прочтению перед каждой задачей;
при расхождении плана и спеки побеждает спека. Формы — `design/45-api-v0-shapes.md` (M1
заморожен). Что уже есть — `plan/56-m1-contract.md` (задачи 1–6 и 8). Проверки —
`design/42 §3`; объём и приёмка — `design/43 §3`.

## Prerequisites

### M1

- Задачи 1–6 и 8 `plan/56` влиты в `main`: `fastform-math`, `fastform-api`,
  канонический CBOR, `fastform-core::apply`, `fastform-compose` (манифест и
  реестр), `fastform-ffi` с C-smoke.
- Для задач 3–4 дополнительно нужен крейт `fastform-compose` из `plan/56` Task 6: реестр
  кистей живёт в `compose`, прямого ребра `ffi → plugins` нет (`design/46 §7.1`). Если
  Task 6 ещё не влит, Task 3 и 4 блокируются, а не создают второй реестр.
- `xtask plugin check` (слои `layout.toml`) из M1 работает на `plugins/brush-pencil`.
  Если проверки нет, Task 3 добавляет её первым шагом с self-test на засеянном обратном
  импорте; это единственная допустимая инфраструктурная работа внутри Task 3.

### Task 0b: расширить red-evidence exemption на M2

До Task 1:

- `NEW_CRATES` в `xtask/src/manifest.rs` расширяется `fastform-render`;
  `plugins/brush-pencil/**` получает `greenfield:`-исключение (путь
  отсутствовал на M2-базе, крейт явно в списке);
- тесты контура (`xtask/tests/**`) и harness
  (`crates/fastform-conformance/tests/**`) помечаются `tooling:`;
- M2-база для greenfield — M1-head SHA (записывается в Task 0b до первого
  коммита M2); `GREENFIELD_BASE` не меняется задним числом для M1;
- seeded-тесты на каждый новый случай; `mark-contract` и `check`
  используют один предикат.

Без Task 0b RED-команды вида «package not found» не станут валидным
red-evidence, и `test-manifest check` заблокирует M2.

### Контрактные пробелы M1, закрываемые до первой задачи

`design/46 §0` разрешает M2 дописать недостающее в M1. Проверить и закрыть до Task 1:

1. **`Vertex` — решено 24 байта.** `alpha` убран, прозрачность живёт в байте A
   `Color`; форма — `pos[2] + width + uv[2] + color`, stride Metal 24,
   `.ffgeom` 24 байта. Вопрос закрыт до Task 1.
2. **`GeometryBuf` host API.** `design/45 §6` перечисляет только `push_vertex`,
   `push_index`, `vertices_mut`, `capacity`, `used`; `render` и `ffi` нужны
   `GeometryBuf::new(&mut [Vertex], &mut [u32])`, `clear()`, `vertices()`, `indices()`.
   Task 1 добавляет их в `crates/fastform-api/src/brush.rs`; тест —
   `crates/fastform-api/tests/geometry_buf.rs`, `red_status = not-applicable`
   (`reason: greenfield: host GeometryBuf accessors for M2`), потому что это контрактный
   тест формы, а не поведенческий.
3. **`OrderKey`.** M1 объявляет тип, но алгоритм `append_after`/`between` — часть контракта
   (`design/46 §1.2`). Он нужен `next_pos_after` и `Move`, поэтому живёт в Task 2, а не в
   Task 3; кисть порядок не генерирует.
4. **`math`.** Если M1 не дал `Mat2x3::compose`/`transform_point` и `Vec2`-арифметику,
   Task 2 добавляет матричные операции (R-tree), Task 3 — только `+ - *` и `math::sqrt`.
   Новых трансцендентных функций не появляется.
5. **Семантика `Remove`.** `design/45 §4.3` требует `Conflict` при удалении контейнера с
   живыми детьми; `design/46 §1.3` делает `Remove` каскадным. Действует `design/46`.
   Если M1-тест фиксирует `Conflict`, он меняется отдельным коммитом
   `test-change(m2): Remove контейнера каскаден` до Task 2. То же для теста, который
   ожидает у инверсии `Origin::Undo` на каждом `apply`: M2 хранит шаблон `Vec<Op>`.
6. **`SampleMode`.** `design/45 §5` объявляет `Append|Replace`, `design/46 §1.5` говорит,
   что `StrokeSamples` — всегда полная замена. M2 принимает оба значения и заменяет
   samples целиком; тест `stroke_samples_patch_replaces_regardless_of_mode` это фиксирует.
7. **Повторный `(actor, seq)`.** `design/45 §11.2` требует `AlreadyApplied` (no-op, не
   ошибка применения), `design/46 §1.5` пишет `Conflict`. M2: повтор уже применённого
   набора — `Ok` с пустой инверсией, `generation` не растёт; `seq` из будущего — `Conflict`.
8. **`BrushError::Internal`.** `design/45 §6` — tuple-вариант `Internal(u32)`;
   `design/46 §3.5` пишет `Internal { code: 1 }`. Действует замороженный tuple:
   `BrushError::Internal(1)`.

### Окружение и пины

- `rust-toolchain.toml` получает `x86_64-apple-darwin` (protected path — отдельный
  `infra`-коммит, не ослабление гейта). Rosetta ставит человек:
  `softwareupdate --install-rosetta`; без неё строка `x86_64` матрицы не выполняется.
- `mise.toml` получает `[tools]`: `wasmtime` и `xcodegen`; `mise.lock` коммитится.
  Версии фиксируются в `plan/milestones/M2.md`. `wasmtime` — единственный runner для
  `wasm32-wasip1` в `.cargo/config.toml`.
- Xcode: версия читается `xcodebuild -version` и записывается в отчёт Task 7; нужен iOS 17+
  SDK (`CAMetalDisplayLink`). `xcodegen --version` — туда же. Точные номера не выдумываются
  планом, а фиксируются командой.
- iPad UDID используется **только** в человеческом шаге Task 7/8 (устройство, Personal
  Team, `push.csv`). Агентские команды адресуют симулятор по имени, без UDID.

Один инфраструктурный коммит до Task 1:

```bash
rustup target add x86_64-apple-darwin
mise use wasmtime@latest xcodegen@latest   # пишет mise.toml + mise.lock
git add rust-toolchain.toml mise.toml mise.lock
git commit -m "infra(m2): таргет x86_64, wasmtime и xcodegen запинены" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

## Global Constraints

- Toolchain строго `1.100.0`, edition 2024, resolver 3, `Cargo.lock` в git, сборки с
  `--locked`. Все крейты наследуют `[workspace.lints]` (`[lints] workspace = true`);
  `clippy::pedantic` — warn, L2 запускает `-D warnings`.
- `fastform-api` и `fastform-math` — `#![no_std]`; `math` без `alloc`. `core`, `render`,
  `plugins` — std, но без `HashMap`/`HashSet` (порядок итерации). `conformance` — std:
  это harness с `Instant`/CSV, а не продуктовый крейт; `no_std` из M0 снимается явно.
- `unsafe_code = "deny"` в workspace; `#![forbid(unsafe_code)]` в каждом крейте, кроме
  `fastform-ffi`; в `ffi` — `#![allow(unsafe_code)]`, `#![deny(unsafe_op_in_unsafe_fn)]`.
- `cfg(target_os|target_arch|target_feature|target_pointer_width)` запрещён в `api`, `math`,
  `core`, `render`, `compose`, `plugins`; разрешён только в `ffi`, `wasm`, `store`,
  `apps/*`. Target для golden-строки приходит переменной `FASTFORM_TARGET`, а не `cfg`.
- Детерминизм: только `+ - * /` и `math::sqrt` (`libm` с `default-features = false`, без
  фичи `arch`). Запрещены `sin/cos/pow/exp`, `mul_add`, `target-cpu=native`,
  `target-feature`. `-0.0` нормализуется в `+0.0`; `NaN`/`Inf` отвергаются на входе;
  накопление длины — `f64`, геометрия — `f32`.
- Границы: `render → api, math`; `plugins → api, math`; `core → api, math`;
  `ffi → api, core, render, compose`. Запрещены `render → core/compose/plugins/ffi`,
  `plugins → core/render/compose/ffi`, GPU-крейты где-либо.
- Бюджеты: `push` 480 сэмплов — p99 ≤ 0.8 мс (гейт — устройство, хост — proxy/advisory);
  кадр 1k штрихов p99 ≤ 2 мс и R-tree 10k p99 ≤ 5 мс — advisory-калибровка. Лимиты:
  16 384 сэмплов/штрих, 32 758 точек, 256 наборов истории, 4096 ops/набор, 64 МиБ кэш
  мешей.
- Ошибки — типизированные коды; строк в error-позициях нет. `size_of`/`align_of` —
  тесты, а не комментарии.
- Один коммит на задачу; сообщение одной строкой по-русски + трейлер
  `Co-Authored-By: Claude Code <noreply@anthropic.com>`. Документы и отчёты — по-русски;
  код, комментарии и идентификаторы — по-английски.
- Тесты — inline-модули или `crates/<crate>/tests/*.rs`, `plugins/brush-pencil/tests/*.rs`;
  корневого `tests/` нет. Каждый новый тест регистрируется `xtask test-manifest generate`;
  правка теста после ревью — отдельный коммит `test-change`.
- Golden благословляет только человек: `GOLDEN_BLESS=human xtask golden bless`; в CI
  `bless` отказывает. `.ffgeom` и `golden/manifest.blake3` — golden-данные, не CSV.
- Числа в отчёт M2 идут только из CSV: «порог / факт / вердикт» и ссылка на файл
  (`design/43 §5`). Пересказ чисел без артефакта не принимается.

## Review Focus

Пять классов входа/отказа, на которых M2 вероятнее всего разойдётся со спекой. Каждый
закреплён тестом конкретной задачи; ревьюер без этого теста задачу не принимает.

| # | Класс | Как ломается | Где пойман |
|---|---|---|---|
| 1 | Батч-инвариантность кисти | состояние (`pending`, `carry`, `path`, `prev_t`) не переносится между `push`; разбиение 1/7/32/480 даёт разные байты | Task 3 `batch_split_does_not_change_a_byte` |
| 2 | Дрейф float: FMA, NaN, wasm | контракция `a*b+c`, `libm` с `arch`, разный `sin/cos`, `-0.0` в вершине; x86_64/aarch64/wasm32 расходятся | Task 5 `fma_canary_*`, `negative_zero_*`, `mise run golden-cross`; Task 3 `non_finite_sample_is_bad_params` |
| 3 | Устаревание R-tree | `apply` не пометил индекс грязным, `query` вернул старый AABB, порядок зависит от формы дерева | Task 2 `query_matches_linear_scan_after_every_step`; Task 1 `frame_is_byte_identical_for_the_same_document` |
| 4 | Undo поверх надгробий | `Remove` родителя не каскаден, инверсия добавляет ребёнка раньше родителя, `at`/`pos` не восстанавливаются, повторный `Remove` не `NotFound` | Task 2 `remove_parent_cascades_and_undo_restores_the_same_ids`, `thousand_random_undo_redo_steps_match_the_reference_model` |
| 5 | Владение и паника в FFI | заимствованный `FfGeometryView` переживает мутацию, `finish`/`free` дают double free, паника пересекает `extern "C"`, `BufferFull` пишет частичный CBOR | Task 4 `stroke_reaches_the_document_and_undo_removes_it`, `finish_reports_buffer_full_and_writes_nothing`, inline `panic_is_reported_as_poisoned` |

---

### Task 1: `fastform-render` — меши, кадр, батчи, кэш

**Files:**
- Create: `crates/fastform-render/Cargo.toml`, `src/lib.rs`, `src/mesh.rs`,
  `src/cache.rs`, `src/scene.rs`
- Create: `crates/fastform-api/tests/geometry_buf.rs`
- Modify: `crates/fastform-api/src/brush.rs` (host-доступ к `GeometryBuf`, если M1 его не дал)
- Modify: `xtask/src/checks/forbidden_api.rs` (добавить `fastform-render` и
  `fastform-core` в `GEOMETRY_CRATES`)
- Test: `crates/fastform-render/tests/mesh.rs`, `tests/frame.rs`, `tests/cache.rs`,
  `tests/support/mod.rs`

**Interfaces:**
- Consumes: `fastform_api::{Vertex, ObjId, ResourceId, DocView, GeometryBuf}`,
  `fastform_math::Rect`.
- Produces (точно по `design/46 §2.2–2.3`):

```rust
pub struct Mesh { pub vertices: Vec<Vertex>, pub indices: Vec<u32>, pub bounds: Rect }

pub struct MeshBuilder { /* private */ }
impl MeshBuilder {
    pub fn with_capacity(vertices: usize, indices: usize) -> Self;
    pub fn clear(&mut self);
    pub fn append_geometry(&mut self, g: &GeometryBuf<'_>) -> Result<(), MeshFull>;
    pub fn mesh(&self) -> &Mesh;
}

pub enum PipelineKind { Solid }

pub struct DrawBatch {
    pub pipeline: PipelineKind,
    pub texture: Option<ResourceId>,
    pub vertex_start: u32, pub vertex_count: u32,
    pub index_start: u32, pub index_count: u32,
    pub z: u32,
}

pub struct Frame {
    pub vertices: Vec<Vertex>, pub indices: Vec<u32>,
    pub batches: Vec<DrawBatch>, pub bounds: Rect,
}
pub const FRAME_VERTICES: usize = 262_144;
pub const FRAME_INDICES: usize = 393_216;
pub const FRAME_BATCHES: usize = 4_096;
impl Frame {
    /// Конструктор обязателен контракту переиспользования §2.2: кадр выделяется один раз.
    pub fn with_capacity(vertices: usize, indices: usize, batches: usize) -> Self;
    pub fn clear(&mut self);
}

pub trait MeshSource { fn mesh(&self, id: ObjId) -> Option<&Mesh>; }

pub fn build(frame: &mut Frame, doc: &dyn DocView, meshes: &dyn MeshSource,
             visible: &[ObjId]) -> Result<(), FrameFull>;

pub struct MeshFull;   // без полей: факт переполнения, не паника
pub struct FrameFull;  // без полей

pub struct StyleKey { pub size_bits: u32, pub color: u32, pub opacity_bits: u32 }
pub struct MeshKey {
    pub transform: [u32; 6], pub style: StyleKey,
    pub sample_count: u32, pub extra_hash: u64,
}
pub struct CacheEntry { pub key: MeshKey, pub mesh: Mesh, pub last_used: u64 }
pub struct MeshCache { /* private; бюджет 64 МиБ, BTreeMap<ObjId, CacheEntry> */ }
impl MeshCache {
    pub fn new(budget_bytes: usize) -> Self;
    pub fn get_or_build(&mut self, id: ObjId, key: MeshKey,
                        build: impl FnOnce(&mut MeshBuilder)) -> &Mesh;
    pub fn len(&self) -> usize;
}
```

- `MeshBuilder::append_geometry` не растёт: при нехватке — `MeshFull`, уже записанный
  префикс остаётся. `Mesh.bounds` — AABB добавленных вершин.
- `build` обходит дерево от `doc.root()` depth-first, дети — в порядке `doc.children`
  (`(pos, actor, counter)`), включает объект только если он есть в `visible` бинарным
  поиском. Родитель раньше детей. Соседние объекты с одинаковыми `pipeline` и `texture`
  сливаются в один `DrawBatch`; `z` — индекс первого объекта в порядке обхода.
- Кэш не знает про кисти: наполняется замыканием хоста. Инвалидация — сравнение
  `MeshKey`; вытеснение — LRU по `last_used`, порядок детерминирован `BTreeMap`.
- Никаких GPU/Metal/WebGPU/`CAMetalLayer` и `core` в крейте.
- `Mesh`, `Frame`, `DrawBatch`, `PipelineKind`, `MeshKey`, `StyleKey`, `MeshFull`,
  `FrameFull` — `Debug + Clone + PartialEq` (для тестов и кэша); `PipelineKind` и
  `DrawBatch` дополнительно `Eq`.

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-render/tests/frame.rs
#[test]
fn frame_is_byte_identical_for_the_same_document() {
    let doc = fixture_doc();                 // ROOT → parent → (child_a, child_b)
    let meshes = fixture_meshes(&doc);
    let visible = fixture_visible(&doc);     // отсортирован по ObjId, как core::query
    let mut a = Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, FRAME_BATCHES);
    let mut b = Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, FRAME_BATCHES);
    build(&mut a, &doc, &meshes, &visible).unwrap();
    build(&mut b, &doc, &meshes, &visible).unwrap();
    assert_eq!(vertices_bytes(&a.vertices), vertices_bytes(&b.vertices));
    assert_eq!(a.indices, b.indices);
    assert_eq!(a.batches, b.batches);
}

#[test]
fn equal_pipelines_merge_into_one_batch_in_tree_order() {
    let doc = fixture_doc_with_children_reversed_by_pos();
    let mut frame = Frame::with_capacity(FRAME_VERTICES, FRAME_INDICES, FRAME_BATCHES);
    build(&mut frame, &doc, &fixture_meshes(&doc), &fixture_visible(&doc)).unwrap();
    assert_eq!(frame.batches.len(), 1);
    assert_eq!(frame.batches[0].z, 0);
    assert_eq!(frame.batches[0].index_count, 18);       // 3 объекта × 6 индексов
    assert_eq!(first_vertex_x(&frame), expected_x_for_first_pos_key());
}
```

```rust
// crates/fastform-render/tests/mesh.rs
#[test]
fn mesh_builder_reports_mesh_full_instead_of_growing() {
    let mut builder = MeshBuilder::with_capacity(1, 0);
    let mut vertices = [vertex(0.0, 0.0), vertex(1.0, 0.0)];
    let mut indices = [];
    let mut g = GeometryBuf::new(&mut vertices, &mut indices);
    g.push_vertex(vertices[0]).unwrap();
    g.push_vertex(vertices[1]).unwrap();
    assert_eq!(builder.append_geometry(&g), Err(MeshFull));
}
```

```rust
// crates/fastform-render/tests/cache.rs
#[test]
fn mesh_cache_rebuilds_when_the_key_changes() {
    let mut cache = MeshCache::new(64 * 1024 * 1024);
    let a = cache.get_or_build(id, key(sample_count = 2), |b| append_line(b, 2)).clone();
    let b = cache.get_or_build(id, key(sample_count = 3), |b| append_line(b, 3)).clone();
    assert_eq!(a.vertices.len(), 2);
    assert_eq!(b.vertices.len(), 3);
    assert_eq!(cache.len(), 2);           // старый ключ не переиспользован
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-render --test frame`
Expected: FAIL — `package ID specification 'fastform-render' did not match any packages`.

Run: `cargo test -p fastform-api --test geometry_buf`
Expected: FAIL — `cannot find function 'new' for struct GeometryBuf` (если M1 не дал доступ).

- [ ] **Step 3: Implement**

`Cargo.toml`: `fastform-api` и `fastform-math` через `path`, `[lints] workspace = true`,
`#![forbid(unsafe_code)]`. `mesh.rs` — `Mesh`/`MeshBuilder`/`MeshFull`; `scene.rs` —
`Frame`/`DrawBatch`/`PipelineKind`/`MeshSource`/`build` по `design/46 §2.3–2.4`;
`cache.rs` — `MeshKey`/`StyleKey`/`CacheEntry`/`MeshCache` по `§2.3`. Порядок обхода и
слияние батчей — только от дерева, не от `visible`-порядка. `GeometryBuf` в `api`
получает `new`/`clear`/`vertices`/`indices`, если их нет.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-render`
Expected: PASS.

Run: `cargo run -q -p xtask -- verify --only forbidden_api`
Expected: ok (новый крейт без `HashMap`/`println`).

Run: `cargo run -q -p xtask -- verify --only cfg`
Expected: ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-render crates/fastform-api xtask .config/test-manifest.toml
git commit -m "feat(m2): крейт fastform-render — меши, кадр и кэш" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

### Task 2: `fastform-core` M2 — документ, R-tree, история, надгробия

**Files:**
- Create: `crates/fastform-core/src/index.rs`, `src/history.rs`
- Create: `crates/fastform-api/src/order.rs` (если M1 оставил только форму `OrderKey`)
- Modify: `crates/fastform-core/src/document.rs`, `src/apply.rs`, `src/lib.rs`,
  `crates/fastform-core/Cargo.toml` (dev-dependency `proptest`),
  `crates/fastform-api/Cargo.toml` (dev-dependency `proptest`),
  `crates/fastform-math/src/lib.rs` (`Mat2x3::compose`/`transform_point`, если их нет)
- Modify: `.config/test-manifest.toml` (через `xtask test-manifest generate`)
- Test: `crates/fastform-api/tests/order_key.rs`,
  `crates/fastform-core/tests/bounds_index.rs`,
  `crates/fastform-core/tests/tombstones.rs`,
  `crates/fastform-core/tests/history.rs`,
  `crates/fastform-core/tests/model_based.rs`,
  `crates/fastform-core/tests/atomicity.rs`

**Interfaces:**
- Consumes: `fastform_api::{ChangeSet, Op, Patch, FieldPatch, PayloadPatch, ObjectRecord,
  Payload, StrokePayload, ObjStamp, Precondition, Origin, TxId, Rect, Mat2x3, Sample,
  StrokeStyle, PluginRef, DocView, ResourceView, DocumentHeader, ActorId, ObjId, OrderKey,
  InvariantError}`.
- Produces (точно по `design/46 §1.1–1.6`):

```rust
pub struct Document { /* поля §1.1; BTreeMap/Vec, без HashMap */ }

pub struct StrokeCommit<'a> {
    pub brush: PluginRef,
    pub seed: u64,
    pub samples: &'a [Sample],
    pub style: &'a StrokeStyle,
    pub bounds: Rect,
}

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
impl DocView for Document { /* children -> &[ObjId], object -> &ObjectRecord, resources -> пустой ResourceView */ }

pub enum ApplyError {
    Denied, InvalidArgument, Unsupported, LimitExceeded { limit: &'static str },
    Internal, Cancelled, Poisoned, NotFound, Conflict, Malformed, BufferFull,
}

// index.rs — контракт ровно из четырёх методов §1.4
struct BoundsIndex { /* revision, nodes: Vec<Node>, entries: Vec<Entry>, root: Option<usize> */ }
impl BoundsIndex {
    fn mark_dirty(&mut self);
    fn rebuild(&mut self, state: &DocumentState);
    fn query_into(&self, rect: Rect, out: &mut Vec<ObjId>);
    fn len(&self) -> usize;
}

// history.rs
const HISTORY_LIMIT: usize = 256;
struct History { undo: Vec<HistoryEntry>, redo: Vec<HistoryEntry> }
struct HistoryEntry { applied: ChangeSet, inverse: Vec<Op>, group: TxId, of: TxId }
```

- `OrderKey`: `between(prev, next)`, `append_after(prev)`, алфавит base-62 в ASCII-порядке,
  длина ≤ 64; точный алгоритм — `design/46 §1.2`. `append_after` для `Add`,
  `between` для `Move`/`FieldPatch::Pos`.
- `apply`: порядок проверок и коммит — `design/46 §1.5` дословно; оверлей `Txn`, никакого
  клона документа. Инверсия — из before-значений оверлея; `Remove` каскаден post-order,
  инверсия — `Add` в обратном порядке. `Add` поверх надгробия разрешён только при
  `object.at == tombstone.at`; иначе `Conflict`.
- `undo`/`redo`: один суммарный `ChangeSet` на группу (`design/46 §1.6`); `Origin::Undo`/
  `Redo` не пишут историю и не очищают redo; `generation` растёт.
- `build_stroke_change`: единственное место выдачи `ObjId`, `pos`, `tx`, `lamport`, `pre`
  для штриха. `origin = Origin::Plugin(commit.brush.id.clone())` — payload создан кистью,
  а id/tx/lamport выдаёт хост (`design/45 §5`); это решение фиксируется тестом.
  `build_stroke_change` читает `next_seq`/`next_op`, но не инкрементирует их: инкремент
  делает успешный `apply`. Иначе `BufferFull`/`Conflict` на финише оставлял бы дыру в
  `seq` и нарушал `design/45 §5`.
- `debug_check` — восемь инвариантов `design/46 §1.7`; в release не вызывается.

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-api/tests/order_key.rs
proptest! {
    #[test]
    fn between_is_strict_and_stays_in_the_alphabet(a in key(), b in key()) {
        let (a, b) = ordered(a, b);
        let k = OrderKey::between(Some(&a), Some(&b)).unwrap();
        prop_assert!(a < k && k < b);
        prop_assert!(k.as_bytes().iter().all(|c| ALPHABET.contains(c)));
        prop_assert!(k.as_bytes().len() <= 64);
    }
}
#[test]
fn no_space_between_empty_and_zero_is_limit_exceeded() {
    assert_eq!(OrderKey::between(None, Some(&OrderKey::fixture("0"))),
               Err(OrderKeyError::LimitExceeded));
}
```

```rust
// crates/fastform-core/tests/tombstones.rs
#[test]
fn remove_parent_cascades_and_undo_restores_the_same_ids() {
    let mut doc = Document::fixture_tree();          // ROOT → P → (C1, C2)
    let before = doc.canonical_state();              // objects + children + tombstones
    let cs = doc.fixture_remove(P);                  // один Op::Remove { id: P }
    doc.apply(&cs).unwrap();
    assert!(doc.object(P).is_none());
    assert!(doc.object(C1).is_none() && doc.object(C2).is_none());
    assert_eq!(doc.tombstone_ids(), vec![P, C1, C2]); // BTreeMap-порядок id
    doc.undo().unwrap();
    assert_eq!(doc.canonical_state(), before);        // те же id, pos, at, порядок детей
    assert!(doc.tombstone_ids().is_empty());
}
```

```rust
// crates/fastform-core/tests/model_based.rs
#[test]
fn thousand_random_undo_redo_steps_match_the_reference_model() {
    let mut doc = Document::fixture();
    let mut model = Model::from(&doc);               // BTreeMap-эталон
    let mut rng = SplitMix64::new(0x5EED);
    for step in 0..1000 {
        match rng.next_u32() % 7 {
            0..=3 => { let cs = random_change(&mut rng, &doc); if doc.apply(&cs).is_ok() { model.apply(&cs); } }
            4 => { if doc.undo().unwrap().is_some() { model.undo(); } }
            5 => { if doc.redo().unwrap().is_some() { model.redo(); } }
            _ => { doc.debug_check().unwrap(); }
        }
        assert_eq!(doc.canonical_state(), model.state(), "step {step}");
    }
}
```

Дополнительно до зелёного: `query_matches_linear_scan_after_every_step` (property,
256 кейсов), `a_failing_op_leaves_state_generation_history_and_index_untouched`,
`history_limit_evicts_the_oldest_and_new_apply_clears_redo`,
`repeated_tx_is_a_noop_and_does_not_bump_generation`,
`stroke_change_uses_host_ids_pos_tx_and_lamport`.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-core --test tombstones`
Expected: FAIL — `no function or associated item named 'fixture_tree'` / `Remove` не каскаден.

Run: `cargo test -p fastform-api --test order_key`
Expected: FAIL — `no function or associated item named 'between'`.

- [ ] **Step 3: Implement**

`order.rs` — алгоритм `design/46 §1.2` без `HashMap`; `index.rs` — STR-перестройка,
листья 16, мировые AABB через `Mat2x3` от `ROOT`, ленивый `rebuild` по `revision`
(`§1.4`); `document.rs` — структура `§1.1`, `DocView`, `alloc_id`, `next_pos_after`,
`build_stroke_change`, `debug_check`; `apply.rs` — оверлей `Txn`, проверки таблицы
`§1.5`, инверсия, `history.rs` — группы, лимит 256, undo/redo `§1.6`. Все обходы — по
`BTreeMap`/`Vec`; строки ошибок не создаются.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-core`
Expected: PASS, включая 1000 undo/redo.

Run: `PROPTEST_CASES=1024 cargo nextest run -p fastform-core --test model_based`
Expected: PASS (ночной профиль).

Run: `cargo run -q -p xtask -- verify --only imports`
Expected: ok (`core → api, math`).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-core crates/fastform-api crates/fastform-math .config/test-manifest.toml
git commit -m "feat(m2): документ, R-tree и история с надгробиями" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

### Task 3: `plugins/brush-pencil` — T0-кисть и реестр

**Files:**
- Create: `plugins/brush-pencil/Cargo.toml`, `plugin.toml`, `layout.toml`,
  `src/lib.rs`, `src/contract.rs`, `src/domain/mod.rs`, `src/domain/params.rs`,
  `src/domain/filter.rs`, `src/domain/taper.rs`, `src/domain/tess.rs`,
  `src/domain/stroke.rs`, `src/domain/tests.rs`
- Create: `plugins/brush-pencil/tests/contract.rs`, `tests/batch_invariance.rs`,
  `tests/no_alloc.rs`
- Modify: `Cargo.toml` (`plugins/*` в `members`, `plugins` убрать из `exclude`)
- Modify: `crates/fastform-compose/Cargo.toml`, `src/lib.rs` (реестр `brush_engine`)
- Modify: `clippy.toml` (`f32::mul_add`, `f64::mul_add`, `f32::sqrt`, `f64::sqrt` в
  `disallowed-methods`)
- Modify: `xtask/src/checks/forbidden_api.rs`: сканировать не только `crates/*/src`, но и
  `plugins/*/src`, и добавить `fastform-plugin-brush-pencil` в `GEOMETRY_CRATES`
- Create: `xtask/tests/forbidden_api_plugins.rs` (засеянный `HashMap` в плагине — violation)
- Modify: `.config/test-manifest.toml`
- Test: перечисленные `tests/*.rs`

**Interfaces:**
- Consumes: `fastform_api::{BrushEngine, BrushStroke, BrushParams, BrushInfo, BrushResult,
  BrushError, CostHint, FrameStats, GeometryBuf, Sample, StrokeStyle, PluginIdRef,
  PrefixVersion, PluginRef}`; `fastform_math::{Vec2, sqrt}`; `cbor2` для `extra`.
- Produces:
  - `pub struct Pencil;` с `impl BrushEngine`; `id()` →
    `PluginIdRef("com.fastform.brush.pencil")`; `info()` — `name = "Pencil"`, `icon = &[]`,
    `params_schema` — статическая JSON-схема таблицы `design/46 §3.1`; `cost_hint()` —
    `ns_per_sample = 250`, `max_samples_per_call = 480`, `restyle_is_cheap = false`,
    `allocates_in_push = false`.
  - `impl BrushStroke for PencilStroke`: `push`, `restyle` (всегда `Unsupported`),
    `finish`, `abort`.
  - `pub fn brush_engine(id: PluginIdRef<'_>) -> Option<&'static dyn BrushEngine>` в
    `fastform-compose` (единственный реестр; `ffi` не зависит от плагина напрямую).
- Константы и состояние — ровно `design/46 §3.2`; алгоритм `push`/`width`/`emit_point`/
  `flush`/`finish` — дословно `§3.3`, без переизобретения. Все вычисления — `+ - * /` и
  `math::sqrt`; `d` — `f64`; `-0.0 → +0.0` при записи вершины; аллокаций в `push` нет.
- Параметры: таблица `§3.1`, значения по умолчанию, лишние ключи игнорируются,
  неизвестный тип — `BadParams`; валидация при `create` — `§3.1`. Отказы — `§3.5`
  (`BadParams`, `LimitExceeded { limit }`, `BufferFull`, `Internal(1)`).
- `plugins` не зависит от `core`, `render`, `compose`, `ffi`; слои — `contract`/`domain`.

- [ ] **Step 1: Write the failing tests**

```rust
// plugins/brush-pencil/tests/batch_invariance.rs
#[test]
fn batch_split_does_not_change_a_byte() {
    let samples = pressure_ramp(480);                  // t растёт, pressure 0..1
    let one = render_all(&samples, &[480]);            // (Vec<Vertex>, Vec<u32>)
    for split in [1, 7, 32, 480] {
        let split_run = render_all(&samples, &chunks(480, split));
        assert_eq!(split_run, one, "split={split}");
    }
}
```

```rust
// plugins/brush-pencil/tests/no_alloc.rs
#[global_allocator]
static COUNTER: CountingAlloc = CountingAlloc;

#[test]
fn push_does_not_allocate() {
    let engine = Pencil;
    let mut stroke = engine.create(&params(), 0).unwrap();
    let mut vertices = vec![vertex(0.0, 0.0); 65_536];   // MAX_VERTICES
    let mut indices = vec![0u32; 196_656];               // MAX_INDICES
    let mut out = GeometryBuf::new(&mut vertices, &mut indices);
    let input = samples(480);
    COUNTER.reset();
    for batch in input.chunks(16) {
        stroke.push(batch, &mut out).unwrap();
    }
    stroke.push(&[], &mut out).unwrap();               // flush
    assert_eq!(COUNTER.allocations(), 0);
}
```

```rust
// plugins/brush-pencil/tests/contract.rs
#[test]
fn finish_without_flush_is_internal_and_params_are_validated() {
    let engine = Pencil;
    assert!(matches!(engine.create(&params_with_size(0.0), 0),
                     Err(BrushError::BadParams(_))));
    let mut stroke = engine.create(&params(), 0).unwrap();
    let mut out = geometry_buf();
    stroke.push(&samples(4), &mut out).unwrap();
    assert!(matches!(stroke.finish(), Err(BrushError::Internal(1))));
}

#[test]
fn non_finite_sample_is_bad_params() {
    let mut stroke = Pencil.create(&params(), 0).unwrap();
    let mut out = geometry_buf();
    assert!(matches!(stroke.push(&[nan_sample()], &mut out),
                     Err(BrushError::BadParams(_))));
}
```

Дополнительно: `cost_hint_and_sizes` (`size_of::<FrameStats>() == 8`,
`size_of::<CostHint>() == 12`, `allocates_in_push == false`),
`restyle_is_unsupported`, `unknown_param_type_is_bad_params`.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-plugin-brush-pencil --test batch_invariance`
Expected: FAIL — package is not a workspace member / `Pencil` not found.

- [ ] **Step 3: Implement**

`Cargo.toml` плагина: `name = "fastform-plugin-brush-pencil"`, зависимости `fastform-api`,
`fastform-math`, `cbor2 = { version = "=1.2", default-features = false, features =
["alloc"] }`; `[lints] workspace = true`; `#![forbid(unsafe_code)]`. `plugin.toml` — id,
`api_level = 1`, `tier = "core"`, версия `0.1.0`; `layout.toml` — `contract`/`domain`.
`contract.rs` — impl трейтов, разбор `extra`; `domain/params.rs` — таблица `§3.1`;
`domain/filter.rs` — сглаживание и передискретизация; `domain/taper.rs` — фаски;
`domain/tess.rs` — лента, шапки, индексы; `domain/stroke.rs` — состояние и буферы
(не персистентное). Порядок операций не менять: байты golden зависят от него.
`compose` получает зависимость и `brush_engine`.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-plugin-brush-pencil`
Expected: PASS.

Run: `cargo run -q -p xtask -- verify --only imports`
Expected: ok.

Run: `cargo run -q -p xtask -- verify --only forbidden_api`
Expected: ok (в плагине нет `HashMap`/`println`).

Run: `cargo test -p xtask --test forbidden_api_plugins`
Expected: PASS (засеянный `HashMap` в fixture-плагине ловится).

Run: `cargo run -q -p xtask -- verify --only clippy`
Expected: ok (нет `mul_add`, `sin/cos/pow`).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml plugins crates/fastform-compose clippy.toml xtask .config/test-manifest.toml
git commit -m "feat(m2): кисть pencil с батч-инвариантной геометрией" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

### Task 4: T0-путь в `fastform-ffi` — штрих, сцена, запрос

**Files:**
- Create: `crates/fastform-ffi/src/stroke.rs`, `src/scene.rs`, `src/query.rs`
- Modify: `crates/fastform-ffi/src/lib.rs`, `Cargo.toml` (deps `core`, `render`, `compose`)
- Modify: `cbindgen.toml`, `contracts/ffi/fastform.h` (генерируется cbindgen, коммитится)
- Modify: `crates/fastform-ffi/tests/c_smoke.c`
- Create: `crates/fastform-ffi/tests/ffi_stroke.rs`, `tests/ffi_scene.rs`
- Test: inline `#[cfg(test)] mod tests` в `src/stroke.rs` (паника и владение)

**Interfaces:**
- Consumes: `fastform_api::{Sample, Vertex, BrushParams, GeometryBuf, ChangeSet}`,
  `fastform_core::Document`, `fastform_render::{Frame, MeshBuilder, build}`,
  `fastform_compose::brush_engine`.
- Produces: ровно C-функции `design/46 §7.3`, существующие сигнатуры M1 не меняются:

```c
typedef struct FfStroke FfStroke;
typedef struct FfBrushParams { float size, opacity; uint32_t color, reserved; } FfBrushParams;
typedef struct FfVertex { float x, y, width, u, v; uint32_t color; } FfVertex;   /* 24 */
typedef struct FfSample { float x, y, pressure, tilt_x, tilt_y, reserved;
                          uint64_t t_micros; } FfSample;                         /* 32 */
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
FfStatus ff_stroke_flush(FfStroke*);
FfStatus ff_stroke_geometry(const FfStroke*, FfGeometryView* out);
uint64_t ff_stroke_last_push_ns(const FfStroke*);
FfStatus ff_stroke_finish(FfDoc*, FfStroke*, uint8_t* cs_buf, size_t cap, size_t* written);
void     ff_stroke_abort(FfStroke*);
void     ff_stroke_free(FfStroke*);
FfStatus ff_scene_build(FfDoc*, const float view_xywh[4], FfGeometryView* out);
void     ff_scene_invalidate(FfDoc*);
FfStatus ff_doc_query(FfDoc*, const float rect_xywh[4], FfObjId* out, size_t cap, size_t* count);
```

- Владение: `FfStroke` хранит `Option<Box<dyn BrushStroke>>` и копию сэмплов
  (`MAX_STROKE_SAMPLES` предвыделены, `push` не аллоцирует). `ff_stroke_finish` забирает
  состояние (`finish(self: Box<Self>)`) и оставляет пустой хендл; `ff_stroke_free`
  освобождает хендл всегда, в том числе после успешного `finish`. `ff_stroke_geometry` и
  `ff_scene_build` отдают заимствованный вид, действительный до следующей мутации
  документа/штриха; вызывающий не освобождает. `ff_stroke_finish` собирает `ChangeSet`
  один раз: при нехватке буфера возвращает `BufferFull`, пишет требуемый размер в
  `*written`, ничего не записывая, и кэширует набор в хендле; повторный вызов с буфером
  достаточного размера пишет те же байты, не пересчитывая id/tx/lamport.
- Каждая `extern "C"`-функция — `#[unsafe(no_mangle)]`, `catch_unwind`; паника →
  `Poisoned`. `ffi` остаётся тонким: только секвенирование; предел ~300 строк логики,
  иначе `fastform-host` в M3 (`design/46 §7.1`).
- `ff_doc_new` — единственный способ создать документ в M2; часы и случайность не читаются.
- `ff_scene_build` вызывает `render::build` только при смене `generation`/viewport,
  кэш мешей — `render::MeshCache` за адаптером.

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-ffi/tests/ffi_stroke.rs
#[test]
fn stroke_reaches_the_document_and_undo_removes_it() {
    let doc = ff_doc_new_fixture();
    let stroke = ff_stroke_begin_fixture();
    push_two_samples(stroke);
    assert_eq!(ff_stroke_flush(stroke), FF_OK);
    let view = ff_geometry(stroke);
    assert!(view.vertex_count > 0 && view.index_count > 0);
    let mut cs = [0u8; 4096];
    let mut written = 0;
    assert_eq!(ff_stroke_finish(doc, stroke, cs.as_mut_ptr(), cs.len(), &mut written), FF_OK);
    assert_eq!(ff_doc_apply(doc, cs.as_ptr(), written), FF_OK);
    assert_eq!(ff_doc_object_count(doc), 1);
    assert_eq!(ff_doc_undo(doc), FF_OK);
    assert_eq!(ff_doc_object_count(doc), 0);
    assert_eq!(ff_doc_redo(doc), FF_OK);
    assert_eq!(ff_doc_object_count(doc), 1);
    let scene = ff_scene_build(doc);
    assert_eq!(scene.batch_count, 1);
    ff_stroke_free(stroke);
}
```

```rust
// crates/fastform-ffi/tests/ffi_stroke.rs
#[test]
fn finish_reports_buffer_full_and_writes_nothing() {
    let doc = ff_doc_new_fixture();
    let stroke = ff_stroke_begin_fixture();
    push_two_samples(stroke);
    ff_stroke_flush(stroke);
    let mut written = 0;
    assert_eq!(ff_stroke_finish(doc, stroke, std::ptr::null_mut(), 0, &mut written),
               FF_BUFFER_FULL);
    assert!(written > 0);
    assert_eq!(ff_doc_generation(doc), 0);             // ничего не применено
    let mut cs = vec![0u8; written];
    assert_eq!(ff_stroke_finish(doc, stroke, cs.as_mut_ptr(), cs.len(), &mut written), FF_OK);
    ff_stroke_free(stroke);                            // хендл жив после finish
}
```

```rust
// crates/fastform-ffi/src/stroke.rs, #[cfg(test)] mod tests
#[test]
fn panic_is_reported_as_poisoned_and_does_not_cross_the_boundary() {
    let stroke = begin_with_test_flag(PANIC_ON_PUSH);
    assert_eq!(unsafe { ff_stroke_push(stroke, samples().as_ptr(), 1) }, FF_POISONED);
    unsafe { ff_stroke_free(stroke) };
}
```

Дополнительно: `nan_sample_is_invalid_argument_and_does_not_poison`,
`finish_with_null_doc_is_invalid_argument`, `scene_view_is_borrowed_until_mutation`.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-ffi --test ffi_stroke`
Expected: FAIL — `ff_stroke_begin` not found.

- [ ] **Step 3: Implement**

`stroke.rs` — `FfStroke` с предвыделенным `GeometryBuf`/samples, `begin/push/flush/
geometry/finish/abort/free`, замер `Instant` вокруг `push` и запись в
`last_push_ns`; `scene.rs` — `ff_scene_build`/`ff_scene_invalidate`, `FfGeometryView`,
кэш мешей; `query.rs` — `ff_doc_new`, `ff_doc_query`, маппинг `ApplyError → FfStatus` 1:1.
`ff_stroke_finish` собирает `StrokeCommit` и зовёт `Document::build_stroke_change`, затем
кодирует `ChangeSet` в canonical CBOR. C-smoke расширяется созданием документа, штрихом,
сценой и undo.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-ffi`
Expected: PASS.

Run: `cargo run -q -p xtask -- codegen --check`
Expected: ok (заголовок совпадает).

Run: `cargo run -q -p xtask -- verify --only ffi_smoke`
Expected: ok (`clang -std=c11 -Wall -Werror`).

Run: `cargo run -q -p xtask -- verify --only unsafe`
Expected: ok (unsafe только в `ffi`).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-ffi contracts/ffi cbindgen.toml .config/test-manifest.toml
git commit -m "feat(m2): T0-путь штриха и сцены в C ABI" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

### Task 5: Golden-геометрия `.ffgeom` и кросс-таргетная матрица

**Files:**
- Create: `crates/fastform-conformance/src/geometry.rs`
- Create: `crates/fastform-conformance/tests/golden_geometry.rs`, `tests/z_order.rs`
- Create: `xtask/src/golden_cross.rs`, `xtask/tests/golden_cross.rs`
- Create: `golden/inputs/geometry/*.ffgeom` (человеческая подпись), обновить
  `golden/manifest.blake3`
- Create: `.cargo/config.toml`
- Modify: `crates/fastform-conformance/Cargo.toml` (std, `blake3`, dev-deps `core`, `render`,
  `plugins/brush-pencil`), `src/lib.rs`
- Modify: `xtask/src/main.rs`, `mise.toml` (tasks `golden-cross`), `xtask/src/golden.rs`
  (каталог `golden/inputs/geometry`)
- Test: перечисленные `tests/*.rs`

**Interfaces:**
- Consumes: `fastform_api::{BrushEngine, Vertex, Sample, StrokeStyle, PluginRef,
  PrefixVersion}`; в интеграционных тестах — dev-deps `fastform_plugin_brush_pencil::Pencil`,
  `fastform_core::Document`, `fastform_render::{MeshBuilder, build}`. Библиотечный
  `geometry.rs` не зависит от плагина: `replay` принимает `&dyn BrushEngine`.
- Produces:

```rust
pub struct GeometryFixture {
    pub name: String,                 // имя сценария, не brush_id
    pub brush_id: String, pub brush_version: (u16, u16, u16),
    pub style: StrokeStyle,           // size/color/opacity + extra: без него replay неоднозначен
    pub params: Vec<u8>, pub batch_size: u32,
    pub samples: Vec<Sample>, pub vertices: Vec<Vertex>, pub indices: Vec<u32>,
    pub digest: [u8; 32],
}
pub fn encode_fixture(f: &GeometryFixture) -> Vec<u8>;
pub fn decode_fixture(bytes: &[u8]) -> Result<GeometryFixture, FixtureError>;
pub fn geometry_digest(vertices: &[Vertex], indices: &[u32]) -> [u8; 32];
pub fn replay(f: &GeometryFixture, engine: &dyn BrushEngine) -> (Vec<Vertex>, Vec<u32>);
pub fn first_difference(expected: &GeometryFixture, actual: &GeometryFixture)
    -> Option<Difference>;
pub enum Difference { Vertex { index: usize, field: &'static str }, Index { index: usize } }
```

- Формат — `design/46 §5.2` дословно: magic `"FFGEOM" 0x00 0x01`, LE-целые, `Sample`
  32 байта, `Vertex` 24 байта, digest BLAKE3 по домену `"fastform/geometry/v1"` (§5.1).
  Сравниваются полные массивы, не только хеш; при расхождении печатается первая вершина,
  поле и биты.
- `replay` режет `samples` по `batch_size`, вызывает переданный
  `engine.create(&BrushParams { common: style.into(), extra: &params }, seed)` →
  `push` батчами → `push(&[])` → `finish`. `style` — общий `StrokeStyle`,
  `params` — CBOR `extra`; без `style` golden не воспроизводится. Плагин в
  библиотеку не протекает: его подставляет тест.
- **Запись фикстур.** Отдельный `#[ignore]`-тест `write_geometry_fixtures`
  (или `xtask golden geometry`) переигрывает сценарии и пишет `.ffgeom` в
  `target/geometry-fixtures/`; в коммит harness попадает только код и пустой
  `golden/inputs/geometry/.gitkeep`. Человек проверяет байты, копирует их в
  `golden/inputs/geometry/` и подписывает `golden/manifest.blake3`. До
  подписи `include_bytes!` не используется: тест читает каталог и
  скипается/падает с понятным сообщением, если файлов нет.
- `xtask golden-cross` запускает три команды (aarch64 нативно, x86_64 через Rosetta,
  wasm32 через `wasmtime`), парсит строки
  `GEOMETRY target=<t> fixture=<name> digest=<hex>` и требует совпадения дайджестов;
  расхождение — ошибка с target/fixture. Target передаётся тесту переменной
  `FASTFORM_TARGET`, без `cfg(target_*)`.
- Сценарии фикстур — `§5.2` (1–8), включая `fma_canary`, `degenerate`, `width_clamp`,
  `long_stroke`. Фикстуры вкомпилированы `include_bytes!`; wasm-тест не читает ФС.

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-conformance/tests/golden_geometry.rs
#[test]
fn ffgeom_round_trips_and_reports_the_first_difference() {
    let fixture = synthetic_fixture();
    let bytes = encode_fixture(&fixture);
    let decoded = decode_fixture(&bytes).unwrap();
    assert_eq!(decoded.vertices, fixture.vertices);
    assert_eq!(decoded.indices, fixture.indices);
    assert_eq!(decoded.digest, geometry_digest(&decoded.vertices, &decoded.indices));
    let mut broken = fixture.clone();
    broken.vertices[3].width = f32::from_bits(0x3f80_0001);
    assert_eq!(first_difference(&fixture, &broken),
               Some(Difference::Vertex { index: 3, field: "width" }));
}

#[test]
fn negative_zero_and_positive_zero_hash_the_same() {
    let mut a = synthetic_fixture();
    let mut b = a.clone();
    a.vertices[0].width = -0.0;
    b.vertices[0].width = 0.0;
    assert_eq!(geometry_digest(&a.vertices, &a.indices),
               geometry_digest(&b.vertices, &b.indices));
}

#[test]
#[ignore = "requires xtask golden bless by a human"]
fn committed_fixtures_match_on_this_target() {
    for fixture in FIXTURES {
        let (vertices, indices) = replay(&fixture, &Pencil);
        assert_eq!(vertices, fixture.vertices, "fixture {}", fixture.brush_id);
        assert_eq!(indices, fixture.indices, "fixture {}", fixture.brush_id);
        println!("GEOMETRY target={} fixture={} digest={}",
                 std::env::var("FASTFORM_TARGET").unwrap_or_else(|_| "host".into()),
                 fixture.brush_id, hex(&geometry_digest(&vertices, &indices)));
    }
}
```

```rust
// xtask/tests/golden_cross.rs
#[test]
fn different_digests_across_targets_are_rejected() {
    let out = run_with_fake_runner(&[("aarch64-apple-darwin", "aa"),
                                     ("x86_64-apple-darwin", "bb")]);
    assert!(!out.status.success());
    assert!(out.stderr.contains("fixture=pressure_ramp"));
}
```

Дополнительно: `z_order` — D3: порядок объектов и батчей не зависит от порядка вставки;
`fma_canary` — synthetic-фикстура, различимая при контракции `a*b+c`.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-conformance --test golden_geometry`
Expected: FAIL — `no module named geometry` / `no function 'geometry_digest'`.

- [ ] **Step 3: Implement**

`geometry.rs` — формат `§5.2`, digest `§5.1`, `replay` через кисть; `golden_geometry.rs` —
synthetic-тесты по умолчанию и `#[ignore]`-тест committed-фикстур. `xtask golden-cross` —
три команды, парсер строк, отказ при расхождении. `.cargo/config.toml`:
`[target.wasm32-wasip1] runner = "wasmtime"`. `mise.toml`:
`[tasks.golden-cross] run = "cargo run -q -p xtask -- golden-cross"`.
Сами `.ffgeom` создаются `xtask golden bless` и подписываются человеком; агент их не
генерирует и не правит.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-conformance`
Expected: PASS (synthetic-часть; committed-фикстуры `ignored`).

Run: `cargo run -q -p xtask -- golden-cross`
Expected: FAIL с `no fixtures` — это корректный fail-closed до человеческой подписи.
После подписи (Task 8): PASS на трёх целях, три одинаковых дайджеста на фикстуру.

Run: `cargo test -p fastform-conformance --test golden_geometry -- --ignored --nocapture`
Expected: строки `GEOMETRY target=... fixture=... digest=...`.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-conformance xtask .cargo/config.toml mise.toml golden/manifest.blake3 .config/test-manifest.toml
git commit -m "feat(m2): golden-геометрия и кросс-таргетный прогон" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

`.ffgeom`-файлы в этот коммит не входят: их создаёт и подписывает человек командой
`GOLDEN_BLESS=human xtask golden bless` (Task 8). Агентский коммит содержит только
harness, формат и пустой каталог.

---

### Task 6: Бенчмарк `push`, CSV и baseline

**Files:**
- Create: `crates/fastform-conformance/src/bench.rs`
- Create: `crates/fastform-conformance/tests/push_bench.rs` (`#[ignore]`, запускает `xtask`)
- Create: `xtask/src/bench.rs`, `xtask/tests/bench.rs`
- Create: `bench/baseline.toml`, `reports/bench/.gitkeep`
- Modify: `crates/fastform-conformance/src/lib.rs`, `xtask/src/main.rs`, `mise.toml`
  (tasks `bench-push`, `bench-compare`)

**Interfaces:**
- Consumes: `fastform_api::{BrushEngine, Sample, GeometryBuf, Vertex}`. Плагин
  `fastform_plugin_brush_pencil::Pencil` подставляет только `tests/push_bench.rs`
  (dev-dep); библиотека `bench.rs` от плагина не зависит.
- Produces:

```rust
pub struct BenchConfig {
    pub strokes: u32, pub pushes_per_stroke: u32, pub samples_per_push: u32,
    pub warmup_strokes: u32, pub runs: u32, pub seed: u64,
}
pub struct PushSample {
    pub run: u32, pub target: String, pub stroke: u32, pub push: u32,
    pub samples: u32, pub duration_ns: u64,
}
pub struct Percentiles { pub p50: u64, pub p95: u64, pub p99: u64,
                         pub min: u64, pub max: u64, pub count: usize }
pub fn stream(config: &BenchConfig) -> Vec<Vec<Sample>>;      // детерминированный вход
pub fn run(config: &BenchConfig, engine: &dyn BrushEngine) -> Vec<PushSample>;
pub fn to_csv(rows: &[PushSample]) -> String;
pub fn percentiles(values: &[u64]) -> Percentiles;
pub fn verdict(p99_ns: u64, threshold_ns: u64) -> &'static str; // "ok" | "exceeded"
```

- CSV: ровно `run,target,stroke,push,samples,duration_ns`, одна строка на `push`, файл
  `reports/bench/push_<target>.csv`. `target` — `aarch64-apple-darwin` (proxy),
  `x86_64-apple-darwin`/`wasm32-wasip1` для бюджета не используются.
- `xtask bench push` запускает `cargo test -p fastform-conformance --test push_bench --
  --ignored --nocapture`; сам замер — в тесте, который передаёт `Pencil` в
  `bench::run`. 100 штрихов × 100 `push` × 480 сэмплов, прогрев 10 штрихов, N = 10 000
  замеров, `Instant` вокруг `push`; печатает p50/p95/p99/min/max/count и
  `threshold=800000ns fact=<p99> verdict=<ok|exceeded>`. `xtask bench compare` читает
  `bench/baseline.toml`; расхождение — advisory (exit 0, предупреждение).
- Измеряется только CPU внутри `push`: без FFI-копии, Metal и композитора. Числа хоста
  помечаются `proxy`; гейт M2 — устройство.

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-conformance/src/bench.rs, #[cfg(test)] mod tests
#[test]
fn csv_has_the_contract_header_and_one_row_per_push() {
    let rows = fixture_rows(2, 3);                     // 2 штриха × 3 push
    let csv = to_csv(&rows);
    assert_eq!(csv.lines().next().unwrap(),
               "run,target,stroke,push,samples,duration_ns");
    assert_eq!(csv.lines().count(), 1 + 6);
}

#[test]
fn percentiles_are_nearest_rank() {
    let p = percentiles(&(1..=100).collect::<Vec<_>>());
    assert_eq!((p.p50, p.p95, p.p99), (50, 95, 99));
}

#[test]
fn verdict_is_ok_at_the_threshold_and_exceeded_above() {
    assert_eq!(verdict(800_000, 800_000), "ok");
    assert_eq!(verdict(800_001, 800_000), "exceeded");
}
```

```rust
// xtask/tests/bench.rs
#[test]
fn baseline_mismatch_is_advisory_and_does_not_fail_the_command() {
    let out = run_compare_with_baseline(p99 = 900_000, baseline = 800_000);
    assert!(out.status.success());
    assert!(out.stdout.contains("advisory"));
}
```

Дополнительно: `stream_is_deterministic_for_the_same_seed` (два прогона дают одинаковые
samples/timestamps), `ten_thousand_measurements_have_one_row_each`.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-conformance --lib bench`
Expected: FAIL — module `bench` not found.

- [ ] **Step 3: Implement**

`bench.rs` — генератор потока, `Instant` вокруг `push`, CSV, перцентили nearest-rank,
вердикт; `tests/push_bench.rs` (`#[ignore]`) прогоняет `Pencil`, пишет
`reports/bench/push_<target>.csv` и печатает сводку; `xtask bench push|compare` —
оркестрация запуска и advisory-сравнение с `bench/baseline.toml`. `bench/baseline.toml`
стартует с
`p99_ns = 800_000`, `n = 10_000`, `target = "aarch64-apple-darwin"`, `note = "proxy"`.
Никакого `criterion` и никакого гейта по walltime в CI (`design/42 §3.4`).

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-conformance`
Expected: PASS.

Run: `mise run bench-push`
Expected: `reports/bench/push_aarch64-apple-darwin.csv` с 10 000 строк данных; в stdout
p50/p95/p99 и `verdict=...`.

Run: `mise run bench-compare`
Expected: exit 0; расхождение с baseline — предупреждение `advisory`.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-conformance xtask mise.toml bench reports/bench .config/test-manifest.toml
git commit -m "feat(m2): бенчмарк push и CSV с числами" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

### Task 7: iOS-оболочка — SwiftUI, Metal-канва, Pencil

**Files:**
- Create: `apps/ios/project.yml`
- Create: `apps/ios/Sources/App/FastFormApp.swift`,
  `Sources/Canvas/CanvasScreen.swift`, `Sources/Canvas/MetalCanvasView.swift`,
  `Sources/Canvas/Renderer.swift`, `Sources/Canvas/StrokeInput.swift`,
  `Sources/Bridge/FastForm.swift`, `Sources/Bridge/SampleMapping.swift`,
  `Sources/Diag/PushLog.swift`
- Create: `apps/ios/Bridging/FastForm-Bridging-Header.h`
- Create: `apps/ios/Tests/SampleMappingTests.swift`, `Tests/BridgeTests.swift`,
  `Tests/PushLogTests.swift`, `Tests/CanvasUITests.swift`
- Create: `xtask/src/ios.rs`, `xtask/tests/ios.rs`
- Modify: `mise.toml` (tasks `ios-build`, `ios-test`, `ios-run`), `xtask/src/main.rs`,
  `.gitignore` (`apps/ios/build`, `DerivedData`)
- `apps/ios` остаётся вне Cargo (`exclude`).

**Interfaces:**
- Consumes: C ABI Task 4 (`ff_doc_new/apply/undo/redo/scene/stroke/query`), `FfSample`,
  `FfVertex`, `FfDrawBatch`, `FfGeometryView`.
- Produces (Swift):
  - `FastForm` — обёртка FFI: `init(documentId:actor:nextSeq:nextOp:)`, `apply(_ cs: [UInt8])`,
    `undo()`, `redo()`, `objectCount`, `scene(viewport:) -> FfGeometryView`,
    `strokeBegin(params:extra:seed:)`, `strokePush(_ samples: [FfSample])`,
    `strokeFlush()`, `strokeGeometry()`, `strokeFinish() -> [UInt8]`, `strokeFree()`.
  - `SampleMapping.toFfSample(uiTouch:previous:) -> FfSample`: `pressure =
    force / maximumPossibleForce` (1.0 для пальца/симулятора), `t_micros` строго растёт
    (`<= prev` → `prev + 1`), `tilt_x/y` из `altitudeAngle`/`azimuthAngle`, `_reserved = 0`.
  - `PushLog` — CSV `run,target,stroke,push,samples,duration_ns` в контейнер приложения;
    `os_signpost` interval вокруг `ff_stroke_push`.
- UI: `CanvasScreen` (SwiftUI) + `MetalCanvasView` (`UIViewRepresentable`,
  `CAMetalLayer`, `CAMetalDisplayLink` 60…120, fallback `CADisplayLink` 60); один pipeline
  `Solid`, MSAA 4x, blending `srcAlpha/oneMinusSrcAlpha`; `cullMode = .none`; stride 24,
  атрибуты `pos float2 @0`, `width float @8`, `uv float2 @12`, `color uchar4 @20 normalized`.
- Поток: `touchesMoved` → coalesced → один `ff_stroke_push` на событие; `touchesEnded` →
  `flush` → `finish` → `ff_doc_apply` → `ff_scene_build`; Undo/Redo → `ff_doc_undo/redo` →
  `ff_scene_build`. Камера фиксирована, страница 1024×1366 pt, без pan/zoom.
- Сборка Rust — только `mise run ios-build` → `xtask ios build`; прямой `cargo` из Xcode
  запрещён (`AGENTS.md`).

- [ ] **Step 1: Write the failing tests**

```swift
// apps/ios/Tests/SampleMappingTests.swift
func testFfSampleStrideIs32() {
    XCTAssertEqual(MemoryLayout<FfSample>.stride, 32)
    XCTAssertEqual(MemoryLayout<FfSample>.size, 32)
}

func testTimestampsAreStrictlyIncreasing() {
    XCTAssertEqual(SampleMapping.tMicros(now: 10, previous: 10), 11)
    XCTAssertEqual(SampleMapping.tMicros(now: 9, previous: 10), 11)
    XCTAssertEqual(SampleMapping.tMicros(now: 12, previous: 10), 12)
}
```

```swift
// apps/ios/Tests/BridgeTests.swift
func testStrokeChangeSetAppliesUndoesAndRedoes() throws {
    let bridge = try FastForm.fixture()
    XCTAssertEqual(bridge.objectCount, 0)
    try bridge.apply(fixtureChangeSet())          // один Op::Add
    XCTAssertEqual(bridge.objectCount, 1)
    try bridge.undo()
    XCTAssertEqual(bridge.objectCount, 0)
    try bridge.redo()
    XCTAssertEqual(bridge.objectCount, 1)
    let scene = try bridge.scene(viewport: .fixture)
    XCTAssertEqual(scene.batchCount, 1)
}
```

```swift
// apps/ios/Tests/PushLogTests.swift
func testPushLogCsvHeader() {
    XCTAssertEqual(PushLog.header, "run,target,stroke,push,samples,duration_ns")
}
```

`CanvasUITests` — XCUITest: drag по канве, скриншот отличается от пустого; Undo,
скриншот возвращается к пустому (допуск по пикселям). Это приёмка симулятора, не
unit-гейт; скриншоты складываются в `reports/ios/`.

- [ ] **Step 2: Run and verify failure**

Run: `mise run ios-test --sdk simulator`
Expected: FAIL — `apps/ios/project.yml`/схема отсутствует, `xtask ios` не существует.

- [ ] **Step 3: Implement**

`project.yml` — xcodegen: target `FastForm`, bridging header, линковка
`libfastform_ffi.a`, тестовые таргеты `FastFormTests`/`FastFormUITests`, deployment
target iOS 17. `xtask ios build` вызывает
`cargo build -p fastform-ffi --target aarch64-apple-ios-sim|aarch64-apple-ios --release`,
копирует `.a` в проект и запускает `xcodegen generate`; `ios test` — `xcodebuild test`
на симуляторе по имени; `ios run` — установка/запуск на симуляторе. `FastForm.swift` —
тонкая обёртка без логики; `StrokeInput` — coalesced touches, без predicted touches.

- [ ] **Step 4: Verify**

Run: `mise run ios-test --sdk simulator`
Expected: PASS (XCTest + XCUITest).

Run: `mise run ios-build --sdk simulator`
Expected: PASS без предупреждений.

Run: `cargo nextest run -p fastform-ffi`
Expected: PASS (ABI не разошёлся).

- [ ] **Step 5: Human step (device)**

Не выполняется агентом: сборка на iPad (Personal Team, профиль 7 дней), 20 штрихов /
20 undo / 20 redo, 5 минут рисования, `push.csv` с устройства, Metal System Trace,
скриншоты. UDID используется только здесь. Результаты — в Task 8.

- [ ] **Step 6: Commit**

```bash
git add apps/ios xtask mise.toml .gitignore .config/test-manifest.toml
git commit -m "feat(m2): iOS-оболочка, Metal-канва и демо штриха" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

### Task 8: Приёмка M2 — пакет, задачи, отчёт, V2

**Files:**
- Create: `plan/milestones/M2.md` (`status: review`, 8 задач, поля подписи)
- Create: `tasks/T-0012.md` … `tasks/T-0019.md` — по одной на задачу M2
- Create: `xtask/tests/milestone_m2.rs`
- Create: `.superpowers/sdd/57-m2-document-brush/report.md`
- Modify: `tasks/index.md` (через `xtask tasks index`), `.config/test-manifest.toml`
- Артефакты человека: `reports/bench/push_<ipad>.csv`, `reports/ios/*.png`,
  Instruments-трейс; `golden/inputs/geometry/*.ffgeom` + подпись.

**Interfaces:**
- Produces: `plan/milestones/M2.md` с таблицей «порог / факт / вердикт / CSV / N»;
  задачи `T-0012…T-0019` со статусами и отчётами; `tasks/index.md` пересобран.
- `xtask/test-manifest check` зелёный; `xtask tasks check` зелёный; `xtask codegen --check`
  зелёный.
- V2 — пять вопросов `design/42 §5.3`; свежий ревьюер на весь diff M2, один фикс-раунд,
  scoped re-review.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/milestone_m2.rs
#[test]
fn m2_milestone_lists_every_task_and_every_link_resolves() {
    let m = read_milestone("plan/milestones/M2.md");
    assert_eq!(m.task_rows().len(), 8);
    for row in m.task_rows() {
        assert!(Path::new(&format!("tasks/{}.md", row.id)).exists(), "{}", row.id);
    }
}

#[test]
fn every_number_in_the_report_cites_an_existing_csv() {
    let report = read_report(".superpowers/sdd/57-m2-document-brush/report.md");
    for number in report.number_rows() {
        if number.verdict == "not measured" { continue; }   // advisory-строки без CSV
        assert!(number.csv_path.starts_with("reports/"), "{number:?}");
        let csv = std::fs::read_to_string(&number.csv_path).unwrap();
        assert_eq!(csv.lines().next().unwrap(),
                   "run,target,stroke,push,samples,duration_ns");
        assert!(number.n > 0);
        assert!(!number.verdict.is_empty());
    }
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test milestone_m2`
Expected: FAIL — `plan/milestones/M2.md` does not exist.

- [ ] **Step 3: Run the full contour**

Run: `mise run verify-l2` → exit 0.
Run: `cargo nextest run --workspace --locked` → PASS.
Run: `mise run golden-cross` → PASS на aarch64/x86_64/wasm32 (после подписи).
Run: `mise run bench-push` → CSV, p99 напечатан.
Run: `mise run ios-test --sdk simulator` → PASS.
Run: `cargo run -q -p xtask -- codegen --check` → ok.

- [ ] **Step 4: Human gates**

- `GOLDEN_BLESS=human xtask golden bless` для `.ffgeom`; без этого M2 не закрыт.
- Устройство: `push.csv`, 20/20 undo/redo, 5 минут, Metal System Trace; UDID — только
  в этом шаге.
- Подпись C1 (24/28 байта `Vertex`) — до Task 1; в отчёте фиксируется выбор.

- [ ] **Step 5: Tasks, report, review**

Создать `T-0012…T-0019` (`milestone: M2`: задачи 1–7 — `done` с отчётами, T-0019 —
`review` до подписи; `depends_on`, `touches`, `acceptance`, отчёт рядом), пересобрать
`tasks/index.md`,
написать `report.md`: обещано/сделано, демо, числа из CSV, контракты и ADR, риски,
следующий шаг. Числа — только «порог / факт / вердикт» со ссылкой на CSV и N.
Свежий ревьюер + V2; найденные дефекты — один фикс-раунд, scoped re-review.

- [ ] **Step 6: Verify the package gates**

Run: `cargo test -p xtask --test milestone_m2` → PASS.
Run: `cargo run -q -p xtask -- tasks check` → ok.
Run: `cargo run -q -p xtask -- test-manifest check` → ok.
Run: `cargo run -q -p xtask -- agents check` → ok.

- [ ] **Step 7: Commit**

```bash
git add plan/milestones/M2.md tasks .superpowers/sdd/57-m2-document-brush xtask .config/test-manifest.toml
git commit -m "docs(m2): приёмка документа и кисти" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

---

## Out of scope

Скопировано из `design/46 §0`; реализация, которая тянет не-цель, отклоняется, а не
«делается попутно»:

- ластик, выделение, панорамирование/зум, палитра;
- сохранение файла, импорт, WASM-рантайм;
- текстуры, AA в геометрии, предикция пера;
- несколько документов, панели.

Всё это — M4/M6. Дополнительно вне M2: сеть/коллаборация, `fastform-store`, инкрементальный
R-tree, `restyle` кисти, `miter` на острых углах, Zstd-контейнер, вторая платформа.

## Self-Review

**Spec coverage.** `design/46 §0` → Out of scope и Global Constraints; `§1.1–1.8` → Task 2;
`§2.1–2.4` → Task 1; `§3.1–3.6` → Task 3; `§4.1–4.3` → Tasks 4 и 6; `§5.1–5.4` → Task 5;
`§6.1–6.4` → Task 7; `§7.1–7.4` → Tasks 1–4 и 7; `§8` → Prerequisites и этот раздел;
`§9` → Task 8. `design/42 §3` → Global Constraints и команды приёмки каждой задачи.
`design/43 §3` (строка M2) → Task 8.

**Type consistency.** `Mesh`/`Frame`/`DrawBatch` определены в Task 1 и используются в
Tasks 4–5. `Document`/`ApplyError`/`StrokeCommit` — Task 2, используются в Tasks 3–6.
`Pencil`/`brush_engine` — Task 3, используются в Tasks 4–6. `GeometryFixture`/`geometry_digest`
— Task 5. `PushSample`/`Percentiles` — Task 6, попадают в CSV и отчёт Task 8.
`FfGeometryView` — Task 4, используется в Task 7.

**Dependency order.** `1, 2, 3 → 4 → 7 → 8`; `1, 2, 3 → 5 → 8`; `3 → 6 → 8`. Задачи 1 и 2
независимы и могут идти в двух worktree; Task 3 не трогает `render`/`core`, Task 4 —
единственная точка сборки. Контрактные изменения (`Vertex`, `GeometryBuf`) закрываются
до Task 1 одним решением человека; `test-change` для `Remove` — до Task 2.

**Review Focus tests.** Батч-инвариантность — Task 3 `batch_split_does_not_change_a_byte`.
Float/NaN/wasm — Task 5 `fma_canary`/`negative_zero` + `mise run golden-cross`, Task 3
`non_finite_sample_is_bad_params`. R-tree — Task 2 `query_matches_linear_scan_after_every_step`
и `debug_check`, Task 1 `frame_is_byte_identical_for_the_same_document`. Undo/надгробия —
Task 2 `remove_parent_cascades_and_undo_restores_the_same_ids` и
`thousand_random_undo_redo_steps_match_the_reference_model`. FFI — Task 4
`stroke_reaches_the_document_and_undo_removes_it`, `finish_reports_buffer_full_and_writes_nothing`,
inline `panic_is_reported_as_poisoned`.

**Решённые противоречия (см. Prerequisites).** `Vertex` — 24 байта, `alpha` убран; решено;
человек. `Remove` каскаден против `design/45 §4.3` — действует `design/46`, тест M1
меняется `test-change`. `SampleMode::Append` — в M2 полная замена. Повторный `(actor, seq)`
— no-op `AlreadyApplied`, а не `Conflict`. `BrushError::Internal` — tuple, не struct.
`conformance` теряет `no_std` ради `Instant`/CSV. `origin` штриха — `Plugin`, хотя
`design/46` его не фиксирует; это решение записано в Task 2.

**Proportion.** План не переписывает алгоритмы `design/46`: кисть — ссылка на `§3.3`,
R-tree — на `§1.4`, golden — на `§5.1–5.2`. Код в плане — сигнатуры, тесты и команды;
реализация остаётся в задачах.

## Next plan

`plan/58-m3-store.md` — поколения, lock, `--frozen`, safe mode, crash-счётчик, GC,
подпись dev-ключом. M3 не начинается до подписи M2: `fastform-store` использует
`Document::to_decoded`/`from_decoded` и тот же `ChangeSet`, поэтому сначала должен быть
закрыт вопрос `Vertex` и подписаны golden-данные M2.

