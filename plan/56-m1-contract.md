# M1: контракт API v0 — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** реализовать и доказать формы `design/45-api-v0-shapes.md`: типы
`fastform-api`, канонический CBOR, `ChangeSet` и его инверсию, схемы
манифестов, WIT, C ABI и коды ошибок.

**Architecture:** `fastform-api` — `no_std` + `alloc`, только формы;
`fastform-math` — детерминированные функции без `alloc`; `fastform-core` —
документ и инверсия `ChangeSet`, не знает GPU и плагинов;
`fastform-compose` — манифесты и генерация схем; `fastform-ffi` —
единственный `unsafe`-крейт, тонкий маршалинг.

**Tech Stack:** Rust 1.100.0, edition 2024, `cbor2` 1.2 (alloc,
default-features=false), `serde_bytes` 0.11, `libm` 0.2
(default-features=false), `schemars =1.2.3`, `serde` 1, `jsonschema` 0.66,
`cbindgen` 0.29 (внешний), `wasm-tools` (внешний).

**Spec:** `design/45-api-v0-shapes.md` (обязателен к прочтению перед каждой
задачей; при расхождении плана и спеки побеждает спека).

## Global Constraints

- `unsafe_code = "deny"` во всём workspace; `#![forbid(unsafe_code)]` в
  каждом крейте, кроме `fastform-ffi`; в `ffi` — `#![allow(unsafe_code)]`
  и `#![deny(unsafe_op_in_unsafe_fn)]`.
- `fastform-api`, `fastform-math` — `no_std`; `api` может `extern crate alloc`.
- Внешние зависимости — `default-features = false` с явными фичами.
- `fastform-math` без `alloc`; без `HashMap`/`HashSet`; без прямых
  `f32::sin/cos/sqrt/powf` в `api`/`math`/`core` — только обёртки `math`.
- `size_of`/`align_of` — тесты, а не комментарии; значения из `design/45 §3`.
- Все ошибки — типизированные коды; строк в error-позициях нет.
- Никаких `cfg(target_*)` в `api`, `math`, `core`, `compose`.
- Один коммит на задачу; сообщение одной строкой по-русски + трейлер
  `Co-Authored-By: Claude Code <noreply@anthropic.com>`.
- Любая правка protected-policy путей (`Cargo.toml`, `clippy.toml`,
  `deny.toml`, `rust-toolchain.toml`, `mise.toml`, `.config/**`, `.cargo/**`,
  `.ast-grep/**`, `.github/workflows/**`, `xtask/**`) требует
  `xtask doctor --write-policy` и метки `gate-change` в сообщении коммита;
  иначе L2 `policy_digest` валит сборку. Это касается Tasks 6–8.
- Тесты — inline-модули или `crates/<crate>/tests/*.rs`; корневого `tests/`
  нет. Интеграционные фикстуры живут рядом с крейтом.
- Каждый публичный тип имеет doc-комментарий; каждый модуль — `//!`.

## Review Focus

1. **Границы.** `core` не тянет `render`/`store`/`compose`; `api` не тянет
   ничего выше; плагин не получает `&mut Doc`. Проверка — `xtask imports`.
2. **Детерминизм.** Кодирование CBOR побайтово одинаково на x86_64 и
   aarch64; NaN канонизирован; порядок карт отсортирован.
3. **Совместимость вперёд.** Неизвестные CBOR-поля сохраняются; неизвестный
   payload не теряет объект (переходит в `Unavailable`).
4. **Владение в FFI.** Ни один указатель не переживает вызов; паника не
   пересекает границу; `BufferFull` не пишет частичный результат.
5. **Обратимость.** `apply` + `inverse` возвращает документ к побайтово
   равному состоянию; 1000 случайных операций без расхождений.

---

### Task 0: манифест — исключение для контрактных тестов

**Причина.** Контрактный тест (`size_of`, существование типа, `no_std`)
не может быть красным на родителе: типа там ещё нет, а `red-check` отвергает
compile error. Это не ослабление защиты от подгонки, а честная граница:
red-evidence применима к поведенческим тестам, не к тестам формы.

**Files:**
- Modify: `xtask/src/manifest.rs`, `xtask/src/main.rs`
- Modify: `xtask/tests/test_manifest.rs`

**Interfaces:**
- Produces: поле записи `red_status = "commit" | "not-applicable"` и
  `reason: String`; `xtask test-manifest mark-contract --test <path>
  --reason <text>`; `check` требует непустой `reason` и путь под
  `crates/fastform-api/` или `crates/fastform-math/` для
  `not-applicable`; `generate` никогда не ставит `not-applicable` сам.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn not_applicable_requires_reason_and_api_or_math_path() {
    let mut m = Manifest::empty();
    m.tests.push(entry("crates/fastform-core/tests/x.rs", "not-applicable", ""));
    assert!(m.validate(...).is_err());
    m.tests[0].reason = "contract test".into();
    assert!(m.validate(...).is_err()); // core не разрешён
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test test_manifest`
Expected: FAIL — `red_status` not found.

- [ ] **Step 3: Implement**

`red_status: "commit"` — текущее поведение; `not-applicable` разрешён при
`reason`, начинающемся `greenfield:`, пустом `red_commit` и одном из двух:
файл в `5281b19` (M0-head) не существовал/не содержал
`#[test]`/`#[cfg(test)]` и лежит в `api`/`math`; либо каталог
`crates/<crate>/` в `5281b19` отсутствовал **и** крейт входит в явный
список M1 (`fastform-core`, `fastform-compose`, `fastform-ffi`); другой
новый крейт — отказ. Отдельно `tooling:` — для `xtask/tests/**` и
`crates/fastform-conformance/tests/**`: это тесты контура, не продукта.
Проверяется `git show`/`git cat-file`. `4ac577a` не годится: там workspace
ещё нет. После M1 ни файлы, ни крейты не greenfield,
поэтому пометить новый тест нельзя. Поведенческий тест поверх
существующего кода так пометить нельзя. `test-diff-guard` продолжает защищать такие тесты
от правки после ревью. Существующие записи без поля читаются как `commit`.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask` → PASS.
Run: `cargo run -q -p xtask -- test-manifest check --staged` → ok.

- [ ] **Step 5: Commit**

```bash
git add xtask
git commit -m "feat(m1): исключение red-доказательств для контрактных тестов"
```

---

### Task 1: `fastform-math` — детерминированные функции

**Files:**
- Modify: `crates/fastform-math/Cargo.toml`
- Modify: `crates/fastform-math/src/lib.rs`
- Test: inline `#[cfg(test)] mod tests` в `lib.rs`

**Interfaces:**
- Produces: `pub fn sqrt(x: f32) -> f32`, `sin`, `cos`, `pow(x: f32, y: f32)`,
  `abs`, `min`, `max`, `floor`, `ceil`, `round`; `pub const PI: f32`.
- Produces: `pub struct Vec2`, `Rect`, `Mat2x3` с методами из `design/45 §3`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn sizes_match_the_contract() {
    assert_eq!(core::mem::size_of::<Vec2>(), 8);
    assert_eq!(core::mem::size_of::<Rect>(), 16);
    assert_eq!(core::mem::size_of::<Mat2x3>(), 24);
}

#[test]
fn sqrt_is_deterministic_and_matches_reference() {
    assert_eq!(sqrt(4.0), 2.0);
    assert_eq!(sqrt(2.0).to_bits(), 0x3fb5_04f3); // 1.4142135
    assert!(sqrt(-1.0).is_nan());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-math`
Expected: FAIL — `cannot find function sqrt`.

- [ ] **Step 3: Implement**

`Cargo.toml`: `libm = { version = "0.2", default-features = false }`.
`lib.rs`: `#![no_std]`, `#![forbid(unsafe_code)]`; обёртки вызывают `libm::*`,
не методы `f32`. `Vec2`/`Rect`/`Mat2x3` — `#[repr(C)]`, `Copy`, без `alloc`.

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-math` → PASS.
Run: `cargo check -p fastform-math --target thumbv7em-none-eabihf` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-math
git commit -m "feat(m1): детерминированная математика"
```

---

### Task 2: `fastform-api` — идентификаторы и скалярные типы

**Files:**
- Create: `crates/fastform-api/src/id.rs`, `version.rs`, `geometry.rs`
- Modify: `crates/fastform-api/src/lib.rs`
- Test: inline-модули в каждом файле; `crates/fastform-api/tests/size_contract.rs`

**Interfaces:**
- Produces: `ObjId { actor, counter }`, `ActorId(u64)`, `DocumentId([u8;16])`,
  `TxId`, `PluginId`, `PrefixVersion`, `PluginRef`, `InterfaceRef`,
  `InterfaceName`, `PluginIdRef<'a>`, `MediaType`, `Sampling`, `Color`,
  `Sample`, `Vertex`, `StrokeStyle`, `OrderKey`.
- Consumes: `fastform_math::{Vec2, Rect, Mat2x3}`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn sample_and_vertex_match_the_contract() {
    assert_eq!(size_of::<Sample>(), 32);
    assert_eq!(align_of::<Sample>(), 8);
    assert_eq!(size_of::<Vertex>(), 24);
    let s = Sample { x: 0.0, y: 0.0, pressure: 1.0, tilt_x: 0.0, tilt_y: 0.0,
                     _reserved: 0.0, t_micros: 7 };
    assert_eq!(s._reserved, 0.0);
}

#[test]
fn obj_id_round_trips_and_reserves_sentinels() {
    let actor = ActorId::new(3).unwrap();
    let id = ObjId::new(actor, 9).unwrap();
    assert_eq!(id.actor(), actor);
    assert_eq!(id.counter(), 9);
    assert!(ActorId::new(0).is_none());
    assert!(ObjId::new(actor, 1).is_none());
    assert_ne!(ObjId::ROOT, ObjId::NONE);
    assert_eq!(size_of::<ObjId>(), 16);
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-api`
Expected: FAIL — module `id` not found.

- [ ] **Step 3: Implement**

`ObjId`/`ActorId` — приватные поля, доступ через `actor()`/`counter()`.
`ActorId::new` принимает любое `u64`, кроме 0; `ObjId::new` требует
`actor != 0`, `counter >= 2` (0/1 — `ROOT`/`NONE`), без ограничения 48
битами. `PluginId::new` — reverse-DNS, `[a-z0-9.-]`, ≤ 96; `MediaType::new` —
`type/subtype`, lowercase. `Color(pub u32)`; `Sample._reserved` публичное
поле, но `Sample::new` всегда пишет `0.0`.

- [ ] **Step 4: Закрыть unit post-red gap (R33)**

`test_diff_guard::post_red_changes` сейчас применяется только к
`kind = integration|bin`: unit-тест живёт в том же файле, что и реализация,
поэтому коммит реализации после red-коммита неотличим от правки теста.
Расширить проверку на unit-записи: для каждого коммита в диапазоне
`red_commit..HEAD` по пути записи смотреть diff (`git show --format= --unified=0`)
и требовать `test-change` только тогда, когда в диффе меняется строка теста —
`#[test]`, `assert`/`assert_eq`/`assert_ne`, `proptest!` или `#[cfg(test)]`.
Коммит, который меняет только реализацию, проходит.

Seeded-тесты: (а) unit-запись, red-коммит с тестом, следующий коммит меняет
только реализацию → guard зелёный; (б) следующий коммит ослабляет
`assert`-строку без `test-change` → violation; (в) тот же коммит с
`test-change` в сообщении → зелёный.

- [ ] **Step 5: Verify**

Run: `cargo test -p fastform-api` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.

- [ ] **Step 6: Commit**

```bash
git add crates/fastform-api
git commit -m "feat(m1): идентификаторы и скаляры API"
```

---

### Task 3: `fastform-api` — документ, `DocView`, `ChangeSet`, `Patch`

**Files:**
- Create: `crates/fastform-api/src/document.rs`, `changeset.rs`, `docview.rs`,
  `patch.rs`, `resource.rs`
- Modify: `crates/fastform-api/src/lib.rs`
- Test: `crates/fastform-api/tests/change_set_contract.rs`

**Interfaces:**
- Consumes: Task 2 types.
- Produces: `DocumentHeader`, `ActorRecord`, `ObjectRecord`, `ObjStamp`,
  `Tombstone`, `Payload`, `StrokePayload`, `ImagePayload`, `EmbeddedPayload`,
  `UnavailablePayload`, `ChangeSet`, `TxId`, `ChangeRef`, `Base`, `Origin`,
  `Precondition`, `Op` (включая `Ext`), `Patch`, `FieldPatch`,
  `PayloadPatch`, `OrderKey`, `DocView`, `ResourceView`, `ResourceError`,
  `BrushEngine`, `BrushStroke`, `BrushParams`, `BrushInfo`, `BrushResult`,
  `GeometryBuf`, `FrameStats`, `CostHint`, `BrushError`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn change_set_limits_are_enforced() {
    let mut ops = Vec::new();
    for i in 0..4097u32 { ops.push(Op::Remove { id: ObjId::ROOT }); }
    let cs = ChangeSet {
        schema: 1,
        doc: DocumentId::new([0x01; 16]),
        tx: TxId { actor: ActorId::new(7).unwrap(), seq: 1 },
        lamport: 1,
        base: Base { rev: 1, deps: vec![] },
        start_op: 1,
        origin: Origin::User,
        gesture: None,
        pre: vec![],
        ops,
        unknown: vec![],
    };
    assert_eq!(cs.validate(), Err(ErrorCode::LimitExceeded));
}

#[test]
fn brush_traits_are_object_safe_and_metadata_sizes_hold() {
    fn takes_engine(_: &dyn BrushEngine) {}
    fn takes_stroke(_: &mut dyn BrushStroke) {}
    let _ = takes_engine;
    let _ = takes_stroke;
    assert_eq!(size_of::<CostHint>(), 12);
    assert_eq!(size_of::<FrameStats>(), 8);
    assert_eq!(size_of::<BrushResult>(), 24);
}

#[test]
fn unknown_payload_is_preserved() {
    let p = Payload::Unavailable(UnavailablePayload {
        original_type: "com.example.3d".into(),
        original_bytes: vec![1, 2, 3],
        reason: UnavailableReason::UnknownType,
        unknown: vec![],
    });
    assert!(matches!(p, Payload::Unavailable(_)));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-api --test change_set_contract`
Expected: FAIL — types not found.

- [ ] **Step 3: Implement**

Точно по `design/45 §4–5`. `Payload` в памяти — enum; на проводе
дискриминатор — строка `"kind"`, числового `kind_tag` нет.
`ChangeSet::validate() -> Result<(), ErrorCode>` проверяет ≤ 4096 ops,
≤ 16 patches, ненулевой `seq`, `samples` ≤ 1 МиБ на op; превышение —
`ErrorCode::LimitExceeded`. `DocView` — трейт из §4.4, только `&self`.
`UnavailablePayload::original_bytes` ≤ 1 МиБ.

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-api` → PASS; `verify --only no_std` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-api
git commit -m "feat(m1): документ, DocView и ChangeSet"
```

---

### Task 4: канонический CBOR и контейнер

**Files:**
- Create: `crates/fastform-api/src/cbor/mod.rs`, `encode.rs`, `decode.rs`,
  `canonical.rs`, `container.rs`
- Modify: `crates/fastform-api/src/lib.rs`, `crates/fastform-api/Cargo.toml`
- Test: `crates/fastform-api/tests/cbor_canonical.rs`,
  `crates/fastform-api/tests/container.rs`
- Fixture: `crates/fastform-api/tests/fixtures/document.cbor`,
  `document.fastform`

**Interfaces:**
- Consumes: Task 2–3 types.
- Produces: `pub fn encode_document(&DecodedDocument) -> Result<Vec<u8>, CborError>`;
  `pub fn decode_document(&[u8]) -> Result<DecodedDocument, CborError>`;
  `DecodedDocument { header: DocumentHeader, objects: Vec<ObjectRecord>,
  tombstones: Vec<Tombstone>, resources: Vec<ResourceMeta>, unknown: Unknown }`;
  `ResourceBytes { id: ResourceId, bytes: Vec<u8> }`; `CborError` deriving
  `Debug + PartialEq`;
  `pub fn encode_container(&DecodedDocument, &[ResourceBytes]) -> Vec<u8>`;
  `pub fn decode_container(&[u8]) -> Result<(DecodedDocument, Vec<ResourceBytes>), ContainerError>`;
  `pub fn document_digest(&[u8]) -> [u8; 32]` =
  BLAKE3("fastform/document/v1" || cbor);
  `pub fn encode_change_set(&ChangeSet) -> Vec<u8>`, `decode_change_set`.
- Layout: `design/45 §8.1–8.5`; `samples` — bstr 32-byte LE; text keys;
  `container_version` и `format_version` независимы.

- [ ] **Step 1: Write the failing test**

`sample_document()` — тестовая фикстура в `tests/cbor_canonical.rs`: один
`DocumentHeader` с `DocumentId::new([0x01;16])`, один stroke-объект с
`ObjId::new(ActorId::new(1).unwrap(), 2)`, пустые resources/unknown.

```rust
#[test]
fn encoding_is_deterministic_and_sorted() {
    let doc = sample_document();
    let a = encode_document(&doc).unwrap();
    let b = encode_document(&doc).unwrap();
    assert_eq!(a, b);
    let decoded = decode_document(&a).unwrap();
    let c = encode_document(&decoded).unwrap();
    assert_eq!(a, c);
}

#[test]
fn document_rejects_nan_and_normalizes_negative_zero() {
    let mut doc = sample_document();
    doc.objects[0].transform.m[0] = f32::NAN;
    assert_eq!(encode_document(&doc), Err(CborError::NonFinite));
    doc.objects[0].transform.m[0] = -0.0;
    let bytes = encode_document(&doc).unwrap();
    let back = decode_document(&bytes).unwrap();
    assert_eq!(back.objects[0].transform.m[0].to_bits(), 0.0f32.to_bits());
}

#[test]
fn unknown_fields_survive_round_trip() {
    let mut doc = sample_document();
    doc.header.unknown.push(("future".into(), vec![0x18, 0x4d]));
    let bytes = encode_document(&doc).unwrap();
    let decoded = decode_document(&bytes).unwrap();
    let again = encode_document(&decoded).unwrap();
    assert_eq!(again, bytes);
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-api --test cbor_canonical`
Expected: FAIL — `cbor` module not found.

- [ ] **Step 3: Implement**

`cbor2 = { version = "1.2", default-features = false, features = ["alloc", "derive"] }`
(MIT, no_std+alloc, `to_canonical_vec` реализует RFC 8949 §4.2.1);
`serde_bytes = { version = "0.11", default-features = false, features = ["alloc"] }`
— без него `Vec<u8>` сериализуется как CBOR-массив, а не bstr
(`#[serde(with = "serde_bytes")]` на samples/resources). Неизвестные поля —
`design/45` `Unknown = Vec<(String, Vec<u8>)>`: писатель сортирует по
закодированному ключу, отвергает дубликаты и вставляет value-байты как есть
(не как bstr). `cbor2::Value`/`RawValue` на границе не используются.
Логический документ — **map**
`{ "header", "objects", "tombstones", "resources", ?"unknown" }` из
`design/45 §8.1`, не массив. Ключи — текстовые; canonical-сортировка
побайтово-лексикографическая по закодированному ключу, не length-first.
Перед кодированием валидатор запрещает `NaN`/`Inf` и нормализует `-0.0`.
Контейнер FFRM — отдельный слой (`container.rs`), не часть CBOR-элемента.

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-api` → PASS.
Run: `cargo run -q -p xtask -- verify --only no_alloc` → ok (энкодер не в
hot path; `alloc` разрешён).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-api
git commit -m "feat(m1): канонический CBOR документа и ChangeSet"
```

---

### Task 5: `fastform-core` — применение и инверсия `ChangeSet`

**Files:**
- Create: `crates/fastform-core/Cargo.toml`, `src/lib.rs`, `src/document.rs`,
  `src/apply.rs`, `src/inverse.rs`
- Modify: `Cargo.toml` (член workspace появляется автоматически через `crates/*`)
- Test: `crates/fastform-core/tests/apply_inverse.rs`

**Interfaces:**
- Consumes: `fastform_api::{ChangeSet, Op, Patch, ObjectRecord, DocView}`.
- Produces: `pub struct Document`; `impl DocView for Document`;
  `pub fn from_decoded(DecodedDocument, Vec<ResourceBytes>) -> Result<Document, ApplyError>`;
  `pub fn to_decoded(&self) -> (DecodedDocument, Vec<ResourceBytes>)`
  (единственный мост к CBOR; байты ресурсов не теряются; второго DTO нет);
  `pub fn apply(&mut self, cs: &ChangeSet) -> Result<ChangeSet, ApplyError>`,
  где возвращённый набор — инверсия с `Origin::Undo { of: cs.tx }`;
  `pub fn apply_inverse(&mut self, cs: &ChangeSet) -> Result<(), ApplyError>`;
  `pub fn undo(&mut self) -> Result<Option<TxId>, ApplyError>`,
  `pub fn redo(&mut self) -> Result<Option<TxId>, ApplyError>` — стек только
  для локальных `User`/`Plugin` наборов, `Remote`/`Derived`/`Replay` в
  историю не входят;
  `pub fn bounds(&self) -> Option<Rect>`, `pub fn object_count(&self) -> usize`;
  `pub fn children(&self, parent: ObjId) -> &[ObjId]` (срез из хранимого
  отсортированного `Vec`, без аллокации), сортировка по
  `(pos, actor, counter)`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn apply_then_inverse_restores_the_document() {
    let mut doc = Document::fixture();
    let before = doc.canonical_objects();
    let cs = fixture_change_set(&doc);
    let inv = doc.apply(&cs).unwrap();
    doc.apply_inverse(&inv).unwrap();
    assert_eq!(doc.canonical_objects(), before);
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-core --test apply_inverse`
Expected: FAIL — crate does not exist.

- [ ] **Step 3: Implement**

Дерево: `BTreeMap<ObjId, ObjectRecord>` + `children: BTreeMap<ObjId, Vec<ObjId>>`
(отсортированы по `(pos, actor, counter)`) + `tombstones: BTreeMap<ObjId, ObjStamp>`.
`apply` атомарен: сначала проверяет `cs.doc == doc.id`, `cs.schema == 1`,
`cs.base.rev == doc.generation` (для локальных origin), все предусловия и
весь набор на копии индексов, затем применяет; при ошибке состояние не
меняется. Инверсия снимает before-значения
для каждого `Modify`/`Remove`/`Move`/`Ext`.

Frozen rules, each with a seeded test:

- `cs.lamport == 1 + max(cs.base.deps.lamport)`; после успеха
  `lamport = max(lamport, cs.lamport)`, `frontier = [{cs.tx, cs.lamport}]`
  (линейный режим), `generation += 1`.
- `ops = []` — no-op: не меняет `generation`/`lamport`/`frontier`,
  инверсия пустая.
- Повторный `(actor, seq)` → `AlreadyApplied`, документ не меняется
  (apply-twice property).
- `Remove` с живыми детьми → `Conflict`; каскад только явными операциями
  «дети → родитель».
- `Add` поверх надгробия разрешён только для `Undo`/`Redo` и несёт
  исходный `ObjectRecord` из истории (его `at` — последнее изменение до
  удаления); `at` надгробия при этом не сравнивается. Обычный `Add` того
  же id — `Conflict`.
- `Add` actor по origin: local — `tx.actor`, remote — remote actor,
  Undo/Redo — исходный `id.actor`.
- Никаких `HashMap` (порядок итерации).

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-core` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok
(`core → api, math` разрешено).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-core Cargo.toml
git commit -m "feat(m1): документ и инверсия ChangeSet"
```

---

### Task 6: `fastform-compose` — манифест, конфиг, lock и схемы

**Files:**
- Create: `crates/fastform-compose/Cargo.toml`, `src/lib.rs`, `src/manifest.rs`,
  `src/config.rs`, `src/lock.rs`, `src/schema.rs`
- Create: `contracts/schema/v1/plugin.schema.json`, `config.schema.json`,
  `lock.schema.json`, `document.cddl`, `changeset.cddl`, `generated.json`
- Create: `contracts/examples/v1/plugin/minimal.toml`,
  `contracts/examples/v1/config/minimal.toml`,
  `contracts/examples/v1/lock/minimal.toml`
- Modify: `xtask/src/codegen.rs` (или новый модуль), `xtask/src/checks/mod.rs`
- Test: `crates/fastform-compose/tests/schemas.rs`, `xtask/tests/codegen.rs`

**Interfaces:**
- Produces: `Manifest`, `Config`, `ResolvedConfig`, `Lock` (serde,
  `deny_unknown_fields`); `pub fn plugin_schema() -> String`,
  `config_schema()`, `lock_schema()`; `pub fn config_hash(&ResolvedConfig)
  -> [u8; 32]` = BLAKE3(canonical CBOR); `pub fn generate_all(root: &Path)
  -> Result<()>`; `xtask codegen --check` перегенерирует схемы в память и
  сравнивает байты.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn manifest_examples_validate_and_unknown_fields_fail() {
    let manifest: Manifest = toml::from_str(include_str!("../../../contracts/examples/v1/plugin/minimal.toml")).unwrap();
    assert_eq!(manifest.plugin.api_level, 1);
    let bad = include_str!("../../../contracts/examples/v1/plugin/minimal.toml").replace("api_level = 1", "api_level = 1\nunknown = true");
    assert!(toml::from_str::<Manifest>(&bad).is_err());
}

#[test]
fn config_hash_ignores_formatting_and_comment_changes() {
    let a = resolve_config(include_str!("../../../contracts/examples/v1/config/minimal.toml")).unwrap();
    let reformatted = include_str!("../../../contracts/examples/v1/config/minimal.toml")
        .replace("config_version = 1", "config_version = 1\n\n# same config, different bytes");
    let b = resolve_config(&reformatted).unwrap();
    assert_eq!(config_hash(&a), config_hash(&b));
}

#[test]
fn lock_generation_is_byte_deterministic() {
    let lock = Lock::fixture();
    assert_eq!(toml::to_string(&lock).unwrap(), toml::to_string(&lock).unwrap());
    assert_eq!(lock.sorted_packages(), lock.sorted_packages());
}

#[test]
fn negative_examples_fail_validation() {
    for path in negative_example_paths() { assert!(validate_example(&path).is_err(), "{path}"); }
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-compose`
Expected: FAIL — crate does not exist.

- [ ] **Step 3: Implement**

`schemars = { version = "=1.2.3", default-features = false, features = ["derive", "std"] }`
(точный пин: структура схемы не обещана стабильной между версиями);
`serde = { version = "1", default-features = false, features = ["derive", "alloc"] }`;
`toml = { version = "0.8", default-features = false, features = ["parse", "display"] }`;
`serde_json` — без `preserve_order`; `jsonschema = "0.66"` с
`should_validate_formats(true)`. `$id` — константа
`https://fastform.dev/schema/v1/<name>.schema.json`; `$comment` —
`generated by xtask codegen; do not edit`.
Схемы — JSON Schema 2020-12, ключи отсортированы (`serde_json` с
`preserve_order` не включать; сортировать вручную при записи). `Manifest`
включает `capabilities.embedded`, `capabilities.document.resources =
"none" | "read"` и `activation.on_media_type = [* media-type]` из
`design/45 §9`; `permissions.filesystem` остаётся только про внешний мир. `config_hash` считается по `ResolvedConfig`, не по
байтам TOML. `xtask codegen --check` расширяется: `tasks/index.md` +
три схемы + `contracts/ffi/fastform.h`.

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-compose` → PASS.
Run: `cargo run -q -p xtask -- codegen --check` → ok.
Run: `cargo run -q -p xtask -- verify --only codegen` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-compose contracts xtask
git commit -m "feat(m1): манифесты, конфиг, lock и генерация схем"
```

---

### Task 7: WIT-контракты и проверка

**Files:**
- Create: `contracts/wit/brush.wit`, `document.wit`, `eraser.wit`,
  `selection.wit`, `import-export.wit`, `panel.wit`
- Create: `xtask/src/checks/wit.rs`
- Modify: `xtask/src/checks/mod.rs`, `xtask/tests/verify.rs`
- Test: `xtask/tests/wit.rs`

**Interfaces:**
- Produces: `check::wit::run(&Path)` — L2 check `wit`; `wasm-tools component
  wit contracts/wit` должен парсить пакет.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn check_rejects_a_wit_file_with_a_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("contracts/wit")).unwrap();
    std::fs::write(dir.path().join("contracts/wit/bad.wit"), "package x; interface {").unwrap();
    let v = xtask::checks::wit::run(dir.path()).unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].rule, "wit");
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test wit`
Expected: FAIL — module `wit` not found.

- [ ] **Step 3: Implement**

WIT по `design/41 §6`: `brush`, `eraser`, `selection`, `import-export`,
`panel`, `document` (чтение). Пакет `fastform:api@1`. Проверка вызывает
`wasm-tools component wit <root>/contracts/wit`; отсутствие `wasm-tools` —
violation `wit-tool`, не skip. Seeded-тест с валидным файлом — ok.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test wit` → PASS.
Run: `cargo run -q -p xtask -- verify --only wit` → ok.

- [ ] **Step 5: Commit**

```bash
git add contracts/wit xtask
git commit -m "feat(m1): WIT-контракты и проверка"
```

---

### Task 8: `fastform-ffi` — C ABI, заголовок и C-smoke

**Files:**
- Create: `crates/fastform-ffi/Cargo.toml`, `src/lib.rs`
- Create: `cbindgen.toml`, `contracts/ffi/fastform.h`
- Create: `crates/fastform-ffi/tests/c_smoke.c`, `tests/ffi_smoke.rs`
- Modify: `xtask/src/codegen.rs`, `xtask/src/checks/mod.rs`

**Interfaces:**
- Consumes: `fastform_api`, `fastform_core`.
- Produces: функции из `design/45 §10`; `FfStatus`; `FfDoc` opaque.

`cbindgen` — внешний инструмент (MPL-2.0 не входит в граф зависимостей),
вызывается из `xtask`: `cbindgen --config cbindgen.toml --crate fastform-ffi
--output contracts/ffi/fastform.h`. `codegen --check` перегенерирует во
временный файл и сравнивает байты.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn codegen_check_rejects_a_missing_header() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("contracts/ffi")).unwrap();
    let v = xtask::checks::codegen::run(dir.path()).unwrap();
    assert!(v.iter().any(|v| v.rule == "codegen"));
}

#[test]
fn save_with_a_small_buffer_writes_nothing_and_reports_the_size() {
    let doc = ffi::doc_fixture();
    let mut buf = [0u8; 4];
    let mut written = 0usize;
    let status = unsafe { ff_doc_save(doc.as_ptr(), buf.as_mut_ptr(), buf.len(), &mut written) };
    assert_eq!(status, 11); // BufferFull
    assert!(written > buf.len());
    assert_eq!(buf, [0u8; 4]);
}

#[test]
fn a_panic_returns_poisoned_and_does_not_cross_the_boundary() {
    let doc = ffi::poisoning_doc_fixture();
    let status = unsafe { ff_doc_undo(doc.as_ptr()) };
    assert_eq!(status, 7); // Poisoned
    assert_eq!(unsafe { ff_doc_object_count(doc.as_ptr()) }, 0);
}

#[test]
fn two_codegen_runs_are_byte_identical() {
    assert_eq!(xtask::codegen::generate_all_bytes(".").unwrap(),
               xtask::codegen::generate_all_bytes(".").unwrap());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-ffi`
Expected: FAIL — crate does not exist.

- [ ] **Step 3: Implement**

`crate-type = ["staticlib", "cdylib"]`; `#![allow(unsafe_code)]`,
`#![deny(unsafe_op_in_unsafe_fn)]`. Каждая функция — `#[unsafe(no_mangle)]
pub extern "C"` + `catch_unwind`; `FfDoc` — `Box<Document>` в
`*mut c_void`. `ff_doc_save` при нехватке места пишет требуемый размер и
возвращает `11`. C-smoke: создать документ из fixture, сохранить, применить
пустой `ChangeSet`, освободить; проверяет, что заголовок компилируется
`clang -std=c11 -Wall -Werror`.

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-ffi` → PASS.
Run: `cargo run -q -p xtask -- codegen --check` → ok.
Run: `cargo run -q -p xtask -- verify --only ffi_smoke` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-ffi contracts/ffi cbindgen.toml xtask
git commit -m "feat(m1): C ABI, cbindgen-заголовок и smoke"
```

---

### Task 9: коды ошибок и `CapToken`

**Files:**
- Modify: `crates/fastform-api/src/error.rs` (15 кодов 0–14 уже есть из
  Task 3; добавить `key()`/`ALL`, не перенумеровывать)
- Create: `crates/fastform-api/src/capability.rs`
- Modify: `crates/fastform-api/src/lib.rs`
- Test: `crates/fastform-api/tests/error_and_cap.rs`

**Interfaces:**
- Produces: `ErrorCode` (15 кодов 0–14 из `design/45 §11.2`), `ErrorCode::key()`
  → `&'static str`, `CapToken { slot, generation }`, `GrantTable`,
  `Cap` enum, `check_cap`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn every_code_has_a_unique_key() {
    let mut keys = std::collections::BTreeSet::new();
    for code in ErrorCode::ALL { assert!(keys.insert(code.key())); }
    assert_eq!(keys.len(), ErrorCode::ALL.len());
}

#[test]
fn a_stale_generation_is_denied() {
    let table = GrantTable::fixture();
    let token = table.issue(PluginId::new("com.example.x").unwrap(), &[Cap::DocumentReadSelection]).unwrap();
    table.revoke_all();
    assert_eq!(table.check(token, Cap::DocumentReadSelection), Err(Denied));
}

#[test]
fn every_right_is_denied_without_a_grant() {
    for cap in Cap::ALL {
        let table = GrantTable::empty();
        let plugin = PluginId::new("com.example.x").unwrap();
        assert_eq!(table.issue(plugin.clone(), &[cap]), Err(Denied), "{cap:?}");
    }
}

#[test]
fn a_derived_token_cannot_widen_rights() {
    let table = GrantTable::fixture();
    let token = table.issue(PluginId::new("com.example.x").unwrap(), &[Cap::DocumentReadSelection]).unwrap();
    let derived = table.narrow(token, Cap::DocumentReadSelection).unwrap();
    assert_eq!(table.check(derived, Cap::DocumentWriteScene), Err(Denied));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-api --test error_and_cap`
Expected: FAIL — types not found.

- [ ] **Step 3: Implement**

`ErrorCode` — `#[repr(i32)]` с явными значениями 0–14 (15 кодов); `key()` — `match`
без `_`-ветки (компилятор ловит новый код). `CapToken` — `#[repr(C)]`, 8
байт. `GrantTable` — `BTreeMap<(PluginId, Cap), Grant>`; `issue` требует
грант; `check` проверяет слот, поколение и право. Негативный тест на каждое
право из `design/45 §11.1` (Cap enum и матрица; дополняет `design/41 §8.3`).

- [ ] **Step 4: Verify**

Run: `cargo test -p fastform-api` → PASS.
Run: `cargo nextest run --workspace` → PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-api
git commit -m "feat(m1): коды ошибок и CapToken"
```

---

### Task 10: приёмка M1

**Files:**
- Create: `plan/milestones/M1.md` (`status: review`, задачи 0–10, поля подписи)
- Create: `tasks/T-0002.md` … `T-0011.md` — по одной на задачу M1
- Modify: `tasks/index.md` через `xtask tasks index`
- Create: `.superpowers/sdd/56-m1-contract/report.md` — итоговый отчёт

- [ ] **Step 1: Run the full contour**

Run: `mise run verify` → 13+ checks ok.
Run: `mise run verify-l2` → 24+ checks ok.
Run: `mise run test` → all tests pass.
Run: `mise run golden` → ok.
Run: `cargo run -q -p xtask -- codegen --check` → ok.

- [ ] **Step 2: Produce the irreversibles list**

Собрать C1/C2/C5/C6/C7 из `design/45 §13` в один список для подписи
человеком: что именно фиксируется, где проверяется, что сломается при
смене.

- [ ] **Step 3: Review**

Свежий reviewer на весь diff M1 + V2 (пять вопросов). Найденные дефекты —
один фикс-раунд и scoped re-review.

- [ ] **Step 4: Commit**

```bash
git add plan tasks .superpowers
git commit -m "docs(m1): приёмка контракта API v0"
```

---

## Self-Review

**Spec coverage.** `design/45 §2` → Task 2; `§3` → Tasks 1–2; `§4–5` →
Tasks 3, 5; `§6` → Tasks 1, 3; `§8` → Task 4; `§9` → Task 6; `§10` → Task 8;
`§11` → Task 9; `§12` → Tasks 4, 6; `§13` → Task 10.

**Type consistency.** `ObjId`/`ActorId` определены в Task 2 и используются
Tasks 3–9. `ChangeSet` определён в Task 3, применяется в Task 5, кодируется
в Task 4, пересекает FFI в Task 8. `Document` — Task 5; `FfDoc` — Task 8.

**Open dependency.** `wasm-tools` и `cbindgen` должны быть установлены до
Task 7/8; контроллер ставит их заранее и фиксирует версии в Task 10.
