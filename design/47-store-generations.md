# 47. Store, поколения и отказоустойчивость (M3) — v2.1

Статус: **проект решения v2.1, 2026-12-13.** Реализуется в M3 (`design/43 §3`). Опирается на
`design/41 §3–5`, `design/42 §2`, `design/43` (M3, R3, R4, P4), `design/44 §7`,
`design/45 §9, §11.2`. Здесь — только решения и точные формы; обоснование, уже записанное в
`design/41`, не повторяется.

v2.1 закрывает второй круг ревью: 52 must-fix v1 и 44 delta-пункта v2/v3 (Приложение D).
Изменена не косметика: граница крейта стала inputs-only (`store → api`), активация получила
durable safe mode, журнал отката, repair указателя и Retry-token; подпись перестала быть
самоссылочной; provenance выводится из источника; карантин применяется к rollback и trial
recovery; cache miss отделён от broken; данные плагинов в M3 не удаляются вообще. Карта
must-fix — Приложение A, delta — Приложение D, отклонённые и отложенные пункты —
Приложения B и C.

Соглашения: идентификаторы и имена файлов — английские, пояснения — русские. Время в UTC,
RFC 3339 — только для отображения; все решения и грации хранятся в epoch-секундах
(`*_unix: u64`). Все хеши — BLAKE3. `blake3:<64 lowercase hex>` — внешняя форма, 32 байта —
внутренняя.

## 0. Решения v2.1 и границы

### 0.1 Что входит в M3 и что нет

Входит (2 недели): крейт `fastform-store`; поколения и указатели; durable safe mode и его три
действия; trial с Retry-token; crash-счётчик; журнал отката; GC с tombstone и fail-closed;
dev-подпись minisign; provenance из источника; машина failpoint и `kill -9` 30 точек (31N CSV-строк).

Не входит: WASM-рантайм и загрузка плагинов (M6); реальный health check (его выполняет хост,
store только фиксирует результат); сеть, канал, индекс и его подпись (M6); **любая работа
T1/T2 и channel**; миграции данных, snapshot и `--restore-data` (M6); UI и строки (M4);
iCloud (`design/43` P4); Windows; несколько одновременных процессов store; несколько
профилей; `fastform lock`; rate limiting; GC данных плагинов; API pins; post-commit crash
streak; проверка `wit_hash`.

Главное решение: **store — это персистентная state machine, а не загрузчик.** Загружает
плагины, проверяет здоровье и рисует кадр хост (`ffi`/`wasm`). Store доходит до шага
«пробное поколение записано, trial durable, указатель переключён», возвращает `BootReport`,
а хост вызывает `commit` или `abort`. Поэтому `kill -9` в любой точке — это смерть процесса
между двумя durable-записями, и восстановление целиком определяется диском.

Store касается периметра безопасности: он проверяет подписи и деревья, ведёт trust store,
владеет safe mode и решает, что активируется. Поэтому безопасность — отдельный раздел (§9), а
не примечание.

### 0.2 Одиннадцать решений, меняющих форму

| # | Решение | Где |
|---|---|---|
| 1 | `store → api` только. Store не знает `compose`, не парсит config/lock, не разрешает зависимости, не считает `config_hash`/`lock_hash`, не реализует `--frozen` и `write_lock`. Вход — `GenerationSpec`/`TargetSet`, собранные хостом | §1.1–1.2, §8 |
| 2 | Trial recovery чинит `current`: валидный trial после durable `attempt+1` выполняет тот же атомарный swap, что и обычная активация. `commit` проверяет `current == generation` как assertion | §4.2, §4.3 |
| 3 | Safe mode — durable и sticky. Автоматическая причина не снимается обычным boot; выход — явное действие или другой identity конфига | §5.1 |
| 4 | `abort` принимает текущий `Activation` с Retry-token; повторный вызов не двигает счётчик, новая неудача после Retry двигает ровно на 1 | §1.3, §4.4 |
| 5 | Rollback — prepare/commit с журналом `pending-change.json`: оба снимка (config и lock) восстанавливаются из одного immutable поколения, убийство между ними завершается на следующем boot | §6 |
| 6 | Quarantine — часть identity поколения и применяется до `target_set_hash`; quarantined `(id, version)` не активируется, dependents отключаются | §3.4, §9.8 |
| 7 | Provenance — из источника, не из заявленного tier. Store несёт `source: SourceClass`; safe mode активен только для bundle-pinned id; `core` из локального файла отвергается | §9.1 |
| 8 | Подпись покрывает `plugin.toml || tree_hash`, а `tree_hash` **исключает ровно** `[signature].file`. Самоссылочности нет; файл подписи остаётся в дереве и переживает GC | §3.3 |
| 9 | Lock — локальная истина хоста, но store сверяет его с подписанным `plugin.toml` (api_level, tier, interfaces, capabilities, dependencies). `artifact_hash` — не identity | §9.6 |
| 10 | M3 гарантирует process-crash (SIGKILL) consistency, не power-loss. `File::sync_all` — это `fsync(2)`, не `F_FULLFSYNC`. Power-loss — отдельный именованный гейт | §4.5 |
| 11 | M3 не удаляет `data/<plugin_id>/` вообще. `--purge`, tombstones и GC данных отложены с триггером; GC никогда не обходит `data/` | §7.4 |

### 0.3 Что считается успехом активации

Успех — не «процесс не упал», а «на диске нет состояния, из которого нет детерминированного
выхода». Для каждой точки падения следующий boot обязан вернуть `Ok(BootReport)` и одно из
трёх: старое поколение, новое поколение (trial или Normal после commit) либо safe mode с
корректной причиной. `Err` в recovery-boot допустим только при неустранимой ошибке ввода-вывода
или нарушении контракта вызывающим; environmental-состояния (битый манифест, отсутствующий
артефакт, битый `boot.json`) — это `Ok(SafeMode)` с заполненным отчётом.

## 1. Крейт, владение и входной контракт

### 1.1 `store → api` только

Новый крейт `crates/fastform-store`, `std`, `#![forbid(unsafe_code)]`, наследует
`[workspace.lints]`. Зависимости по workspace: **только `fastform-api`**. Внешние:
`blake3 1.8`, `cbor2 1.2`, `serde 1`, `serde_json 1`, `toml 0.8`, `tar 0.4`, `ruzstd 0.9.1`
(только декодер zstd, без C; 0.8.3 закрыт как RUSTSEC-2026-0344),
`unicode-normalization 0.1`, `unicode-casefold 0.2` (сравнение NFD + full casefold
для запрета регистр/NFC-NFD-коллизий; таблицы данных, без build script),
`minisign-verify 0.2`. Dev: `proptest 1`, `tempfile 3`.

Это решение суда B: `design/42 §2.3` разрешает store только `api`, а
`xtask/src/checks/imports.rs:453` реализует белый список буквально. Добавление
`store → compose` потребовало бы правки жёсткого шва, ADR и фикстур — и притащило бы
статический реестр `plugins/*` в каждую сборку store и в crash-harness, что противоречит
«store никогда не загружает плагины». Разделение compose на `schema` и `compose` тоже не
нужно для M3.

Что остаётся в store: `Hash`/`GenerationId`, каноническое дерево, приём артефакта
(распаковка, `tree_hash`, проверка подписи по публичному ключу и байтам), самосогласованность
манифеста, `target_set_hash`/`quarantine_hash` над собственным списком, trial/указатели/
`boot.json`, quarantine, safe mode, журнал, GC, `data/`.

Что переезжает к вызывающему (хост/`ffi`, который уже зависит от `compose`): разбор
`config.toml`/`lock.toml`/`plugin.toml` типами compose, раскрытие пресетов, разрешение
зависимостей и топосортировка, `config_hash`/`lock_hash`/`settings_hash`, `--frozen`,
`write_lock`, проверка `api_level` и `source` на входе в установку.

Store не копирует типы compose. Он определяет только свой входной словарь
(`GenerationSpec`, `TargetSet`, `GenerationPlugin`, `LockSnapshot`); конверсия — адаптер хоста.
Единственный общий словарь — замороженные `fastform-api` типы `PluginId`/`PrefixVersion`/
`PluginRef`/`InterfaceName`/`InterfaceRef` (`design/45 §2.3`); своих двойников store не
заводит. `Tier` из compose не переносится: store моделирует `source: SourceClass`
(происхождение) и `tier_label: String` (только диагностика).

Для проверки подписи и lock↔manifest store читает `plugin.toml` в приватное
`BoundedManifest`-представление: только поля, которые он сверяет (`plugin.id/version/
api_level/tier`, `entry.path/component_hash/kind`, `interfaces.provides`, поддерево
`capabilities`, `dependencies`, `[signature]`, пути assets). Это не второй источник схемы:
неизвестные поля при чтении допустимы (их покрывает подпись), а запись `generation.toml`
ведётся только store-owned `ManifestPlugin`. Полный `Manifest`/`Lock`/`Config` остаются в
compose.

### 1.2 Входные типы (store-owned)

```rust
pub struct GenerationSpec {
    pub host_api: u32,                 // = SUPPORTED_HOST_API (1)
    pub config_hash: Hash,             // opaque, считает хост/compose
    pub lock_hash: Hash,               // opaque, считает хост/compose
    pub reason: Reason,                // закрытый словарь §1.6
    pub target: TargetSet,             // уже разрешён и топосортирован хостом
    pub snapshot: LockSnapshot,        // байты, которые откат вернёт как есть
}

impl GenerationSpec {
    pub fn validate(&self) -> Result<(), StoreError>;
}

pub struct TargetSet { /* Vec<GenerationPlugin>, проверен конструктором */ }

impl TargetSet {
    pub fn new(plugins: Vec<GenerationPlugin>) -> Result<Self, StoreError>;
    pub fn plugins(&self) -> &[GenerationPlugin];
}

pub struct GenerationPlugin {
    pub id: PluginId,
    pub version: PrefixVersion,
    pub source: SourceClass,           // единственный trust-бит: Builtin = bundle
    pub tier_label: String,            // "core"|"verified"|"community"|"local", диагностика
    pub required: bool,                // хост: обязательный или необязательный
    pub enabled: bool,
    pub api_level: u32,
    pub artifact_hash: Hash,           // адрес сжатого файла, не identity активации
    pub tree_hash: Hash,               // identity активации; покрыт подписью
    pub interfaces: Vec<InterfaceRef>, // frozen api type: name + u16 min version
    pub capabilities: Vec<String>,     // канонический словарь §9.6
    pub dependencies: Vec<PluginRef>,  // точные id@version
    pub optional_dependencies: Vec<PluginRef>, // точные id@version, могут отсутствовать
    pub settings_hash: Hash,           // opaque, считает хост
}

impl GenerationPlugin {
    pub fn bundled(&self) -> bool { matches!(self.source, SourceClass::Builtin) }
}

pub struct LockSnapshot {
    pub config_toml: Vec<u8>,          // байт-в-байт, что вернёт откат
    pub lock_toml: Vec<u8>,
}

pub enum SourceClass { Builtin, Local, File, Channel }

pub struct ArtifactInput<'a> {
    pub path: &'a Path,
    pub source: SourceClass,
}

pub struct Artifact {
    pub id: PluginId,
    pub version: PrefixVersion,
    pub artifact_hash: Hash,
    pub tree_hash: Hash,
    pub size_bytes: u64,
    pub source: SourceClass,
}

pub struct BundleEntry {
    pub version: PrefixVersion,
    pub api_level: u32,
    pub tree_hash: Hash,               // пин descriptor-дерева из bundle
    pub artifact_hash: Hash,           // адрес упакованного descriptor tree
}

pub struct BundleInventory(/* BTreeMap<PluginId, BundleEntry>, host-provided */);
```

`BundleInventory` — trust anchor бандла, а не просто список id: он пинит версию,
`api_level`, `tree_hash` и `artifact_hash` каждого bundled-плагина. Для T0 (статический
Rust в бандле, `design/41 §5.3`) bundle поставляет **descriptor tree**: каталог с
`plugin.toml`, assets и (при наличии) файлом подписи, но без исполняемого кода — код T0
уже слинкован в приложение. Хост материализует этот каталог через `install_artifact` с
`source = Builtin`; store хеширует его как любое другое дерево и сверяет `tree_hash` /
`artifact_hash` / `api_level` с `BundleEntry`. Store никогда не загружает и не исполняет
T0: для него это такое же дерево метаданных, как у T1. Это делает `GenerationPlugin`
валидным для bundled-плагина без исключений из §3.5, а safe mode, fixture «bundle-плагин»
и `BundleInventory`-проверки получают определённое представление.

`GenerationManifest` — persisted-форма поколения; `plugins` — `Vec<ManifestPlugin>`, где
`ManifestPlugin` содержит все поля `GenerationPlugin` (включая `source`) плюс
`signature_key_id: Option<String>` и `signature_hash: Option<Hash>` (заполняются store при
проверке; для `Builtin` — `None`). Это store-owned формат `generation.toml`, а не входной
тип.

Проверки `TargetSet::new`: `id` уникален (одна версия на id в наборе), `id`/`version` валидны,
`tree_hash` уникален для `(id, version)`, зависимости существуют в наборе **с точной
`(id, version)`** и идут раньше зависимых (топосортировка хоста), optional-зависимость, если
присутствует, — тоже с точной версией, размер набора ≤ 4096. Нарушение —
`Err(InvalidArgument)`: это ошибка конвертации хоста, а не environmental-состояние.
`GenerationSpec::validate` дополнительно требует `plugin.api_level == spec.host_api` для
каждого плагина: store сам решает, что активирует, и не полагается только на проверку
адаптера (N5/C-v2). Конструктор также нормализует set-like массивы: `interfaces` сортируется
по `(name, version)`, `capabilities` — по строке, `dependencies`/`optional_dependencies` — по
`(id, version)`, дубликаты отвергаются. Порядок входа хоста не влияет ни на сравнение, ни на
`target_set_hash` (N4/B-v2).

`GenerationSpec.host_api != SUPPORTED_HOST_API` — тоже ошибка контракта (`Err(Unsupported)`).
Store не гадает, что делать с чужим API.

### 1.3 Публичная поверхность

```rust
pub struct Store { /* root, profile, clock, lock_guard, tokens, ... */ }

impl Store {
    pub fn open(
        root: impl Into<PathBuf>,
        profile: ProfileName,
        bundle: BundleInventory,
        options: &OpenOptions,
    ) -> Result<Self, StoreError>;                 // SystemClock

    pub fn open_with_clock(
        root: impl Into<PathBuf>,
        profile: ProfileName,
        bundle: BundleInventory,
        options: &OpenOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StoreError>;

    /// Read-only, без эксклюзивной блокировки. Для `--report`; может видеть
    /// смесь поколений, но каждый файл цел (все писатели используют rename).
    pub fn open_for_report(
        root: impl Into<PathBuf>,
        profile: ProfileName,
    ) -> Result<Self, StoreError>;

    pub fn boot(&mut self, options: &BootOptions, input: BootInput<'_>)
        -> Result<BootReport, StoreError>;
    pub fn commit(&mut self, activation: &Activation) -> Result<Activation, StoreError>;
    pub fn abort(&mut self, activation: &Activation, fault: ActivationFault)
        -> Result<Activation, StoreError>;

    pub fn load_generation(&self, id: GenerationId)
        -> Result<GenerationManifest, StoreError>;
    /// Read-only access to the resolved `profiles/<name>` directory.
    /// Diagnostics and integration tests use it; the caller can already write
    /// this path directly, so it gains no new capability or bypass.
    pub fn profile_dir(&self) -> &Path;
    pub fn current(&self) -> Result<Option<GenerationId>, StoreError>;
    pub fn last_good(&self) -> Result<Option<GenerationId>, StoreError>;

    pub fn install_artifact(&mut self, input: ArtifactInput<'_>)
        -> Result<Artifact, StoreError>;
    pub fn verify_tree(&self, hash: Hash) -> Result<(), StoreError>;
    pub fn tree_path(&self, hash: Hash) -> Result<PathBuf, StoreError>;
    pub fn data_dir(&self, id: &PluginId) -> Result<PathBuf, StoreError>;

    pub fn rollback_plan(&self, target: RollbackTarget, spec: Option<&GenerationSpec>)
        -> Result<RollbackPlan, StoreError>;
    pub fn rollback(&mut self, plan: &RollbackPlan, confirmed: bool)
        -> Result<BootReport, StoreError>;

    pub fn enter_safe_mode(&mut self) -> Result<SafeMode, StoreError>;
    pub fn disable_third_party(&mut self, spec: Option<&GenerationSpec>)
        -> Result<SafeMode, StoreError>;
    pub fn quarantine(&mut self, spec: Option<&GenerationSpec>, id: &PluginId,
                      version: PrefixVersion, reason: QuarantineReason)
        -> Result<ActionOutcome, StoreError>;
    pub fn release(&mut self, spec: Option<&GenerationSpec>, id: &PluginId,
                   version: PrefixVersion) -> Result<ActionOutcome, StoreError>;

    pub fn gc(&mut self, options: &GcOptions) -> Result<GcReport, StoreError>;
    pub fn export_diagnostics(&self, path: &Path) -> Result<(), StoreError>;
}

/// Результат `quarantine`/`release`: действие могло сменить активацию
/// (например, снять Trial и вернуть `Normal{last_good}` или войти в safe mode).
pub struct ActionOutcome {
    pub activation: Option<Activation>,   // None — активация не менялась
    pub skipped: Vec<SkippedPlugin>,      // optional-плагины, выключенные карантином
    pub warnings: Vec<StoreWarning>,
}
```

`commit`/`abort` принимают **последний** `Activation`, который вернул store (`Trial` из `boot`
или `Retry` из `abort`), а не `BootReport`: отчёт — для человека, активация — для state machine.
`BootReport.activation` — копия для рендера.

`commit` возвращает `Activation::Normal { generation }` при успехе (включая идемпотентный
повтор, когда `last_good == generation` и trial снят) и `Activation::SafeMode` при отказе из-за
карантина; `Err(Invariant)`, если `current != generation`. `abort` для
`Activation::Normal { generation }`
разрешён (MF2d): store сначала durable пишет `trial { target_gen, attempt: 0 }`, затем
применяет ту же логику Retry/SafeMode. Это закрывает дыру «Normal не имеет abort-пути» и
делает строку матрицы «trap после загрузки» реальной.

`BootOptions`:

```rust
pub struct BootOptions {
    pub explicit_safe_mode: bool,      // --safe-mode
}

pub struct OpenOptions {
    pub allow_local_sources: bool,     // false на iOS; true на macOS в M3
}

pub struct GcOptions {
    pub artifact_grace_secs: u64,      // 7 * 86_400
    pub keep_recent: usize,            // 5
}

pub trait Clock: Send + Sync {
    fn now_unix(&self) -> u64;
    fn now_rfc3339(&self) -> String;
}
pub struct SystemClock;
pub struct FixedClock { /* unix seconds, сдвигаемый тестом */ }
```

`max_attempts` — не опция, а константа `MAX_ATTEMPTS: u8 = 2`, записанная в trial. Это
устраняет противоречие «опция не переживает первый boot» (MF3, C-K7). Чтение trial с
`max_attempts` вне `1..=8` трактуется как 2.

### 1.4 `StoreError` и отображение в `ErrorCode`

`ErrorCode` из `fastform-api` заморожен (`design/45 §11.2`), новых номеров M3 не вводит.
`StoreError` имеет собственный стабильный строковый код `store.*`, i18n-ключ и **явное**
отображение в существующие 0–14. Строки `store.*` не пересекают C ABI; в M4 появится
тонкая обёртка, номеров не прибавится (C-R9, C-D-08).

```rust
pub enum StoreError {
    Io { path: PathBuf, source: std::io::Error },
    Parse { file: &'static str },              // bounded detail в Display
    Invariant { check: &'static str },
    Unsupported { what: &'static str },
    LimitExceeded { limit: &'static str },
    AlreadyOpen,
    InvalidArgument { what: &'static str },
    PathEscape { path: &'static str },
    InvalidArchive { what: &'static str },
    GenerationNotFound(GenerationId),
    NoUsableGeneration,
    ArtifactUnavailable { id: String, version: String },
    ArtifactHashMismatch { expected: Hash, actual: Hash },
    TreeHashMismatch { expected: Hash, actual: Hash },
    SignatureInvalid { fault: SignatureFault },
    UnknownSigningKey,
    TierMismatch { id: String, claimed: String, source: &'static str },
    SourceNotAllowed { source: &'static str },
    ManifestMismatch { field: &'static str },
    RollbackPlanStale,
    IncompleteInventory,
    DuplicateTreeIdentity { id: String, version: String },
    GenerationExhausted,
    FormatTooNew { file: &'static str, version: u32 },
    CorruptState { file: &'static str },
    QuarantineCorrupt,
    PendingChangeCorrupt,
    BrokenGeneration(GenerationId),
    ConfirmationRequired { message_key: &'static str },
    SafeModeRequired { reason: SafeModeReason },
    GcIncomplete { kept: usize },
    DiagnosticsRefused,
}

impl StoreError {
    pub fn store_code(&self) -> &'static str;          // "store.tree_hash_mismatch"
    pub fn error_code(&self) -> fastform_api::ErrorCode;
    pub fn i18n_key(&self) -> &'static str;           // "error.store.tree_hash_mismatch"
}
```

Отображение (exhaustive match; тест перебирает все варианты):

| StoreError | ErrorCode |
|---|---|
| `Io`, `Invariant`, `GcIncomplete` | `Internal` |
| `Parse`, `InvalidArchive`, `CorruptState`, `QuarantineCorrupt`, `PendingChangeCorrupt`, `ArtifactHashMismatch`, `TreeHashMismatch` | `Malformed` |
| `Unsupported` | `Unsupported` |
| `FormatTooNew` | `FormatTooNew` |
| `LimitExceeded`, `GenerationExhausted` | `LimitExceeded` |
| `AlreadyOpen`, `BrokenGeneration`, `ManifestMismatch`, `RollbackPlanStale`, `IncompleteInventory`, `DuplicateTreeIdentity`, `ConfirmationRequired`, `SafeModeRequired` | `Conflict` |
| `InvalidArgument`, `PathEscape`, `DiagnosticsRefused` | `InvalidArgument` |
| `GenerationNotFound`, `NoUsableGeneration`, `ArtifactUnavailable` | `NotFound` |
| `SignatureInvalid`, `UnknownSigningKey`, `TierMismatch`, `SourceNotAllowed` | `Denied` |

`Display` и `std::error::Error` пишутся вручную, как в `fastform-api/src/error.rs`. Detail в
`Display` обрезается до 512 байт; в error-позициях нет несвязанных строк (I12).

### 1.5 Версии, идентификаторы, сериализация

- `STORE_GEN_VERSION: u32 = 1`, `STORE_BOOT_VERSION: u32 = 1`,
  `STORE_SUPPORTED_MANIFEST_SCHEMA: u32 = 1`. M3 пишет только их.
  `gen_version > 1` — структурная невалидность поколения (broken, fallback);
  `boot_version > 1` — `SafeMode(VersionTooNew)` без записи (нельзя понижать чужой маркер).
  `config_version`/`lock_version` — забота хоста.
- `GenerationId`: `1..=999_999`, `GenerationId::new` отвергает 0 и > 999_999; `FromStr`
  строгий. Сканирование каталогов — только `^[0-9]{6}$` (MF8/A, B-#11). Исчерпание —
  `GenerationExhausted`.
- `ProfileName`: `[a-z0-9][a-z0-9-]{0,31}`; конструктор проверяет до любого join.
- `Hash::from_str` принимает ровно `blake3:` + 64 lowercase hex; ошибка — документированный
  `HashParseError`.
- `GenerationId` сериализуется целым в `generation.toml`/`boot.json` и шестью ASCII-цифрами
  только в pointer-файлах. Это два разных serde-представления, не `Display` для обоих.
- `BootMarker`, `Trial`, `SafeModeRecord`, `PendingChange` — `pub(crate)`; публично только
  `BootReport` и вложенные read-only отчёты.
- `BootReport.generation` — производное от `activation`: Normal/Trial/Retry → поколение,
SafeMode → `failed_generation`, FirstRun → `None`; поле не хранится отдельно.
- `StoreWarning::i18n_key()` обязателен.

### 1.6 Закрытый словарь `Reason`

```rust
pub enum Reason {
    Boot,                                   // "boot"
    Lock,                                   // "lock"
    User { verb: UserVerb, plugin: PluginId },
}
pub enum UserVerb { Enable, Disable, Settings }   // "user:<verb>:<id>"
pub enum TrialCause { Boot, Rollback { to: GenerationId } }
```

`Reason` сериализуется строкой: `boot`, `lock`, `user:enable:<id>`, `user:disable:<id>`,
`user:settings:<id>`. `<id>` валидируется `PluginId`; неизвестная строка — ошибка загрузки,
не предупреждение (I13). Откат и safe-mode действия новое поколение не создают; причину trial
хранит `TrialCause { Boot | Rollback { to } }`. `reason=lock` достижим, потому что identity
включает `lock_hash` (§3.4, C-K10).

## 2. Раскладка, истина/кеш, лимиты

### 2.1 Раскладка на диске

```text
$APP_DATA/                                  # iOS: Library/Application Support/FastForm
  store.lock                                # flock; один писатель на root
  store/                                    # КЕШ: удаляем, восстанавливаем
    artifacts/blake3/<64hex>/plugin.tar.zst
    artifacts/blake3/<64hex>/meta.json      # {"tree_hash","size_bytes","source"}
    trees/blake3/<64hex>/...                # каноническое дерево, источник сверки
    staging/<nonce>/                        # распаковка; чистится при open
    trash/<nonce>/                          # удаление через rename; чистится при open
    identities.json                         # КЕШ (id,version)->tree_hash; восстанавливается
    gc.json                                 # tombstone GC, atomic
  profiles/<name>/                          # M3: ровно один "default"
    config.toml                             # ИСТИНА: правит человек
    lock.toml                               # ИСТИНА: пишет хост/сборка
    current                                 # КЕШ: "000003\n"
    last-good                               # КЕШ: "000002\n"
    generations/000003/
      generation.toml                       # ИСТИНА, immutable
      config.toml                           # снимок на момент поколения
      lock.toml                             # снимок на момент поколения
    state/                                  # 0700, файлы 0600
      boot.json                             # ИСТИНА: trial, last_good, safe_mode, last_failure
      quarantine.json                       # ИСТИНА: (id, version) -> reason
      pins.json                             # ИСТИНА (read-only в M3; нет API)
      pending-change.json                   # ИСТИНА: журнал rollback/release/disable
      trust/keys/<key_id>.pub               # ИСТИНА: публичные ключи доверия
      broken/<000003>.json                  # диагностика структурного отказа
  data/<plugin_id>/                         # ИСТИНА: данные плагина; M3 их не удаляет
```

Инварианты:

1. Каталог поколения после `rename` не меняется. Исправление — новое поколение.
2. `generation.toml` парсится строго (`deny_unknown_fields`), `gen` совпадает с именем
   каталога, `gen_version` поддерживается.
3. `current`/`last-good` содержат ровно 6 ASCII-цифр и `\n`; иное — указатель битый.
4. `boot.json` — источник истины о `last_good`; указатель `last-good` — его кеш. При
   расхождении побеждает `boot.json`, указатель переписывается durable (§4.2).
5. `trial.target_gen` всегда указывает на полный каталог поколения.
6. `store/trees/blake3/<hash>` хешируется в `<hash>`; иначе дерево битое.
7. `config.toml`/`lock.toml` в корне профиля boot не пишет никогда; пишут только хост
   (пользователь/`fastform lock`) и `rollback` через журнал.
8. `current`, `last-good`, `data/`, `store/`, `state/` не содержат симлинков; store их не
   создаёт и не проходит по ним (`symlink_metadata`, не `canonicalize`).
9. `data/<plugin_id>` не трогается boot-ом и GC; только плагин через хост.
10. Удаление `store/` не теряет историю поколений; теряется только кеш, и поколение
    становится неактивируемым до повторной установки артефактов.

Профиль. Пути параметризованы именем профиля; M3 открывает только `default` и проверяет это.
`data/` — общий для профилей, потому что данные принадлежат плагину, а не профилю.

Почему указатели — файлы, а не симлинки (`design/41 §4.1`): `rename(2)` файла с известным
содержимым атомарен, не оставляет висячего симлинка, одинаково работает в песочнице iOS и на
APFS, и позволяет отличить «битый указатель» от «поколение удалено». Симлинк-вариант
отклонён; в матрице крашей строка «симлинк в никуда» заменена на «указатель не парсится».

### 2.2 Источник истины против кеша

| Объект | Класс | Восстановление |
|---|---|---|
| `generations/*/generation.toml` | истина | нет; потеря = потеря поколения |
| `profiles/*/config.toml`, `lock.toml` | истина | человек / `fastform lock` / журнал отката |
| `profiles/*/generations/*/config.toml`, `lock.toml` | истина | часть immutable поколения |
| `state/boot.json` | истина | потеря = safe mode (fail-safe) |
| `state/quarantine.json`, `pins.json` | истина | потеря/порча = fail-closed (§9.8) |
| `state/pending-change.json` | истина | потеря/порча = safe mode; журнал идемпотентен |
| `data/<plugin_id>/` | истина | резервная копия — вне M3 |
| `store/artifacts`, `store/trees` | кеш | повторная установка артефакта |
| `store/identities.json` | кеш | пересчёт по манифестам и `meta.json` |
| `current`, `last-good` | кеш | из `boot.json` |
| `store/staging`, `store/trash`, `broken/` | диагностика/мусор | удаляются/пересоздаются |

I9 (`design/41 §0`) выполняется в границах M3 так: «удали `store/` → состояние восстановимо из
манифестов **при доступном источнике артефактов**». Источник в M3 — локальный файл
(`install_artifact`) или бандл; сети нет.

### 2.3 Лимиты: архив, распаковка, state-файлы

Лимиты — часть контракта, а не «настройка». Проверяются до выделения памяти; декомпрессия
идёт через counting writer и обрывается на квоте. `read_to_end` архива или члена запрещён.

| Объект | Лимит |
|---|---|
| Сжатый артефакт | 64 MiB |
| Распакованный архив | 1 GiB |
| Число записей | 10 000 |
| Один файл | 256 MiB |
| Коэффициент сжатия | 100:1 |
| zstd window | 8 MiB (проверка frame header до декодирования) |
| Путь в архиве/манифесте | 4096 байт |
| Компонент пути | 255 байт |
| `config.toml` | 1 MiB |
| `lock.toml` | 4 MiB |
| `generation.toml` | 1 MiB |
| `boot.json` | 64 KiB |
| Другой state-файл (`quarantine`, `pins`, `pending-change`, `gc`, `broken`) | 1 MiB |
| Плагинов в наборе/поколении | 4096 |
| `interfaces`/`capabilities` | по 256 на плагин |
| Строка detail в отчёте | 512 байт |

Перед разбором любого файла проверяется `metadata().len()`; после — структура. Превышение —
`LimitExceeded` (или `Parse` для state-файла), не паника и не OOM.

### 2.4 Один писатель: блокировка в `open`

`Store::open` открывает `store.lock` (`create`, read+write, **без truncate**), берёт
эксклюзивный `File::try_lock` и держит guard до `Drop`. `WouldBlock` → `AlreadyOpen`. Все
мутаторы (`boot`, `commit`, `abort`, `install_artifact`, `rollback`, `quarantine`, `release`,
`enter_safe_mode`, `disable_third_party`, `gc`) выполняются только на открытом `Store` и
проверяют, что guard жив. Отдельного `GcBusy` нет: GC — метод того же `Store`; второй процесс
получает `AlreadyOpen` на `open`. Это устраняет самоблокировку «GC против собственного store»
(B-C1, C-MF-17).

`open_for_report` не берёт эксклюзивную блокировку и ничего не пишет; он возвращает `Store`
в режиме ReadOnly, и все мутаторы на нём возвращают `Unsupported`/`Invariant`. Он
документирован как диагностический: все писатели используют atomic rename, поэтому каждый файл цел, но набор
файлов может быть из разных моментов. Для отчёта это допустимо.

Два процесса: один получает `open`, второй — `AlreadyOpen`. Внутри процесса второй `open` на
тот же root тоже получает `AlreadyOpen` (flock различает open-file-description). Тесты:
`locking_second_open`, `locking_two_processes`, `gc_while_open_does_not_self_block`.

### 2.5 `open`: что создаёт, что чистит

`open` создаёт отсутствующие каталоги `store/{artifacts,trees,staging,trash}`,
`profiles/<p>/{generations,state,state/trust/keys,state/broken}` и `data/` (0700). Он **не**
создаёт `config.toml`, `lock.toml`, `current`, `last-good`, `boot.json`, `generation.toml`.

После взятия блокировки `open` удаляет crash-litter: `generations/.tmp-*`, `state/.tmp-*`,
`store/staging/*`, `store/trash/*`, stray `*.tmp-*` в профиле. Имена temp-файлов содержат
`<unix_nanos>-<pid>-<counter>` (не только pid), поэтому коллизий между процессами и
поколениями нет. Любая enumeration поколений игнорирует имя, не совпавшее с `^[0-9]{6}$`.
Инвариант: после recovery-boot `.tmp-*` не существует (MF8/A, C-MF-18).

## 3. Хеши, дерево и identity поколения

### 3.1 Домены и функции

```rust
pub const TREE_DOMAIN:       &[u8] = b"fastform/tree/v1";
pub const TARGET_DOMAIN:     &[u8] = b"fastform/target/v1";
pub const QUARANTINE_DOMAIN: &[u8] = b"fastform/quarantine/v1";
pub const SIGNATURE_DOMAIN:  &[u8] = b"fastform/sig/v1";

pub fn artifact_hash(bytes: &[u8]) -> Hash;                  // BLAKE3(bytes), без домена
pub fn tree_hash(root: &Path, exclude: Option<&SafeRelPath>)
    -> Result<Hash, StoreError>;
pub fn target_set_hash(plugins: &[GenerationPlugin]) -> Hash;
pub fn quarantine_hash(entries: &[QuarantineEntry]) -> Hash;
pub fn bytes_hash(bytes: &[u8]) -> Hash;                     // для снимков config/lock
```

`artifact_hash` — сырой `BLAKE3` сжатого файла, потому что это content address
(`design/41 §4.2`); `container_digest` в `design/45 §8.4` следует тому же правилу. Остальные
хеши — составные, поэтому получают домен; домен пишется без NUL, как
`DOCUMENT_DIGEST_DOMAIN` в `fastform-api/src/cbor/mod.rs`.

`config_hash` и `lock_hash` store **не считает** — это opaque-токены хоста/compose. Store
хранит их для identity и для отчёта. `settings_hash` — тоже opaque. Формулы
`config_hash = BLAKE3(canonical_cbor(ResolvedConfig))` и
`lock_hash = BLAKE3(LOCK_DOMAIN || canonical_cbor({host_api, config_hash, packages}))`
принадлежат хосту (§8) и в store не дублируются.

### 3.2 Каноническое дерево

`tree_hash(root, exclude)`:

```text
h = BLAKE3(init)
h.update(TREE_DOMAIN)
entries = все регулярные файлы и каталоги под root, без самого root,
          кроме ровно одного пути exclude (если задан)
для каждой записи (после сортировки):
    rel  = относительный путь, компоненты через '/', UTF-8
    kind = 'd' | 'f'
    mode = 0755 для каталога и для файла с executable-битом, иначе 0644
    data = содержимое файла ('f') или пусто ('d')
    h.update(kind)
    h.update((len(rel) as u32).to_le_bytes())
    h.update(rel.as_bytes())
    h.update((mode as u16).to_le_bytes())
    h.update((len(data) as u64).to_le_bytes())
    h.update(data)
return h.finalize()
```

Сортировка — по байтам `rel`. Время, uid/gid, порядок обхода, порядок в архиве и сжатие не
входят: канон эквивалентен `mtime = 0`, `uid = gid = 0`. Каталог входит, поэтому пустой
каталог меняет хеш; это делает дерево воспроизводимым между `tar` и распакованным видом.

Обход использует `symlink_metadata` и **не следует** симлинкам. Разрешены только каталоги и
регулярные файлы. Запрещено и является ошибкой установки: абсолютный путь, `.`/`..`, пустой
компонент, `\`, NUL, не-UTF-8, компонент длиннее 255 байт, путь длиннее 4096 байт, симлинк,
hardlink (`nlink > 1` на Unix), устройство, FIFO, socket, setuid/setgid/sticky, дубликат пути,
дубликат с точностью до регистра (APFS по умолчанию регистронезависим), коллизия NFC/NFD.
Права нормализуются, а не сохраняются: `0755` ставится только при наличии любого
executable-бита.

`component_hash` из `plugin.toml` сверяется с фактическим файлом `entry.path` после
распаковки в staging и **до** `rename` в `store/trees` (`design/41 §4.2` шаг 5).
Политика `entry.kind` (N6/C-v2): `bundled` (`source == Builtin`) допускает
`core`/`static-rust` и `wasm-component`; не-bundled — только `wasm-component`;
`declarative` отвергается при установке (`Unsupported`), как и любой неизвестный kind.
Статический Rust — код, слинкованный в хост; локальный артефакт не может его подменить или
объявить, даже если M3 его не исполняет. Тест `static_rust_non_bundled_rejected`.

### 3.3 Подпись: исключение ровно одного пути и подписываемое сообщение

r1 был самоссылочным: `plugin.minisig` лежал внутри дерева, `tree_hash` включал его байты, а
подпись считалась от `tree_hash`. Фиксированное правило:

1. `[signature].file` — валидированный `SafeRelPath` внутри корня (не абсолютный, без `..`,
   без выхода за root). `plugin.toml` не может быть исключён.
2. `tree_hash` вычисляется по дереву **с исключением ровно этого пути**. Все остальные файлы,
   включая `plugin.toml`, входят.
3. Подписываемое сообщение:
   `SIGNATURE_DOMAIN || u32_le(len(plugin_toml_bytes)) || plugin_toml_bytes || tree_hash[32]`.
   Домен и длина убирают неоднозначность конкатенации; `tree_hash` — фиксированный 32-байтовый
   суффикс (C-MF-01).
4. Файл подписи остаётся в дереве: он нужен для повторной проверки на boot и переживает GC
   вместе с деревом. Он не входит в `tree_hash`, поэтому байты подписи не влияют на identity.
5. Перед публикацией дерева: staging → `tree_hash` c исключением → проверка подписи →
   `component_hash` → `rename` в `content address`. Порядок обязателен: неподписанное дерево
   никогда не попадает в `store/trees`.

Тесты: `tree_hash_invariant_to_signature_bytes`, `signed_fixture_verifies_end_to_end`,
`corrupted_plugin_toml_fails_signature`, `boot_without_compressed_artifact_still_verifies`.

Правило записывается в `design/41 §4.2` как уточнение (P9); форма подписи `design/45` не
меняется.

### 3.4 Target identity и identity поколения

`target_set_hash`:

```text
BLAKE3(TARGET_DOMAIN || canonical_cbor(sorted [
  {id, version, source, enabled, required, api_level,
   tree_hash, settings_hash,
   interfaces: sorted [{name, version}],
   capabilities: sorted [string],
   dependencies: sorted [{id, version}],
   optional_dependencies: sorted [{id, version}]}
]))
```

Включены все поля, которые меняют активируемый набор или права; `artifact_hash` не входит
(пересборка другим компрессором не меняет identity), `tier_label` не входит (диагностика).
`interfaces`, `capabilities` и `dependencies` — set-like: они сортируются канонически и в
preimage, и при сравнении, поэтому перестановка элементов внутри массива не меняет
`target_set_hash` (N4/B-v2). `SourceClass` в preimage — строка `builtin`/`local`/`file`/
`channel`; `fastform_api::InterfaceRef` — `{name: tstr, version: uint}`. Версия интерфейса —
часть identity: `fastform:brush@1` и `fastform:brush@2` различаются.

`quarantine_hash = BLAKE3(QUARANTINE_DOMAIN || canonical_cbor(sorted [(id, version)]))` по
всем записям `quarantine.json`, включая версии, которых нет в текущем target set. Это делает
изменение quarantine изменением identity.

`GenerationIdentity` — то, что сравнивается при переиспользовании поколения:

```text
{ config_hash, lock_hash, target_set_hash, quarantine_hash }
```

```rust
pub struct GenerationIdentity {
    pub config_hash: Hash,        // семантический хеш compose (§8), не сырые байты
    pub lock_hash: Hash,
    pub target_set_hash: Hash,
    pub quarantine_hash: Hash,
}

pub struct GenerationManifest {
    pub gen_version: u32,
    pub gen: GenerationId,
    pub parent_gen: Option<GenerationId>,
    pub created_at: String,
    pub host_api: u32,
    pub config_hash: Hash,
    pub lock_hash: Hash,
    pub config_bytes_hash: Hash,
    pub lock_bytes_hash: Hash,
    pub quarantine_hash: Hash,
    pub target_set_hash: Hash,
    pub reason: Reason,
    pub plugins: Vec<ManifestPlugin>,
}

pub struct ManifestPlugin {
    /* все поля GenerationPlugin */ 
    pub signature_key_id: Option<String>,   // только для source != Builtin
    pub signature_hash: Option<Hash>,
}
```

Все четыре поля `GenerationIdentity` обязаны совпасть. Следствия:

- изменение только lock (тот же target set, другой `lock_hash`) → новое поколение с
  `reason = lock` (C-K10);
- изменение config, меняющее `config_hash` (семантику), но не target set (например,
  настройки) → новое поколение (`config_hash`), а не «переиспользовать current»;
- **косметическая** правка config/lock (комментарий, форматирование, порядок ключей), не
  меняющая семантический `config_hash`/`lock_hash`, переиспользует current: нового
  поколения и trial нет (N3/B-v2);
- изменение quarantine → новое поколение и новый trial (MF5/A, B-C7);
- пересборка артефакта с тем же деревом → identity не меняется.

`generation.toml` хранит `config_hash`, `lock_hash`, `config_bytes_hash`, `lock_bytes_hash`,
`quarantine_hash`, `target_set_hash`, `gen_version`, `parent_gen`, `host_api`, `created_at`,
`reason` и список плагинов с `source`, `signature_key_id`/`signature_hash` (для не-bundled).
`config_bytes_hash`/`lock_bytes_hash` — **integrity снимков**, не identity: они не входят в
`GenerationIdentity` и потому не создают поколение при косметической правке. При
`load_generation` и перед откатом они пересчитываются по файлам
`generations/<id>/config.toml` и `lock.toml`; несовпадение — `ManifestMismatch`/повреждение
поколения, а не повод для нового trial (N3/B-v2).

### 3.5 Порядок проверки артефакта и поколения

Установка (`install_artifact`):

1. `metadata().len()` сжатого файла ≤ 64 MiB; source policy (§9.1).
2. Распаковка в `store/staging/<nonce>/` через counting writer: лимиты §2.3; raw tar header
   проверяется до нормализации пути (абсолютный/`..`/NUL/не-UTF-8/PAX xattr/ACL/sparse/
   device/FIFO/hardlink/setuid/дубликаты/регистр/NFC-NFD).
3. `plugin.toml` читается bounded, парсится строго; все пути манифеста (`entry.path`,
   `[signature].file`, `assets.icons`, `assets.params`, пути команд) проходят `SafeRelPath`
   (C-K2).
4. `tree_hash` с исключением `[signature].file`.
5. Проверка подписи (для не-bundled) по trust store; для `Builtin` подпись не требуется, но
   `version`, `api_level`, `tree_hash` и `artifact_hash` обязаны совпасть с `BundleEntry`
   из `BundleInventory`, иначе `TreeHashMismatch`/`TierMismatch`. Это единственная
   разрешённая форма установки без подписи.
6. `component_hash` файла `entry.path`.
7. `fsync` файлов staging и каталога; публикация дерева: `rename` в
   `store/trees/blake3/<tree_hash>`; `fsync` родителя.
8. Публикация сжатого артефакта: temp-файл, `fsync`, `rename` в
   `store/artifacts/blake3/<artifact_hash>/plugin.tar.zst`; `meta.json` атомарно; `fsync`.
9. `identities.json` обновляется атомарно; конфликт `(id, version)` с другим `tree_hash` —
   `DuplicateTreeIdentity` (C-MF-04).

Boot (`§4.6`) для каждого `enabled` плагина, включая bundled: descriptor tree T0
материализован хостом по §1.2, поэтому проверки одинаковы для всех источников.

1. дерево `store/trees/blake3/<tree_hash>` существует и его `tree_hash` (с исключением
   подписи) совпадает;
2. `plugin.toml` внутри дерева парсится, `plugin.id`/`version`/`api_level` совпадают со
   спецификацией;
3. `interfaces.provides`, `capabilities` (каноническая проекция), `dependencies` совпадают с
   lock-производной спецификацией (§9.6);
4. для не-bundled подпись проверена доверенным ключом, файл подписи на месте; для
   `source == Builtin` id ∈ `BundleInventory` и `version`/`api_level`/`tree_hash` совпадают
   с `BundleEntry` (подпись не требуется);
5. `component_hash` совпадает с файлом;
6. `identities.json` согласован; при расхождении — пересчёт/ошибка.

Полная переhashировка дерева на каждом boot — осознанная цена: без неё «повреждённый
артефакт не активируется» недоказуемо. Бюджет измеряется `reports/store/boot_verify_<target>.csv`
(§10.6); если p99 выходит за `design/41 §5.3`, ленивая проверка для `source != Builtin`
вводится отдельным решением (D-10) — не тихо.

## 4. Активация

### 4.1 Вход и классификация исходов

```rust
pub enum BootInput<'a> {
    Resolved(&'a GenerationSpec),
    Unresolved(Unresolved),
}

pub enum Unresolved {
    NoProfile,                         // нет config/lock/поколений — FirstRun
    ConfigUnreadable,                  // хост не смог прочитать config.toml
    ConfigInvalid { code: &'static str },  // parse/validate/preset/dependency/api
    LockMissing,
    ResolveFailed { code: &'static str },  // package missing, cycle, version conflict
}
```

Правило: `boot` возвращает `Ok(BootReport)` для **любого** environmental-состояния. `Err`
зарезервирован для (а) ошибки контракта вызывающего (`InvalidArgument`, `Unsupported` при
чужом `host_api`, дубликате id, нарушенной топосортировке) и (б) неустранимой ошибки
ввода-вывода, при которой нельзя даже прочитать/записать состояние. Это прямое следствие
`design/41 §5.3`/§5.4 и I17 (C-K8).

`Unresolved` даёт `SafeMode` с причиной: `ConfigInvalid` (в т.ч. resolve-ошибки),
`LockMissing`, `CorruptConfig`. Если есть валидный `last_good` и причина — отсутствие
артефакта, допустим fallback на `last_good` с `RecoveryKind::ArtifactFallback`; для ошибок
конфига fallback не маскирует проблему: пользователь должен увидеть safe mode и действия.

### 4.2 Алгоритм boot

Пути ниже — относительно `profiles/<p>/`, кроме `store/` и `store.lock`.

```text
boot(options, input):
  0. assert: store.lock удерживается; open уже почистил litter.
  1. прочитать state/boot.json.
       нет файла:
         нет истории = нет current, last-good, поколений и state-файлов
         quarantine/pins/pending-change.
         если нет истории и input = Resolved(spec):
             это первый запуск с готовым конфигом, а не corruption;
             считать маркер пустым и продолжить (шаг 7 создаст поколение,
             trial и boot.json);
         если нет истории и input = Unresolved(NoProfile):
             FirstRun, ничего не писать;
         если нет истории и input = Unresolved(другое):
             durable записать свежий boot.json {boot_version, trial: None,
             last_good: None, safe_mode: {reason, failed_identity: None}},
             затем SafeMode(reason);
         если история есть -> durable записать свежий boot.json
                  {boot_version, trial: None, last_good: reconstructed,
                   safe_mode: {CorruptBootMarker, failed_identity: identity(spec)
                   если input = Resolved(spec), иначе None}, last_failure: None},
                  затем SafeMode(CorruptBootMarker).
       битый/слишком большой JSON -> переименовать в boot.json.corrupt-<nonce>,
         durable записать свежий маркер с восстановленным last_good и
         failed_identity = identity(spec), если input = Resolved(spec), иначе None,
         затем SafeMode(CorruptBootMarker). Без failed_identity следующий Resolved-boot
         считал бы identity «другой» и снова входил в цикл (N11/A-v2).
       boot_version > 1 -> SafeMode(VersionTooNew), ничего не писать.
  2. прочитать current и last-good (кеш); reconcile last_good с boot.json.
       boot.json побеждает; указатель переписывается durable, если расходится.
       Указатель не парсится -> считать отсутствующим + Warning, не Err.
  3. consume pending-change.json (§6.3) ДО safe-mode latch и trial.
       журнал есть -> завершить/продолжить его идемпотентно;
       журнал битый -> SafeMode(CorruptJournal).
  4. options.explicit_safe_mode -> SafeMode(Explicit), trial не трогать.
  5. durable safe mode:
       sticky-причины (совпадает с §5.1): CrashLoop, CorruptBootMarker,
       CorruptJournal, CorruptQuarantine, QuarantineConflict и durable-запись
       Explicit от enter_safe_mode().
       Остальные автоматические причины (CorruptConfig, ConfigInvalid, LockMissing,
       ArtifactUnavailable, NoUsableGeneration, VersionTooNew) пересчитываются
       каждым boot: после переустановки артефакта или исправления конфига состояние
       может стать рабочим, и вечный latch здесь был бы ошибкой.
       если boot.json.safe_mode — sticky-причина:
          если reason = Explicit и failed_identity = None
             (fresh root: активировать ещё нечего)
             -> вернуть SafeMode(Explicit), ничего не писать: запись латчит
                любой Resolved boot до явного действия;
          иначе если input = Resolved(spec) и
             (spec.config_hash != failed_identity.config_hash или
              spec.lock_hash != failed_identity.lock_hash или
              identity(current effective активации) != failed_identity)
             -> продолжить (RecoveryKind::SafeModeReconfigured), commit снимет запись;
                target_set_hash в сравнении spec не участвует;
          иначе -> вернуть SafeMode(stored.reason, attempts, failed_identity),
                    ничего не писать и trial не трогать.
       identity везде (enter_safe_mode, boot step 5, abort, commit) — одна
       manifest-derived формула: hashes поколения + effective target set под
       текущим quarantine + quarantine hash. Spec-derived identity разошлась бы
       с ней, если prepare выключил optional-плагин без артефакта: `enabled`
       входит в target_set_hash, и latch снялся бы преждевременно.
  6. если trial есть:
       a. load_generation(target) структурно:
            битое -> пометить broken durable, снять trial durable,
                     RecoveryKind::BrokenGeneration;
                     last_good валиден:
                       если required-набор effective-set(last_good) под текущий
                         quarantine меняется -> durable SafeMode(QuarantineConflict),
                         НЕ возвращать Normal{last_good} (F3/adversary); optional
                         quarantined-плагины исключаются со skipped/Warning, не конфликт;
                       иначе durable repair current=last_good,
                         durable boot.json.last_good=last_good, Normal{last_good};
                     иначе -> durable SafeMode(NoUsableGeneration).
            cache miss (дерево отсутствует/не совпало):
                     артефакт есть -> re-extract по §3.5 и продолжить trial recovery;
                     артефакта нет -> снять trial durable, fallback/ArtifactUnavailable,
                       поколение НЕ помечать broken.
       a2. применить **текущий** quarantine к target (effective set, §9.8):
             если **required** target-плагин quarantined или **required-зависимый** от
               quarantined-плагина выключается -> durable SafeMode(QuarantineConflict),
               trial снять, current не менять, target не активировать (R5/adversary).
               Optional quarantined-плагин и его необязательные зависимые не конфликт:
               исключаются из activation с BootReport.skipped/Warning, как в 7.2 для
               required=false (F10/adversary). Это защищает recovery-Trial от обхода карантина, даже
               если поколение создано до `disable_third_party`.
       b. если живые config.toml/lock.toml байт-в-байт не равны снимкам поколения
          trial -> снять trial durable, RecoveryKind::TrialExpired, перейти к шагу 7.
          (Человек исправил конфиг — его правка побеждает trial.)
       c. attempts = trial.attempt; если attempts >= MAX_ATTEMPTS или attempts == 255
          -> durable SafeMode(CrashLoop, attempts), trial сохранить как evidence.
       d. failed = attempts.saturating_add(1);
          если failed >= MAX_ATTEMPTS -> durable SafeMode(CrashLoop, failed),
            trial остаётся с attempt=failed (evidence; §5.4 attempts согласован).
       e. durable boot.json: trial.attempt = failed, boot_nonce = новый.
       f. если current != target -> durable swap current=target (тот же atomic writer,
          что шаг 7.6; no-op, если уже target).
       g. вернуть Trial{target, failed, MAX_ATTEMPTS, token}.
  7. обычный путь:
       match input:
         Unresolved(reason) ->
             durable SafeMode(reason) с заполненным отчётом;
             current/last_good не менять.
         Resolved(spec) ->
             7.1 применить quarantine overrides (§9.8) -> effective target;
                 dependents выключенных quarantine-плагинов выключаются с
                 DisabledReason::DependencyDisabled.
             7.2 проверить деревья/подписи/манифесты effective target (§3.5):
                   дерево отсутствует/не совпало (cache miss):
                     артефакт есть и валиден -> re-extract по §3.5, проверить tree_hash,
                       опубликовать и продолжить (поколение остаётся reusable);
                     артефакта нет/не совпал:
                       required=true -> fallback:
                          last_good структурно валиден:
                            если required-набор effective-set(last_good) под текущий
                              quarantine меняется -> durable SafeMode(QuarantineConflict);
                              optional quarantined-плагины -> skipped/Warning, не конфликт;
                            иначе durable repair current=last_good,
                              RecoveryKind::ArtifactFallback, Normal{last_good};
                          иначе -> durable SafeMode(ArtifactUnavailable);
                       required=false -> исключить из activation, BootReport.skipped,
                            Warning; identity пересчитать без него.
                   манифест/подпись/component_hash/identity не валидны -> structural failure,
                     broken/<G>, fallback (не cache miss).
             7.3 identity = {config_hash, lock_hash, target_set_hash,
                             quarantine_hash}.
             7.4 если current структурно валиден и identity(current) == identity(spec)
                 -> Normal{current}, ничего не писать.
             7.5 найти переиспользуемое поколение с той же identity, не в state/broken/:
                   есть -> (G, created=false);
                   нет  -> G = max(gen)+1 по ^[0-9]{6}$; G > 999_999 ->
                           durable SafeMode(NoUsableGeneration) с warning
                           store.generation_exhausted;
                           записать поколение durable, (G, created=true).
             7.6 durable записать trial{G, attempt:0, cause:Boot, max_attempts}
                 (токен в disk-формат не входит; он minted в памяти ниже).
             7.7 durable swap current=G.
             7.8 вернуть Trial{G, 0, MAX_ATTEMPTS, token} — токен только in-memory.
```

`reason` нового поколения берётся из `GenerationSpec` (хост вывел диффом: `boot`, `lock`,
`user:*`). Store его только валидирует.

`parent_gen` = `current`, если он структурно валиден, иначе `None`. При переиспользовании
orphan-поколения `parent_gen` не переписывается (immutable).

Порядок «поколение → trial → current» отличается от нумерации `design/41 §4.4`, но сохраняет
все состояния матрицы крашей: trial никогда не указывает на недописанное поколение, а
orphan-поколение без trial безвредно и либо переиспользуется шагом 7.5, либо удаляется GC.
Шаг 6f чинит указатель, поэтому recovery-Trial всегда может дойти до `commit` (A-C1, B-C8,
C-K9).

`max(gen)+1` сканирует только `^[0-9]{6}$`; `.tmp-*` и мусорные имена игнорируются (B-C10,
MF8/A).

### 4.3 commit

```text
commit(activation):
  1. допустить Activation::Trial{..} или Activation::Retry{..};
     Activation::Normal{g} — только если last_good == g и trial снят: Ok (no-op,
     идемпотентное повторение); иначе InvalidArgument. Обычный Normal-путь commit
     не требует.
     target = generation; токен обязан совпадать с текущим ожиданием store.
     Устаревший токен: если last_good == target и trial снят -> Ok (идемпотентно);
     иначе Conflict/Invariant. Только после этого шага `target` определён.
  2. прочитать durable boot.json; require trial.target_gen == target.
  3. require current == target (assertion; swap уже сделан boot/abort-путём).
  4. пересчитать effective required set target под **текущий** `quarantine.json` (§9.8).
     Конфликт — если required target-плагин теперь quarantined **или** required-зависимый
     от quarantined-плагина выключается (тот же effective-набор, что 6a2/R1):
     durable SafeMode(QuarantineConflict), `last_good` не писать, trial не коммитить;
     вернуть `Ok(Activation::SafeMode(..))`. Иначе можно закоммитить поколение, которое
     следующий boot отвергнет (R5/A-v5). Это защищает commit от карантина, записанного
     после активации (N-A/C-v3); проверка идёт после валидации активации, чтобы не писать
     при чужом токене.
  5. вычислить clear_latch = (identity(target) != safe_mode.failed_identity).
     Если safe_mode есть и !clear_latch -> вернуть SafeModeRequired, **ничего не записывать**
     (иначе отклонённый commit уже мутирует marker; H4/A-v3).
  6. durable boot.json: trial=None, last_good=target, safe_mode=None (latch снят по п.5),
     last_failure=None, boot_nonce=новый.
  7. durable last-good pointer = target (temp + fsync + rename + fsync профиля).
  8. если pending-change.json указывает на target — удалить журнал durable.
  9. вернуть `Ok(Activation::Normal{target})`.
```

`commit` не пишет `config.toml`/`lock.toml`, не пересчитывает target и не создаёт поколение.
Он только фиксирует уже durable-состояние. `clean_shutdown` в M3 отсутствует: это диагностика,
а не safety-input; удаление поля снимает противоречие «commit ставит true, а boot ничего не
пишет» (A-D1, C-K7).

### 4.4 abort и Retry-token

```rust
pub enum ActivationFault {
    Load { plugin: PluginRef, detail: String },
    Health { plugin: Option<PluginRef>, detail: String },
    Timeout { plugin: Option<PluginRef> },
    Host { detail: String },                 // без атрибуции плагину
}

pub struct RetryToken(u64);      // opaque, in-memory; не сериализуется
pub struct TrialToken(u64);

pub enum Activation {
    FirstRun,
    Normal { generation: GenerationId },
    Trial { generation: GenerationId, attempt: u8, max_attempts: u8, token: TrialToken },
    Retry { generation: GenerationId, attempt: u8, max_attempts: u8, token: RetryToken },
    SafeMode(SafeMode),
}
```

```text
abort(activation, fault):
  1. target = activation.generation (Trial/Retry/Normal).
  2. если activation — Normal{g}:
       require current == g;
       если durable trial с target == g уже существует:
         вернуть сохранённый Activation (Retry/SafeMode) — no-op, attempt не сбрасывать;
       иначе durable записать trial{g, attempt:0, cause:Boot, max_attempts}
         (без токена), mint TrialToken в памяти; текущий attempt = 0.
     иначе:
       токен должен совпадать с ожиданием store; устаревший токен ->
       вернуть текущий сохранённый Activation (no-op, не Invariant).
       прочитать durable trial; require trial.target_gen == target.
       текущий attempt = trial.attempt.
  3. failed = attempt.saturating_add(1).
  4. durable записать last_failure = FailureRecord{fault, attempts: failed,
     plugin version, generation}; health.log в M3 нет.
  5. если failed >= MAX_ATTEMPTS:
       a. если fault называет плагин и его source != Builtin — durable записать
          quarantine-запись {id, version, ActivationFailed} **объединением** с текущим
          quarantine (существующие записи не перезаписываются) ДО boot.json и БЕЗ снятия
          trial/current: это внутренний auto-quarantine, а не публичное действие §5.3
          (публичное `quarantine()` снимет trial — здесь trial нужен как evidence).
          Builtin-плагин не авто-карантинится: safe mode и так активирует только bundle
          (F4/adversary); его отказ остаётся CrashLoop.
       b. вычислить failed_identity = identity(target) с **уже применённым** текущим
          quarantine (effective target), чтобы следующий boot с тем же набором увидел
          sticky-latch, а не «identity изменилась из-за собственного quarantine»
          (F9/adversary).
       c. durable boot.json: trial остаётся с attempt=failed (evidence),
          safe_mode={CrashLoop, since_unix, failed_identity, attempts: failed},
          last_failure.
       d. вернуть SafeMode(CrashLoop).
  6. иначе:
       durable boot.json: trial.attempt = failed; mint RetryToken;
       вернуть Retry{target, failed, MAX_ATTEMPTS, token}.
```

Свойства:

- `abort` берёт attempt из **диска**, а не из `BootReport`; хосту не нужно мутировать отчёт
  (B-#5, A-MF3).
- Повторный вызов с тем же (уже потреблённым) `Activation` — no-op: возвращается сохранённый
  `Retry`/`SafeMode`, счётчик не растёт. Новая неудача после `Retry` несёт новый токен и
  двигает счётчик ровно на 1.
- `attempt = 255` и любое значение ≥ `MAX_ATTEMPTS` — safe mode; `saturating_add` исключает
  wrap (C-K7).
- Обычный `kill -9` вне trial счётчик не увеличивает: принудительное завершение при
  рисовании — не crash loop.
- `Activation::Normal` получает abort-путь: load/trap после нормального boot учитывается, а не
  теряется (A-C2, MF2d). Повторный `abort(Normal{g})` при уже существующем trial не пишет
  `attempt=0` заново, а возвращает сохранённый `Retry`/`SafeMode`; иначе хост, повторивший
  ту же `Normal`-активацию, обнулял бы счётчик и никогда не дошёл до safe mode
  (`abort_normal_twice_does_not_reset_counter`, N7/C-v2, N9/A-v2).
- Auto-quarantine в `abort` не снимает trial и не меняет `current`; публичное
  `quarantine()` — снимает. Это разные пути, и тест
  `abort_auto_quarantine_keeps_trial_evidence` фиксирует различие (N1/adversary).

### 4.5 Durability: что именно гарантируется

Нормативное предложение: **M3 гарантирует process-crash (SIGKILL) consistency, а не
power-loss durability.** `File::sync_all()` на macOS — это `fsync(2)`, не `F_FULLFSYNC`;
успешный `fsync` каталога не доказывает порядок записей на носителе. Поэтому:

- `kill -9` 100/100 доказывает: после смерти процесса на диске нет состояния, из которого нет
  детерминированного выхода; каждый kill-точка восстанавливается в old/new/safe.
- Он **не** доказывает, что при отключении питания `trial` не потеряется, а `current`
  сохранится. Этот сценарий — отдельный именованный гейт `store-power-loss` с аудируемой
  обёрткой `F_FULLFSYNC` (macOS) и/или Disk-trait с durable-образом. В M3 его нет; если
  человек потребует power-loss, он добавляется отдельно, а не подменяет SIGKILL-гейт
  (A-C5/MF6, R2, C-MF-20).

Атомарная замена — это `write_all` во временный файл в том же каталоге, `sync_all` файла,
`rename`, `sync_all` каталога (через `File::open(dir)?.sync_all()`). Если платформа не
поддерживает directory-fsync, store не подменяет ошибку тишиной: факт попадает в
`BootReport.warnings` (`store.dir_fsync`) и в матрицу гарантий. M3 проверяет macOS; iOS — M4.

Конструкционный тест: `atomic_write_orders_fsync_before_rename_and_parent_after` — instrumented
writer доказывает порядок «файл → rename → каталог». Short-write: `write_atomic_with(&mut impl
Write)` возвращает ошибку после половины байт; целевой файл остаётся старым, temp удалён
(C-MF-18, A-D7).

Нормальный boot без изменений **не пишет ничего**: ни `boot.json`, ни указатели, ни
поколение. Иначе каждый запуск платит fsync и изнашивает flash.

### 4.6 Структурная валидность поколения

`load_generation(id)` проверяет только структуру, **не** сравнивая с живым профилем
(B-C3, B-#4):

1. каталог `generations/<id>` существует, имя `^[0-9]{6}$`, `generation.toml` парсится
   bounded, `gen == id`, `gen_version <= STORE_GEN_VERSION`;
2. `config.toml`/`lock.toml` в каталоге существуют, `config_bytes_hash`/`lock_bytes_hash`
   совпадают;
3. `target_set_hash` пересчитывается по списку плагинов и совпадает;
4. `quarantine_hash` присутствует и используется как часть identity; он **не**
   пересчитывается из текущего `quarantine.json` — это снимок решения на момент
   поколения, а не функция от manifest-плагинов;
5. манифест, подпись, `component_hash` и identity-поля валидны. **Наличие и целостность
   дерева — не structural-валидность, а cache availability** (N1/A-v2): дерево
   отсутствует или его `tree_hash` не совпал — это cache miss;
6. identity-поля согласованы между собой.

Cache miss обрабатывается re-extract из сжатого артефакта по протоколу §3.5 (staging →
`tree_hash` → публикация), после чего проверка повторяется. Если артефакт отсутствует или
тоже не совпал — `ArtifactUnavailable`/fallback, **не** `BrokenGeneration`. В
`state/broken/` попадают только отказы манифеста, подписи, `component_hash` и identity;
поэтому после переустановки артефакта или восстановления `store/` то же поколение снова
активируется (MF11/A-v2).

Сравнение с текущими `config.toml`/`lock.toml` профиля — только в boot-шаге «является ли это
текущей целью?» (§4.2 7.4) и в проверке trial (§4.2 6b). Это позволяет `rollback_plan`
читать исторические поколения и не помечать их broken.

Любой структурный отказ: `state/broken/<id>.json` (bounded, atomic) и
`RecoveryKind::BrokenGeneration`. Broken-поколение **никогда не переиспользуется** шагом 7.5
(MF9/A): если единственное совпадение identity — broken, создаётся новое поколение или
возвращается `SafeMode(NoUsableGeneration)`. Broken-манифест остаётся диагностикой; каталог
поколения может быть удалён GC, если не входит в keep.

Corrupt `state/broken/<id>.json` трактуется как «поколение broken»: reuse запрещён
(fail-closed). Если broken оказался `last_good`: store один раз durable снимает
`last_good` (demote),
пишет `RecoveryKind::LastGoodDemoted`, пробует новейшее структурно валидное поколение; иначе
`SafeMode(NoUsableGeneration)`. Это не повторяется каждый boot (A-D4).

### 4.7 Матрица крашей (M3)

| Точка падения | Диск | Следующий boot |
|---|---|---|
| до записи поколения | `current=old`, trial нет | обычный boot; при совпадении identity — Normal{old}, иначе новое поколение |
| после `fsync` temp поколения | temp-каталог | open удаляет `.tmp-*`; обычный boot |
| после `rename` поколения, до trial | orphan `G`, `current=old` | identity совпала → переиспользовать `G` (created=false), trial+swap |
| после trial, до swap | `trial(G, attempt=0)`, `current=old` | attempt=1, repair `current=G`, Trial |
| после swap, до `commit` | `trial(G, attempt=0)`, `current=G` | attempt=1, Trial{G}; commit Ok |
| после `commit`, до `last-good` | trial нет, `boot.json.last_good=G`, указатель старый | reconcile указателя, Normal{G} |
| после `last-good` | всё согласовано | Normal{G}, ничего не пишет |
| `current` не парсится | мусор | fallback `last_good`, warning, durable repair указателя |
| `current` парсится, каталога нет | указатель в никуда | fallback `last_good`; если нет — SafeMode(NoUsableGeneration) |
| `generation.toml` битый | нет манифеста | broken/<G>, fallback `last_good` |
| `boot.json` битый | нет счётчика | move aside + свежий маркер durable → SafeMode(CorruptBootMarker) |
| `boot.json` потерян, состояние есть | нет счётчика | свежий маркер durable → SafeMode(CorruptBootMarker) |
| `boot.json` потерян, состояния нет | пусто | FirstRun |
| `store/` удалён | деревьев нет | cache miss: после переустановки артефакта то же поколение активируется; без артефакта — fallback на `last_good`, иначе `SafeMode(ArtifactUnavailable)` (broken не ставится) |
| trial указывает на отсутствующее поколение | битый target | broken, trial снят, fallback/safe |
| trial указывает на broken-поколение | broken tombstone | не переиспользовать; fallback/safe |
| trial, конфиг исправлен | снимок trial ≠ живые байты | trial снят, обычный resolve |
| trap плагина после Normal boot | хост жив | `abort(Normal)` → счётчик 1 → Retry |
| падение между config и lock при откате | журнал `phase=config_restored` | boot завершает restore из `generations/<to>`, trial{Rollback}, commit |
| падение после trial отката | `trial(Rollback{to})` | обычный trial recovery, цель `to` |
| падение при GC | tombstone и/или частичное удаление | следующий GC пересчитывает keep; last_good цел |
| quarantine.json битый | нет решения пользователя | fail-closed: quarantine всех non-bundled + safe mode |
| pending-change.json битый | неизвестное намерение | SafeMode(CorruptJournal), файлы не трогать |
| часы назад (NTP) | `marked_at_unix > now` | `saturating_sub` → 0, ничего не удаляется раньше срока |

### 4.8 Состояние boot/активации

```mermaid
stateDiagram-v2
    [*] --> ReadMarker
    ReadMarker --> FirstRun: нет состояния
    ReadMarker --> SafeMode: marker corrupt / without state
    ReadMarker --> VersionTooNew: boot_version > 1
    ReadMarker --> Journal: pending-change есть
    Journal --> SafeMode: journal corrupt
    Journal --> ReadMarker: journal completed
    ReadMarker --> SafeMode: --safe-mode
    ReadMarker --> StickySafe: sticky safe_mode (incl. durable Explicit)
    StickySafe --> Resolve: identity(current effective) differs
    StickySafe --> SafeMode: same identity
    ReadMarker --> TrialRecovery: trial есть
    TrialRecovery --> SafeMode: broken target / attempts >= 2
    TrialRecovery --> Resolve: config fixed (TrialExpired)
    TrialRecovery --> Trial: attempt+1, current repaired
    ReadMarker --> Resolve: trial нет
    Resolve --> SafeMode: unresolved / required artifact missing
    Resolve --> Normal: identity(current) == identity(spec)
    Resolve --> Prepare: identity differs
    Prepare --> Trial: generation durable, trial durable, current swapped
    Trial --> Commit: host health ok
    Trial --> Retry: abort, failed < 2
    Retry --> Trial: host reloads
    Trial --> SafeMode: abort, failed >= 2
    Commit --> [*]
    Normal --> [*]
    FirstRun --> [*]
    SafeMode --> [*]
```

### 4.9 Fresh root и пустой профиль

| `config.toml` | `lock.toml` | поколения | `boot.json` | Исход |
|---|---|---|---|---|
| нет | нет | нет | нет | `Activation::FirstRun`; `open` создал только каталоги |
| есть, валиден | есть, валиден | нет | нет | новое поколение 1 + trial |
| есть, валиден | нет | любые | любые | `SafeMode(LockMissing)`; rollback last_good доступен, если есть |
| есть, невалиден | любые | любые | любые | `SafeMode(ConfigInvalid)`; действия восстановления доступны |
| нет | любые | есть | любые | `SafeMode(CorruptConfig)`; last_good восстанавливается из поколений |
| любые | любые | есть | потерян | `SafeMode(CorruptBootMarker)`; last_good из указателя или новейшего валидного |

`FirstRun` — единственный случай, когда отсутствие `boot.json` не safe mode: в профиле нет
никакого состояния. Если `open` успел создать пустые каталоги, это не считается состоянием.

## 5. Safe mode и crash-счётчик

### 5.1 Durable safe mode

Safe mode — это запись в `state/boot.json`, а не вычисляемое настроение:

```rust
pub enum SafeModeSource { Automatic, Explicit, Journal }

pub(crate) struct SafeModeRecord {
    pub reason: SafeModeReason,
    pub since_unix: u64,
    pub source: SafeModeSource,          // Automatic | Explicit | Journal
    pub failed_identity: Option<GenerationIdentity>,
    pub attempts: u8,
}
```

Автоматические причины: `CrashLoop`, `CorruptBootMarker`, `CorruptConfig`, `ConfigInvalid`,
`LockMissing`, `ArtifactUnavailable`, `NoUsableGeneration`, `CorruptJournal`,
`CorruptQuarantine`, `QuarantineConflict`, `VersionTooNew`. Явная: `Explicit` — флаг
`--safe-mode` действует только на этот boot и записи не создаёт; `enter_safe_mode()`
пишет durable-запись (см. ниже). Sticky — `CrashLoop`, `CorruptBootMarker`,
`CorruptJournal`, `CorruptQuarantine`, `QuarantineConflict` и durable-запись `Explicit` от
`enter_safe_mode()`: повторный boot с той же identity не должен возвращаться в тот же цикл.
Флаг `--safe-mode` записи не создаёт и потому sticky не становится.
`CorruptConfig`/`ConfigInvalid`/`LockMissing`/`ArtifactUnavailable`/`NoUsableGeneration`
пересчитываются каждым boot (иначе переустановка артефакта или исправление конфига не
выпустили бы пользователя из safe mode). Два явных пути различаются (N11/C-v2):
`--safe-mode` (reason `Explicit`) действует только на этот boot и записи не создаёт;
`enter_safe_mode()` — действие, которое durable пишет
`SafeModeRecord{source: Explicit, reason: Explicit, failed_identity: <identity текущего
effective-поколения>}` и снимает trial, поэтому следующий обычный boot с той же identity
возвращает `SafeMode(Explicit)`, а не `Normal`. Один enum-вариант, две
задокументированные семантики; тесты `safe_mode_explicit_boot_does_not_write`,
`enter_safe_mode_writes_and_clears_trial`,
`enter_safe_mode_latches_the_next_plain_boot`,
`enter_safe_mode_on_fresh_root_latches_resolved_boot`,
`enter_safe_mode_replaces_an_existing_record`,
`explicit_action_clear_latch_removes_the_record`,
`optional_unavailable_plugin_does_not_release_explicit_latch`,
`commit_of_another_identity_clears_the_sticky_latch`,
`crash_loop_latch_is_released_by_config_change`.
`SafeModeRecord` остаётся на диске, пока его не снимет:

- успешный `commit` поколения с identity, отличной от `failed_identity`
  (`RecoveryKind::SafeModeReconfigured`); или
- смена `config.toml`/`lock.toml`: `config_hash` или `lock_hash` из spec
  отличаются от `failed_identity`. Boot step 5 продолжает
  (`SafeModeReconfigured`), создаёт/активирует новое поколение, `commit`
  снимает запись. `target_set_hash` в этом сравнении **не участвует**, чтобы
  optional-плагин, выключенный `prepare`, не снимал латч; или
- явное действие (`quarantine`, `release`, `rollback`, `disable_third_party`).

`enter_safe_mode` запись **не снимает, а пишет/заменяет**: `source=Explicit`,
`reason=Explicit`, `failed_identity` = identity текущего effective-поколения или `None`
на fresh root; trial снимается. Запись с `failed_identity=None` латчит любой Resolved
boot до явного действия. `--safe-mode` записи не создаёт и остаётся одномоментным.

`failed_identity` может оказаться `None` не только на fresh root, но и когда текущее
поколение или `quarantine.json` нечитаемы: `effective_identity` тогда ничего не выводит.
Это безопасно — boot в таких состояниях уже входит в safe mode
(`NoUsableGeneration`/`CorruptQuarantine`), — и durable `Explicit` становится
action-only: снять его может только явное действие (или ручной ремонт `boot.json`, §5.3).
`abort(Normal)` под `Explicit`+`None` тоже блокирует retry и возвращает сохранённый
`SafeMode`; fresh root до этой ветки не доходит, потому что `abort(Normal)` требует
`current == generation`, а нечитаемый current/quarantine уже означает safe mode.

Обычный boot со sticky-причиной и той же identity возвращает `SafeMode(stored.reason)` и
**не трогает trial, current и поколения**. Identity здесь — одна manifest-derived identity
текущей effective-активации под текущим quarantine (`enter_safe_mode`, `abort`, boot step 5
и `commit` считают её одной и той же формулой); spec-derived identity разошлась бы, если
`prepare` выключил optional-плагин без артефакта, потому что `enabled` входит в
`target_set_hash`. Это устраняет повторный вход в crash loop после
«отключить все сторонние» (A-C2, MF2). Boot с не-sticky причиной заново проверяет
артефакты/конфиг и либо выходит в Normal/Trial, либо снова возвращает safe mode с той же
причиной.

`--safe-mode`: возвращает `SafeMode(Explicit)` и не пишет ничего; это режим текущего запуска.
Если человек выбирает «безопасный режим» как состояние, он вызывает `enter_safe_mode()`.

Потеря `boot.json` при наличии состояния — fail-safe: свежий маркер пишется durable **до**
возврата safe mode, поэтому второй kill не делает состояние fail-open. `last_good` при этом
реконструируется: указатель `last-good`, если валиден, иначе новейшее структурно валидное
поколение, иначе `None` (C-MF-15).

### 5.2 Crash-счётчик

Persisted-формы:

```rust
pub(crate) struct BootMarker {
    pub boot_version: u32,
    pub trial: Option<Trial>,
    pub last_good: Option<GenerationId>,
    pub safe_mode: Option<SafeModeRecord>,
    pub last_failure: Option<FailureRecord>,
}

pub(crate) struct Trial {
    pub target_gen: GenerationId,
    pub attempt: u8,
    pub max_attempts: u8,
    pub started_at_unix: u64,
    pub cause: TrialCause,
    pub boot_nonce: u64,
}
```

Счётчик живёт в `boot.json` (`trial.attempt`) — атомарность trial и счётчика это одно и то же
`rename`. Порог — `MAX_ATTEMPTS = 2`, записанный в trial. Первая попытка — 0; boot, нашедший
trial, увеличивает на 1; две неудачи подряд → safe mode. Успешный `commit` удаляет trial и
обнуляет счёт.

Затухания по времени нет: успех — единственное затухание, потому что «давно было» не делает
падение безопасным. Явные действия `rollback`/`quarantine`/`disable_third_party` снимают
trial и начинают счёт заново. `release` — исключение: он меняет только `quarantine.json`,
**не трогает trial/current** и оставляет счётчик как есть; trial снимается обычным
`commit`/`abort` (U1/adversary).

Целостность:

- `attempt: u8`; любое значение ≥ 2 или `u8::MAX` — исчерпание, safe mode; без wrap.
- `max_attempts`, прочитанный из trial, вне `1..=8` → 2.
- Обычные `kill -9` вне trial счётчик не увеличивают.
- Rate limiting (`max_activations_per_hour`) отложен (C-D-07, B-D2); `activations.log` и
  `TooManyActivations` в M3 отсутствуют, поэтому счётчик — единственный механизм.

Тесты: `attempt_255_enters_safe_mode`, `abort_twice_same_attempt_is_noop`,
`two_in_process_failures_reach_safe_mode`, `kill_at_abort_counter_advances_exactly_once`.

### 5.3 Действия safe mode и журнал

Действия I17 реализуются методами store и не требуют ни одного плагина:

| Действие | Метод | Что пишет | Чего не делает |
|---|---|---|---|
| Отключить все сторонние | `disable_third_party(spec: Option<&GenerationSpec>)` | журнал → `quarantine.json` для всех `source != Builtin`, снятие trial/safe_mode | не правит `config.toml` |
| Карантин одного плагина | `quarantine(spec: Option<&GenerationSpec>, id, version, reason)` | журнал → одна запись `quarantine.json`; во время Trial — снятие trial и repair `current=last_good` | не правит `config.toml`/`data/` |
| Откатиться на last-good | `rollback_plan(LastGood)` + `rollback` | журнал → снимки config/lock, trial{Rollback}, указатель | не трогает `data/` |
| Экспорт диагностики | `export_diagnostics(path)` | один JSON: версии, boot, поколения, quarantine, последний failure, инвентарь | не содержит секретов и приватных ключей |

**Явное действие снимает durable `Explicit`-запись всегда** — `quarantine`, `release`,
`rollback`, `disable_third_party` (Tasks 9–10), — включая `failed_identity=None`
(fresh root или нечитаемый current/quarantine), даже когда перечислять нечего:
`NoThirdParty`, пустой quarantine или отсутствие поколений не отменяют снятие латча —
действие journaled, и его решение (включая «ничего не карантинить») durable. Иначе
пользователь остался бы в safe mode без доступного действия. Аварийный ручной выход
(документированный, не API): при остановленном хосте заменить `safe_mode` в
`state/boot.json` на `null`, остальные поля не трогать; boot восстановит `last_good` и
продолжит.

`disable_third_party` перечисляет id не из `config.toml` (он может быть битым), а из
**всех** каталогов поколений профиля (включая `enabled=false`) и, если доступен,
`GenerationSpec`. Для каждого non-bundled `(id, version)` пишется quarantine-запись
`UserSafeMode`, при этом `quarantine_after` — **объединение** с уже существующими записями:
ручной карантин Builtin-плагина или другой записи не теряется (R3/adversary). Каждый
каталог структурно валидируется: если `generation.toml` не читается,
поколение durable помечается broken, **и** действие `release`/`disable_third_party`/
`quarantine` отказывается писать (`SafeMode(CorruptQuarantine)`, файл не трогать), пока
инвентарь неполон. Причина: плагин мог существовать только в нечитаемом поколении и не
попасть в fail-closed набор, после чего следующий boot включил бы его (F2b/adversary).
`identities.json`/`artifacts/*/meta.json` используются только для диагностики и для
tombstone broken, но не как достаточная база решения. Полный инвентарь = все поколения
читаемы + `spec`, если он доступен; `None` допустим, когда `config.toml` битый, но
все поколения читаемы (иначе `disable_third_party` нарушил бы I17). Нечитаемое
поколение — отказ, а не частичный набор.
Если поколений нет и перечислить нечего, действие возвращает `available=false` с причиной
`NoThirdParty`.

`quarantine(id, version, reason)` — отдельное журналируемое действие (kind `quarantine`,
§6.2), а не прямой write. Если оно вызывается во время Trial, trial снимается, `current`
durable возвращается на `last_good`, и только затем пишется quarantine; активированное
поколение с этим плагином больше не может быть закоммичено. Если `last_good` отсутствует
(fresh root), trial снимается, `current` удаляется, и store durable входит в
`SafeMode(QuarantineConflict)` с `failed_generation` = снятый target — активировать
нечего, но решение пользователя сохранено (C7/crosscheck). `release(id, version)` снимает
ровно эту запись; следующая версия — новое решение (`design/41 §9.4`). `quarantine`/`release`
используют журнал, чтобы решение и trial не разъехались при kill (N-A/C-v3).

**Возврат действия проходит ту же проверку, что boot (R1/adversary).** Любой
`ActionOutcome`, который возвращает активацию (`Normal{g}`/`Trial{g}`/`SafeMode`),
пересчитывает `eff(g, Q_after)`; если **required**-плагин целевого набора оказывается
quarantined (включая required-зависимых от него), действие не возвращает `Normal/Trial`:
оно durable входит в `SafeMode(QuarantineConflict)` с `failed_generation = g`, а
`current`/trial не указывают на такой набор. `release` во время Trial **не меняет**
trial/current и возвращает `activation: None`; если release снимает safe mode, возвращается
`Normal{current}` только после той же проверки, иначе `SafeMode(QuarantineConflict)`.
Если trial существует, приоритет у trial: `activation: None`, trial продолжается;
`Normal{current}` возвращается только когда trial нет (§6.2, U6/adversary).
`ActionOutcome.activation` без такой проверки запрещён контрактом, это L2-тест
`action_return_is_quarantine_checked`. Если `last_good` сам конфликтует с `Q_after`,
`quarantine` не оставляет `current` на нём: указатель удаляется durably (или остаётся
`None`), и store входит в `SafeMode(QuarantineConflict)`; «безопасного кандидата нет»
не означает «оставить конфликтный current». Этот же инвариант проверяется
`quarantine_during_trial_cancels_and_commit_refused`.

### 5.4 Модель отчёта: человеку всё выводимо из состояния

```rust
pub struct BootReport {
    pub boot_version: u32,
    pub activation: Activation,
    pub generation: Option<GenerationId>,       // derived
    pub last_good: Option<GenerationId>,
    pub recovered: Vec<Recovery>,
    pub quarantined: Vec<QuarantineEntry>,
    pub skipped: Vec<SkippedPlugin>,
    pub warnings: Vec<StoreWarning>,
    pub last_failure: Option<FailureRecord>,
    pub available_actions: Vec<AvailableAction>,
    pub rollback: Option<RollbackReport>,
}

pub struct StoreWarning {
    pub code: &'static str,                     // "store.dir_fsync"
    pub detail: String,                         // <= 512
}

pub struct FailureRecord {
    pub code: &'static str,                     // "store.activation.health"
    pub plugin: Option<PluginRef>,              // id + version
    pub generation: Option<GenerationId>,
    pub attempts: u8,
    pub detail: String,                         // <= 512
    pub at_unix: u64,
    pub at: String,                             // RFC3339 для рендера
}

pub struct SafeMode {
    pub reason: SafeModeReason,
    pub failed_generation: Option<GenerationId>,
    pub last_good: Option<GenerationId>,
    pub disabled: Vec<DisabledPlugin>,
    pub attempts: u8,
    pub available_actions: Vec<AvailableAction>,
}

pub struct AvailableAction {
    pub action: SafeAction,                     // DisableThirdParty | RollbackLastGood
                                                // | ExportDiagnostics
    pub available: bool,
    pub unavailable_reason: Option<ActionUnavailable>,
}

pub struct RollbackReport {
    pub from: GenerationId,
    pub to: GenerationId,
    pub config_changed: bool,
    pub downgraded: Vec<DowngradedPlugin>,
    pub restored: bool,
}

pub enum SafeAction { DisableThirdParty, RollbackLastGood, ExportDiagnostics }

pub enum ActionUnavailable {
    NoThirdParty, NoLastGood, NoGenerations, DiagnosticsUnavailable,
}

pub struct DisabledPlugin {
    pub id: PluginId,
    pub version: PrefixVersion,
    pub reason: DisabledReason,
}

pub enum DisabledReason {
    NotBundled, Quarantined, ConfigInvalid, NoArtifact, DependencyDisabled,
}

pub struct QuarantineEntry {
    pub id: PluginId,
    pub version: PrefixVersion,
    pub reason: QuarantineReason,
    pub first_seen_at_unix: u64,
    pub failures: u32,
}

pub enum QuarantineReason { ActivationFailed, HealthFailed, UserSafeMode, Manual }

pub struct Recovery {
    pub kind: RecoveryKind,
    pub generation: Option<GenerationId>,
    pub plugin: Option<PluginRef>,
    pub detail: String,                         // <= 512
}

pub enum RecoveryKind {
    TrialRetried, TrialExpired, FellBackToLastGood, BrokenGeneration,
    LastGoodDemoted, CorruptBootMarker, PointerReconciled, QuarantineApplied,
    StagingCleaned, UncommittedCurrent, SafeModeReconfigured, ArtifactFallback,
    JournalCompleted, LitterCleaned,
}

pub struct SkippedPlugin {
    pub plugin: PluginRef,
    pub reason: SkipReason,
}

pub enum SkipReason {
    Unavailable, Quarantined, DependencyDisabled, Declarative, NotInBundle,
}

pub enum SafeModeReason {
    Explicit, CrashLoop, CorruptBootMarker, CorruptConfig, ConfigInvalid,
    LockMissing, ArtifactUnavailable, NoUsableGeneration, CorruptJournal,
    CorruptQuarantine, QuarantineConflict, VersionTooNew,
}

pub enum SignatureFault { Malformed, BadSignature, KeyMismatch, MissingSignature }
```

Семантика `failed_generation`: `CrashLoop` — цель, которая не запустилась; `Explicit`/
`CorruptConfig`/`ConfigInvalid` — поколение, которое было бы активировано (`current`);
`NoUsableGeneration` — `None`; `CorruptBootMarker` — реконструированный `last_good` или
`None` (C-K11).

Текст рендерится **чистой функцией** от `BootReport` (`fastform-store-crash --report`):

```text
Поколение 7 не запустилось (2 попытки): health check,
com.example.brush.pencil-texture 1.3.0. Безопасный режим.
Отключено: com.example.brush.pencil-texture 1.3.0.
Восстановлено: fallback на поколение 6 (last-good), указатель current переписан.
Доступно: [отключить все сторонние] [откатиться на 6] [экспорт диагностики].
```

Golden-тест `golden_boot_report_safe_mode` фиксирует JSON и текст; M4 локализует строки, не
меняя поля. Ни одно поле отчёта не требует свободного текста от хоста (C-MF-11, C-MF-14).

## 6. Откат: код, конфиг, данные

### 6.1 План и подтверждение

Поколение содержит код (ссылки на деревья), конфиг и lock. Откат обязан вернуть все три,
иначе следующий boot выведет target set из текущего конфига и немедленно отменит откат.
Поэтому `rollback` восстанавливает `config.toml` и `lock.toml` из каталога целевого
поколения — байт-в-байт, из одного immutable источника.

```rust
pub enum RollbackTarget { Previous, Generation(GenerationId), LastGood }

pub struct RollbackPlan {
    pub from: GenerationId,
    pub to: GenerationId,
    pub downgraded: Vec<DowngradedPlugin>,   // version to < version from
    pub config_changed: bool,                // снимок to != живые байты
    pub re_enabled: Vec<PluginRef>,          // quarantined, которые откат вернул бы
    pub quarantine_hash: Hash,               // H(Q) на момент plan
    pub requires_confirmation: bool,         // downgraded || config_changed || re_enabled
    pub message_key: &'static str,          // "store.rollback.confirm"
}

pub struct DowngradedPlugin {
    pub id: PluginId,
    pub from_version: String,
    pub to_version: String,
}
```

`Previous` = `current.parent_gen`, если он существует и структурно валиден; иначе `last_good`,
если он не равен `current`; иначе `NoUsableGeneration`. `Generation(id)` и `LastGood`
проверяются структурно (§4.6). Версия, которую не удалось разобрать, считается downgrade
(безопасное направление) (C-MF-14).

`rollback_plan(target, spec)` пересчитывает effective set цели под **текущий** quarantine
(§9.8), а не только исторические `enabled`-флаги: каждый quarantined-плагин, который откат
вернул бы в строй, попадает в `re_enabled` и делает `requires_confirmation=true`. Это
закрывает сценарий «disable all third-party → rollback возвращает всё обратно» (C-N1).
Если `quarantine.json` corrupt и хотя бы одно поколение нечитаемо, `rollback_plan`
возвращает `IncompleteInventory` и **не строит** частичный `quarantine_after`; `rollback`
повторяет эту проверку перед записью журнала (R2/adversary). `spec` нужен только для
неполного/битого config; при здоровом quarantine и читаемых поколениях допускается `None`.

`rollback(plan, confirmed)`: если `plan.quarantine_hash != quarantine_hash(current)` →
`RollbackPlanStale` (план устарел, нужен новый `rollback_plan`; F6/adversary). Если
`requires_confirmation && !confirmed` → `ConfirmationRequired`. `confirmed=true` — явное
согласие ровно с перечисленным планом: store пересчитывает `quarantine_after` из **текущего**
quarantine и `re_enabled`, пишет его в журнал; снимаются только записи `re_enabled`,
поэтому отдельный `release` не нужен. Без `confirmed` откат отклоняется; скрытого снятия
карантина нет. Текст подтверждения перечисляет `re_enabled` по id/version. Восстановление
данных (`--restore-data`) в M3 — `Unsupported`; `SnapshotId` и `RestoreData` отсутствуют в
API (B-#12). Текст подтверждения расширен и обязателен:

> «Код плагинов и настройки откатятся к состоянию от <дата>. Данные, созданные после этого,
> останутся — но плагины старых версий могут их не понять. Текущие правки `config.toml` будут
> заменены снимком поколения <N>. Будут снова включены: <id version, …>» — список
> `re_enabled` подставляется дословно; если он пуст, строка отсутствует (F7/adversary).

### 6.2 Журнал `pending-change.json`

Один журнал на все изменяющие действия. Формат:

```json
{
  "change_version": 1,
  "kind": "rollback",
  "from": 7,
  "to": 5,
  "plugin": null,
  "quarantine_before": null,
  "quarantine_after": null,
  "trial_cancelled": false,
  "current_after": null,
  "phase": "prepared",
  "created_at_unix": 1790000000
}
```

`trial_cancelled: bool` и `current_after: Option<GenerationId>` — часть strict-схемы
(`deny_unknown_fields`), а не свободные поля. Значения по действиям:
`quarantine` во время Trial — `trial_cancelled=true`, `current_after` = безопасный
`last_good` под `quarantine_after`, либо `null`, если `last_good` конфликтует (тогда
`SafeMode(QuarantineConflict)`); `disable_third_party` — `trial_cancelled=true` (если trial
есть), `current_after=null`; `release` — `false`/`null`; `rollback` использует собственные
фазы и это поле не читает (U5/adversary). Recovery применяет ровно `current_after`, а не
пересчитывает `last_good` заново.

`kind`: `rollback`, `quarantine`, `release`, `disable_third_party`. `phase`:
`prepared` → `config_restored` → `lock_restored` → `quarantine_restored` → `trial_written`
→ `done`. `quarantine_restored` обязателен только если `quarantine_after` отличается от
текущего набора; иначе фаза фиксируется no-op переходом (F1/adversary).
Для `quarantine`/`release`/`disable_third_party` фазы: `prepared` → `decision_written`
→ `done`, где `decision_written` означает, что `quarantine.json` уже заменён (для
`quarantine` — до снятия trial/смены `current`, если они меняются).

Payload для действий с карантином определён (N10/C-v2), иначе kill между `prepared` и
`decision_written` не знает, что писать:

- `quarantine`: `plugin = {id, version}` и `quarantine_after` — полный целевой набор после
  добавления записи; во время Trial журнал фиксирует `trial_cancelled=true` и
  `current_after` = безопасный `last_good` или `null` при конфликте;
- `release`: `plugin = {id, version}`, `quarantine_after` — полный целевой набор
  `(id, version)` после снятия записи, `trial_cancelled = false`, `current_after = null`:
  release не трогает trial/current (U1/adversary). Если release снимает safe mode, но trial
  существует, приоритет у trial: возвращается `activation: None`, trial продолжается;
  `Normal{current}` возвращается только когда trial нет (U6/adversary). Если
  `quarantine.json` был corrupt, набор строится по fail-closed базе §9.8, а не из пустой
  карты;
- `disable_third_party`: `plugin = null`, `quarantine_after` — **объединение** текущего
  quarantine (включая ручные записи Builtin, если они есть) и всех `source != Builtin`,
  `trial_cancelled=true` при наличии trial, `current_after=null`; существующие записи
  никогда не отбрасываются (R3/U5);
- `rollback`: `plugin = null`, `quarantine_after` — текущий quarantine плюс явно
  разрешённые `release`-записи, если план их требовал (§9.8); recovery применяет этот набор
  до `trial{to}`, поэтому откат не включает карантинный плагин. `spec=None` допустим только
  при битом config и читаемых поколениях: плагин, существующий только в живом spec, не
  входит ни в одно историческое поколение, поэтому откат к поколению его не активирует;
  после исправления config обычный boot создаст новое поколение с ним (U3/adversary).

`quarantine_before` нужен для диагностики/отката действия; `quarantine_after` — истина для
recovery. Списки ограничены 4096 записями, журнал — 1 MiB.

Журнал пишется atomic writer (temp + fsync + rename + fsync `state/`) **до** первого
изменения. Он bounded 1 MiB и строго парсится.

### 6.3 Последовательность и восстановление

`rollback`:

```text
1. проверить plan структурно; при необходимости — подтверждение.
2. durable journal {kind: rollback, from, to, phase: prepared}.
3. durable записать config.toml = generations/<to>/config.toml (atomic),
   проверить config_bytes_hash; phase: config_restored.
4. durable записать lock.toml = generations/<to>/lock.toml (atomic),
   проверить lock_bytes_hash; phase: lock_restored.
5. durable записать quarantine.json = quarantine_after из журнала (atomic, hash-check),
   ТОЛЬКО если набор отличается; phase: quarantine_restored (no-op, если равен).
   Порядок обязателен: карантин durable до trial/current, поэтому и live-сессия, и
   kill-recovery видят один и тот же effective set (F1/adversary).
6. снять старый trial; durable записать trial{to, attempt:0,
   cause: Rollback{to}, max_attempts}; phase: trial_written.
7. durable swap current=to.
8. вернуть BootReport{activation: Trial{to,0}, rollback: Some(...)}.
```

`boot` потребляет журнал на шаге 3, **до** safe-mode latch и trial:

- **Сначала committed-shortcut, до любого replay:** `phase == done`; или
  `last_good == to` **и** `current == to` **и** trial снят **и** живые
  `config.toml`/`lock.toml` байт-в-байт равны снимкам `to`, **и** карантин уже
  применён: `phase >= quarantine_restored` или живой `quarantine_hash` равен
  `quarantine_after` из журнала — тогда удалить журнал и продолжить Normal. Одного
  `last_good == to` недостаточно: no-op откат (current уже `to`, trial нет), убитый на
  `lock_restored` с непустым `re_enabled`, иначе потерял бы подтверждённый release
  (F14/A-v4). Shortcut проверяется **первым**, иначе kill после commit-записи
  `last_good`, но до удаления журнала, заново создаст trial из `phase=trial_written`.
- `rollback` и `phase != done` (после shortcut): заново применить оба снимка из
  `generations/<to>/` (идемпотентно), проверить byte-hash, **записать
  `quarantine_after` из журнала** (atomic, hash-check; фаза `quarantine_restored`), затем
  durable swap `current=to`, durable `trial{Rollback{to}}` (если ещё нет), затем
  продолжить обычный trial recovery. Никогда не возникает «новый config + старый
  lock»/`LockStale`: оба снимка из одного поколения, и карантин применяется до активации.
  Journal recovery — явное действие, поэтому снимает safe-mode record, но только по
  завершении записанного действия и только если rollback не требует ещё одного
  подтверждения; это исключение из инварианта §10.4.8 не ослабляет sticky-latch для
  boot-путей без журнала (H1/A-v3).
- `quarantine`/`release`/`disable_third_party` и `phase != done`: записать
  `quarantine_after` из журнала (не пересчитывать заново и не начинать с пустой карты),
  затем применить `trial_cancelled` строго по журналу: если `true` — снять trial и
  поставить `current = current_after` (может быть `null`); если `false` — trial и `current`
  не трогать; снять safe mode, `phase=done`. `release` всегда `false`; `disable` —
  `true` при наличии trial; `quarantine` — `true`, если trial был. Если
  `quarantine_after` отсутствует/невалиден — `SafeMode(CorruptJournal)`, файл не трогать.
  Один и тот же журнал даёт один и тот же исход при kill (U1/U5/adversary).
- битый журнал: `SafeMode(CorruptJournal)`, файлы не трогать. Это лучше, чем угадать
  намерение и перезаписать конфиг. In-API repair в M3 нет: действия
  (`quarantine`/`release`/`rollback`/`disable_third_party`) отказываются перезаписывать
  журнал. Единственный документированный ручной выход — остановить хост и удалить
  `state/pending-change.json`; `config.toml`/`lock.toml` при этом не меняются, а
  следующий boot строит состояние из текущих указателей. Это аварийное действие
  человека, не автоматика (R2/Task 10).

Журнал удаляется только после успешного `commit` целевого поколения или после завершения
явного действия. Падение в любой фазе идемпотентно повторяется (A-C4/MF4, B-C9/B-#10,
C-MF-14).

**Порядок для хоста (F8/adversary).** `Store::open` (write-режим) потребляет
`pending-change.json` до возврата: replay идемпотентен и не требует `GenerationSpec`.
Хост обязан строить `GenerationSpec` из `config.toml`/`lock.toml` **после** `open`, иначе
он прочитает смешанную пару убитого отката. `open_for_report` журнал не потребляет и
ничего не пишет; отчёт честно показывает `RecoveryKind::JournalCompleted`/warning.
`boot` повторно проверяет отсутствие журнала как assertion.

Corrupt journal (A-v4): `open` **не трогает** нечитаемый файл, не пытается угадать фазу и
возвращает `Ok(Store)` с флагом `journal_corrupt`; контракт хоста — не строить активацию
из смешанной пары, а вызвать `boot`, который на шаге 3 вернёт `SafeMode(CorruptJournal)`.
`open` не может вернуть `BootReport`, поэтому safe mode здесь — ответственность `boot`,
а не `open`. Флаг виден в `BootReport.warnings`.

### 6.4 Данные

- `data/<plugin_id>/` не трогается откатом никогда.
- `--restore-data` → `Unsupported` (M6).
- `last_good` обновляется только после успешного `commit` отката.
- Tombstones данных и `--purge` в M3 не существуют: GC не обходит `data/` (§7.4). Это
  сознательный safe cut: правило «данные живут 30 дней» нельзя реализовать наполовину, а
  ошибка удаления необратима.

## 7. GC

GC запускается явно (`fastform gc`, тест), не на boot, и работает в открытом профиле.
M3 открывает только `default`; мультипрофильный GC отложен (B-D3, C-D-06). `data/` общий, но
GC его не посещает.

### 7.1 Keep-set и достижимость

```text
keep_generations =
  current (если структурно валиден),
  last_good (если структурно валиден) — НИКОГДА не удаляется,
  trial.target_gen (если есть),
  keep_recent (5) новейших структурно валидных поколений,
  id из pins.json (если файл есть; API pins в M3 нет).
```

- Если поколение из keep не читается, **весь проход удаления деревьев/артефактов
  отменяется** (`GcIncomplete`/warning): неизвестная достижимость не должна приводить к
  удалению исполняемого. Сохранять только сжатые артефакты без деревьев бессмысленно —
  поколение не исполняется.
- `reachable_trees` = `tree_hash` всех записей всех keep-поколений, включая `enabled=false`
  (они часть истории).
- `reachable_artifacts` = все `A`, у которых `artifacts/blake3/A/meta.json.tree_hash` входит в
  `reachable_trees`, плюс манифестные `artifact_hash` keep-поколений.
- `identities.json` не является keep-источником; он кеш и пересчитывается.

### 7.2 Fail-closed

| Файл | Порча/нечитаемость | Поведение |
|---|---|---|
| `pins.json` | corrupt | не удалять поколения в этом прогоне; `GcError`/warning |
| `quarantine.json` | corrupt | quarantine не влияет на keep поколений; записи не удалять; warning |
| `generation.toml` keep-поколения | corrupt | отменить удаление деревьев/артефактов целиком |
| `gc.json` | corrupt | пересчитать pending с нуля; удалять только по свежему keep |
| `meta.json` артефакта | corrupt | артефакт считается недостижимым, но удаляется только по grace; warning |
| `identities.json` | corrupt | пересчитать по манифестам и `meta.json`; при расхождении — ошибка, не удаление |
| `broken/<id>.json` | corrupt | поколение считается broken; reuse запрещён |
| `data/` | любой | не трогать |

Deletion set = **свежий** pending этого прогона, явно отфильтрованный свежим keep. Запись из
старого `gc.json`, чей ключ попал в свежий keep, удаляется из pending и не удаляется
(A-R1/MF10). Это правило проверяется тестом
`gc_promoted_generation_survives_stale_tombstone`.

### 7.3 Tombstone, удаление и content-addressed публикация

```text
1. вычислить keep; если keep-поколение нечитаемо — стоп (7.1).
2. вычислить reachable; если pins/quarantine нечитаемы — пропустить соответствующий класс.
3. pending:
     поколения вне keep — сразу (но не last_good никогда);
     деревья вне reachable_trees и артефакты вне reachable_artifacts —
       только если запись в gc.json старше artifact_grace_secs (7 дней);
       первый раз только помечаются;
     quarantine — не удаляется автоматически в M3;
     data — не удаляется.
4. durable записать store/gc.json (atomic + fsync) ДО удаления.
5. удалить: staging -> trees -> artifacts -> generations.
   Каждый путь: symlink_metadata + component-wise containment (внутри store/),
   symlink запрещён, `NotFound` — успех. Удаление — `rename` в store/trash/<nonce>,
   затем unlink; ошибка -> GcError, остальные удаления продолжаются.
6. переписать gc.json без завершённых записей; fsync.
7. вернуть GcReport.
```

`open` очищает `store/trash/`; падение между rename и unlink не оставляет мусора навсегда.
Публикация деревьев/артефактов (§3.5) также идёт через полный temp-каталог и `rename`, поэтому
частичного дерева по content address не бывает: если финальный путь существует, он
проверяется; валидный — успех, невалидный — `trash` + повторная распаковка (A-MF11).

Свойства:

- `last_good` и его деревья не удаляются **никогда**, даже если формально недостижимы — это
  единственное исключение из достижимости (`design/41 §4.8`).
- Грация считается по `marked_at_unix`, а не по mtime.
- Падение между tombstone и удалением: следующий GC пересчитывает достижимость.
- Падение между удалением и перезаписью `gc.json`: отсутствующие пути считаются
  завершёнными.
- Часы назад: `elapsed = now.saturating_sub(marked_at)`, отрицательное — ноль.
- Параллельный GC исключён `store.lock`; `gc.json` — не блокировка.
- Владелец блокировки — `open` (§2.4); `GcBusy` не существует.

### 7.4 Данные плагинов

В M3 GC **не удаляет** ничего под `data/`. `--purge` возвращает `Unsupported`; tombstones
данных не пишутся. Причина: ошибка удаления данных необратима, а правило «30 дней после
удаления из конфига» требует полноценной модели владения и snapshot, которой в M3 нет.
Триггер возврата — первая реальная миграция данных (M6); тогда правила:

- keep, если id есть в любом keep-поколении или в читаемом `config.toml`/`lock.toml`;
- `--purge` снимает только 30-дневную грацию, никогда не удаляет live-id;
- никогда не удалять `data/<id>` без tombstone; orphan без tombstone — keep + warning;
- corrupt tombstone — keep всё;
- удаление только через `symlink_metadata`, без следования симлинкам; `NotFound` — успех.

Это резолюция C-K12: опасная операция не реализована, а не «реализована осторожно».

### 7.5 Отчёт GC

`GcReport`:

```rust
pub struct GcReport {
    pub removed_generations: Vec<GenerationId>,
    pub removed_artifacts: Vec<Hash>,
    pub removed_trees: Vec<Hash>,
    pub pending: Vec<PendingDeletion>,
    pub kept: Vec<KeepEntry>,
    pub freed_bytes: u64,
    pub errors: Vec<GcError>,
}

pub enum GcKind { Generation, Artifact, Tree }

pub struct PendingDeletion {
    pub kind: GcKind,
    pub key: String,
    pub marked_at_unix: u64,
}

pub struct KeepEntry {
    pub kind: GcKind,
    pub key: String,
    pub reason: KeepReason,
}

pub enum KeepReason { Current, LastGood, Trial, Recent, Pinned }

pub struct GcError {
    pub path: PathBuf,
    pub code: &'static str,
    pub detail: String,
}
```

`kept` объясняет каждое сохранение (`Current`, `LastGood`, `Trial`, `Recent`, `Pinned`) —
это нужно отчёту человеку и тесту «GC не трогает last-good». Карантинные записи не являются
кандидатами на удаление и потому не нуждаются в `KeepReason::Quarantined` (N7/B-v2): GC их
просто не рассматривает. Времена в `PendingDeletion`/`KeepEntry` — `*_unix`; RFC3339 только
в рендере (B-C5, B-#6).

## 8. Host pipeline: config, lock, presets, `--frozen`

Всё в этом разделе исполняется **вне** store. Store получает готовый `GenerationSpec` и байты
снимков. Это не «перенос кода», а восстановление границы `design/42 §2.3`.

### 8.1 Разрешение target set (хост)

0. `Store::open` уже потребовал `pending-change.json` (§6.3); только после этого читать
   файлы. Иначе убитый откат даст смешанную пару config/lock (F8/adversary).
1. Прочитать `config.toml` и `lock.toml` типами `fastform-compose`.
2. Раскрыть пресет (см. §8.2) и получить эффективный список `[[plugin]]`.
3. Для каждой записи (и `enabled=true`, и `enabled=false`) найти пакет в lock по `id`:
   нет пакета → `PackageMissing`; версия не совпала → `VersionConflict`;
   `package.api_level`/`lock.host_api` не совпал с `config.host_api` → `ApiMismatch`.
4. `enabled=false`: запись попадает в `GenerationPlugin` с `enabled=false`; зависимости не
   разрешаются, но `artifact_hash`/`tree_hash`/`settings_hash` фиксируются.
5. `enabled=true`: зависимости из lock должны присутствовать и быть включены; иначе
   `DependencyMissing`/`DependencyDisabled`.
6. Топосортировка DFS; при равенстве — по `id`; цикл → `DependencyCycle`.
7. `yanked=true` разрешён: он уже в lock.
8. Собрать `GenerationPlugin` (добавив `source` из источника, `required`, `api_level`,
   `dependencies`, `optional_dependencies`, `interfaces`, `capabilities`) →
   `TargetSet::new`. `capabilities` берутся из lock, а lock-писатель обязан использовать ту
   же проекцию §9.6, включая `[permissions]`; иначе `ManifestMismatch` на первом boot.
9. Установить недостающие артефакты через `install_artifact`; затем `boot(spec)`.

Ошибки 1–7 — это `Unresolved { code }`, а не `Err` store: хост передаёт их в `boot`, store
возвращает `SafeMode` с отчётом (C-K8). Сеть в M3 не используется.

### 8.1a Грамматика адаптера хоста (N6/B-v2)

Lock `design/41 §3.2` пишет `id@x.y.z` и `namespace:name@v`. Адаптер хоста — единственное
место, где строки lock превращаются во входные типы store; грамматика фиксирована и не
заводит двойников замороженных типов (R1/B-v3):

- `id@version` → `PluginId` + `PrefixVersion` (поле `PluginRef.version`); `@` обязателен,
  иначе `InvalidArgument`. `version` — `[0-9]+(\.[0-9]+)*` (та же грамматика, что
  `PrefixVersion::new` в `fastform-api`).
- `namespace:name@v` → **`fastform_api::InterfaceRef`** `{ name: InterfaceName, version:
  u16 }`; `InterfaceName` получает часть до последнего `@`, `v` — один `u16` (`@1` → 1),
  как в `design/41 §3.2`. `@1.2.0` для интерфейса — `InvalidArgument`: версия интерфейса
  не `PrefixVersion`. Своего `InterfaceRef` store не определяет.
- Версия интерфейса **входит** в identity (`target_set_hash`, §3.4) и в сравнение с
  `plugin.toml` (§9.6); нормализации «снять версию» нет.
- `capabilities` lock уже плоские строки; проекция `plugin.toml` в них — §9.6 и общий
  golden (N5/B-v2).

Векторы конверсии лежат в `contracts/fixtures/store/host_adapter.tsv` (входная строка →
`TargetSet`-поле или ошибка); тест `host_adapter_vectors` в
`crates/fastform-conformance/tests/host_adapter.rs` читает файл и обязан пройти вместе с
compose-стороной. Conformance — dev-only хост-адаптер: store-грамматика (`parse_plugin_ref` /
`parse_interface_ref`) живёт в store, а чтение lock/compose — нет, поэтому тест не даёт ребра
`store → compose`. Неизвестный синтаксис — ошибка адаптера до `install_artifact`, не
молчаливый пропуск.

### 8.2 Пресеты

`design/41 §3.1` говорит, что пресет определяет эффективный набор и входит в `config_hash`.
В M3 принят безопасный срез: **хост либо раскрывает пресет, либо отвергает не-`full` пресет
явной ошибкой `Unsupported`** (B-C6, B-#8). Молча активировать полный список нельзя. Store
никогда не видит имя пресета и не может «проигнорировать» его.

Триггер полной поддержки — первый пользовательский пресет в UI (M4): раскрытие
`plugins`/`extends`/`disable`/`set` с сохранением позиции в compose, тест «read-only не
активирует полный набор». Именованный host-тест `non_full_preset_rejected` обязан доказать,
что не-`full` пресет возвращает `Unsupported` и **ни один** `GenerationSpec` не строится
(N7/B-v2).

### 8.3 `--frozen`

Boot никогда не пишет lock (`design/45 §9`). `--frozen` — режим хоста:

| Проверка | без `--frozen` | `--frozen` |
|---|---|---|
| lock отсутствует | `LockMissing` → safe mode | `LockMissing` → safe mode |
| `lock.config_hash != config_hash(resolved)` | `LockStale` + подсказка `fastform lock` | `FrozenMismatch` |
| в конфиге есть id, которого нет в lock | `PackageMissing` | `PackageMissing` |
| в lock есть лишние пакеты | допустимо | допустимо |
| переиспользовать current с той же identity | да | да; identity включает `lock_hash` |

`--frozen` не «замораживает» файлы: он запрещает активацию, если набор был бы другим.
`FrozenMismatch` содержит ожидаемый и фактический `blake3:`. Host-side тесты:
`frozen_mismatch_fails_before_boot`, `boot_never_writes_lock`.

### 8.4 Lock-only изменение

`lock_hash` (семантический, а не байтовый) входит в `GenerationIdentity` (§3.4), поэтому
изменение целевого набора или `config_hash`, записанного внутри lock, создаёт новое
поколение с `reason=lock`, а не «переиспользует current с устаревшим снимком». Косметическая
перегенерация lock (комментарии, форматирование) даёт тот же `lock_hash` и переиспользует
current; байтовое расхождение ловится integrity-проверкой снимка, но trial не создаёт
(N3/B-v2). Это устраняет мёртвый `reason=lock` и порчу current (C-K10).

### 8.5 `write_lock` отложен

`fastform lock` в M3 отсутствует. Store lock не пишет и не собирает. Причина: для builtin-
плагинов нужен полный инвентарь бандла, а для сети — индекс; ни того, ни другого в M3 нет.
M3 читает lock из сборки и проверяет его против подписанного манифеста. Триггер — M4 CLI или
первая установка без bundled lock (B-D1, C-D-05). Если человек потребует lock в M3, добавляются
тесты детерминированного вывода и «никаких частичных lock», а также строка приёмки.

## 9. Безопасность

### 9.1 Provenance: tier из источника, не из заявления

`compose/src/manifest.rs` прямо говорит: «Claimed promotion tier; the host verifies it against
the source». Store следует этому:

- `GenerationPlugin.source` и `ArtifactInput.source` несут
  `SourceClass { Builtin, Local, File, Channel }`; `bundled()` — производное
  (`source == Builtin`). Отдельного `bundled: bool`, который мог бы разойтись с источником,
  нет (N2/B-v2).
- Потолок tier по источнику: `Builtin → core`, `Local/File → local`, `Channel → verified`
  или `community` только с подписанным индексом (M6). Заявленный tier выше потолка —
  `TierMismatch`. Проверка выполняется при создании поколения и на каждом boot по
  **persisted `source`** из `generation.toml` и `tier` из подписанного `plugin.toml`.
- `install_artifact`: `Builtin` разрешён только для id из `BundleInventory` с совпадающими
  `version`/`api_level`/`tree_hash`/`artifact_hash` и не требует подписи; `Local`/`File` —
  только при `allow_local_sources`; `Channel`/`https` в M3 — `SourceNotAllowed`. Инвариант
  источника: `source == Builtin ⟺ id ∈ BundleInventory`; `Builtin` для id вне инвентаря или
  `Local`/`File` для id внутри инвентаря — `TierMismatch`. Поэтому локальный артефакт не
  может «стать core», даже если его `plugin.toml` это заявляет.
- Boot может проверить только то, что у него есть: `source` из durable `generation.toml`
  плюс `BundleInventory` и пины `BundleEntry`. Для `Builtin` он обязан проверить членство в
  инвентаре и совпадение пинов; для не-bundled — подпись и доверенный ключ. Заново вывести
  `SourceClass` из lock на boot нельзя (в lock источника нет), и текст это не утверждает.
- Safe mode активирует только `source == Builtin` и id из `BundleInventory`; «что угодно,
  что назвалось core» — не trust anchor.
- `disable_third_party` карантинит только `source != Builtin`.
- Store отвергает `source == Builtin` для id вне инвентаря и не принимает
  `source != Builtin` для id внутри инвентаря.

Тесты: `local_artifact_claiming_core_rejected`, `safe_mode_active_set_is_bundle_only`,
`allow_local_sources_false_rejects_before_generation_write`, `channel_source_rejected_in_m3`.

### 9.2 Подпись и trust (TOFU)

- Схема M3 — `minisign`; иные схемы — `Unsupported`/`SignatureInvalid`.
- Подписываемое сообщение — §3.3. Подпись покрывает `plugin.toml` и `tree_hash`, не
  `artifact_hash`.
- Trust store: `state/trust/keys/<key_id>.pub`; `key_id = BLAKE3(public_key_bytes)` (hex,
  первые 16 байт для имени файла). `public_key_bytes` — **декодированный** minisign
  public-key material (32+2 байта), а не ASCII/base64-строка из `plugin.toml`; при чтении
  файла trust store его имя сверяется с хешем содержимого, имя не является непроверенным
  alias (N12/C-v2). `[signature].public_key` в манифесте — копия; байты обязаны совпасть с
  доверенным ключом. Неизвестный ключ — `UnknownSigningKey`.
- M3 trust — **TOFU**: доверенным считается ключ, уже лежащий в trust store; ротации,
  отзыва и прозрачности нет (M6). Store не называет local/file-артефакты
  `verified`/`community`.
- На каждом boot подпись не-bundled плагина проверяется заново по файлу в дереве; удаление
  сжатого артефакта не мешает проверке. `signature_key_id` — id доверенного ключа,
  `signature_hash = BLAKE3(подпись)`; оба пишутся в `generation.toml`.
- Нечитаемый/битый файл в `state/trust/keys/` не считается доверенным: ключ игнорируется,
  подпись, требующая его, отвергается (`UnknownSigningKey`).
- Приватный dev-ключ в репозиторий и env агента не попадает: путь
  `~/.config/fastform/dev/minisign.key`, права 0600, создаёт человек (`minisign -G`).
  Публичный ключ и заранее сделанная подпись — фикстуры (`tests/fixtures/dev.pub`,
  `tests/fixtures/plugin.minisig`).
- `SignaturePolicy::AcceptAll` существует только под feature `crash-harness` и выбирается
  только store, открытым `Store::open_harness` (seed и crash-бинарь). Политика пропускает и
  trust lookup, и проверку подписи: seed фабрикует архивы с разными id/версиями, а приватного
  ключа для их подписи в репозитории нет. Обычные сборки и обычные тесты (`Store::open`)
  всегда используют `TrustStore`; именно они покрывают проверку подписи. Публичного
  конструктора с произвольной политикой нет.

### 9.3 Пути: один парсер на все границы

`SafeRelPath`:

- относительный, непустой, UTF-8 без потерь;
- без абсолютного префикса, `.`, `..`, пустого компонента, `\`, NUL;
- компонент ≤ 255 байт, весь путь ≤ 4096;
- нормализация — только `./` → пусто; никаких Unicode-нормализаций.

Применяется к:

- `entry.path`, `[signature].file`, `assets.icons`, `assets.params`, путям параметров команд в
  `plugin.toml`;
- записям tar **по raw header bytes** до любой нормализации;
- публичным аргументам store: `ProfileName`, `PluginId`, `PrefixVersion`;
- `tree_path`, `data_dir`, `export_diagnostics` (последний отказывается писать внутрь
  `$APP_DATA`).

Правило: ни один путь не строится конкатенацией сырой строки. `PluginId`/`PrefixVersion` —
замороженные типы `fastform-api`; `ProfileName` — новый store-owned newtype. `PluginId`
проверяется ещё раз внутри store, даже если хост уже проверил (C-K6, C-MF-06). Та же чистая
функция `SafeRelPath` живёт в compose для проверки на входе; store не зависит от compose и
потому реализует её сам — это дублирование маленького валидатора, а не второй источник
схемы. Чтобы копии не разошлись, обе реализации обязаны пройти один файл
`contracts/fixtures/store/safe_rel_path.tsv` (accept/reject/нормализация, включая абсолютные
пути, `..`, NUL, `\`, NFC/NFD, длину); расхождение любой стороны с фикстуром — падение
теста (N5/B-v2). Сами пути не нормализуются; коллизии в наборе имён определяются сравнением
`NFD(full casefold(NFD(path)))` (`unicode-normalization` + `unicode-casefold`).

Резолв внутри дерева — `symlink_metadata` + component-wise containment; симлинк, hardlink и
не-regular цель отвергаются. `canonicalize` не используется: он резолвит симлинки и создаёт
TOCTOU (A-R8, C-MF-23).

### 9.4 Архив и декомпрессия

Проверки до/во время распаковки:

- сжатый размер ≤ 64 MiB; zstd frame header window ≤ 8 MiB;
- распакованный объём ≤ 1 GiB; один файл ≤ 256 MiB; записей ≤ 10 000; ratio ≤ 100:1;
- tar raw header: нет absolute/`..`/NUL/не-UTF-8; нет PAX xattr/ACL/sparse; нет device/FIFO/
  socket; нет hardlink/symlink; нет setuid/setgid/sticky; нет data у directory-entry;
- duplicate path, case-collision, NFC/NFD-collision, component/path length;
- распаковка через counting writer, обрыв на квоте; никакого `read_to_end`.

Бомбы (`zstd_bomb`, `entry_count`, `single_file`, `ratio`, `window`) — отдельные фикстуры и
тесты (C-K3, C-MF-05, B-#14).

### 9.5 State-файлы

- Перед разбором — `metadata().len()` и лимиты §2.3.
- `generation.toml`, `boot.json`, `quarantine.json`, `pins.json`, `pending-change.json`,
  `gc.json`, `broken/*.json` парсятся строго (`deny_unknown_fields`), с ограничением
  плагинов/строк/вложенности.
- `detail`/`message` обрезаются до 512 байт; количество diagnostics-записей ограничено.
- Строки в error-позициях запрещены, кроме bounded detail (I12).
- Все truth-файлы пишутся atomic writer; append-only логов в M3 нет.

### 9.6 Lock против подписанного манифеста

Lock — локальная истина хоста, но store не доверяет ему слепо. На установке и на каждом boot
store парсит `plugin.toml` из дерева и требует:

- `plugin.schema == STORE_SUPPORTED_MANIFEST_SCHEMA (1)`; `schema > 1` — `FormatTooNew` на
  установке и на boot. Неизвестные поля допустимы только внутри schema 1 (их покрывает
  подпись); bump schema без понимания store не активируется (N4/C-v2);
- `plugin.id`, `plugin.version`, `plugin.api_level` совпадают со спецификацией;
- `interfaces.provides` совпадает с `GenerationPlugin.interfaces` как множество пар
  `(name, version)`; версия разбирается по грамматике §8.1a и не отбрасывается;
- `dependencies` (id → version) совпадает с `GenerationPlugin.dependencies`;
- `capabilities` в канонической проекции совпадает с `GenerationPlugin.capabilities`.
  Проекция определена полностью (N3/C-v2), чтобы валидный артефакт не отвергался и поле
  не могло исчезнуть из проверки:
  - обходятся таблицы `[capabilities]` **и** `[permissions]`; путь второго получает
    префикс `permissions.` (`permissions.network=[a,b]`, `permissions.filesystem=data-dir`,
    `permissions.clipboard=none`). `[limits]` в проекцию не входит: это runtime-квоты,
    а не права активации, и они не меняют target set;
  - листья в отсортированном порядке; `string`/`int`/`enum` → `path=value`; `bool true` →
    голый `path`; `bool false`, `null` и пустой массив/таблица **опускаются** (поэтому
    `document.history=false`, `ai.invoke=false`, `interop.other_plugin=[]` не появляются);
  - непустой массив → `path=[v1,v2,...]`, значения сортируются как строки, дубликаты —
    `ManifestMismatch`;
  - результат сравнивается как множество строк с lock-списком. Это тот же словарь, что у
    `capabilities` в lock (`design/41 §3.2`), поэтому расхождение — `ManifestMismatch`.
  Обе стороны — compose (писатель lock) и store (проверяющий) — обязаны пройти общий
  фикстур `contracts/fixtures/store/capability_projection.tsv` (фрагмент `plugin.toml` →
  ожидаемые строки); намеренно разошедшаяся проекция валит фикстур-тест (N5/B-v2).
  Негативные кейсы — `capability_false_omitted`, `capability_empty_array_omitted`,
  `permission_escalation_detected`;
- `dependencies` сравнивается как множество точных `(id, version)`; `[optional_dependencies]`
  идёт отдельным полем `GenerationPlugin.optional_dependencies` (тоже точные пары) и
  сравнивается отдельно — optional-версия не может быть подменена или забыта (N3/C-v2);
- `plugin.tier` не выше потолка источника (§9.1), а `tier_label` совпадает с заявленным;
- `tree_hash` — тот, под которым подпись проверяется; подмена `tree_hash` ломает подпись;
- `artifact_hash` **не** сравнивается с `plugin.toml`: это content address для дедупликации,
  не identity активации (C-R5).

`ManifestMismatch { field }` при любом расхождении. `(id, version) → tree_hash` уникален:
`identities.json` хранит кеш; второй другой `tree_hash` для той же пары — `DuplicateTreeIdentity`
без явного потока замены. `generation.toml` записывает `signature_key_id` и `signature_hash`
для каждого не-bundled плагина (C-K5, C-MF-04).

### 9.7 Trust boundary и права

Честная граница (design/41 §8.4, `design/44 §7`): M3 — **детектор повреждений и подмены
артефакта**, а не замок против concurrent same-user writer. Модель угроз не включает второго
писателя с теми же правами; `VerifiedTree`/open-handle гарантия — M6 (C-R1/D-02).

- `$APP_DATA`, `state/`, `trust/` — 0700; state-файлы и ключи — 0600; деревья плагинов —
  нормализованные 0644/0755.
- Диагностика: allowlist полей, редакция секретов, отказ писать внутрь `$APP_DATA`, файл
  0600, открытие с `create_new` (существующий файл не перезаписывается; ошибка —
  `DiagnosticsRefused`), источник «последних ошибок» — `boot.json.last_failure` +
  `broken/*.json` + инвентарь, а не удаляемый лог (C-MF-16, N8/C-v2). Приёмка:
  `diagnostics_redacts_sentinel_secret`, `diagnostics_allowlisted_fields_only`,
  `diagnostics_export_refuses_app_data_path`, `diagnostics_file_mode_0600`,
  `diagnostics_last_errors_source_defined`.
- Store не пишет в `data/` и не читает чужие пути.

### 9.8 Quarantine: fail-closed

`quarantine.json` — истина решения пользователя. Порча/нечитаемость **не** означают «пусто»:

- при corrupt/unreadable `quarantine.json` boot возвращает `SafeMode(CorruptQuarantine)` и
  считает quarantined все `source != Builtin` (эквивалент «отключить все сторонние»).
  Sticky-причина `CorruptQuarantine` не даёт прочитать файл снова до явного действия;
- **база для release из corrupt-файла** (N2/C-v2, F2b/adversary): `release` не начинает
  с пустой карты. Сначала материализуется fail-closed набор — все `(id, version)` с
  `source != Builtin` из **полного** инвентаря: все поколения читаемы и передан `spec`.
  Если хотя бы одно поколение нечитаемо (даже при `spec=None`), `release`/`disable`/
  `quarantine` возвращают `ActionOutcome { activation: Some(Activation::SafeMode(..)) }`
  (для `disable` — `SafeMode`) и **ничего не пишут**; частичный набор и пустая карта
  никогда не публикуются. `spec=None` разрешён только при всех читаемых поколениях —
  иначе `disable_third_party` был бы недоступен при битом `config.toml` (I17).
  `disable_third_party` по полному инвентарю пишет полный набор;
- при корректном файле quarantined `(id, version)` принудительно получает `enabled=false`
  **до** вычисления `target_set_hash`; dependents выключаются с `DependencyDisabled`;
- правило действует на **любой** путь активации, включая trial recovery и rollback (N1/C-v2):
  `rollback_plan` пересчитывает effective set цели под текущий quarantine; если rollback
  вернул бы в строй quarantined-плагин, план помечается `requires_confirmation` со списком
  «будет включено», и без `confirmed=true` откат возвращает `ConfirmationRequired`
  (§6.1; `QuarantineConflict` — только для trial recovery/commit, не для rollback).
  Recovery-Trial применяет текущий quarantine к цели; если набор меняется, trial не
  возвращается как активный — `SafeMode(QuarantineConflict)`, старое поколение и указатель
  не трогаются. Идентификатор rollback-цели сам по себе не является разрешением обойти
  карантин;
- `release` снимает ровно `(id, version)`; новая версия — новое решение;
- `quarantine_hash` входит в identity, поэтому изменение quarantine создаёт новое поколение
  и trial; поколение с другим `quarantine_hash` не переиспользуется;
- дубликат `(id, version)` в `quarantine.json` — `CorruptQuarantine`, как и нечитаемый
  файл; `quarantine_hash` для corrupt-состояния — хеш **синтетического fail-closed
  набора**, который реально применён, а не исходных байтов (F13/adversary);
- записи quarantine в M3 не удаляются GC автоматически (удаление — только `release`).

Это делает «отключить все сторонние» реальным действием, а не no-op (A-C7, B-C7, C-K4,
C-MF-13).

## 10. Тестирование и доказательства

### 10.1 Уровни

| Что | Где | Уровень |
|---|---|---|
| Юнит-тесты хешей, указателей, manifest, atomic writer | `fastform-store` inline | L2 |
| Коррупция, короткая запись, пути, архив, подпись | `fastform-store/tests/` | L2 |
| Property-тесты | `fastform-store/tests/properties.rs` | L2 (256 кейсов) |
| GC, last-good, fail-closed, promoted generation | `fastform-store/tests/gc.rs` | L2 |
| Lock identity, quarantine identity, historical generations | `fastform-store/tests/identity.rs` | L2 |
| Fresh root, locking, report golden | `fastform-store/tests/` | L2 |
| `kill -9` по 30 точкам | `fastform-conformance/tests/kill9.rs` | L3 |
| Host adapter (compose → GenerationSpec) без линковки compose в store | `fastform-conformance/tests/host_adapter.rs` | L2 |

`kill -9` — L3, потому что это тысячи процессов; в L2 он не входит.

### 10.2 Протокол crash-harness

`fastform-store` имеет feature `crash-harness` (не default) и бинарь
`src/bin/fastform-store-crash.rs` (`required-features = ["crash-harness"]`). Feature включает:

- `failpoint::hit(FailPoint)` в точках §10.3; без feature — no-op;
- `Store::open_harness`, `FixedClock`, `BundleInventory` из фикстуры и
  `SignaturePolicy::AcceptAll` (только fixture; см. §9.2);
- `fixtures::seed(root)` — детерминированный мир: bundle-дескриптор, подписанный demo-плагин
  и три community-плагина `alpha`/`beta`/`gamma` с разными id/версиями
  (`SignaturePolicy::AcceptAll`), baseline-поколение, чей target set содержит все пять.
  Архивы alpha/beta/gamma фабрикуются seed-ом (валидный tar + несжатый zstd-frame);
  подпись они не проходят, потому что приватного ключа в репозитории нет. Quarantine-записи
  создаются только теми сценариями, которым они нужны (release/rollback). Seed доступен и
  L2-тестам через `cfg(any(test, feature = "crash-harness"))` (B-#13).

Протокол:

```text
fastform-store-crash --root <tmp> --profile default --op <op> \
  --failpoint <point> --host-outcome success|fail|fail-twice \
  [--scenario default|trial-one|rollback|quarantine|release|disable|gc]

fastform-store-crash --report --root <tmp> [--profile default]
```

`--report` открывает профиль через `Store::open_for_report` (read-only, без
эксклюзивной блокировки и без boot-мутаций), строит `BootReport` из durable state
(`Store::read_report`: `boot.json`, указатели, `quarantine.json`, инвентарь) и печатает
`render_report` через `std::io::Write`. Нечитаемое состояние — ненулевой exit; отсутствие
маркера при наличии истории рендерится как `SafeMode(CorruptBootMarker)`, пустой профиль —
`FirstRun`.

Дочерний процесс сеет/открывает store, доходит до точки, пишет в stdout
`READY <point>\n` через `std::io::Write` (не `println!`, запрещённый `forbidden_api`), и
блокируется на чтении stdin. Родитель читает строку, вызывает `Child::kill()` (SIGKILL),
ждёт `wait()`, затем открывает store в том же root и проверяет инварианты. Watchdog: если
`READY` не пришёл за 10 с, тест падает с именем точки, а не висит. Таймеров и гонок нет:
точка достигнута до сигнала.

`--op`: `install`, `boot`, `commit`, `abort`, `rollback`, `quarantine`, `release`,
`disable`, `gc`. Каждая точка принадлежит ровно одной операции; `hit` вызывается один раз
(`every_failpoint_hit_once`).
Хостовые точки `BeforeHostLoad/AfterHostLoad/BeforeHealth/AfterHealth` удалены: хост
симулируется в дочернем процессе, а `AfterBootReturn`/`AfterAbortCounterWrite` покрывают
границу. Недостижимых точек нет (A-C5, C-MF-19).

Драйвер живёт в `fastform-conformance/tests/kill9.rs` (dev-dependency на store и compose —
только для host adapter, не для store). Один раз за прогон:
`cargo build --locked -p fastform-store --features crash-harness --bin fastform-store-crash`,
затем бинарь ищется в `target/<profile>/fastform-store-crash`. Каждая итерация пересеивает
root заново.

### 10.3 Тридцать точек и ожидаемый исход

| # | op | FailPoint | Ожидаемый исход recovery-boot |
|---|---|---|---|
| 1 | install | `BeforeStagingExtract` | Old; staging пуст |
| 2 | install | `AfterStagingExtractFsync` | Old; staging очищен `open` |
| 3 | install | `BeforeTreePublish` | Old; staging очищен |
| 4 | install | `AfterTreePublish` | Old; дерево в кеше, поколения нет |
| 5 | install | `AfterArtifactPublish` | Old; артефакт+дерево в кеше |
| 6 | boot | `BeforeGenerationTmpWrite` | Old |
| 7 | boot | `AfterGenerationTmpFsync` | Old; `.tmp-*` очищен |
| 8 | boot | `AfterGenerationRename` | Old; orphan `G` переиспользуется |
| 9 | boot | `BeforeTrialWrite` | Old; orphan `G` переиспользуется |
| 10 | boot | `AfterTrialWrite` | Trial(G); attempt+1, current repaired |
| 11 | boot | `BeforeCurrentSwap` | Trial(G); current repaired |
| 12 | boot | `AfterCurrentSwap` | Trial(G) |
| 13 | boot | `AfterBootReturn` | Trial(G); commit Ok; следующий boot Normal{G} |
| 14 | abort | `AfterAbortCounterWrite` | SafeMode(CrashLoop), attempts=2 |
| 15 | commit | `BeforeCommitMarker` | Trial(G); commit Ok |
| 16 | commit | `AfterCommitMarker` | New(G); указатель reconciled |
| 17 | commit | `BeforeLastGoodPointer` | New(G); указатель reconciled |
| 18 | commit | `AfterLastGoodPointer` | New(G); Normal, ничего не пишет |
| 19 | gc | `BeforeGcTombstoneWrite` | Old; ничего не удалено |
| 20 | gc | `AfterGcDelete` | Old; last_good и keep целы; следующий GC завершает |
| 21 | rollback | `AfterRollbackConfigRestore` | журнал завершает restore, Trial(to), commit Ok |
| 22 | rollback | `AfterRollbackLockRestore` | журнал завершает trial/swap, Trial(to), commit Ok |
| 23 | rollback | `AfterRollbackTrialWrite` | Trial(to), current repaired, commit Ok |
| 24 | release | `AfterReleaseJournalWrite` | журнал пишет `quarantine_after`; recovery возвращает `Trial`/`Normal` по seed, `commit` — `Ok`; снят ровно запрошенный `(id, version)`, минимум двое других остаются quarantined (seed с тремя non-bundled); safe mode снят только явным действием |
| 25 | rollback | `AfterRollbackQuarantineWrite` | `quarantine_after` durable до trial; recovery не возвращает Trial, который обходит карантин (F1) |
| 26 | release | `AfterReleaseDecisionWrite` | `quarantine.json` уже заменён, журнал ещё нет; следующий boot доводит `phase=done`, набор ровно из payload |
| 27 | quarantine | `AfterQuarantineJournalWrite` | action kind `quarantine`; trial снят/current=last_good, запись durable; повторный boot не активирует (N1) |
| 28 | abort | `AfterAutoQuarantineWrite` | trial evidence сохранён, safe_mode(CrashLoop) durable, quarantined-плагин не активен |
| 29 | disable | `AfterDisableDecisionWrite` | все non-bundled quarantined, trial/safe_mode сняты, partial inventory отвергнут |
| 30 | quarantine | `AfterQuarantineDecisionWrite` | `quarantine.json` заменён, журнал ещё `decision_written`; boot доводит trial-cancel/current и `phase=done` |

22–29 добавлены по N6/N10 (A/C-v2): журнал отката идемпотентен, но kill между фазами должен
иметь точку, а release без payload не восстановим. Точки 10/11 дополнительно прогоняются
с `--op boot --failpoint BeforeCurrentSwap` на состоянии `trial(G, attempt=0), current=old`:
первый дочерний процесс доходит до точки, родитель его убивает; recovery-boot пишет
`attempt=1` и сам убивается до swap. Второй recovery-boot видит `trial(G, attempt=1),
current=old`, инкрементирует до 2 и возвращает **`SafeMode(CrashLoop, attempts=2)`**, trial
остаётся evidence, `current` не меняется. Это ожидание объявлено в CSV; «Trial/current
repaired» здесь неверно (H3/A-v3).

30 точек; `N` итераций на точку, CSV — `31N` строк (`BeforeCurrentSwap` — `2N`).
«Old» в `expected` раскрывается в конкретную активацию (`Normal{old}` или `Trial{old}`) по
seed, но **без нового поколения** при неизменной identity; «New» — `Normal{G}`;
«Safe(reason)» — законный `Ok(BootReport)`, а не ошибка.

Точки 25/27/29/30 объявляют конкретный финальный recovery-boot: действие меняет
quarantine/identity, поэтому boot создаёт новое поколение под новым набором
(`27/29/30` → `Trial(new;0)`, в фикстуре поколение 3) либо восстанавливает записанный
`trial(to)` после replay журнала (`25` → `Trial(to;1)`). Это ожидаемый исход, а не ошибка:
таблица фиксирует durable-запись действия, а CSV `expected` несёт конкретную активацию.

### 10.4 Инварианты после каждого kill

После каждого `kill -9` recovery-boot обязан:

1. вернуть `Ok(BootReport)` (Normal, Trial, Retry или SafeMode с корректной причиной), не
   `Err` и не зависнуть;
2. оставить `current`/`last-good` либо отсутствующими, либо парсящимися;
3. не оставить каталог поколения, чей `generation.toml` не парсится;
4. не оставить trial, указывающий на отсутствующее или broken-поколение;
5. сохранить байты `config.toml`/`lock.toml` неизменными, кроме rollback-сценария;
6. пройти §3.5 для `last_good` и всех `enabled` плагинов;
7. если recovery вернул `Trial` — `commit` обязан быть `Ok`, а следующий boot —
   `Normal{G}`, без записи нового поколения и без нового trial;
8. если до kill был **sticky automatic** safe mode и нет durable `pending-change.json`,
   следующий boot обязан остаться `SafeMode` с той же причиной. Исключение — явное
   действие, начатое до kill: **любой** durable `pending-change.json` — `rollback`,
   `quarantine`, `release`, `disable_third_party` (§6.2/§6.3) — может снять safe mode;
   запись об этом обязана быть в журнале, иначе инвариант не ослабляется (H1/A-v3);
9. не оставить `.tmp-*`, staging или trash после `open` (проверяется по каталогам);
10. для GC: `last_good` и его деревья/артефакты на месте, pins intact, ни один keeper не
    удалён устаревшим tombstone, нет частичного дерева по content address;
11. для rollback: попасть в `to`, без `LockStale`/`FrozenMismatch`, без нового поколения,
    `data/` байт-в-байт.

Эти инварианты — не пожелание: harness падает на пропущенном commit после recovery-Trial,
не-sticky safe mode, втором boot с новым поколением при неизменной identity, выжившем
`.tmp-*` или нарушении GC-инварианта (A-MF12, C-MF-19/20).

### 10.5 Коррупция и короткая запись

Тесты запускаются **целым** test-бинаrём, не подстрокой `corrupt`:

```text
cargo nextest run --locked -p fastform-store --test corrupt
cargo nextest run --locked -p fastform-store --test gc
cargo nextest run --locked -p fastform-store --test identity
cargo nextest run --locked -p fastform-store --test signature
cargo nextest run --locked -p fastform-store --test path
cargo nextest run --locked -p fastform-store --test host_adapter
cargo nextest run --locked -p fastform-compose --test store_contract
```

Критерий формулируется честно: «испорченное поколение **не активируется**; активируется
`last_good`» (а не «ни один corrupt-тест не активирует поколение», что противоречило бы
fallback). Набор:

`corrupt_generation_toml_falls_back_to_last_good`, `corrupt_plugin_toml_in_tree_is_not_activated`,
`truncated_tree_file_is_hash_mismatch`, `artifact_hash_mismatch_is_rejected`,
`signature_is_rejected_before_tree_install`, `unknown_signing_key_is_rejected`,
`tree_hash_invariant_to_signature_bytes`, `corrupt_boot_json_enters_safe_mode_and_writes_marker`,
`missing_boot_json_with_state_enters_safe_mode`, `garbage_current_falls_back_to_last_good`,
`missing_tree_reextracts_from_artifact`, `partial_tree_with_valid_artifact_reextracts`,
`partial_tree_without_artifact_is_artifact_unavailable`, `case_collision_in_archive_is_rejected`,
`symlink_in_archive_is_rejected`, `hardlink_in_archive_is_rejected`,
`pax_xattr_in_archive_is_rejected`, `manifest_path_escape_is_rejected`,
`profile_plugin_version_traversal_rejected`, `zstd_bomb_rejected`, `entry_count_limit`,
`oversized_boot_json_rejected`, `attempt_255_enters_safe_mode`,
`short_write_never_replaces_target`, `broken_generation_is_not_reused`,
`quarantine_corrupt_fails_closed`, `lock_manifest_mismatch_rejected`,
`duplicate_id_version_different_tree_rejected`, `declarative_install_rejected`,
`channel_source_rejected`, `local_core_claim_rejected`,
`generation_scan_six_digits_only`, `generation_exhausted`,
`gc_promoted_generation_survives_stale_tombstone`, `corrupt_pins_aborts_gc`,
`unreadable_keep_generation_preserves_trees`, `purge_is_unsupported`,
`historical_generation_loads`, `rollback_recovers_from_kill_between_restores`,
`abort_twice_same_attempt_is_noop`, `two_in_process_failures_reach_safe_mode`,
`identity_comment_only_edit_reuses_current`, `tampered_snapshot_bytes_are_rejected`,
`bundle_descriptor_tree_installs_and_activates`, `bundle_pin_mismatch_rejected`,
`gc_grace_boundaries`, `gc_clock_back_no_early_delete`, `host_adapter_vectors`,
`interface_ref_u16_grammar`, `interface_ref_prefix_version_rejected`,
`safe_rel_path_vectors`, `capability_projection_vectors`,
`disable_then_rollback_keeps_third_party_disabled`,
`rollback_requires_release_for_quarantined_plugin`,
`trial_recovery_applies_current_quarantine`,
`corrupt_quarantine_release_one_keeps_others_quarantined`,
`release_without_inventory_refuses`, `manifest_schema_2_rejected`,
`api_level_mismatch_rejected_by_store`, `dependency_version_mismatch_rejected_by_store`,
`static_rust_non_bundled_rejected`, `diagnostics_redacts_sentinel_secret`,
`diagnostics_allowlisted_fields_only`, `diagnostics_export_refuses_app_data_path`,
`diagnostics_file_mode_0600`, `diagnostics_last_errors_source_defined`,
`abort_normal_twice_does_not_reset_counter`, `abort_normal_with_existing_trial_is_noop`,
`capability_false_omitted`, `capability_empty_array_omitted`,
`permission_escalation_detected`, `manifest_schema_unknown_fields_within_schema_1`,
`partial_tree_with_valid_artifact_reextracts_and_activates`,
`missing_store_reinstall_artifact_reactivates_same_generation`,
`confirmation_required_blocks_rollback`, `rollback_restores_config_and_lock_byte_for_byte`,
`safe_mode_explicit_boot_does_not_write`,
`enter_safe_mode_writes_and_clears_trial`,
`enter_safe_mode_latches_the_next_plain_boot`,
`enter_safe_mode_on_fresh_root_latches_resolved_boot`,
`enter_safe_mode_replaces_an_existing_record`,
`explicit_action_clear_latch_removes_the_record`,
`optional_unavailable_plugin_does_not_release_explicit_latch`,
`commit_of_another_identity_clears_the_sticky_latch`,
`crash_loop_latch_is_released_by_config_change`,
`parseable_broken_returns_safe_mode_variants`, `release_journal_payload_recovers`,
`rollback_journal_payload_restores_quarantine_after`,
`quarantine_is_journaled`,
`quarantine_during_trial_cancels_and_commit_refused`, `commit_rechecks_quarantine`,
`disable_third_party_marks_unreadable_generation_broken`,
`tree_symlink_rejected_after_install`, `state_dirs_mode_0700`,
`rollback_forward_writes_quarantine_after`, `rollback_plan_rejects_stale_quarantine_hash`,
`rollback_kill_at_lock_restored_with_re_enabled_applies_quarantine`,
`release_from_corrupt_refuses_on_partial_inventory`,
`fallback_last_good_applies_current_quarantine`,
`broken_trial_fallback_applies_current_quarantine`,
`abort_builtin_failure_not_auto_quarantined`,
`abort_auto_quarantine_keeps_trial_evidence`,
`quarantine_journal_clears_trial_before_activation`,
`trial_conflict_only_required_plugins`,
`open_replays_journal_before_host_resolution`,
`release_exact_version_only_keeps_other_version`,
`quarantine_json_duplicate_records_rejected`,
`rollback_journal_done_requires_snapshots`, `manifest_schema_2_rejected_at_boot`,
`action_return_is_quarantine_checked`, `release_during_trial_returns_none`,
`release_during_trial_preserves_trial_across_kill`,
`rollback_plan_incomplete_inventory_refuses`, `disable_preserves_builtin_quarantine`,
`auto_quarantine_unions_existing`, `required_dependent_of_quarantined_conflicts`,
`quarantine_decision_write_recovers`, `commit_rechecks_required_dependents`,
`disable_during_trial_kill_matches_completed`,
`release_clears_safe_mode_with_trial_returns_none`.

Property-тесты: `Hash`/`GenerationId` roundtrip; `tree_hash` не зависит от порядка обхода,
mtime и uid/gid; изменение одного байта меняет хеш; `target_set_hash` инвариантен к порядку
`[[plugin]]` **и к перестановкам внутри `interfaces`/`capabilities`/`dependencies`** (N4),
меняется от версии интерфейса и от quarantine; `boot.json` JSON-roundtrip; GC не уменьшает
keep-set ниже `last_good`; `rollback_plan` не содержит операций над `data/`; atomic writer
при short-write не заменяет target.

### 10.6 Артефакты чисел: схема, producer, gate

Ни одно число не живёт только в прозе. Каждый принятый порог имеет CSV, producer и гейт.

`reports/store/kill9_aarch64-apple-darwin.csv`:

```text
point,iteration,outcome,expected,activation,current,last_good,config_unchanged,commit_ok,next_boot,next_boot_new_generation,safe_mode_reason,trial_attempt
```

`next_boot`/`next_boot_new_generation` доказывают инвариант §10.4.7 (второй boot —
`Normal{G}` без нового поколения), `safe_mode_reason`/`trial_attempt` — совпадение
`SafeMode.attempts` и trial evidence (N5/A-v2). Обычный прогон даёт `30 × N` строк, по `N`
на точку. Re-run точек 10/11 с `BeforeCurrentSwap` даёт ещё `N` строк с
`point=BeforeCurrentSwap` и `expected=SafeMode(CrashLoop,2)`, поэтому в CSV `31 × N`
строк, различных ключей — ровно 30, а у `BeforeCurrentSwap` — `2N`. `outcome` совпадает с
`expected` из таблицы §10.3 и несёт конкретную активацию, а не коарсное «Old»
(N8/A-v2, H2/A-v3); для точек 25/27/29/30 это `Trial(to;1)`/`Trial(new;0)` по правилу
§10.3 (действие изменило quarantine/identity). `trial_attempt` читается из `boot.json`
(evidence), а не копируется из возвращённой активации. Producer: `mise run store-kill9`. Gate:
`kill9_csv_one_row_per_point_iteration` — `N` строк для каждой точки и `2N` для
`BeforeCurrentSwap`.

`reports/store/boot_verify_aarch64-apple-darwin.csv`:

```text
machine,os,toolchain,target,N,p50_us,p95_us,p99_us,tree_count,tree_bytes
```

Producer: `mise run store-boot-verify`; гейт — сравнение p99 с бюджетом `design/41 §5.3`.
Ленивая проверка (D-10) вводится только при наличии этой строки.

`reports/store/tests_aarch64-apple-darwin.csv`:

```text
suite,command,test_count,passed,failed,sha
```

Producer: `mise run store-tests`. Gate: `plan_m3_numbers_cite_existing_csv` (M2-style) —
каждое число в `plan/milestones/M3.md` обязано разрешаться в существующую строку CSV.
Golden `BootReport` JSON и `--report` текст фиксируют ключи для M4. Пакет M3 сливает
store `BootReport` с host `StartupReport` (`design/41 §5.4`).

### 10.7 Команды и landing gates

```toml
[tasks.store-tests]
run = "cargo nextest run --locked -p fastform-store"

[tasks.store-kill9]
run = "cargo test --locked -p fastform-conformance --test kill9 --release -- --ignored --nocapture"
# Матрица помечена #[ignore], чтобы L2/nextest не запускал тысячи процессов;
# --ignored запускает её здесь. Task завершается ошибкой, если в выводе нет
# строки `test kill9_every_point_recovers_to_old_new_or_safe ... ok`: двух
# не-ignored тестов достаточно для `N passed`, но матрица при этом пропущена.
# KILL9_ITERATIONS=100 по умолчанию; KILL9_POINTS=... — подмножество.

[tasks.store-boot-verify]
run = "cargo test --locked -p fastform-conformance --test boot_verify --release -- --ignored --nocapture"
```

Landing gates (C-MF-22, C-MF-24):

- все тесты store внесены в `.config/test-manifest.toml` одним коммитом с кодом;
- `fastform-store` добавлен в `NEW_CRATES`/red-check, `cargo nextest` зелёный на M3-ветке;
- `crash-harness` не default; `xtask` проверяет, что release/CI не включает feature;
- `cargo tree -p fastform-store -e normal` не содержит `fastform-compose` и
  `fastform-plugin-*`;
- `xtask verify --only imports` остаётся зелёным без нового ребра;
- `cargo public-api` snapshot не содержит недостижимого `pub`.

## 11. Файлы, границы, изменения вне крейта

```text
crates/fastform-store/
  Cargo.toml                     # только fastform-api + внешние
  src/lib.rs                     # Store, re-exports, #![forbid(unsafe_code)]
  src/error.rs                   # StoreError, StoreWarning, SignatureFault, mapping
  src/hash.rs                    # Hash, домены, artifact/tree/target/quarantine
  src/id.rs                      # GenerationId, ProfileName
  src/manifest.rs                # GenerationManifest, GenerationPlugin, Reason, TOML
  src/boot.rs                    # BootMarker, Trial, BootReport, Activation, SafeMode
  src/pointer.rs                 # current/last-good, atomic replace, reconcile
  src/atomic.rs                  # write_atomic, write_atomic_with, fsync, failpoints
  src/tree.rs                    # обход, канон, TreeEntry, извлечение tar, запреты
  src/archive.rs                 # raw tar header checks, bounds, counting writer
  src/safepath.rs                # SafeRelPath
  src/install.rs                 # install_artifact, publish tree/artifact, identities
  src/signature.rs               # TrustStore, minisign verify, SignaturePolicy
  src/quarantine.rs              # quarantine.json, release, key (id, version)
  src/safe_mode.rs               # durable record, disable_third_party, diagnostics
  src/journal.rs                 # pending-change.json, rollback/journal phases
  src/gc.rs                      # keep, reachability, fail-closed, trash
  src/data.rs                    # data dirs; M3 не удаляет
  src/clock.rs                   # Clock, SystemClock, FixedClock
  src/limits.rs                  # все лимиты §2.3
  src/failpoint.rs               # FailPoint, hit (cfg crash-harness)
  src/fixtures.rs                # seed (cfg test/crash-harness)
  src/bin/fastform-store-crash.rs
  tests/boot.rs, corrupt.rs, gc.rs, identity.rs, signature.rs, path.rs, report.rs,
        properties.rs, fresh_root.rs, locking.rs, host_adapter.rs
contracts/fixtures/store/
  capability_projection.tsv         # общий вход compose и store (§9.6, N5)
  safe_rel_path.tsv                 # общий accept/reject (§9.3, N5)
  host_adapter.tsv                  # грамматика id@v / ns:name@v (§8.1a, N6)
crates/fastform-conformance/tests/kill9.rs
crates/fastform-conformance/tests/host_adapter.rs   # lock-fixture → TargetSet e2e
crates/fastform-conformance/tests/boot_verify.rs
```

Границы (`design/42 §2.3`, `design/44 §7`):

- store не зависит от `core`, `render`, `ffi`, `wasm`, `plugins`, `compose`;
- `cfg(target_*)` разрешён (пути, Windows reserved names, dir fsync);
- `unsafe` запрещён;
- строки в error-позициях запрещены, только `store_code()`/`i18n_key()`;
- `println!/eprintln!/std::process::Command` в `src/` запрещены `forbidden_api`;
  отчёт печатает бинарь через `std::io::Write`, процессы запускает только тест-драйвер.

Изменения вне крейта: `Cargo.toml` workspace (member подхватывается `crates/*`);
`crates/fastform-conformance/Cargo.toml` — dev-dependencies на store и compose;
`crates/fastform-compose/tests/store_contract.rs` — общие фикстуры capability projection и
`SafeRelPath` (плюс `host_pipeline.rs` для `frozen_*`/`non_full_preset_rejected`);
`contracts/fixtures/store/*.tsv`; `mise.toml` — задачи `store-tests`, `store-kill9`,
`store-boot-verify`;
`.config/test-manifest.toml` — записи store; `reports/store/*.csv`;
`plan/milestones/M3.md`. `xtask/src/checks/imports.rs` **не меняется**: ребро
`store → api` уже разрешено. `.config/supply-chain.toml` не меняется: новые зависимости не
добавляют build script.

## 12. Риски, противоречия, что нужно от человека

### 12.1 Риски

| Риск | Симптом | Мера |
|---|---|---|
| Граница inputs-only не принята хостом | host adapter не собирает `GenerationSpec` | конверсионный тест `host_adapter`; store не линкует compose |
| Полная проверка деревьев не влезает в бюджет старта | первый кадр позже 400 мс | `boot_verify_*.csv`; ленивая проверка — отдельное решение D-10 |
| directory-fsync не поддерживается | «атомарная» замена теряет состояние после питания | warning `store.dir_fsync`; SIGKILL-гарантия, power-loss — отдельный гейт |
| Регистронезависимая ФС | два пути дерева перезаписывают друг друга | case/NFC-NFD-запрет при извлечении |
| Симлинк/hardlink в дереве или данных | выход за root, удаление чужого | `symlink_metadata`, запрет, containment |
| Часы назад (NTP) | GC не ждёт грацию или ждёт вечно | `*_unix` + `saturating_sub` |
| Два процесса store | порча указателей | flock в `open`, `AlreadyOpen` |
| Подмена ключа в манифесте | подпись «валидна», но чужим ключом | ключ обязан быть в trust store; TOFU |
| `quarantine.json` потерян | ложное включение плагинов | fail-closed: quarantined все non-bundled + safe mode |
| `boot.json` потерян | ложный safe mode/пустой старт | fail-safe, свежий маркер durable, реконструкция last_good |
| Rollback перезаписал конфиг | потеря пользовательских правок | подтверждение и текст; журнал; `data/` не трогается |
| Signature exclusion реализован неверно | `tree_hash` не воспроизводится | фиксированное правило §3.3 + golden-тест |
| Lock-only изменение маскируется | current с устаревшим снимком | identity включает `lock_hash`; `reason=lock` |
| GC удалил promoted generation | last_good потерян | fresh keep + явный фильтр; тест |
| `--purge` удалил live-данные | необратимая потеря | в M3 `--purge` = `Unsupported`, GC не ходит в `data/` |

### 12.2 Противоречия с существующими документами

**P1. `store → compose`.** Закрыт решением суда B: ребро `store → api` только, входной
словарь store-owned, resolve/presets/frozen/write_lock — у хоста. `design/42 §2.3` не
меняется; `xtask` не меняется. Вопрос человеку больше не нужен.

**P2. Порядок trial и поколения.** `design/41 §4.4` нумерует trial (4) раньше поколения (5).
Здесь поколение пишется первым, trial — вторым, swap — третьим; recovery чинит указатель.
Состояния матрицы сохранены, причина — trial не должен ссылаться на недописанное поколение.
Требуется ADR или правка `design/41 §4.4`.

**P3. Указатели — файлы, не симлинки.** `design/41 §4.1` говорит «симлинк». M3 использует
атомарную замену файла `current` с содержимым `000003\n`. Матрица крашей сохраняется.
Требуется фиксация в `design/41`.

**P4. Откат восстанавливает конфиг.** `design/41 §4.6` говорит только «код откатывается,
данные — нет». Без восстановления `config.toml`/`lock.toml` следующий boot отменит откат;
здесь восстановление идёт через журнал. Текст подтверждения расширен (§6.1). Требуется
решение человека по тексту и по перезаписи пользовательских правок.

**P5. Health check не в store.** `plan/57` упоминает `Document::to_decoded` в store; это
потребовало бы `store → core`, что запрещено. В M3 документ, активацию и кадр делает хост;
store принимает `commit`/`abort`. `plan/58` пишется с этой поправкой.

**P6. Store-коды ошибок.** C8 требует стабильных кодов; `ErrorCode` заморожен. M3 вводит
`store.*` внутри крейта и явное отображение в 0–14; строки не пересекают C ABI. Требуется
подтверждение, что это не нарушает C8.

**P7. Дополнительные поля `generation.toml`.** К `design/41 §4.3` добавлены `gen_version`,
`config_bytes_hash`, `lock_bytes_hash`, `quarantine_hash`, `target_set_hash`,
`signature_key_id`, `signature_hash`, `source`, `required`, `api_level`, `dependencies`.
Поля аддитивны, но строгая схема (`deny_unknown_fields`) означает, что старый хост их
отвергнет; M3 — первый store, цена нулевая.

**P8. Раскладка store.** `design/41 §4.1` держит `generation.toml` в корне профиля и
распакованный payload в `artifacts/`; здесь `generation.toml` только в `generations/N/`,
`artifacts/` хранит сжатый файл и `meta.json`, дерево — только в `trees/`. Причина: один
экземпляр дерева и единственный источник текущего поколения — указатель. Требуется фиксация
в `design/41 §4.1`.

**P9. Подпись и `tree_hash`.** `design/41 §4.2` не говорит, что `[signature].file`
исключается из `tree_hash`. Без этого подпись самоссылочна. Требуется записать правило §3.3
(исключение ровно одного пути + домен/длина сообщения) в `design/41 §4.2`. Форма `design/45`
не меняется.

**P10. Identity и lock/quarantine.** `design/41 §4.4` шаг 8 сравнивает только target set;
здесь identity переиспользования включает `config_hash`, `lock_hash`, `target_set_hash`,
`quarantine_hash`. Байтовые `config_bytes_hash`/`lock_bytes_hash` остаются в манифесте как
integrity снимков, но в identity не входят: косметическая правка config не должна создавать
поколение и trial. Это делает `reason=lock` достижимым и не оставляет current со старым
снимком. Требуется фиксация в `design/41`.

**P11. Данные и `--purge`.** `design/41 §3.1/§4.8` обещают 30-дневную грацию и `--purge`.
В M3 эти операции отсутствуют (`Unsupported`), данные не удаляются. Требуется подтверждение
safe cut и триггера возврата (M6).

**P12. Lock и полная проекция прав.** `design/41 §3.2` показывает в lock только
`capabilities`; M3 добавляет в ту же проекцию `[permissions]` (с префиксом `permissions.`) и
`optional_dependencies` как отдельный список. Требуется фиксация в `design/41 §3.2`, иначе
lock, собранный старым писателем, не покроет внешние права и optional-зависимости.

### 12.3 Что нужно от человека

1. **P4**: утвердить, что откат восстанавливает `config.toml`/`lock.toml`, и расширенный
   текст подтверждения.
2. **P6**: подтвердить, что `StoreError` живёт со своими `store.*` кодами и явным
   отображением в `ErrorCode` до выхода в C ABI (M4).
3. **Ключи**: подтвердить путь `~/.config/fastform/dev/` для приватного dev-ключа и
   `state/trust/keys/` для публичных; кто и когда устанавливает публичный ключ (TOFU).
4. **Bundle inventory**: подтвердить, что `BundleInventory` (`id → version/api_level/
   tree_hash/artifact_hash`) — host-provided trust anchor для safe mode, T0 представлен
   descriptor tree без кода, и safe mode активирует только `source == Builtin` из инвентаря.
5. **Safe cuts**: подтвердить отложенные `write_lock`, rate limiting, multi-profile GC,
   post-commit streak, `wit_hash`, сеть/индекс, `--purge`/GC данных, API pins — с триггерами
   из Приложения C.
6. **Профили**: M3 поддерживает ровно один профиль `default`; мультипрофильность — M4+.
7. **P9**: подтвердить правило исключения файла подписи из `tree_hash` (уточнение
   `design/41 §4.2`).
8. **P12**: подтвердить расширение lock-проекции на `[permissions]` и
   `optional_dependencies` (`design/41 §3.2`).

## 13. Приёмка M3

| Пункт `design/43` | Проверка | Критерий |
|---|---|---|
| `kill -9` в каждой стадии активации | `mise run store-kill9` | 30 точек; 100/100 каждая; CSV §10.6 — 31N строк (BeforeCurrentSwap 2N); declared outcomes |
| Испорченный манифест не активируется | `cargo nextest run -p fastform-store --test corrupt` | испорченное поколение не активируется; активируется last_good; отчёт называет файл и поколение |
| GC не трогает last-good | `cargo nextest run -p fastform-store --test gc` | артефакт и дерево last-good на месте; promoted generation переживает stale tombstone |
| Отчёт по сбоям | golden `BootReport` + `fastform-store-crash --report` | есть «что сломалось», «что восстановилось», «что увидел пользователь», «доступные действия»; все поля выводимы из состояния |
| Поколения и lock | `cargo nextest run -p fastform-compose --test host_pipeline` (`frozen_*`, `non_full_preset_rejected`), `cargo nextest run -p fastform-store --test identity --test host_adapter` | `--frozen` падает до boot; boot не пишет lock; lock-only изменение создаёт поколение `reason=lock`; комментарий в config не создаёт поколение |
| Dev-подпись | `cargo nextest run -p fastform-store --test signature` | неверная подпись/чужой ключ отвергнуты до установки дерева; `tree_hash` не зависит от байтов подписи |
| Безопасность путей и архива | `--test path`, `--test corrupt` | traversal, symlink/hardlink, PAX, bomb, case/NFC-NFD отвергнуты |
| Provenance | `--test identity` | local-артефакт с `tier=core` отвергнут; safe mode bundle-only; `static-rust` не-bundled отвергнут |
| Диагностика | `--test report` (`diagnostics_*`) | allowlist, sentinel-секрет отредактирован, `$APP_DATA` отвергнут, файл 0600, `create_new` |
| Данные | `purge_is_unsupported` | M3 не удаляет `data/`; `--purge` → `Unsupported` |
| Числа | `plan_m3_numbers_cite_existing_csv` | каждое число в `plan/milestones/M3.md` имеет CSV-строку |

Машинный вывод и числа — в пакет M3 (`reports/store/*.csv`). `store-kill9` доказывает
**process-crash (SIGKILL) consistency, а не power-loss**; отдельного `store-power-loss`
гейта в M3 нет (§4.5). Человек проверяет: запускается ли `mise run store-kill9`, совпадают
ли числа с порогом, не ослаблены ли гейты, приняты ли решения §12.3.

Принятое ограничение `--report` (V2 r3, 0 Critical / 0 Important / 1 Minor): при активном
durable Trial и corrupt `quarantine.json` отчёт отражает durable snapshot (`Trial` с
fail-closed списком карантина и warning `store.quarantine_corrupt`), тогда как настоящий
boot в этом состоянии вернёт `SafeMode(CorruptQuarantine)`. Отчёт read-only, `commit`
перепроверяет quarantine до записи — активационного риска нет; расхождение
диагностическое и принято, гейты не ослаблены.

## Приложение A. Карта must-fix трёх судов (v1)

52 пункта: A-MF1…A-MF12, B-#1…B-#15, C-MF-01…C-MF-25. Все подтверждённые Critical
закрыты; принятые в v1 решения (truth/cache split, file pointers, two-phase activation,
reachability GC, явный crash-матрикс) сохранены, если не противоречат перечисленному.

### A.1 Суд A — crash consistency (12)

| ID | Где закрыто | Что именно |
|---|---|---|
| A-MF1 | §4.2 (6f), §4.3, §4.7, §10.4 | trial recovery чинит `current`; commit проверяет как assertion; fallback durable переписывает указатель |
| A-MF2 | §5.1, §4.2 (1,5), §5.4, §9.8 | durable/sticky safe mode; missing boot.json fail-closed; abort для Normal; config fix снимает trial |
| A-MF3 | §1.3, §4.4, §5.2, §10.3 | Retry-token, attempt с диска, повторный abort — no-op, `AfterAbortCounterWrite` |
| A-MF4 | §6.2–6.3, §5.3 | журнал rollback/release/disable; обе истины из одного поколения |
| A-MF5 | §3.4, §4.2 (7.1), §9.8 | quarantine в identity и в resolve; corrupt — fail-closed |
| A-MF6 | §4.5, §10.6, §13 | SIGKILL-consistency, не power-loss; F_FULLFSYNC — отдельный гейт |
| A-MF7 | §4.1, §4.2 (7.2), §4.7 | pre-trial failure → fallback/SafeMode, abort без trial запрещён |
| A-MF8 | §2.5, §4.2 (0), §10.4 | nonce-имена, очистка `.tmp-*`/staging/trash при open |
| A-MF9 | §4.6, §4.2 (7.5) | broken-поколение никогда не переиспользуется |
| A-MF10 | §7.1–7.3, §2.4 | fresh keep, fail-closed, lock lifetime, promoted generation |
| A-MF11 | §3.5, §7.3, §2.5 | атомарная публикация/удаление через staging/trash |
| A-MF12 | §10.2–10.6 | 30 точек, declared outcomes, per-point инварианты, CSV |

### A.2 Суд B — API/integration (15)

| ID | Где закрыто | Что именно |
|---|---|---|
| B-#1 | §1.1, §1.2, §8 | inputs-only, `store → api`, resolve/presets/frozen/write_lock у хоста |
| B-#2 | §2.4, §1.3 | flock в `open` на всю жизнь; `open_for_report`; `GcBusy` удалён |
| B-#3 | §9.1 | `bundled` из источника; safe mode bundle-only; core-claim отвергается |
| B-#4 | §4.6 | `load_generation` — структурная проверка, без сравнения с живым профилем |
| B-#5 | §4.4 | attempt с диска, Retry-token, double-abort no-op |
| B-#6 | §7.1, §7.5, §5.2, §2.3 | все решения/грации в `*_unix`; RFC3339 только рендер; один Clock |
| B-#7 | §9.8, §3.4 | quarantine применяется до target hash и входит в identity |
| B-#8 | §8.2 | не-`full` preset отвергается хостом; store не видит preset |
| B-#9 | §4.2 (6f) | recovery-Trial завершает swap; commit не ослаблен |
| B-#10 | §6.2–6.3 | rollback — journaled prepare/commit; снимки из одного поколения |
| B-#11 | §4.2 (7.5), §2.5 | `(G, created)`; запись только при created; `.tmp-*` очищается |
| B-#12 | §1.4, §1.5 | `ErrorCode` mapping, `Parse`, строгие id, serde int/6-digits, `pub(crate)` |
| B-#13 | §4.9, §1.3 | fresh-root таблица; `tree_path`/`data_dir`; seed под cfg |
| B-#14 | §9.3, §9.4 | id/version/profile validation, archive root, bomb caps, declarative reject |
| B-#15 | §10.6, §13 | `plan/milestones/M3.md`, `reports/store/kill9.csv`, golden BootReport |

### A.3 Суд C — security/simplicity (25)

| ID | Где закрыто | Что именно |
|---|---|---|
| C-MF-01 | §3.3, §9.2, §9.6 | исключение ровно `[signature].file`; домен+длина; подпись переживает GC |
| C-MF-02 | §9.3, §3.5 | `SafeRelPath` для всех путей манифеста и raw tar headers |
| C-MF-03 | §9.1, §5.3 | tier из источника; TOFU; safe mode bundle-only; channel reject |
| C-MF-04 | §9.6, §3.4, §3.5 | lock↔signed manifest cross-check; uniqueness; key_id/hash |
| C-MF-05 | §2.3, §9.4, §9.5 | archive/decompression/state limits и counting writer |
| C-MF-06 | §9.3, §1.5, §1.3 | `ProfileName`/`PluginId`/`PrefixVersion` на всех публичных границах |
| C-MF-07 | §5.2, §4.4, §4.3 | saturating counter, attempt=255 → safe, max_attempts, clean_shutdown удалён |
| C-MF-08 | §4.1, §4.2 (7), §4.9 | parseable-broken → `Ok(SafeMode)`; pre-trial abort удалён; required/optional |
| C-MF-09 | §4.2 (6f), §4.3 | repair current на recovery-Trial; commit достигает clean state |
| C-MF-10 | §3.4, §8.4 | identity включает lock; lock-only → `reason=lock`; six-digit scan |
| C-MF-11 | §5.4 | attempts/plugin_version/failed_generation/last_failure/available_actions |
| C-MF-12 | §7.4, §6.4 | M3 не удаляет data; purge Unsupported; правила для будущего |
| C-MF-13 | §9.8, §7.2, §5.1, §9.5 | corrupt truth-файлы fail-closed; quarantine precedence |
| C-MF-14 | §6.1, §5.4 | confirmation text, byte-for-byte restore, RollbackReport, unparsable downgrade |
| C-MF-15 | §5.1, §5.3 | last_good reconstruction; action availability; disable без config |
| C-MF-16 | §5.3, §9.7 | diagnostics allowlist/redaction/0600/refuse APP_DATA |
| C-MF-17 | §2.4 | lock lifetime в `open`; report mode; second open |
| C-MF-18 | §2.5, §4.5 | litter cleanup; short-write unit test |
| C-MF-19 | §10.2, §10.3 | точки = (op, durable step), без недостижимых host-точек, watchdog |
| C-MF-20 | §4.5, §10.6 | process-crash guarantee; порядок fsync; нет fsync-точек без Disk-trait |
| C-MF-21 | §10.6, §13 | полные test-бинари; CSV schemas; plan numbers cite CSV |
| C-MF-22 | §10.7 | test-manifest, NEW_CRATES, red-check, kill9 как tooling |
| C-MF-23 | §9.7 | честная trust boundary, 0700/0600, symlink_metadata |
| C-MF-24 | §1.1, §11, §10.7 | store метаданные без compose/plugins; crash-harness не default |
| C-MF-25 | §0.1, Приложение C | таблица отложенного с триггером/артефактом/гейтом |

## Приложение B. Отклонённые и переклассифицированные пункты

| ID | Вердикт | Причина и где учтено |
|---|---|---|
| A-R1 | Critical отклонён, принят как hardening | §7 уже пересчитывает keep; явный fresh-фильтр и тест — A-MF10/§7.2 |
| A-R2 | Требование F_FULLFSYNC отклонено для M3 | M3 принимает `kill -9`; power-loss — отдельный гейт §4.5 |
| A-R3 | Не отдельный Critical | Missing points спрятаны за A-C1…A-C4; покрыто A-MF12/§10.3 |
| A-R4 | Не crash-critical | Broken tombstone остаётся диагностикой; каталог может уйти в GC §4.6/§7.1 |
| A-R5 | Поглощён | Unbounded fallback — следствие отсутствия repair/latch; исправлено §4.2 |
| A-R6 | Отложено/удалено | `clean_shutdown` — диагностика; в M3 поля нет §4.3 |
| A-R7 | Вне scope A | `--frozen` исправлен на стороне хоста §8.3 |
| A-R8 | Вне scope A | `canonicalize` заменён на `symlink_metadata` + containment §9.3 |
| A-R9 | Разнесено | Signature sidecar/§3.3, test-manifest/§10.7, GcReport/§5.4/§7.5, evidence/§10.6 |
| B ruling | Принят | `store → api` only, без split compose и без registry leak §1.1 |
| C-R1 | Critical отклонён, substance принят | Trust boundary — детектор, не замок; §9.7, VerifiedTree — D-02 |
| C-R2 | Отложено | Post-commit streak требует runtime M6; overflow-часть — C-MF-07 |
| C-R3 | Не blocker | `wit_hash` не потребляется в M3; D-04 |
| C-R4 | Принято как scope cuts | write_lock/rate-limit/multi-profile → Приложение C |
| C-R5 | Частично отклонено | `artifact_hash` не сравнивается с `plugin.toml`; §9.6 |
| C-R6 | Отклонено как scope creep | Channel/index/T1/T2/network — M6; §0.1/§9.1 |
| C-R7 | Частично отклонено | точные колонки CSV — предложение; принцип принят §10.6 |
| C-R8 | Подтверждено как wording | «purge → не keep» заменено на «M3 не удаляет data» §7.4 |
| C-R9 | Принято с условиями | design/45 не меняется; mapping в §1.4 |
| C-R10 | Принято как документация, отложено | TOFU честно; rotation/revocation — D-03 |

## Приложение C. Отложено: триггер, артефакт, гейт

| Пункт | Почему не M3 | Триггер | Артефакт/гейт |
|---|---|---|---|
| `write_lock` / `fastform lock` (B-D1, C-D-05) | нет сети/индекса и полного builtin-инвентаря | M4 CLI или первая установка без bundled lock | детерминированный вывод + no-partial-lock tests |
| Rate limiting (B-D2, C-D-07) | нет UI-переключателей и авто-переписывания конфига | M4 первая автоматическая активация | `store.rate_limited` + acceptance-строка |
| Multi-profile GC (B-D3, C-D-06) | M3 открывает один `default` | M4 второй профиль | union keep с origin; L2 |
| Post-commit crash streak (C-D-01) | нет рантайма; меняет frozen trial model | M6 первая runtime-неудача | ready marker + capped streak; L2/L3 |
| VerifiedTree / open handle (C-D-02) | в M3 плагин не загружается по пути | M6 загрузка байтов по пути | open-handle/re-verify; L3 |
| Index signing, rotation, TUF, network (C-D-03, C-R10) | вне сети/индекса | M6 первый канал | ADR + signed index + rotation tests |
| `wit_hash`/WIT (C-D-04, C-R3) | контракт не потребляется | M6 первый WIT/WASM consumer | wit_hash check + capability tests |
| Declarative packages (B-D5, C-D-04) | нет потребителя | M6 первый declarative пакет | M3 отвергает при install |
| Data GC, tombstones, `--purge` (B-D6, C-MF-12) | ошибка необратима; нет модели владения | M6 первая миграция данных | правила §7.4 + purge tests |
| API pins (B-D7) | нет UI закрепления | M4 «pin generation» | pins API + fail-closed чтение |
| health.log rotation / diagnostics log (B-D8) | отчёт уже выводим из boot/broken | M4 diagnostics work | bounded log + redaction tests |
| Artifact-recovery «любой локальный артефакт» (B-D9) | недетерминированная identity | явная переустановка | require manifest artifact |
| View state / documents (B-D4) | store не знает документов | M4/M6 collaboration | зарезервировать пути, GC не ходит |
| `clean_shutdown` (A-D1) | диагностика, не safety | M4 shutdown UX | поле + тест «нет ложного clean» |
| Configurable `max_attempts` (A-D2) | константа 2 достаточна | M4 настройка | persisted limit + clamp |
| Broken-generation diagnostics (A-D3) | не влияет на recovery | M4 диагностика | tombstone keep/delete policy |
| `last_good` demotion (A-D4) | реализовано в M3 | — | §4.6, тест |
| Config fix vs trial (A-D5) | реализовано в M3 | — | §4.2 6b, тест |
| Short-write seam (A-D7) | unit-тест достаточен | — | §4.5, `write_atomic_with` |
| GcBusy (A-D8) | заменён `AlreadyOpen` | — | §2.4 |
| `--frozen` (A-D9) | хост-режим | — | §8.3 |
| `canonicalize` (A-D10) | заменён | — | §9.3 |
| Temp-name collisions (A-D11) | nonce | — | §2.5 |
| Trial tree restore (A-D12) | repair через §3.5 | — | §4.2 7.2 |
| Evidence CSVs (A-D13, C-MF-21) | реализовано в M3 | — | §10.6 |
| StoreError→ErrorCode (C-D-08) | mapping уже документирован | M4 C ABI | §1.4, uniqueness test |
| Windows/iOS dir-fsync (C-D-09) | M3 macOS | первая iOS/Windows сборка | матрица гарантий; L3 |
| Lazy tree verification (C-D-10) | нужен замер | p99 > бюджет по `boot_verify.csv` | lazy для non-bundled; L4 |
| Snapshot / `--restore-data` (C-D-11) | нет миграций | M6 | `Unsupported` в M3 |
| iCloud / Windows reserved names (C-D-12) | вне M3 | платформенный milestone | ADR + path tests |
| Power-loss / F_FULLFSYNC (A-R2) | SIGKILL-гейт не доказывает порядок | человек требует power-loss | отдельный `store-power-loss` gate |

## Приложение D. Delta-карта v2 → v2.1

Ответы на замечания второго прохода. Каждый пункт либо закрыт в тексте, либо явно
переклассифицирован.

### D.1 Суд A (crash), v2

| ID | Статус | Где |
|---|---|---|
| A-N1 / MF11 | closed | §4.6: cache miss отделён от structural; re-extract по §3.5; §4.2 6a/7.2; тесты `partial_tree_with_valid_artifact_reextracts_and_activates`, `missing_store_reinstall_artifact_reactivates_same_generation` |
| A-N2 | closed | §4.7: строка `store/` удалён |
| A-N3 | closed | §4.2 6d: trial остаётся с `attempt=failed` |
| A-N4 | closed | §4.3 шаг 4: latch снимается только при другой identity |
| A-N5 | closed | §10.6: `next_boot`, `next_boot_new_generation`, `safe_mode_reason`, `trial_attempt` |
| A-N6 | closed | §10.3 точки 22–23 |
| A-N7 | closed | §10.3: прогон 10/11 на `trial(G), current=old` с `BeforeCurrentSwap` |
| A-N8 | closed | §10.3/§10.6: `expected` несёт конкретную активацию |
| A-N9 | closed | §4.4: повторный `abort(Normal)` — no-op |
| A-N10 | closed | §4.3 шаг 1: `commit(Normal)` контракт |
| A-N11 | closed | §4.2 шаг 1: corrupt `boot.json` пишет `failed_identity` |
| A-H1 | closed | §10.4.8: sticky-latch исключает только durable `pending-change.json`; §6.3: recovery снимает record |
| A-H2 | closed | §10.6: `31N` (30×N обычных + N re-run) |
| A-H3 | closed | §10.3: re-run объявляет `SafeMode(CrashLoop,2)` и механику двух дочерних процессов |
| A-H4 | closed | §4.3: `clear_latch` вычисляется до любой записи |
| A-H5 | closed | §10.3 точка 24 + seed с тремя non-bundled плагинами |

### D.2 Суд B (API), v2

| ID | Статус | Где |
|---|---|---|
| B-N1 | closed | §1.2 `BundleEntry` + descriptor tree T0; §3.5 шаги 5/4; тест `bundle_descriptor_tree_installs_and_activates` |
| B-N2 | closed | `GenerationPlugin.source`; `bundled()` производный; §9.1 boot-проверки честные |
| B-N3 | closed | §3.4: byte-хеши вне identity; `identity_comment_only_edit_reuses_current`, `tampered_snapshot_bytes_are_rejected` |
| B-N4 | closed | §1.2/§3.4: set-like сортировка; property-тест перестановок |
| B-N5 | closed | §9.3/§9.6/§11: общие фикстуры `contracts/fixtures/store/*.tsv` |
| B-N6 | closed | §8.1a: грамматика `id@x.y.z` → `PrefixVersion`, `ns:name@v` → frozen `InterfaceRef{u16}`; `host_adapter.tsv` |
| B-R1 | closed | §1.2/§8.1a: store не заводит свой `InterfaceRef`, использует `fastform_api::InterfaceRef` (`version: u16`) |
| B-R2 | closed | заголовок/статус: v2.1, актуальный SHA фиксируется в отчёте пакета |
| B-R3 | closed | §8.1a явно разделяет типы `id` и `interface` |
| B-R4 | closed | документ самоидентифицируется как v2.1 |
| B-N7 | closed | `KeepReason::Quarantined` удалён; тесты добавлены; §13 называет команды |

### D.3 Суд C (security/simplicity), v2

| ID | Статус | Где |
|---|---|---|
| C-N1 (Critical) | closed | §9.8: quarantine применяется к rollback/trial recovery; `QuarantineConflict`; payload журнала |
| C-N2 (Critical) | closed | §9.8: release из corrupt строит fail-closed базу; §6.2 payload |
| C-N3 | closed | §9.6: полная проекция capabilities/permissions; optional deps; негативные тесты |
| C-N4 | closed | §9.6: `plugin.schema == 1`; `manifest_schema_2_rejected` |
| C-N5 | closed | §1.2 `GenerationSpec::validate`; `api_level`/точные версии |
| C-N6 | closed | §3.2: `entry.kind` политика; `static_rust_non_bundled_rejected` |
| C-N7 | closed | §4.4: `abort(Normal)` идемпотентен |
| C-N8 | closed | §9.7/§10.5/§13: diagnostics-тесты, `create_new` |
| C-N9 | closed | §9.3/§9.6: общий corpus |
| C-N10 | closed | §6.2 payload release/disable/rollback; точка 24 |
| C-N11 | closed | §5.1: две семантики Explicit |
| C-N12 | closed | §9.2: `public_key_bytes` определён |
| C-N13 | closed | §1.2: `BundleInventory` пинит версии/хеши |
| C-N-A | closed | §5.3 `quarantine()` — journaled kind `quarantine`; §4.3 шаг 0 перепроверяет quarantine перед commit; тесты `quarantine_is_journaled`, `commit_rechecks_quarantine` |
| C-N-B | closed | §5.3: `disable_third_party` структурно валидирует каждый каталог, нечитаемые помечает broken; тест `disable_third_party_marks_unreadable_generation_broken` |
| C-N-C | closed | §10.6: `31N` (проверено grep) |
| C-N-D | closed | R1/B-R1: `InterfaceRef` — frozen api-тип с `u16` |

## Приложение E. Adversarial-карта v2.1 → v2.2

Независимая атака на карантин/откат/release нашла пять Critical и пять Important
сверх судов A–C. Все закрыты в тексте; ниже — адрес.

| ID | Статус | Где |
|---|---|---|
| F1 rollback не писал `quarantine_after` | closed | §6.3 шаг 5 + фаза `quarantine_restored`; point 25; recovery-ветка rollback |
| F2b release из corrupt с неполным инвентарём | closed | §5.3/§9.8: полный инвентарь или отказ без записи; `release_from_corrupt_refuses_on_partial_inventory` |
| F3 fallback `last_good` без карантина | closed | §4.2 6a/7.2: `QuarantineConflict` вместо Normal; два теста fallback |
| F4 Builtin-запись терялась | closed | §4.4: auto-quarantine только `source != Builtin`; `abort_builtin_failure_not_auto_quarantined` |
| F5 `quarantine()` без journal kind | closed | §6.2 kind `quarantine`; point 27 |
| F6 plan не привязан к H(Q) | closed | `RollbackPlan.quarantine_hash`; §6.1 `Conflict` на stale |
| F7 подтверждение без перечисления | closed | §6.1 текст перечисляет `re_enabled` |
| F8 хост резолвит до journal replay | closed | §6.3/§8.1: `open` потребляет журнал до возврата |
| F9 failed_identity до auto-quarantine | closed | §4.4 5b: identity после применения карантина |
| F10 optional vs required | closed | §4.2 6a2: конфликт только required; optional -> skipped |
| F11/R-счётчики 22 vs 24 | closed | §10.6 `31N` |
| F13 duplicate quarantine/хеш corrupt | closed | §9.8: дубликат = corrupt; hash синтетического набора |
| F14 done при `last_good == to` | closed | §6.3: нужны байт-равные снимки |
| N1 abort auto-quarantine снимал trial | closed | §4.4 5a: внутренний путь без снятия trial; point 28 |

Матрица расширена до 30 точек: 25 rollback-quarantine, 26 release-decision,
27 quarantine-journal, 28 abort-auto-quarantine, 29 disable-decision.

### E.1 Re-check v2.2 (r4)

| ID | Статус | Где |
|---|---|---|
| R1 ActionOutcome без проверки карантина | closed | §5.3: любой возврат проходит `eff(g,Q_after)`; required-конфликт -> SafeMode; `release` во время Trial -> None; `action_return_is_quarantine_checked` |
| R2 rollback без полного инвентаря | closed | `rollback_plan(target, spec)`; `IncompleteInventory` (Conflict); §6.1; `rollback_plan_incomplete_inventory_refuses` |
| R3 disable теряет Builtin-карантин | closed | §5.3/§6.2: `quarantine_after` — union с текущим; `disable_preserves_builtin_quarantine` |
| R4 auto-quarantine не union | closed | §4.4 5a: union; `auto_quarantine_unions_existing` |
| R5 required dependent quarantined | closed | §4.2 6a2: required-зависимый -> QuarantineConflict; `required_dependent_of_quarantined_conflicts` |
| R6 «24, а не 26» | closed | §10.6: 31N |
| R7 нет point decision-write | closed | point 30 `AfterQuarantineDecisionWrite`; `quarantine_decision_write_recovers` |
| R8 нет теста action-return | closed | §10.5: `action_return_is_quarantine_checked` |
