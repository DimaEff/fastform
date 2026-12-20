# M5: Release candidate — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development
> (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use
> checkbox (`- [ ]`) syntax for tracking.

**Goal:** Реализовать объём M5 из `design/50-m5-release.md` v4: **M5a** (ядро и общие
хелперы, пиксельный ластик `Split`/`Mask`, restyle штрихов, живой импорт и resource-add,
пользовательская export frame, Pencil prediction/squeeze/double-tap/barrel-roll, UI/state/
contracts, ABI v3, golden-кандидаты) и **M5b** (crash log C10, host/device измерения,
`release-check`, документы/упаковка 0.5.0, человеческий гейт M5b-H), с машинной приёмкой и
пакетом `plan/milestones/M5.md`. M5 не отменяет человеческие гейты M4 и не подписывает M3/M4.

**Architecture:** Один источник истины — Rust/контракт. `fastform-core` владеет документом,
историей, bounds в world-пространстве, пиксельным ластиком, restyle-bounds и вставкой
объектов; `fastform-render` — производная геометрия; `fastform-ffi` — единственный `unsafe`
адаптер и единственный C ABI (`ff_api_version = 3`, аддитивные символы). Swift не строит
`ChangeSet`, canonical CBOR, `OrderKey`, матрицы и геометрию кисти; все мутации идут через
`ff_edit_*`/`ff_tool_begin_v2`/`ff_resource_add_*`/`ff_stroke_*`. Features/Inspector и новые
M5-презентеры не вызывают FFI/UIKit напрямую: чтение стиля и typed `extra` — через нейтральные
протоколы `StrokeStyleReading`/`BrushParamsDrafting`, реализация — в `Shared/FFI`
(`StrokeStyleAdapter`), resolver значений — в `Shared/State`, UIKit — только в
`PencilInteractionAdapter`. Предсказание Pencil — только представление через scratch `FfStroke`
вне `FfDoc`, никогда не `finish`/`apply`. Crash log пишет только Swift (`CrashLogWriter`,
serial queue); Rust (`fastform-diagnostics`) — только схема/валидатор/словарь, без writer и
без C ABI. Export frame — локальный view state по `DocumentId`, не документ и не undo.
Пиксельный ластик — world-space coverage вокруг trail-капсулы, `ChangeSet` из существующих
`Op::Remove`+`Op::Add`. Restyle — детерминированный replay через общий `replay_stroke`,
bounds в parent-space считает ядро. Ресурс — immutable content-addressed blob вне
`ChangeSet`/undo; один BLAKE3 на путь внутри `Document::add_resource`.

**Tech Stack:** Rust 1.100.0, edition 2024, resolver 3, `--locked`, `Cargo.lock` в git;
`cbor2 = 1.2`, `blake3`, `proptest`, `schemars` (для `contracts/schema/crash.json` в M5b-01);
cbindgen 0.29.4 (внешний бинарь, конфиг `cbindgen.toml`). Swift 5, SwiftUI + UIKit
(`UIViewRepresentable`, `UIPencilInteraction`, ImageIO), Metal, XcodeGen 2.46;
`apps/ios/project.yml` (deployment target iOS 27.2, `TARGETED_DEVICE_FAMILY = 2`); `apps/ios`
вне Cargo. Тесты: Rust — inline-модули, `crates/*/tests/*.rs`, `xtask/tests/*.rs`; Swift —
`apps/ios/Tests` (unit) и `apps/ios/UITests` (XCUITest).

**Spec pin:** `design/50-m5-release.md` — **v4** (базовый коммит `4d61aac`, blob SHA-256
`5d861084962f77ddb488275697a2a8f7f960ce0bddab656b153baf4f04a9c1af`, 1392 строки) +
**согласованные review-consistency правки в рабочем дереве** (blob SHA-256
`32bd1cea16e9879dd6ae712d00772ca892098abd9f7372bb12354d9d0dd10a0f`, **1397 строк**):
§1.3 — исполнимая red/manifest-процедура и удаление obsolete Swift-записей до `--record`;
§1.1/§1.2/§10.4 — перенос `ExportDocumentSource` в `Shared/Contracts` и `FastForm` conformance
в `Shared/FFI`; §7.5 — padding +24 pt на сторону (`x-24,y-24,w+48,h+48`); §10.1/§10.5 —
точные JSON pointers схем; §12.1/§12.3/§12.8 — `SignpostMetric.rawValue` = CSV-имя,
`signpostName` отдельно; §1.1/§1.2 — M5a-02 → M5a-03 последовательны (общий
`core/apply.rs`), сериализация `Cargo.lock`/`.config/test-manifest.toml`, `FfResourceAdd`
opaque в `m4_abi`, `ExportDocumentSource`-ссылки из `Shared/Contracts` допустимы в
`ExportPresenter`; §4.6/§5.7/§8.5 — `ff_resource_add_begin` не вызывается до M5a-04
(проверяется в M5a-04 тестами `resource_add_blocks_doc_calls_while_active` и
`tool_session_blocks_resource_add_begin`); §1.2/§10.5 — M5a-07 `xtask/src/codegen.rs` 48 — implementation-коммит,
`xtask/tests/codegen.rs` не меняется; tooling `generate` не добавляет unlisted-файлы.
Других правок спеки нет; при расхождении кода и спеки — спека и этот план. `design/50` опирается на `design/43`, `design/44`,
`design/41`, `design/45` (**поправка A-M5-1** в §8), `design/46`, `design/47`, `design/48`
(D4 — решение M4 о ресурсах), `design/49` (точный C ABI v2), `plan/59`,
`plan/milestones/M4.md` (`status: review` + addendum 2026-12-20), `AGENTS.md`,
`reports/ios/README.md`, `spike/decisions.md` (D5/D6), `golden/README.md`.

**Base:** worktree `m0-standards`, ветка `worktree-m0-standards`, HEAD **`4d61aac`**
(`docs(m5): спецификация release candidate (design/50 v4) и M5-хендофф`). Код M4 влит в
`ad58fd0` (задачи 0–22 — `a76eb83..02f2475`, фикс `31fd886`). Пакет `plan/milestones/M4.md`
и `plan/milestones/M3.md` — оба **`status: review`**, **не signed**; handoff go-ahead
2026-12-20 и его интерпретация записаны в отслеживаемом addendum `M4.md` (не подпись M4/M3).
Этот план и пакет M5 никогда не объявляют M3/M4 signed; `status: signed` появляется только
после явной подписи человека (M5b-H, `test-change` в `xtask/tests/milestone_m4.rs`).

**M5 status:** план — не контракт. M5 разделён на **M5a** (Tasks 0–8, WP M5a-01…09; без
устройства) и **M5b** (Tasks 9–12, WP M5b-01…04; агент + человек), человеческий гейт
**M5b-H** (Task 13) и финальный пакет (Task 14, `T-0062…T-0076`). M5-D15 (пересмотренный
scope) и M5-D7 (платёж/TestFlight/bundle id) — **блокирующие человеческие решения**; без
явного подтверждения действует исходная строка M5 `design/43` (W3 измеряется, TestFlight
принимается) → NO-GO, а не молчаливое «ok». Запись подтверждения — только в отслеживаемом
`plan/milestones/M5.md`; gitignored `.superpowers/...` не является доказательством.

## Prerequisites

### Что уже есть в коде и что отсутствует (проверено по репозиторию)

- **Rust-крейты:** `fastform-api`, `fastform-math`, `fastform-core`, `fastform-render`,
  `fastform-compose`, `fastform-ffi`, `fastform-store`, `fastform-conformance`, `xtask`;
  плагины `plugins/brush-eraser` (0.1.0), `plugins/brush-pencil` (0.1.0). `fastform-api` и
  `fastform-math` — `no_std`; `unsafe` только в `fastform-ffi`; C ABI —
  `FF_API_VERSION = 2` (`crates/fastform-ffi/src/lib.rs`), plugin `api_level = 1`, WIT package
  `fastform:api@1.0.0` во всех 7 `contracts/wit/*.wit`; заголовок `contracts/ffi/fastform.h`
  (cbindgen 0.29.4, static_assert в trailer `cbindgen.toml`).
- **Ядро M4:** `Document::bounds()` объединяет `record.bounds` без композиции родителей
  (`core/document.rs`); `world_aabb` композирует только родительскую цепочку; `ffi/scene.rs`
  имеет `bounds_world = transform_rect(world_transform(...), record.bounds)` (двойной
  transform), дубли `rect_under`/`rect_aabb`/`transform_rect`; `ffi/lib.rs` `with_doc` имеет
  только `allow_poisoned` и ошибочно пропускает save/scene/read/resource-read при
  `tool_active && !allow_poisoned`; `DocHandle` имеет `retired_edits`, `tool_active`,
  `retired_tools`, но нет `resource_active`/`retired_resource_writers`.
- **Кисть/replay:** `cost_hint` (`max_samples_per_call = 480` у pencil); `replay`-цикл только
  локально в `ffi/scene.rs` (`max_samples_per_call.max(1)`); `ff_stroke_push` передаёт весь
  batch одним `push`; `restyle` в `brush-pencil` возвращает `Unsupported`.
- **Пиксельный ластик:** `EraseMode::{Object,Split,Mask}`, `EraseOp::{Delete,Split,Mask}`,
  `Cut`, `Range` есть в `fastform-api/src/tools.rs`; `Eraser` не имеет `supports_pixel`/
  `plan_pixel`; `plugins/brush-eraser` возвращает пустой план для Split/Mask;
  `core/tools/eraser.rs` `plan_to_change_set` → `Unsupported` для Split/Mask; core зависит
  только от `api`/`math` (нет `compose`). WIT: `selection.wit` объявляет локальный
  `variant tool-error { unsupported, bad-params(string), internal(u32) }`; `eraser.wit` без
  `tool-error`, `hit { id, distance }`, `cut { at: f32 }`, `range { start: f32, end: f32 }`.
- **Стиль/ресурсы:** `StrokeStyle { size, color, opacity, extra }`; проверка `extra <= 4096`
  только в encode/build_stroke; нет валидации `size>0 finite`, `opacity 0..1`, canonical CBOR
  и bounds-инвариантов в `apply`; нет `Document::add_resource`; `MAX_RESOURCES = 4096` есть в
  `cbor/encode.rs`/`decode.rs`, но лимиты 2 ГиБ/ресурс и 8 ГиБ/документ не enforced;
  `cbor/mod.rs::resource_digest` — `pub(crate)`; `ff_resource_meta/read` read-only через
  `with_doc(..., true, ...)`; `fastform-ffi/src/scene.rs` `classify`/`item_texture`: M4
  fallback `Embedded` poster → main resource.
- **UI/Contracts:** `contracts/ui/ui-node.schema.json` содержит закрытый `$defs.CommandId.enum`
  (46); `contracts/ui/slot-contract.schema.json` — **второй дублированный** закрытый enum
  `$defs.CommandId.oneOf[0].enum` (46; `oneOf[1]` — plugin-pattern) и
  `$defs.CommandRouteRegistryFixture.properties.host_commands.minItems`/`.maxItems` = 46;
  `contracts/ui/fixtures/slot/command-route-registry.json` — 46 host
  commands; `xtask/src/codegen.rs` `builtin_command_ids`: `commands.len() != 46`;
  `apps/ios/Sources/Shared/Contracts/DTOs.swift` — 46 `CommandId` cases + `builtInCases`,
  `Shared/Commands/CommandId.swift` — комментарий «46»; `UiAction` без value-change;
  `LeafViews.swift` slider/toggle на `.constant`, segmented умеет только command;
  `SlotEnvironment` без `ValueResolving`; `UiState.documentEmpty = generation == 0 &&
  selection.isEmpty` (неверно после delete-all/undo); `InspectorPresenter` read-only;
  `ToolOptionsTests.testToolOptionsPopoverIs320By220` пиннит `imageImportAllowed == false` и
  `insert.image` disabled; `ToolState.imageImportAllowed = false`,
  `eraserPixelControlsAvailable = false`; `EraserMode` — только `.object = 0`;
  `ExportPresenter.dialogNode(request:enabled:)` — существующая перегрузка; fixture
  `contracts/ui/fixtures/state-export-dialog.json` расходится с presenter; `DocumentPicker.swift`
  уже есть (`#if canImport(UIKit)` + host stub), но без `DocumentPickerPresenting`.
- **Pencil/crash:** нет `UIPencilInteraction`, маппинга `preferredTapAction`/
  `preferredSqueezeAction`, barrel roll; `GestureRouter` без `PencilEvent` seam; crash log и
  `contracts/schema/crash.json` отсутствуют; крейта `fastform-diagnostics` нет.
- **Release/golden:** `reports/ios/{README.md,device-checklist.md}` есть; `reports/rc/` нет;
  `metrics.csv`/`push.csv` device-артефактов нет; `Signposts.swift` — 10 M4-метрик,
  `PushLog.swift` — `run,target,stroke,push,samples,duration_ns`; `xtask release-check` и
  `xtask/tests/{release_check,milestone_m5}.rs`, `plan/milestones/M5.md`, `mise.toml`
  `release-check` отсутствуют; `golden/documents/` и `golden/inputs/geometry/` содержат только
  `.gitkeep`; `xtask golden-cross` без `--suite` и гоняет только `golden_geometry`;
  `golden compare` падает на любом лишнем файле в `golden/`; `canvas-golden-ios.json` —
  `human_bless: pending`; `apps/ios/project.yml` не перечисляет `PrivacyInfo.xcprivacy`,
  `Info.plist` жёстко `1.0`/`1`; `apps/ios/Tests/{EraserTests,InspectorTests,ToolOptionsTests}.swift`
  содержат M4-пины; `xtask/tests/milestone_m4.rs` пинит `status: review` и запрещает
  `status: signed`.
- **Окружение:** на машине **нет iOS simulator runtime** (Xcode 27.3 требует CoreSimulator
  1215.3.0, установлен 1174.21.0); `mise run ios-test`/XCUITest не выполняются, Swift unit
  tests требуют iOS runtime и остаются `[Д]` для агента; `mise run ios-build --sdk simulator`
  собирается; host-SwiftPM/компиляционные прогоны — только `proxy`. Устройство iPad Air 11"
  M3, 60 Гц, `dev.fastform.spike` — у человека. Сеть в M5 не используется.
- **Манифесты:** `.config/test-manifest.toml` — **113** file-записей (хеш файла, не
  отдельного теста; red-evidence на файл); `apps/ios/test-manifest.toml` — **193**
  per-test-записи (`target`, `file`, `name`, `sha256`). Все **113** записей
  `.config/test-manifest.toml` — `red_status = "not-applicable"` (M1–M4 greenfield/tooling);
  `record` для них отклоняется (`test-not-applicable-record`), `generate` лишь обновляет
  sha256 уже записанных файлов. `generate` **не добавляет** новые tooling-файлы
  (`xtask/tests/**`, `crates/fastform-conformance/tests/**`): они появляются только через
  `test-manifest mark-contract`; unlisted tooling-файлы (например
  `xtask/tests/test_diff_guard.rs`, `xtask/tests/codegen.rs`) в манифесте отсутствуют и
  защищены `test-diff-guard` (`tooling_changes`/`test-change`). `xtask ios test-guard --record` пересчитывает sha256 **только уже объявленных**
  записей: новых `[[test]]` не добавляет, а отсутствующий у объявленной записи тест —
  ошибка (`test '<name>' not found`); поэтому obsolete-записи удаляются вручную до `--record`.
  Текущий `main` (`4ac577a`) не содержит `.config/test-manifest.toml` — это bootstrap-база
  для L2 `test-diff-guard`; план всё равно исполняет **не-bootstrap** правила (см. Global
  Constraints: `test-change` в финальном HEAD-коммите).

### Human decisions M5-D1…D15 (дефолты и блокирующие флаги)

План идёт с дефолтами `design/50 §2`; дефолты **не переоткрываются**. Изменение любого
дефолта после старта — отдельное решение человека, не правка задним числом.

| ID | Решение | Дефолт | Блокирует |
|---|---|---|---|
| **M5-D1** | Семантика пиксельного ластика | (a) destructive sample-level через `Op::Remove`+`Add`; hard erase `strength=1.0±0.001`; только `Stroke` с разрешимой кистью через `BrushResolver`; `Split` = разрез центр-линии по пересечениям (сэмплы не удаляются, путь из 1 точки — no-op); `Mask` = удаление покрытых сэмплов (путь из 1 точки — точечное покрытие); world-space coverage с учётом transform и `style.size` | нет; отмена — до M5a-02 |
| **M5-D2** | Resource-add/undo | (a) content-addressed монотонные ресурсы вне `ChangeSet`/undo, удаления/GC нет; `Document::add_resource` (один BLAKE3, возвращает `ResourceId`) | нет |
| **M5-D3** | Нормализация импорта | (a) ImageIO decode + EXIF orientation → PNG без метаданных; `media_type=image/png`; natural = oriented dims | нет |
| **M5-D4** | Recovery actions P7b | (a) D5(a) read-only; P7b/`ff_store_action` исключён из M5 (agent-proposed, подтверждение — M5-D15) | подтверждение до go/no-go |
| **M5-D5** | Предсказание Pencil | (a) включено по умолчанию + настройка Off; только scratch `FfStroke`; cap 2000 сэмплов; чанкованный `ff_stroke_push` (480 для pencil, правило `max_samples_per_call.max(1)`); бюджет p95 ≤4 мс | нет |
| **M5-D6** | Squeeze / double-tap / barrel roll | (a) squeeze уважает `UIPencilInteraction.preferredSqueezeAction` (`UIPencilPreferredAction`); double-tap реализуется в M5 по `preferredTapAction`; barrel roll — только нейтральное событие из `UITouch.rollAngle`/hover pose без семантики документа; `.ignore`/`.runSystemShortcut`/unknown → no-op | нет |
| **M5-D7** | TestFlight и распространение | (b) no-payment fallback: RC = подписанный free-team архив на устройство; TestFlight отложен. (a) платный $99 + App Store Connect record + bundle id (`dev.fastform.spike` или новый) — только по явному решению человека | **да** (платёж/bundle id/TestFlight; явное подтверждение deferral до go/no-go) |
| **M5-D8** | Pin-пороги M5 | memory ≤250 МиБ footprint на 10k/10 мин; `.ipa`/`.app` ≤50 МБ; T0 restyle replay 5k p95 ≤16.7 мс (host proxy и device); T0 batch 480 p99 ≤0.8 мс; preview replay ≤4 мс p95 для ≤2000 сэмплов; import incremental footprint ≤96 МиБ и finish p95 ≤16.7 мс; export limits §7.2 (raster side ≤16384 px); crash log limits §11.3 | **да для release-check**; изменение (особенно снижение import cap) — только решением человека до прогона |
| **M5-D9** | Export frame | локальный view state по `DocumentId` в `UserDefaults`; mode `content`/`custom`; не в документе/undo | нет |
| **M5-D10** | Restyle | только `Stroke` одной кисти (id+version, разрешимой через `BrushResolver`); один `ChangeSet` на release/выбор; mixed → disabled с причиной; replay `create(new_params, seed)+push+finish` через общий `replay_stroke`; `extra` сохраняется, если не передан явно | нет |
| **M5-D11** | Crash log privacy | только локально, без сети/автоотправки/crash SDK; закрытые enum/коды/счётчики/версии; без PII/путей/строк документа; file protection; opt-in share — M6+ | нет |
| **M5-D12** | `DocumentQueue` | исключён из M5 (agent-proposed, подтверждение — M5-D15); при нарушении device p95 save/open — стоп и ADR; queue-тесты не пишутся | подтверждение до go/no-go |
| **M5-D13** | Границы пиксельного ластика | только `Stroke` с разрешимой кистью; `Image`/`Embedded`/`Group`/`Plugin`/`Unavailable` и missing-brush не попадают в hits; план, назвавший missing-brush штрих, → `Unsupported`; hard erase; world-space; radius в pt документа | нет |
| **M5-D14** | Вставка `Embedded` | `ff_edit_insert_embedded`: `resource` обязателен, `poster` опционален, но если задан — `image/png|webp` ≤1 МиБ; без poster scene рисует placeholder (не texture); `Insert → File` disabled до M6; смена poster существующего — M6 | нет |
| **M5-D15** | Пересмотренный scope M5 vs `design/43` | **agent-proposed** на blanket go-ahead 2026-12-20 (отслеживаемая запись — addendum `M4.md`); не поимённое подтверждение. Подтверждение — в отслеживаемом `plan/milestones/M5.md` (дата/решение): M5a/M5b split и объём/ориентир; P7b/`DocumentQueue` excluded; W3→M6; TestFlight (b). Не подтверждено → действует исходная строка `design/43` (W3 измеряется, TestFlight принимается) → NO-GO | **да — до go/no-go M5b-H** |

### Contract deltas M5 (сводка обязательных форм)

- `ff_api_version()` 2 → **3**; plugin `api_level` = **1**; `brush-eraser` 0.1.0 → **0.2.0**,
  `brush-pencil` остаётся 0.1.0; WIT package `fastform:api@1.0.0` → **`1.1.0`** во всех 7
  файлах, один общий `variant tool-error { invalid-argument, limit-exceeded, unsupported,
  internal }` в `interface types` (`document.wit`), `selection.wit` и `eraser.wit` используют
  его; `format_version = 1`, `container_version = 1`, `ChangeSet.schema = 1`,
  `fastform.boot-report/1` без изменений; новая `fastform.crash/1` (`contracts/schema/crash.json`).
- **10 новых C-функций:** `ff_tool_begin_v2`; `ff_edit_restyle`, `ff_doc_stroke_style`,
  `ff_brush_params_load`; `ff_resource_add_begin`, `ff_resource_add_write`,
  `ff_resource_add_finish`, `ff_resource_add_abort`; `ff_edit_insert_image`,
  `ff_edit_insert_embedded`. **5 новых `Ff*` типов:** `FfToolParamsV2` (32 B, align 4),
  `FfStrokeStyle` (40 B, align 8), `FfStrokeStyleView` (24 B, align 4), `FfResourceAdd`
  (opaque), `FfEmbeddedInsert` (172 B, align 4). В header: 23 `OLD_FUNCTIONS` + 47
  `NEW_FUNCTIONS` + 10 `M5_FUNCTIONS` = **80 функций**.
- До M5a-05 все новые M5-символы/типы объявляются **`pub(crate)` без `#[unsafe(no_mangle)]`**
  (module-local тесты); `m4_abi.rs` остаётся зелёным. M5a-05 — единственный промотирует их в
  `pub` + `#[unsafe(no_mangle)]`, делает root `pub use`, ставит `FF_API_VERSION = 3`,
  генерирует header и обновляет ABI-пины.
- `ChangeSet`: ≤4096 ops, ≤1 МиБ canonical CBOR, ≤16 полей `Patch`; `StrokeStyle`: `0 < size
  <= 1024` finite, `opacity ∈ [0,1]` finite, `extra <= 4096` (пустой или canonical CBOR),
  bounds finite, `w,h >= 0`, центры сэмплов в parent-space внутри bounds; ресурсы: один ≤2 ГиБ,
  ≤4096, документ ≤8 ГиБ, `ff_resource_add` `expected_size` 1..=64 МиБ; export frame min 16×16
  pt, side ≤8192, area ≤1_800_000 pt², raster pixels ≤16_777_216, raster side ≤
  min(16384, device limit), raster bytes ≤64 МиБ, файл ≤64 МиБ, content padding 24 pt;
  import вход ≤16 МиБ, пиксели ≤4_000_000, сторона ≤8192, PNG ≤24 МиБ, incremental footprint
  ≤96 МиБ, finish p95 ≤16.7 мс; crash log запись ≤2 КиБ, ≤32 записей, файл ≤64 КиБ.

### Задачи, которые нельзя начинать раньше gate

- **M5a-01 первым:** shared-хелперы `parent_world_for`/`world_transform_for`, `rect_under`,
  `point_segment_distance`/`segment_segment_distance`, `BrushResolver`/`RegistryBrushResolver`,
  `replay_stroke`/`replay_chunk_size`, `Document::add_resource` + `test-hooks`, guard
  plumbing/`DocHandle` поля, `pub(crate)` counter-хелперы принадлежат Task 0 (M5a-01).
- После Task 0 **Task 1 (M5a-02) → Task 2 (M5a-03) строго последовательно**: оба меняют
  `crates/fastform-core/src/apply.rs` (Task 0 — инварианты, Task 1 — pixel-undo тесты, Task 2 —
  restyle-undo тест; одна file-запись манифеста). Task 3 (M5a-04) — **после Task 1 и Task 2**
  (`guard` в `tool.rs`, общие `core/edit.rs`, `ffi/edit.rs`; `resource_add_blocks_doc_calls_while_active`
  требует tool-guard). Task 4 (M5a-05) — после Task 0–3.
- Task 5 (M5a-06) → Task 6 (M5a-07) → Task 7 (M5a-08) строго последовательны. Task 6 сам
  несёт `test-change` для пинов, чьё поведение меняет (`ToolOptionsTests` image, `CommandId`/
  fixtures/`codegen.rs`, `UiNodeTests`/`CommandRouteTests`/`RendererTests`, descriptors).
  Task 7 — только последующие семантические замены (Eraser/Inspector/ToolOptions eraser).
- Task 8 (M5a-09) — после Task 1–4 (M5a-02..05); код может идти параллельно Task 5–7, но
  общие `Cargo.lock` (`fastform-conformance` dev-deps) и `.config/test-manifest.toml`
  сериализуются: manifest-коммит Task 8 — после Task 5 (5 → 8), lock-коммит — после уже
  влитого lock-коммита (перегенерация поверх HEAD, без ручного merge; `cargo check
  --workspace --all-targets --locked`); `fastform-conformance/Cargo.toml` — его.
- Task 9 (M5b-01) Rust-часть — после Task 0, параллельно Task 1/2 (после Task 0; общий
  `Cargo.lock` сериализуется: перегенерация поверх HEAD перед коммитом), если не трогает чужие
  файлы; **`xtask/src/codegen.rs` + `xtask/tests/codegen.rs` — только после Task 6** (serialize:
  M5a-07 CommandId 46→48 → M5b-01 crash schema). Swift-часть M5b-01 и M5b-02 сериализуются по
  `apps/ios/test-manifest.toml` после Task 7 (Task 5 → 6 → 7 → 9 → 10 → 13).
- Task 10 (M5b-02) — после Task 5/6/8 (dev-deps готовы) и Task 9 (Swift test-manifest
  сериализован: 9 → 10; Rust host-бенчи могут разрабатываться параллельно, но
  Swift-манифест/`--record` — только после Task 9). Task 11 (M5b-03) — после Task 9/10.
  Task 12 (M5b-04) — после Task 9/10/11/7/8, последним перед M5b-H; `xtask/src/lib.rs`/`main.rs`
  — его. Task 13 (M5b-H) — после Task 12 (который после 7/8/9/10/11), т.е. 7,8,10,11,12. Task 14 (пакет) — после всех, включая M5b-H.

### Решённые противоречия и трактовки плана

1. **Дублирующийся ABI-статус `accepted` vs `signed`.** Канонические статусы milestone —
   `review → signed`; `accepted` не используется. `milestone_m4.rs` до подписи пинит
   `status: review` и запрещает `status: signed`; только M5b-H после подписи человека делает
   `test-change` (и `gate-change` для xtask) в `xtask/tests/milestone_m4.rs`.
2. **Двойная строка `restyle_raw_apply_rejects_invalid_style` в `design/50 §6.6`.** Строка
   помечена WP M5a-01 и «дублирует M5a-01». План держит **одно тело** в M5a-01
   (`raw_apply_rejects_invalid_style_and_bounds`), а `restyle_raw_apply_rejects_invalid_style`
   — именованный алиас-набор кейсов (size/opacity/extra/bounds) внутри того же теста; в
   таблице Task 0 он указан строкой-алиасом и не считается отдельным телом.
3. **`release_check_verifies_signed_app` (§12.4) vs `release_check_verifies_signed_app_and_rejects_unsigned_strict` (§12.8).**
   Авторитетна именованная таблица §12.8; используется второе имя, первое — алиас в
   Self-Review. То же для `release_check_unsigned_ci_mode_marks_no_go` (совпадает в обоих).
4. **`testAcceptanceCsvSchemaMatchesReportReader` (WP M5b-02) и xtask reader (M5b-04).**
   `xtask/src/release_check.rs` — эксклюзивная зона M5b-04, которая зависит от M5b-02. В
   M5b-02 тест реализуется в `apps/ios/Tests/AcceptanceProbeTests.swift` против зафиксированной
   таблицы схем §12.1 (writer output + эталонные строки), а M5b-04 добавляет xtask-reader
   (`release_check_validates_artifact_schemas_per_file`) против той же таблицы и тех же
   committed `reports/rc/*.csv`; файлы не пересекаются.
5. **`container.rs` и `resource_id_matches_container_hash_check` (WP M5a-04).** В
   `.config/test-manifest.toml` нет записи `crates/fastform-api/src/cbor/container.rs` и в
   файле нет тестов; Task 0 добавляет туда `resource_codec_validates_id_and_size` → новая
   `red_status = "commit"` запись (red-check + record в Task 0). Production-валидация
   container.rs принадлежит Task 0; Task 3 последовательно дописывает
   `resource_id_matches_container_hash_check` в тот же файл отдельным red-коммитом и
   пере-записывает `red_commit` записи из него (`generate`+`record`); параллельной записи нет.
6. **Порядок `plan/milestones/M5.md`.** M5b-03 создаёт черновик (включая tracked раздел
   scope-confirmation с agent-proposed дефолтами и датой, без подписи); M5b-04 обновляет
   числа/ссылки; M5b-H человек заполняет подтверждение/подпись; Task 14 финализирует таблицу
   задач `T-0062…T-0076`, статус `review`, отчёт. `milestone_m5.rs` создаётся в M5b-04 и
   принимает WP/ссылки, а строки `T-NNNN` проверяет, когда таблица задач добавлена; после
   подписи M5b-H обновляет ожидания по `status: signed` (`test-change`).
7. **Новый крейт `fastform-diagnostics` и red-фаза.** `NEW_CRATES` в `xtask/src/manifest.rs`
   не расширяется: red-фаза идёт обычным путём — red-only `test(...)`-коммит (`--no-verify`,
   без staged манифеста) содержит компилируемый скелет крейта (stub-типы/функции) и тесты;
   `red-check --parent <red-sha>` падает поведенчески (не компиляцией); `generate`+`record`
   заполняют `red_commit` новых `commit`-записей до реализации; затем `feat` (см. Global
   Constraints). Крейт не имеет workspace-зависимостей
   (`serde`, `serde_json`, `schemars`), поэтому `xtask verify --only imports` зелёный без
   новой записи layer; xtask получает зависимость `fastform-diagnostics` (dev/tooling,
   `DEV_ONLY_PACKAGES` включает `xtask`).
8. **`cbindgen.toml` в M5a-05.** Static_assert'ы новых форм и regenerируемый header живут в
   trailer `cbindgen.toml` (вне списка `PROTECTED` в `policy_digest.rs`, но это контракт);
   M5a-05 обновляет `cbindgen.toml` вместе с `contracts/ffi/fastform.h`. Проверка —
   `xtask codegen --check`.
9. **`gate-change` и `test-change`.** По факту `policy_digest.rs` любой коммит, меняющий
   `xtask/**`, `mise.toml`, корневой `Cargo.toml`, `.cargo/**`, `.github/workflows/**` и др.
   из списка `PROTECTED`, обязан пере-пинить `.config/policy.blake3`
   (`cargo run -q -p xtask -- doctor --write-policy`) и содержать `gate-change` в сообщении;
   изменение уже записанных тестов дополнительно требует `test-change`. Для WP, меняющих
   xtask/mise, в шагах указаны оба маркера там, где это применимо.
10. **Swift-тесты и CoreSimulator блокер.** Red-check для Swift не применяется
    (`xtask red-check --test` принимает только `.rs`). Swift-тесты, требующие UIKit/iOS runtime
    или XCUITest, помечены `[Д]`/`simulator` и не засчитываются агентом как прогнанные.
    Host-компилируемые тесты (pure DTO/DTO-мапперы/нормализатор) — `host proxy` (компиляция +
    прогон, если host-харнесс доступен; иначе `mise run ios-build --sdk simulator` +
    `xcodebuild build-for-testing`). M5a-07 не редактирует EraserTests/InspectorTests/eraser-
    часть ToolOptionsTests; их заменяет M5a-08 отдельным `test-change` (по `design/50 §1.1`).
11. **`--suite all` и пустой geometry.** До отдельного человеческого geometry bless
    `golden/inputs/geometry/` пуст, и `golden-cross --suite all` fail-closed падает. M5a-09
    принимает только `FASTFORM_GOLDEN_CANDIDATES=1 ... golden-cross --suite documents`.
12. **`test-manifest` Rust — на файл.** `.config/test-manifest.toml` хранит запись на файл
    (sha256 + `red_commit`), поэтому `test-manifest record --test <path>` записывает red-коммит
    файла; тесты в одном файле имеют общую запись. `record` работает только с
    `red_status = "commit"` (`not-applicable` отвергается), а guard читает только HEAD-коммит —
    точная исполнимая последовательность и правило `test-change` в Global Constraints и
    «Манифесты и test-change: точная последовательность». Новые файлы в `xtask/tests/**` и
    `crates/fastform-conformance/tests/**` — tooling: `test-manifest mark-contract --test
    <path> --reason "tooling: ..."` (после появления файла). `generate` добавляет только
    продуктовые записи и обновляет sha существующих; unlisted tooling-файлы
    (`xtask/tests/test_diff_guard.rs`, `xtask/tests/codegen.rs`) в манифесте отсутствуют и
    защищены `tooling_changes`/`test-change` (не `generate`).
13. **Общие `Cargo.lock` и `.config/test-manifest.toml` — один writer.** `Cargo.lock` меняют
    Task 0 (`fastform-math` dev-dep `proptest`), Task 8 (dev-deps `fastform-conformance`) и
    Task 9 (`fastform-diagnostics` + `xtask` dep); изменения перегенерируются `cargo` поверх
    актуального HEAD и коммитятся сериализованно (без ручного merge; перед коммитом
    `cargo check --workspace --all-targets --locked`). `.config/test-manifest.toml` пишется
    через `test-manifest`, коммиты с ним сериализованы: Task 5 → Task 8 (M5a-09 после
    M5a-06); M5b-01/02/04 — последовательно. `fastform-math/Cargo.toml` (dev-dep `proptest`)
    и `Cargo.lock` для него — Task 0.
14. **Post-commit гейты.** `test-diff-guard` читает дерево HEAD и сообщение HEAD-коммита, а
    `policy_digest` проверяет сообщение HEAD, если HEAD меняет `.config/policy.blake3`; запуск
    `verify-l2` до финального коммита не валидирует финальный HEAD. После финального коммита
    WP (чистое дерево) обязательна post-commit проверка: `mise run verify-l2`,
    `xtask test-diff-guard --base main`, `xtask verify --only policy_digest`; при отсутствии
    `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

## Global Constraints

- **TDD, red-check и Rust-манифест (исполнимо по `xtask/src/{red_check,manifest}.rs`).** Каждый продуктовый Rust-тест сначала пишется красным на компилируемом stub-коммите:
  1. **Red-only commit.** Добавить компилируемые stub-сигнатуры (возврат `Err(Unsupported)`/пустых значений; не `unimplemented!`, ломающий type-check) и новые/изменённые тесты; `cargo fmt --all`. Манифест **не** стейджить. Commit только stub+тестов с явно разрешённым bypass pre-commit: `git commit --no-verify -m "test(m5): red — <...>"` (это **единственный** разрешённый `--no-verify`: L1 `test_manifest` проверяет staged-манифест и отверг бы unrecorded/unrecorded-red записи; все остальные коммиты идут через хук). Запустить целевой `cargo nextest run ...` вручную: поведенческий FAIL (не `could not compile`); запомнить `<red-sha>`.
  2. **Пока рабочее дерево равно red-блоба (до реализации):** `cargo run -q -p xtask -- red-check --test <repo-relative.rs> --parent <red-sha> --out target/red/<name>.json` → `accepted: true`; `cargo run -q -p xtask -- test-manifest generate` (новые записи получают `red_status = "commit"` + пустой `red_commit`; существующие сохраняют статус/`reason`/`red_commit`, sha обновляется); затем `cargo run -q -p xtask -- test-manifest record --test <path> --evidence target/red/<name>.json` **только** для новых/затронутых записей с `red_status = "commit"` (пустой `red_commit`). **Не** вызывать `record` для `red_status = "not-applicable"` (все 113 существующих записей, включая записанные tooling-записи): `record_red` падает `test-not-applicable-record`; для них `generate` лишь обновляет sha256, а `red-check` можно прогнать как доказательство. `generate` не создаёт новые tooling-записи: unlisted tooling-файлы (`xtask/tests/test_diff_guard.rs`, `xtask/tests/codegen.rs`) в манифесте отсутствуют; их изменение защищено `tooling_changes`/`test-change`. `container.rs` — новая продуктовая `commit`-запись (Task 0), не `not-applicable`. `record` требует, чтобы `--parent` содержал блоб с тем же sha256, что записан в манифесте, поэтому `generate`+`record` идут **до** изменения реализации в том же файле.
  3. **Реализация и feat.** Реализовать; перед коммитом ещё раз `test-manifest generate` (refresh sha256 конечных файлов; `red_commit`/`red_status`/`reason` сохраняются; удалённые файлы удаляются из манифеста); `test-manifest check`; застейджить `.config/test-manifest.toml` вместе с кодом; `feat(...)` проходит pre-commit L1 (staged `test_manifest`) и `mise run verify`.
  4. **Новые tooling-файлы** `xtask/tests/**`, `crates/fastform-conformance/tests/**`: после появления файла `cargo run -q -p xtask -- test-manifest mark-contract --test <path> --reason "tooling: ..."` (не `record`), затем `generate`/`check`. Уже существующие unlisted tooling-файлы (`xtask/tests/test_diff_guard.rs`, `xtask/tests/codegen.rs`) `generate` не добавляет; их правки идут с `test-change` в HEAD-коммите (`tooling_changes`), запись в манифесте не требуется.
  5. **Новые тесты в существующем файле после его red-фазы** получают собственную red-фазу (stub-коммит, тот же файл, новая функция); `mark-contract`/`greenfield:` — только для реальных greenfield-контрактов, не для поведенческих тестов. Если файл уже имеет `not-applicable`-запись, `record` не вызывается. Cross-task добавления в файл, записанный ранее, идут строго последовательно: `core/apply.rs` Task0→Task1→Task2 (Task 2 не параллелен Task 1) и `api/cbor/container.rs` Task0→Task3; `core/edit.rs`/`core/document.rs` Task0/2→Task3. Каждая такая задача делает свой red-only коммит, пере-записывает `red_commit` записи (`generate`+`record`) и требует `test-change` в финальном HEAD-коммите (и в red-коммите, если у записи есть `red_commit` и меняются тестовые строки — `post_red_changes`).
  `red-check` отклоняет отсутствие файла на `--parent`, отсутствие target, успешный тест и ошибку компиляции.
- **Swift-политика.** Red-check для Swift не заявляется. Каждый новый Swift-тест вручную
  добавляется записью `[[test]]` (`target = "FastFormDemoTests"`, `file`, `name`) в
  `apps/ios/test-manifest.toml`; каждый **заменяемый/удаляемый** тест — его `[[test]]`-блок
  вручную **удаляется до** `xtask ios test-guard --record` (иначе `record_test_manifest`
  падает `test '<name>' not found in <file>`, а `test_guard` даёт `ios-test-removed`).
  Порядок: (1) заменить/удалить тела и `[[test]]`-блоки, добавить новые `[[test]]`-записи;
  (2) `xtask ios test-guard --record` (только пересчёт sha256 уже объявленных, теперь
  существующих тел); (3) `xtask ios test-guard`. Тело теста обязано содержать
  XCTAssert/XCUITest assertion. Изменение/удаление существующей Swift-записи требует
  `test-change` в сообщении финального **HEAD**-коммита (после расширения
  `xtask test-diff-guard` в M5a-06; guard смотрит только сообщение HEAD); новые записи с
  assertion разрешены, но `--record` их не создаёт. Коммиты, меняющие
  `apps/ios/test-manifest.toml`, строго последовательны: Task 5 → 6 → 7 → 9 → 10 → 13.
- **Rust test-diff-guard (фактическая семантика).** `xtask test-diff-guard --base main`
  сравнивает **дерево HEAD** с манифестом на `--base` и читает сообщение **только HEAD-коммита**
  (`git log -1 --format=%B`), а не более ранних коммитов. Правила:
  (a) `changed_entries`: изменённый/удалённый файл, записанный в base-манифесте (включая
  integration-тесты и unit-файлы с `#[cfg(test)]`), требует `test-change` **в финальном
  HEAD-коммите** (маркер в предыдущем `test-change`-коммите не спасает на не-bootstrap базе);
  (b) `tooling_changes`: изменённый/удалённый `xtask/tests/*.rs` (включая unlisted
  `test_diff_guard.rs`/`codegen.rs`) также требует `test-change` в HEAD-коммите (новые файлы
  разрешены); `generate` при этом обновляет sha только записанных в манифесте файлов и не
  добавляет unlisted tooling-записи; (c) `new_tests`: новый продукт-тест должен быть в
  HEAD-манифесте с точным sha HEAD; (d) `post_red_changes`: для записи с непустым
  `red_commit` любой коммит после него, меняющий тестовые строки (`#[test]`, `#[cfg(test)]`,
  `assert!`/`assert_eq!`/… или integration-файл), требует `test-change` в своём сообщении.
  Поэтому: финальный HEAD-коммит каждого WP, меняющего любой записанный Rust-тест/тест-
  содержащий unit-файл или `xtask/tests/*.rs`, содержит `test-change`; затем `xtask
  test-manifest generate` (refresh sha256) и `test-manifest check`. Ослабление/удаление тестов
  без `test-change` отклоняется. Списки замен — в §10.5 `design/50` и в таблицах
  `test-change` этого плана; никаких внеплановых `test-change` (стоп-условие).
- **Гейты L1/L2.** `mise run verify` (L1: fmt, taplo, typos, unsafe, cfg, imports,
  forbidden_api, no_alloc, insta, test_manifest, agents, tasks, codegen, workspace_lints,
  workflows) — перед каждым коммитом; `mise run verify-l2` (compile, clippy, no_std, ast_grep,
  features, build_scripts, deny, shear, test_diff_guard, golden, policy_digest, wit + `xtask
  ios arch-check` + `xtask ios test-guard`) — перед пушем; `mise run ci` — L2 + nextest +
  doctest. Никаких allow/ослаблений ради зелёного. **Post-commit HEAD-гейт:** `test_diff_guard`
  читает дерево HEAD и сообщение HEAD (`git log -1`), `policy_digest` — сообщение HEAD, если
  HEAD меняет `.config/policy.blake3`; поэтому после финального коммита WP (чистое дерево)
  обязательно повторить `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base
  main` и `cargo run -q -p xtask -- verify --only policy_digest` на HEAD; если HEAD-сообщению
  не хватает `test-change`/`gate-change` — `git commit --amend` (без нового пустого коммита) и
  повторить. `verify-l2` в Step 4 до коммита — только предпроверка, не доказательство HEAD.
- **Policy/gate changes.** Изменения `xtask/**`, `mise.toml`, корневого `Cargo.toml` и других
  путей из `PROTECTED` (`xtask/src/checks/policy_digest.rs`) требуют пере-пина
  `.config/policy.blake3` (`cargo run -q -p xtask -- doctor --write-policy`) и маркера
  `gate-change` **в том коммите, который меняет `.config/policy.blake3`**; изменения
  записанных тестов — дополнительно `test-change` (см. правило HEAD выше). Каждый такой WP
  фиксирует это в отчёте. Гейты не ослабляются.
- **Запрещённые символы в Swift.** `encode_change_set`, `decode_change_set`, `ChangeSet`,
  `Op::`, `FieldPatch`, `OrderKey::`; Swift не строит CBOR/матрицы/OrderKey. `Shared/Contracts`
  не импортирует `Shared/FFI`. Запрет Features→FFI **скоупный**: `Features/Inspector/**` и новые
  M5-файлы (`Features/Tools/ImportPresenter.swift`, `Features/Export/ExportPresenter.swift` —
  после переноса `ExportDocumentSource` в `Shared/Contracts` и `extension FastForm:
  ExportDocumentSource` в `Shared/FFI` в Task 5, — `Features/Export/ExportFrameOverlay.swift`,
  `Features/Tools/ToolOptionsPresenter.swift`) не ссылаются на
  `Shared/FFI`/`FastForm`/`FastFormError`/`Ff*`/`ff_*`; M4-презентеры с явным legacy-allowlist
  (`LibraryPresenter`, `BrushPanelPresenter`, `RecoveryPresenter`, `CanvasPresenter`,
  `EraserPresenter`, `SelectionPresenter`, `Features/Drawing/Platform/**`) разрешены, но
  новый M5-код там идёт через нейтральные протоколы без новых FFI-вызовов. Проверено по коду:
  единственные реальные FFI-ссылки в `Features/**` — allowlist + `ExportPresenter.swift`
  (`protocol ExportDocumentSource` + `extension FastForm`, переносится в Task 5); ссылки на
  контрактный тип `ExportDocumentSource` из `Shared/Contracts` в `Features/Export/ExportPresenter.swift`
  (свойство/init/attach/isEnabled) допустимы и не являются FFI-ссылками; строковый литерал
  `kCGPDFContextCreator: "FastForm"` маскируется сканером;
  `SelectionOverlay.swift`/`ToolOptionsPresenter.swift` упоминают `ff_*` только в
  комментариях/строках, которые masked-сканер игнорирует. `Features/Inspector/**` уже
  FFI-free. Сканер `xtask ios arch-check` работает по masked-коду (комментарии/строки
  игнорируются) и не считает `ChangeSetProposal` запрещённым токеном `ChangeSet`.
- **Unsafe/границы.** `#![forbid(unsafe_code)]` везде, кроме `fastform-ffi`; `fastform-api` и
  `fastform-math` — `no_std` (`math` без `alloc`); каждая `extern "C"` в `catch_unwind`, паника
  → `Poisoned`; новые коды ошибок не вводятся (0–14). Core зависит только от `api`/`math`;
  `fastform-diagnostics` без UIKit/writer/C ABI; crash log — только локально, без сети/PII.
- **Один writer на файл/зону.** Зоны зафиксированы в `design/50 §1.1–1.2` и в этом плане;
  общий worktree: стейджить только свои пути, `verify` гонять в отдельном worktree, после
  коммита проверять, что он не выпал. `lib.rs`: M5a-01 (guard plumbing) → M5a-03 (только
  приватная строка `mod style;`) → M5a-05 (финальная интеграция/exports/версия). Promotion
  `pub(crate)→pub` + `#[unsafe(no_mangle)]` в `tool/edit/brush/style/resource.rs` — только M5a-05.
  `scene.rs`: M5a-01 → M5a-04. `core/edit.rs` и `ffi/edit.rs`: M5a-01 (counter-хелперы/общие) →
  M5a-03 → M5a-04. `resource.rs`: M5a-01 (guard call sites) → M5a-04 (writer/весь файл).
  `core/apply.rs`: M5a-01 → M5a-02 → M5a-03 (строго последовательно). `api/cbor/container.rs`:
  M5a-01 (новая `commit`-запись) → M5a-04 (re-record). `Cargo.lock`: изменения M5a-01/M5a-09/
  M5b-01 перегенерируются `cargo` поверх HEAD и коммитятся сериализованно (один writer, без
  ручного merge; `cargo check --workspace --all-targets --locked`). `.config/test-manifest.toml`:
  коммиты сериализованы — M5a-09 после M5a-06 (Task 5 → Task 8), M5b-01/M5b-02/M5b-04
  последовательно.
  `contracts/wit/**` — только M5a-02; `contracts/ui/**` и descriptor goldens — только M5a-07;
  `xtask/src/codegen.rs` — M5a-07 → M5b-01; `golden/documents/**`, `golden/inputs/**`,
  `golden/manifest.blake3`, `reports/ios/golden-bless.json`, `canvas-golden-ios.json` — только
  человек (M5b-H); корневой `golden/README.md` — Task 11 (root doc, исключён из golden compare);
  агентские golden-кандидаты — `reports/rc/golden-candidates/documents/**`.
- **Никаких выдуманных device-чисел.** Host-числа всегда `proxy`; device-артефакты
  (`metrics.csv`, `push.csv`, `rc-size.csv`, `*.trace`, `*.png`, checklist §7.4) — только
  человек; `release-check` отклоняет proxy/simulator/unsigned как device-доказательство.
  Симулятор не заменяет устройство; при отсутствии CoreSimulator runtime Swift unit/XCUITest
  `[Д]` (не заявляются прогнанными).
- **Анти-цели M5.** Swift не строит `ChangeSet`/CBOR/матрицы; prediction не становится
  данными (`finish`/`apply` на scratch запрещён); никаких новых вариантов `Payload`/`Op`/
  `FieldPatch`/`PayloadPatch`, версий контейнера/документа; никаких write-действий store
  (`ff_store_action` нет); никаких секретов/PII/путей/содержимого документа в crash log и
  диагностике; никаких скрытых мутаций документа; никакого снижения гейтов и подмены
  симулятором/proxy.
- **Стоп-правила (`design/50 §1.4`).** Немедленно остановиться и записать в отчёт/M5.md, если:
  нарушен любой pin-порог §2/§14 на устройстве или host-proxy (не маскировать fallback; для
  save/open — ADR; для import — стоп, снижение cap/правил импорта только решением человека);
  test-guard требует `test-change` вне §10.5; нужно изменить `golden/manifest.blake3` или
  canvas golden агентом; нужна платёжная/аккаунтная операция Apple без решения человека или
  изменение scope M5-D15; всплывает неопределённость контракта (WIT/Rust, ABI, UI schema), не
  покрытая `design/50`. Расширение объёма (новый `Op`/`Payload`, изменение `format_version`,
  `ChangeSet.schema`, `boot-report/1`, store-запись, `DocumentQueue`, WASM-тип, сеть) — стоп:
  ADR и решение человека.
- **Коммиты.** Сообщение одной строкой по-русски (Conventional Commits: `test(m5):`,
  `feat(m5):`, `docs(m5):` и т.д.) + trailer `Co-Authored-By: Claude Code
  <noreply@anthropic.com>`. Один WP — серия коммитов `test(...)`/`test-change` → `feat(...)`
  (плюс `docs`/`infra` при необходимости); один коммит меняет только свои пути. Документы/
  отчёты — по-русски; код, комментарии, идентификаторы, команды — по-английски. `Cargo.lock`
  коммитится; сборки с `--locked`.
- **Не трогать.** `design/44`, остальные `design/*` (правки спеки — только человек);
  `design/50` — только зафиксированные в Spec pin review-consistency правки этого ревью;
  `plan/59`, `plan/milestones/{M0..M4}.md` (кроме явного `test-change` M5b-H), `spike/**`,
  `.superpowers/**` правила. `golden/**`: агент не трогает данные/манифест
  (`golden/documents/**`, `golden/inputs/**`, `golden/manifest.blake3`) и `canvas-golden-ios.json`;
  **исключение — корневой `golden/README.md`** (Task 11): `xtask golden compare` хеширует все
  файлы `golden/`, кроме `<root>/README.md` (`ROOT_DOC_NAME`/`is_root_doc` в `xtask/src/golden.rs`);
  вложенные `README.md` (`golden/documents/README.md` и т.п.) остаются golden-данными.

## Agent vs human

| Работа | Кто |
|---|---|
| M5a-01…09, M5b-01…04: Rust/FFI/Swift, тесты, fixtures, golden-кандидаты, документы, `release-check` | агент |
| Host-бенчи/CSV `reports/rc/**`, acceptance probes, `reports/rc/golden-candidates/**`, свод чисел из device-артефактов | агент (всегда `proxy`) |
| Device-прогон W1-A, W8, W4/M4-бюджеты, память/размер, import; `reports/ios/{metrics.csv,push.csv,rc-size.csv,*.trace,*.png}`, device-checklist §7.4 (12/12 + M5-сценарий) | человек `[Д]` |
| Golden bless: canvas (`human_bless: blessed`), перенос `reports/rc/golden-candidates/documents/*` → `golden/documents/`, `GOLDEN_BLESS=human ... golden bless`, tracked `reports/ios/golden-bless.json` | человек `[Д]` |
| Подписи M3/M4 (`status: signed`) или явный отдельный отказ; подтверждение scope M5-D15 в tracked `plan/milestones/M5.md` | человек |
| M5-D7: $99 Apple Developer Program, App Store Connect record, bundle id, cert/profile, TestFlight upload/приёмка, установка на iPad; либо явное подтверждение D7=b | человек |
| Изменение pinned порогов/дефолтов M5-D1…D15 (включая снижение import cap D8) | человек (решение до гейта) |
| Финальная подпись пакета M5 | человек |

## File structure

```text
design/50-m5-release.md                 # spec pin v4 + review-consistency правки (см. Spec pin)
crates/fastform-math/{Cargo.toml,src/lib.rs}  # Task 0: rect_under, distances; proptest dev-dep
crates/fastform-api/{Cargo.toml,src/{lib,docview,geometry,resource,document,patch,brush,tools,test_hooks}.rs}
  src/cbor/{mod,encode,decode}.rs             # Task 0: test-hooks, limits, hash/validate (not-applicable записи)
  src/cbor/container.rs                       # Task 0: новая commit-запись; Task 3: доп. тест + re-record
crates/fastform-core/{Cargo.toml,src/{document,apply,edit,index,tools/{eraser,selection}}.rs}  # apply.rs: Task 0→1→2; edit.rs: 0→2→3
crates/fastform-compose/src/lib.rs      # Task 0: RegistryBrushResolver
Cargo.lock                              # Task 0/8/9: перегенерация + сериализованный коммит (--locked)
crates/fastform-ffi/{Cargo.toml,src/{lib,read,scene,stroke,resource,query,replica,tool,edit,brush,style}.rs}
  tests/{ffi_read,ffi_scene_v2,ffi_tool,ffi_stroke,ffi_abi_v2,ffi_conformance}.rs, tests/c_smoke.c
cbindgen.toml                           # Task 4: root cbindgen config + trailer static_asserts
contracts/{ffi/fastform.h,ui/**,wit/*.wit,schema/crash.json}
crates/fastform-diagnostics/{Cargo.toml,src/{lib,code,validate}.rs,fixtures/*.json}  # Task 9
plugins/brush-eraser/{plugin.toml,src/lib.rs}  # Task 1: 0.2.0
crates/fastform-conformance/{Cargo.toml,src/{lib,rc_bench}.rs,tests/{m4_abi,wit_contract,golden_documents,rc_bench}.rs}
apps/ios/Sources/Shared/{Contracts,Commands,State,FFI,Platform}/**          # Tasks 5, 6, 9, 10 (ExportDocumentSource/Adapter — Task 5)
apps/ios/Sources/Shared/{UI/{Render,Slots},Localization,Diagnostics}/**     # Tasks 6, 9, 10
apps/ios/Sources/{Entities/Tool/{EraserMode,ToolState},Features/**,Screens/**}  # Tasks 5, 6
apps/ios/Tests/{ImportNormalizerTests,ExportTests,ImportTests,UiBindingTests,PredictionTests,EffectAtomicityTests,GestureRouterTests,DescriptorFixturesTests,CommandRouteTests,UiNodeTests,RendererTests,RendererConformanceTests,ConformanceSupport,ToolOptionsTests,EraserTests,InspectorTests,ExportAcceptanceTests,CrashLogTests,AcceptanceProbeTests}.swift
apps/ios/Tests/Conformance/{canvas-golden-ios.json,platform-matrix.json,snapshot-matrix.json,descriptor-goldens/**}
apps/ios/{test-manifest.toml,project.yml,Support/{Info,PrivacyInfo}.plist,README.md}
RELEASING.md, docs/incidents.md, CHANGELOG.md, reports/ios/{README.md,device-checklist.md}
reports/ios/{metrics.csv,push.csv,rc-size.csv,*.trace,*.png,golden-bless.json}  # человек M5b-H
reports/rc/{w2,t0_batch,restyle_replay,preview_replay,import_finish,memory_host}.csv, archive.txt, release-check.txt
reports/rc/golden-candidates/documents/{*.fastform,documents.blake3}  # Task 8
golden/documents/**, golden/manifest.blake3                             # человек M5b-H
 golden/README.md                                                      # Task 11 (root doc; excluded by golden compare)
xtask/{Cargo.toml,src/{test_diff_guard,ios,golden_cross,codegen,lib,main,release_check}.rs}
xtask/tests/{ios_arch,golden_cross,codegen,release_check,milestone_m4,milestone_m5}.rs  # codegen.rs только Task 9
xtask/tests/test_diff_guard.rs          # Task 5 (unlisted tooling; защищён tooling_changes/test-change)
mise.toml                               # Task 12: release-check
plan/milestones/M5.md, plan/milestones/{M3,M4}.md  # Task 11/12/13/14; M3/M4 — человек
tasks/T-0062.md … tasks/T-0076.md, tasks/index.md   # Task 14
.superpowers/sdd/60-m5-release/report.md             # gitignored, Task 14
```

## Review Focus (pre-mortem)

| # | Класс отказа | Механизм + симптом | Где пойман |
|---|---|---|---|
| 1 | **Bounds/двойной transform** | `Document::bounds` без parent-композиции или `scene.rs` применяет child transform дважды; export frame и scene врут для групп/поворотов | Task 0 `document_bounds_composes_parent_transforms`, `document_bounds_does_not_double_apply_child_transform`, `ff_doc_bounds_matches_object_info_bounds_world`, `scene_item_bounds_world_uses_parent_transform_only`; Task 6 `testExportContentFrameUsesWorldBoundsOfGroupedStrokes` |
| 2 | **Дырявый guard сессии** | `tool_active && !allow_poisoned` пропускает save/scene/read/resource-read; writer не блокирует вызовы; мёртвый resource-writer провоцирует UB | Task 0 `active_tool_session_blocks_mutations_save_scene_and_reads_but_allows_pure_reads`; Task 1 `tool_begin_v2_borrows_document_and_blocks_mutations`; Task 3 `resource_add_blocks_doc_calls_while_active`, `tool_session_blocks_resource_add_begin`, `resource_add_abort_and_retired_handles_protocol` |
| 3 | **Split/Mask неоднозначны** | разные модели/координаты; tap в Split режет; `Cut.t` не exact bits; проходы по сэмплам теряют/дублируют индексы | Task 1 `pixel_split_mask_partition_property`, `pixel_split_cut_t_boundary_mapping_is_exact_bits`, `pixel_split_cut_t_rejects_noncanonical_t`, `pixel_split_and_mask_are_distinct_for_crossing_trail`, `pixel_mask_single_tap_covers_samples_within_radius`, `pixel_split_single_tap_is_noop` |
| 4 | **Быстрый trail теряет объекты** | M4 batched probes/AABB не ловят длинный сегмент/большой радиус | Task 1 `pixel_sparse_and_fast_path_does_not_skip_objects`, `pixel_eraser_hit_candidates_use_swept_path_radius` |
| 5 | **Fragment build оставляет мусор** | `alloc_id`/счётчик не восстановлен; лимит посреди мутации; z-order сдвинут | Task 1 `pixel_plan_failed_build_restores_id_counter`, `pixel_eraser_limit_exceeded_leaves_document_unchanged`, `pixel_eraser_limit_atomicity_property`, `pixel_split_preserves_z_order` |
| 6 | **Restyle расходится с кистью/чанкованием** | вызов `BrushStroke::restyle`, fallback 480, один `push` >480; bounds в world вместо parent | Task 0 `replay_stroke_chunks_by_max_samples_per_call`, `replay_stroke_zero_max_samples_per_call_chunks_by_one`, `stroke_push_accepts_large_batch_and_matches_chunked`; Task 2 `restyle_replay_matches_canonical_replay`, `restyle_replay_chunks_at_480_for_pencil_and_1_for_zero_hint`, `restyle_does_not_use_brush_restyle`, `restyle_bounds_parent_space_under_transform` |
| 7 | **Prediction стал данными** | predicted touches попадают в samples/документ/undo; 2000 сэмплов одним push | Task 6 `testPredictedTailNeverEntersSamplesOrDocument`, `testPredictionScratchStrokeIsNeverFinishedOrApplied`, `testPredictionScratchPushAcceptsBatchAbove480`, `testPredictedTailClearedOnLiftAndRebuildMatchesDelivered` |
| 8 | **Restyle стирает extra / Swift собирает CBOR** | Swift шлёт пустой CBOR или кодирует extra | Task 2 `restyle_size_only_preserves_extra_bytes`, `restyle_extra_clear_and_null_preserve_semantics`, `brush_params_load_preserves_extra_and_rejects_bad_schema`; Task 6 `testInspectorRestyleSizeOnlyPreservesExtraAppearance`, `testStrokeStyleAdapterReadsAndDraftsExtra`; Task 5 `testArchCheckAllowsNewFilesAndBlocksFeaturesFFI` |
| 9 | **WIT расходится с Rust** | локальный `tool-error` с payload'ами; package не 1.1.0 | Task 1 `tool_error_wit_matches_rust_contract`, `eraser_wit_matches_rust_contract`, `selection_wit_uses_shared_tool_error`, `wit_package_version_is_1_1_0` |
| 10 | **Двойной BLAKE3/импорт блокирует память** | finish хеширует повторно; копии Vec; 64 МиБ pipeline | Task 0 `resource_add_single_hash_moves_and_is_idempotent`, `resource_format_limits_enforced_in_codec`; Task 3 `resource_add_path_hashes_once`, `resource_add_writer_state_machine_transitions`; Task 6 `testImportMemoryAccountingWithinCap`, `testImportRunsPreprocessingOffMainAndBlocksDocWhileWriting` |
| 11 | **Writer protocol/UB** | `finish(out_id=NULL)` потребляет handle; повторный write/finish на retired; двойной хеш | Task 3 `resource_add_writer_state_machine_transitions`, `resource_add_rejects_bad_args_and_limits`, `resource_add_abort_and_retired_handles_protocol`, `resource_add_poisoned_handle` |
| 12 | **Embedded без poster рисует мусор** | M4 fallback poster→main resource | Task 3 `embedded_without_poster_renders_placeholder_not_texture`, `scene_textures_only_for_referenced_resources`, `insert_embedded_flags_reserved_and_media_validation` |
| 13 | **ABI-пины ломаются раньше/не обновлены** | новые `no_mangle`/`Ff*` до M5a-05; CommandId 46→48 в двух схемах/`codegen.rs`/`CommandRouteTests` 47→49/`ToolOptionsTests` | Task 4 `m4_abi` exact sets + `header_functions_match_exported_ffi_symbols`, `header_types_match_ffi_pod_definitions` (включая opaque `FfResourceAdd`), `api_version_is_three`; Task 6 `CommandId`/`ToolOptions` test-change + `xtask/src/codegen.rs` 48 implementation (`gate-change`); `xtask codegen --check` |
| 14 | **Export 3× падает/OOM** | 24576 px > texture/bitmap limit; рендер до проверки | Task 6 `testExportRejectsRasterSideAboveDeviceLimitAt3x`, `testExportRasterBytesWithinCap`, `testExportFramePixelLimitCheckedBeforeRenderAtAllScales` |
| 15 | **Pencil SDK mismatch** | несуществующий `UIPencilSqueezeAction`; «double-tap уже есть»; host-тест против UIKit-only адаптера | Task 6 `testPencilInteractionAdapterMapsPreferredActionRawValues`, `testDoubleTapRoutingMatchesPreferredAction`, `testSqueezeRespectsPreferredSqueezeAction`, `testBarrelRollHasNoDocumentEffectAndSeamIsExercised` |
| 16 | **Crash log PII/гонки/ложный safe mode** | строки/пути в записи; два writer'а; `backgrounded` не пишется при failed save; marker без документа | Task 9 `crash_record_never_contains_pii_or_paths_all_paths`, `testCrashLogConcurrentWritesAreSerialized`, `testBackgroundAlwaysWritesBackgroundedEvenWhenSaveFails`, `testUncleanMarkerNoDocumentDoesNotCreateRecord`, `testExceptionMarkerIsFixedSizeAndSignalSafe` |
| 17 | **Golden bless неотличим от наличия файлов / кандидаты в `golden/`** | агент кладёт файлы в `golden/` или подделывает bless; `manifest.blake3` без привязки к canvas sha | Task 8 `golden_documents_candidates_are_outside_blessed_tree`, `golden_cross_candidates_use_documents_suite_only`, `golden_cross_documents_suite_requires_human_bless`; Task 12 `release_check_requires_golden_bless_record`, `release_check_requires_human_gates` |
| 18 | **W3 подменён T0-бенчем / scope-дефолты за подпись** | native bench выдан за W3; deferred TestFlight без подтверждения; `.superpowers` как доказательство | Task 12 `release_check_does_not_accept_w3_or_w1ad_proxy`, `release_check_requires_explicit_scope_override_signoff`, `release_check_rejects_silent_testflight_deferral`, `m5_w3_remains_open_and_separate`, `m5_scope_override_recorded_without_claiming_signature` |
| 19 | **Proxy/unsigned выдан за device/подпись** | текстовые проверки без схем/target/codesign | Task 12 `release_check_rejects_proxy_and_simulator_rows`, `release_check_validates_artifact_schemas_per_file`, `release_check_verifies_signed_app_and_rejects_unsigned_strict`, `release_check_unsigned_ci_mode_marks_no_go` |
| 20 | **Тесты M4 ослаблены тихо** | Swift guard не смотрел `apps/ios/test-manifest.toml`; `accepted` вместо `signed` | Task 5 `testSwiftTestDiffGuardRequiresTestChange`; Task 7 `testEraserDefaultsToObjectMode`, замена старых Eraser/Inspector/ToolOptions; Task 12 `release_check_rejects_accepted_status` |

## Pre-flight conflicts

| Пары задач | Общий файл/интерфейс | Producer → consumer | Разрешение |
|---|---|---|---|
| 0 → 1,2,3,8,9 | `docview` хелперы, `math::rect_under`/distances, `BrushResolver`, `replay_stroke`, `Document::add_resource`, guard/DocHandle | 0 → 1–3, 8, 9 | Task 0 владеет; остальные только потребляют; дубли `rect_under`/`rect_aabb`/`transform_rect`/`world_aabb` удалены |
| 0 → 3 | `cbor/container.rs` (новая `commit`-запись, валидация id/размера) | 0 → 3 | Task 0 создаёт запись `commit` (`resource_codec_validates_id_and_size`, red-check+record) и владеет production-кодом; Task 3 последовательно добавляет `resource_id_matches_container_hash_check` отдельным red-коммитом и пере-записывает `red_commit` через `generate`+`record` |
| 0 → 1 → 2 | `core/apply.rs` (инварианты + undo-тесты) | 0 → 1 → 2 | Один файл/одна file-запись: Task 1 не параллелен Task 2; Task 2 стартует после Task 1, пере-записывает `red_commit` из своего red-коммита (`test-change` в HEAD) |
| 1 → 2 | `core/edit.rs`, `ffi/edit.rs` | 1 (только `core/tools/eraser.rs` + `apply.rs`) → 2 (`core/edit.rs`/`ffi/edit.rs` + `apply.rs`) | Task 2 строго после Task 1 (общий `apply.rs` — реальное пересечение); параллельно нельзя; Task 3 после обоих |
| 1,2 → 3 | `core/edit.rs`, `ffi/edit.rs`, `ffi/tool.rs` guard, `ffi/scene.rs`, `cbor/container.rs` | 1/2 → 3 | Task 3 стартует после обоих; `scene.rs` сериализован с Task 0; `container.rs` — `commit`-запись Task 0 |
| 0 → 4; 1,2,3 → 4 | `lib.rs` (`mod style;` — Task 2; guard — Task 0), promotion | 0–3 → 4 | Task 4 промотирует `pub(crate)→pub` + `no_mangle` после owners; `lib.rs` series 0→2→4 |
| 4 → 5 | C ABI v3 / `fastform.h` / Swift FFI bindings | 4 → 5 | Task 5 только после Task 4; Ff* границы в `Shared/FFI` |
| 5 → 6 → 7 | `Shared/Contracts`, presenters/ToolState, тесты; `Features/Export/ExportPresenter.swift` | 5 (move-only `ExportDocumentSource`) → 6 (UI export frame) → 7 | Строго последовательно; `ExportDocumentSource` в `Shared/Contracts`, `FastForm` conformance в `Shared/FFI` (Task 5), затем Task 6 правит ExportPresenter; Swift manifest коммиты 5→6→7 |
| 6 → 7 | `ToolOptionsTests`/`EraserTests`/`InspectorTests` | 6 (image test-change; UI source) → 7 (eraser/inspector test-change) | M5a-07 не редактирует eraser/inspector-тесты; M5a-08 заменяет отдельным `test-change` |
| 6 → 9 | `xtask/src/codegen.rs`; `xtask/tests/codegen.rs` | 6 → 9 | `xtask/src/codegen.rs`: M5a-07 (46→48, implementation) строго до M5b-01 (crash schema); `xtask/tests/codegen.rs` не меняется в Task 6 (unlisted tooling) и изменяется только в Task 9 (`test-change`) |
| 0,8,9 | `Cargo.lock` (общий lock-файл) | 0 → 8/9 (сериализованно) | Task 0 — `proptest` для `fastform-math`; Task 8 — dev-deps `fastform-conformance`; Task 9 — `fastform-diagnostics`/`xtask`; без ручного merge: поздний перегенерирует lock поверх HEAD и проверяет `cargo check --workspace --all-targets --locked` |
| 5 → 8 | `.config/test-manifest.toml` (параллельно Task 5–7 и 8) | 5 → 8 | Task 5 (sha `ios_arch.rs`) и Task 8 (`golden_documents` mark-contract, sha `golden_cross.rs`) не пишут манифест параллельно: коммит манифеста Task 8 — после Task 5 (код Task 8 может разрабатываться параллельно; regenerate поверх HEAD, ручной merge запрещён) |
| 8 → 10 | `fastform-conformance/Cargo.toml` dev-deps, `Cargo.lock` | 8 → 10 | Task 8 владеет dev-deps (`fastform-ffi`, `fastform-plugin-brush-eraser`) и lock; Task 10 использует |
| 9 → 10 | `apps/ios/test-manifest.toml` (Swift test-guard) | 9 → 10 | Task 10 добавляет `[[test]]`/делает `--record` только после Task 9: Swift-манифест строго `5→6→7→9→10→13`; Rust host-бенчи могут разрабатываться параллельно, но Swift-манифест — после Task 9 |
| 9,10 → 11 | `plan/milestones/M5.md`, docs | 9/10 → 11 | Task 11 создаёт черновик/документы; Task 12 обновляет числа/ссылки; M5b-H человек; Task 14 финализирует |
| 11 → 12 | `M5.md`, release-check schemas | 11 → 12 | Task 12 валидирует схемы артефактов; требует существующий M5.md |
| 9,10,11,7,8 → 12 | `xtask/src/{lib,main}.rs`, `mise.toml`, `xtask/tests/{release_check,milestone_m5}.rs` | все → 12 | Task 12 — единственный writer `lib.rs`/`main.rs`/`release_check.rs`/`mise.toml`; последний перед M5b-H |
| 7,8,10,11,12 → 13 | `ExportAcceptanceTests`, `RendererConformanceTests`, `milestone_m4/m5`, `golden/**`, manifest, device-артефакты | 7/8/10/11/12 → 13 | M5b-H человек + агентские `test-change`; Swift manifest последний writer — M5b-H; device-протокол опирается на Task 10 |
| все → 14 | `M5.md`, `tasks/T-0062…T-0076.md`, `tasks/index.md`, report | все → 14 | Task 14 — финальный пакет; код не меняет |

## Task map

| Task | WP | T-ID | Содержание | Зависит от |
|---|---|---|---|---|
| 0 | M5a-01 | T-0062 | Ядро/хелперы: world bounds, math, BrushResolver, replay/chunking, инварианты стиля, лимиты ресурсов, `add_resource` + test-hooks, guard split/DocHandle | — |
| 1 | M5a-02 | T-0063 | Пиксельный ластик Split/Mask, swept hit-test, `Eraser` trait, `brush-eraser 0.2.0`, WIT 1.1.0, `ff_tool_begin_v2` | 0 |
| 2 | M5a-03 | T-0064 | Restyle: `edit_restyle`, `ff_edit_restyle`, `ff_doc_stroke_style`, `ff_brush_params_load`, `style.rs` | 0,1 |
| 3 | M5a-04 | T-0065 | Ресурсы/вставка: `ff_resource_add_*`, `ff_edit_insert_{image,embedded}`, scene poster/placeholder, textures referenced | 0,1,2 |
| 4 | M5a-05 | T-0066 | FFI-интеграция/ABI v3: promotion, exports, `FF_API_VERSION=3`, header, c_smoke, ABI-пины | 0,1,2,3 |
| 5 | M5a-06 | T-0067 | Swift contracts/FFI: DTO, CommandId 48 source, protocols/adapters, normalizer, arch-check/test-diff-guard | 4 |
| 6 | M5a-07 | T-0068 | UI: bindings, presenters, export frame, inspector, eraser UI, import, Pencil adapter/events, fixtures/schemas/goldens, codegen 48 | 5 |
| 7 | M5a-08 | T-0069 | Swift test-change: Eraser/Inspector/ToolOptions eraser + bless pin | 6 |
| 8 | M5a-09 | T-0070 | Golden-документы D1–D3: кандидаты вне `golden/`, `golden-cross --suite documents`, `golden_documents`, dev-deps | 1,2,3,4; 5 (`.config/test-manifest.toml`/`Cargo.lock` — сериализованный коммит после Task 5; код можно вести параллельно 5–7) |
| 9 | M5b-01 | T-0071 | Crash log: `fastform-diagnostics`, `crash.json`, Swift writer/marker/metrics/exception, тесты | 0; codegen после 6 |
| 10 | M5b-02 | T-0072 | Host-бенчи/CSV, acceptance probes/signposts/push CSV, Swift probe tests | 5,6,8,9 |
| 11 | M5b-03 | T-0073 | Документы/упаковка: RELEASING, incidents, CHANGELOG, PrivacyInfo, 0.5.0, README/checklist, M5.md draft+scope section | 9,10 |
| 12 | M5b-04 | T-0074 | `xtask release-check`, `mise`, `milestone_m5`, схемы артефактов, `lib/main` wiring, M5.md числа/ссылки | 7,8,9,10,11 |
| 13 | M5b-H | T-0075 | Человеческие гейты: device-прогон/артефакты, golden/canvas bless, подписи M3/M4, M5-D15/D7, go/no-go, follow-up `test-change` | 7,8,10,11,12 |
| 14 | пакет | T-0076 | Финал: `plan/milestones/M5.md` (review), `tasks/T-0062…T-0076.md`, index, отчёт, финальные гейты | все |

---

### Task 0 (WP M5a-01, T-0062): Ядро и общие Rust-хелперы

Закрывает world-bounds без двойного transform, инварианты стиля/bounds, format-лимиты
ресурсов, `Document::add_resource` (один BLAKE3), `BrushResolver`, общий `replay_stroke`,
чанкование `ff_stroke_push`, guard split `with_doc`/`DocHandle` и удаление дублей матриц.

**Files:**
- Modify: `crates/fastform-math/src/lib.rs` — `rect_under`, `point_segment_distance`,
  `segment_segment_distance`; unit/property/golden-биты (proptest — dev-only, не входит в
  `no_std`-сборку библиотеки).
- Modify: `crates/fastform-math/Cargo.toml` — dev-dependency
  `proptest = { version = "1", default-features = false, features = ["std"] }` (как в
  `fastform-api`/`fastform-core`); `Cargo.lock` обновляется для `fastform-math` и коммитится
  в Task 0 (сериализованный писатель lock; проверка `cargo check --workspace --all-targets
  --locked`).
- Modify: `crates/fastform-api/src/lib.rs` — экспорт `parent_world_for`, `world_transform_for`,
  `rect_under` (через math), `BrushResolver`, `replay_stroke`, `replay_chunk_size`,
  `MAX_STYLE_SIZE`, `MAX_RESOURCE_BYTES`, `MAX_DOCUMENT_BYTES`, `MAX_RESOURCE_ADD_BYTES`,
  `ResourceId::of_bytes`; `#[cfg(feature = "test-hooks")] pub mod test_hooks;`.
- Create: `crates/fastform-api/src/test_hooks.rs` — `no_std` атомарный счётчик
  `reset_hash_count()`, `hash_count() -> u64`; инкремент только под `cfg(feature =
  "test-hooks")` из `ResourceId::of_bytes`.
- Modify: `crates/fastform-api/Cargo.toml` — `[features] test-hooks = []` (off по умолчанию).
- Modify: `crates/fastform-api/src/{docview,geometry,resource,document,patch,brush}.rs` —
  `parent_world_for(doc: &dyn DocView, id: ObjId) -> Mat2x3`,
  `world_transform_for(doc, id) = parent_world_for(doc,id).compose(record.transform)`;
  `MAX_STYLE_SIZE = 1024.0`; `ResourceId::of_bytes(&[u8]) -> ResourceId` (BLAKE3) и лимиты;
  `BrushResolver`, `replay_chunk_size`, `replay_stroke`.
- Modify: `crates/fastform-api/src/cbor/{mod,encode,decode,container}.rs` — проверки
  `MAX_RESOURCE_BYTES` (2 ГиБ), `MAX_DOCUMENT_BYTES` (8 ГиБ), `MAX_RESOURCES` (4096),
  уникальность id, `meta.size == len`, `id == BLAKE3(bytes)`, `media_type` валиден,
  `uncompressed_len <= MAX_RESOURCE_BYTES`; без аллокации 2 ГиБ заранее; `resource_digest`
  делегирует `ResourceId::of_bytes` (один алгоритм/один счётчик). **`container.rs` не в
  манифесте и не имеет тестов**: Task 0 добавляет в него `resource_codec_validates_id_and_size`
  → новая `red_status = "commit"` запись (red-check + `record` в Task 0).
- Modify: `crates/fastform-core/src/document.rs` — `bounds()` = union
  `rect_under(parent_world_for(doc,id), record.bounds)` (собственный `record.transform` не
  применяется); `Document::add_resource(media_type, bytes: Vec<u8>) ->
  Result<ResourceId, ApplyError>` (move Vec, один BLAKE3, идемпотентность, проверки лимитов,
  generation/lamport/history не меняются); убрать локальный `world_aabb`/дубли.
- Modify: `crates/fastform-core/src/apply.rs` — `validate_style`/`validate_record` для
  `Op::Add`/`Op::Modify` (включая сырой `ff_doc_apply`): `size` finite `0 < size <= 1024`,
  `opacity` finite `[0,1]`, `extra <= 4096` (пустой или canonical CBOR: decode→re-encode
  байт-в-байт), bounds finite `w,h >= 0`, центры сэмплов Stroke после `record.transform` в
  parent-space лежат в `record.bounds` (точное `<=`); Image/Embedded `w,h > 0`,
  `natural[0..2] in 1..=65535`; legacy-терпимость decode/encode сохраняется. Файл — новая
  `commit`-запись Task 0; далее строго последовательно `apply.rs` → Task 1 (pixel-undo) →
  Task 2 (restyle-undo).
- Modify: `crates/fastform-core/src/edit.rs` — использовать `fastform_math::rect_under`
  (удалить дубль); `local_actor_counter`/`restore_local_actor_counter` сделать `pub(crate)`.
- Modify: `crates/fastform-core/src/index.rs` — удалить `rect_aabb` (делегировать/удалить).
- Modify: `crates/fastform-core/src/tools/selection.rs` — переписать `collect`/`topmost_visit`
  на `parent_world_for`/`rect_under`; удалить дубль `rect_under`.
- Modify: `crates/fastform-core/Cargo.toml` — dev-dependency
  `fastform-api = { version = "0.1.0", path = "../fastform-api", features = ["test-hooks"] }`.
- Modify: `crates/fastform-compose/src/lib.rs` — `RegistryBrushResolver` (проверяет
  `brush_engine(PluginIdRef(brush.id.as_str()))` и `brush_version(id) == brush.version`).
- Modify: `crates/fastform-ffi/src/lib.rs` — **только** guard plumbing: раздельные
  `allow_poisoned`, `tool_active`, `resource_active` в `with_doc`/`DocHandle`;
  `DocHandle { resource_active: bool, retired_resource_writers: Vec<Box<dyn std::any::Any>> }`
  (тип-agnostic хранение); call sites save/apply/undo/redo; **без** exports, `mod style`,
  `FF_API_VERSION`. Сохранить совместимую внутреннюю обёртку с сигнатурой `(doc,
  allow_poisoned, body)` для существующих вызовов `edit.rs`/`tool.rs` (политика = mutation:
  блокирует активную сессию и poisoned), чтобы не трогать их в Task 0.
- Modify: `crates/fastform-ffi/src/read.rs` — guard call sites (`ff_doc_object_info(s)`,
  `ff_doc_children`, `selection_bounds`, `history` — чистые чтения по §3.2; `hit_test` —
  блокируется активной сессией), `bounds_world` через `parent_world_for`.
- Modify: `crates/fastform-ffi/src/scene.rs` — `bounds_world = rect_under(parent_world_for(doc,
  id), record.bounds)`; `world_transform_for` для геометрии штриха; `replay_stroke`;
  удалить `transform_rect`; guard call sites `ff_scene_build*`/`dirty`/`invalidate`.
- Modify: `crates/fastform-ffi/src/stroke.rs` — чанкованный `ff_stroke_push`
  (`replay_chunk_size(engine.cost_hint()) = max_samples_per_call.max(1)`, `last_push_ns` на
  весь вызов FFI, flush = отдельный `push(&[])`); resource-writer guard на `ff_stroke_finish`.
- Modify: `crates/fastform-ffi/src/resource.rs` — **только** guard call sites
  `ff_resource_meta`/`ff_resource_read` (активная сессия → `Protocol`).
- Modify: `crates/fastform-ffi/src/query.rs`, `replica.rs` — адаптация к guard-политике:
  `ff_doc_query`/`ff_doc_replica` — чистые чтения (разрешены при активной сессии),
  `ff_doc_clone` — блокируется активной сессией.
- Tests: inline `crates/fastform-api/src/brush.rs`, `crates/fastform-math/src/lib.rs`,
  `crates/fastform-api/src/cbor/{encode,decode,container}.rs` (`container.rs` — новая
  `commit`-запись), `crates/fastform-core/src/{document,apply}.rs`,
  `crates/fastform-compose/src/lib.rs`, `crates/fastform-ffi/src/stroke.rs`; integration
  `crates/fastform-ffi/tests/{ffi_read,ffi_scene_v2,ffi_tool,ffi_stroke}.rs`; manifests.

**Interfaces (exact):**

```rust
// fastform-api::docview
pub fn parent_world_for(doc: &dyn DocView, id: ObjId) -> Mat2x3;
pub fn world_transform_for(doc: &dyn DocView, id: ObjId) -> Mat2x3;
// fastform-math
pub fn rect_under(matrix: Mat2x3, rect: Rect) -> Rect;
pub fn point_segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32;
pub fn segment_segment_distance(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32;
// fastform-api::brush
pub trait BrushResolver {
    fn resolves(&self, brush: &PluginRef) -> bool;
}
impl<F: Fn(&PluginRef) -> bool> BrushResolver for F { /* ... */ }
pub fn replay_chunk_size(cost_hint: CostHint) -> usize {
    usize::try_from(cost_hint.max_samples_per_call).unwrap_or(usize::MAX).max(1)
}
pub fn replay_stroke(engine: &dyn BrushEngine, params: BrushParams<'_>, seed: u64,
                     samples: &[Sample], vertices: &mut GeometryBuf)
    -> Result<BrushResult, BrushError>;
// fastform-api::resource
pub const MAX_RESOURCE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_DOCUMENT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const MAX_RESOURCE_ADD_BYTES: u64 = 64 * 1024 * 1024;
impl ResourceId { pub fn of_bytes(bytes: &[u8]) -> Self; }
// fastform-core::Document
pub fn bounds(&self) -> Option<Rect>;
pub fn add_resource(&mut self, media_type: MediaType, bytes: Vec<u8>)
    -> Result<ResourceId, ApplyError>;
```

- `replay_stroke`: `create` → `samples.chunks(replay_chunk_size(engine.cost_hint()))` (`push`)
  → `push(&[], buf)` (flush) → `finish`; при ошибке `stroke.abort()` и вернуть ошибку
  (включая `BufferFull(required)`). Никакого отдельного «480 fallback»: `0 → 1`, pencil `480`.
- `Document::add_resource`: дубликат id с теми же `media_type`/`size` → `Ok(id)` (входящий
  Vec дропается без копии); тот же id с другим `media_type` → `InvalidArgument`; пустой →
  `InvalidArgument`; `> MAX_RESOURCE_BYTES`, `resources.len() == 4096`, суммарный размер
  `> MAX_DOCUMENT_BYTES` → `LimitExceeded`; метаданные выводятся из аргументов/байт;
  generation/lamport/frontier/history/undo depth не меняются.
- Guard-политики (`design/50 §3.2`): при активной `FfTool`-сессии `Protocol` для второго
  `ff_tool_begin*`/apply/undo/redo/edit-конструкторов/`ff_edit_commit`/`ff_stroke_finish`/save/
  scene/hit_test/clone/resource_meta/read; `ff_resource_add_begin` появится только в Task 3 и
  там блокируется активной tool-сессией (тест Task 3); `resource_active`-флаг в `DocHandle`
  в Task 0 вводится, но взводится только writer'ом Task 3; чистые чтения
  (`generation`, `object_count`, `bounds`, `history`, `object_info(s)`, `children`,
  `selection_bounds`, `query`, `replica`) разрешены; `ff_tool_update/end/cancel/geometry` — для
  собственного хендла. При активном writer'е: `Protocol` для всех status-вызовов
  `FfDoc*`/`FfEdit*`/`FfTool*`/`ff_stroke_finish`/`ff_resource_meta/read`/`ff_scene_*`, кроме
  writer'а и чистых чтений `generation`/`object_count`. Paника → `Poisoned`.
- `MAX_OPAQUE_BYTES = 4096`, `MAX_CHANGESET_BYTES = 1 МиБ`, `MAX_OPS = 4096`, `MAX_OBJECTS = 1_000_000`,
  `MAX_PATCH_FIELDS = 16` — без изменений.

**Named tests and assertions (19 + 1 alias):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `document_bounds_composes_parent_transforms` | `crates/fastform-core/src/document.rs` | core | M4: union сырых parent bounds | union world AABB совпадает с `ff_doc_object_info.bounds_world` для translate/rotate/non-uniform scale/вложенной группы |
| `document_bounds_does_not_double_apply_child_transform` | `crates/fastform-core/src/document.rs` | core | M4/v2: двойной transform | identity-parent + не-identity child `record.transform`: world AABB = parent-space `record.bounds`; с поворотом родителя — `rect_under(parent_world, bounds)` |
| `ff_doc_bounds_matches_object_info_bounds_world` | `crates/fastform-ffi/tests/ffi_read.rs` | ffi | M4 расхождение | `ff_doc_bounds` = union world AABB из `ff_doc_object_info.bounds_world`; `ff_doc_bounds` в `lib.rs` не редактируется |
| `scene_item_bounds_world_uses_parent_transform_only` | `crates/fastform-ffi/tests/ffi_scene_v2.rs` | ffi | M4/v2 двойной transform | `FfSceneItem.bounds_world` без собственного transform ребёнка; эквивалент `rect_under(parent_world_for, record.bounds)` |
| `active_tool_session_blocks_mutations_save_scene_and_reads_but_allows_pure_reads` | `crates/fastform-ffi/tests/ffi_tool.rs` | ffi | M4: `tool_active && !allow_poisoned` пропускал save/scene/read/resource-read | во время M4 `ff_tool_begin`: apply/undo/redo/save/scene_build*/dirty/invalidate/hit_test/clone/resource_meta/read → `Protocol`; generation/object_count/bounds/history/object_info(s)/children/selection_bounds/query/replica → `Ok`/значение без мутации; `ff_resource_add_begin` здесь не вызывается (символ появится в Task 3; покрыто в Task 3: `tool_session_blocks_resource_add_begin`) |
| `rect_under_and_segment_distance_are_deterministic` | `crates/fastform-math/src/lib.rs` | unit/prop | функций нет | одинаковые биты на x86_64/aarch64/wasm32; нулевые сегменты → точечный тест; без деления на ноль/fma; дублей `rect_under`/`rect_aabb`/`transform_rect`/`world_aabb` нет (удалены/делегируют) |
| `raw_apply_rejects_invalid_style_and_bounds` | `crates/fastform-core/src/apply.rs` | core | M4 пропускает size<=0/NaN/opacity>1/не-canonical extra/bounds вне сэмплов | `InvalidArgument`/`LimitExceeded` до мутации; generation/документ не изменены; покрывает `Add` и `Modify` |
| `restyle_raw_apply_rejects_invalid_style` (alias) | `crates/fastform-core/src/apply.rs` | core (alias) | — | алиас-набор кейсов к `raw_apply_rejects_invalid_style_and_bounds` (size/opacity/extra/bounds для restyle); отдельного тела нет |
| `legacy_document_with_loose_bounds_still_roundtrips` | `crates/fastform-core/src/document.rs` | core | — | decode/encode M4-документа с loose bounds не ломается; `save→open→save` байт-в-байт |
| `resource_format_limits_enforced_in_codec` | `crates/fastform-api/src/cbor/{encode,decode}.rs` | api | M4: 2 ГиБ/8 ГиБ не проверяются | >2 ГиБ ресурс, >8 ГиБ документ, >4096 ресурсов, дубликаты, неверный size/media → `LimitExceeded`/`Malformed` без аллокации 2 ГиБ и частичной записи |
| `resource_codec_validates_id_and_size` | `crates/fastform-api/src/cbor/{container,decode}.rs` (`container.rs` — новая `commit`-запись; `decode.rs` — существующая `not-applicable`) | api | decoder не проверяет size/дубликаты | `id != BLAKE3(bytes)` или `size != len(bytes)` или дубликат id/чанка → `Malformed` |
| `resource_add_single_hash_moves_and_is_idempotent` | `crates/fastform-core/src/document.rs` | core | метода нет | id = BLAKE3(bytes); повтор того же контента → тот же id без дубля; Vec перемещён (без копии); возвращает `ResourceId` |
| `resource_add_rejects_media_conflict_and_limits` | `crates/fastform-core/src/document.rs` | core | метода нет | тот же id с другим media_type → `InvalidArgument`; 4097-й ресурс/превышение лимита → `LimitExceeded`; пустой → `InvalidArgument` |
| `resource_add_does_not_change_generation_or_history` | `crates/fastform-core/src/document.rs` | core | метода нет | generation/lamport/frontier/undo depth не меняются |
| `brush_resolver_matches_exact_id_and_version` | `crates/fastform-compose/src/lib.rs` | unit | трейта/резолвера нет | `RegistryBrushResolver` true для зарегистрированной кисти с её версией; false для чужой версии/неизвестного id; fake-closure резолвер работает в core |
| `replay_stroke_chunks_by_max_samples_per_call` | `crates/fastform-api/src/brush.rs` | unit | helper нет; push не чанкует | fake brush `max_samples_per_call=2`, 5 сэмплов → вызовы `[2,2,1]` + flush `[]` + finish; bounds возвращён |
| `replay_stroke_zero_max_samples_per_call_chunks_by_one` | `crates/fastform-api/src/brush.rs` | unit | helper нет/fallback 480 | fake brush `0`: 3 вызова по 1 + flush; ни один вызов не превышает объявленный max |
| `replay_stroke_flushes_and_aborts_on_error` | `crates/fastform-api/src/brush.rs` | unit | helper нет | ошибка push → `abort` вызван, `finish` нет; `BufferFull(required)` проброшен для retry |
| `stroke_push_chunks_at_max_samples_per_call` | `crates/fastform-ffi/src/stroke.rs` | ffi/unit | M4: один push на весь batch | 1000 сэмплов через `ff_stroke_push` = чанки ≤480; геометрия совпадает с ручным чанкованием; `ff_stroke_flush` — отдельный `push(&[])` |
| `stroke_push_accepts_large_batch_and_matches_chunked` | `crates/fastform-ffi/tests/ffi_stroke.rs` | ffi | M4 | 2000 сэмплов (prediction cap) без ошибки; байты геометрии совпадают с ручным чанкованием |

- [ ] **Step 1: Red-only commit (stub + named tests, `--no-verify`)** Добавить компилируемые stub-сигнатуры (возврат `Err(Unsupported)`/пустых значений, без `unimplemented!`, ломающего type-check) и все named тесты: inline в `crates/fastform-core/src/{document,apply}.rs`, `crates/fastform-api/src/brush.rs`, `crates/fastform-api/src/cbor/{encode,decode,container}.rs` (`container.rs` — новый тестовый файл и новая `commit`-запись), `crates/fastform-math/src/lib.rs`, `crates/fastform-compose/src/lib.rs`, `crates/fastform-ffi/src/stroke.rs`; новые `#[test]` в существующих `crates/fastform-ffi/tests/{ffi_read,ffi_scene_v2,ffi_tool,ffi_stroke}.rs`. Добавить dev-dep `proptest` в `crates/fastform-math/Cargo.toml` (нужен для компиляции red-тестов). `cargo fmt --all`. Застейджить **только** stub+tests+`fastform-math/Cargo.toml` (`.config/test-manifest.toml` и `Cargo.lock` не стейджить!) и закоммитить `git commit --no-verify -m "test(m5): red — ядро, bounds, ресурсы и guard"`; запомнить `<red-sha>`. (Единственный разрешённый bypass; see Global Constraints.)

- [ ] **Step 2: Red evidence + manifest (до реализации)** `cargo nextest run -p fastform-math -p fastform-api -p fastform-core -p fastform-compose -p fastform-ffi` → поведенческие FAIL по новым тестам (не ошибка компиляции). Пока рабочее дерево равно red-блоба: для каждого затронутого продуктового файла (включая новые file-записи `core/{document,apply}.rs`, `api/src/brush.rs`, `api/src/cbor/container.rs`, `compose/src/lib.rs`, и существующие `not-applicable` записи) выполнить `cargo run -q -p xtask -- red-check --test <path> --parent <red-sha> --out target/red/<name>.json` → `accepted: true`; затем `cargo run -q -p xtask -- test-manifest generate`; затем `cargo run -q -p xtask -- test-manifest record --test <path> --evidence target/red/<name>.json` **только** для новых записей с `red_status = "commit"` и пустым `red_commit` — `core/{document,apply}.rs`, `api/src/brush.rs`, `api/src/cbor/container.rs`, `compose/src/lib.rs` (для существующих `not-applicable` — `api/cbor/{encode,decode}`, `math/lib`, `ffi/stroke`, `ffi/tests/*` — `record` не вызывать; `generate` обновит sha).

- [ ] **Step 3: Implement** Хелперы в порядке: `fastform-math` → `api::docview`/`brush`/`resource`/cbor → `core/document`/`apply`/`edit`/`index`/`selection` → `compose::RegistryBrushResolver` → `ffi` guard/bounds/replay/chunking. Удалить дубли `rect_under`/`rect_aabb`/`transform_rect`/`world_aabb`. `with_doc` guard split без изменения `FF_API_VERSION` и без новых экспортов. `cargo metadata`/`cargo check -p fastform-math --tests` обновляет `Cargo.lock` для `proptest`; `Cargo.lock` коммитится с `feat` (сериализованный lock-writer).

- [ ] **Step 4: Verify (pre-commit)** `cargo run -q -p xtask -- test-manifest generate` (refresh sha256 конечных файлов, сохраняя `red_commit`), `cargo run -q -p xtask -- test-manifest check`; `cargo nextest run -p fastform-math -p fastform-api -p fastform-core -p fastform-compose -p fastform-ffi` → PASS; `cargo check --workspace --all-targets --locked` → PASS (lock обновлён и застейджен); `cargo test -p fastform-conformance --test m4_abi` → зелёный (M4-набор не изменился); `git add` кода+`Cargo.lock`+`.config/test-manifest.toml`; `mise run verify` (L1 проходит со staged-манифестом); `mise run verify-l2` (предпроверка; финальный HEAD-гейт — в Step 6).

- [ ] **Step 5: Commit** `test(m5): red — ядро, bounds, ресурсы и guard` (red-only, `--no-verify`) + `feat(m5): world-bounds, общие хелперы, лимиты ресурсов и guard split (test-change)` — финальный HEAD-коммит содержит `test-change` (меняются записанные unit-файлы/integration-тесты относительно не-bootstrap базы) и staged `.config/test-manifest.toml`+`Cargo.lock`; сообщения одной строкой + `Co-Authored-By`.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; если HEAD-сообщению не хватает `test-change` (или `gate-change`, если HEAD меняет `.config/policy.blake3`) — `git commit --amend` и повторить проверки.

**High-stakes / risks / rollback:** world-bounds формула и guard-политика — контракт для
всех последующих WP; ошибка даёт двойной transform или дырявый guard. Откат — только
переделкой до Task 1; после Task 1 формула не дублируется. `test-hooks` — dev-only feature,
не попадает в прод-сборку. Не добавлять C-символы и не менять `FF_API_VERSION`.

---

### Task 1 (WP M5a-02, T-0063): Пиксельный ластик `Split`/`Mask` и `ff_tool_begin_v2`

**Files:**
- Modify: `crates/fastform-api/src/tools.rs` — default-методы `Eraser::supports_pixel` и
  `Eraser::plan_pixel`; типы `Cut`/`Range`/`EraseMode`/`EraseOp` (существующие).
- Modify: `crates/fastform-core/src/tools/eraser.rs` — swept hit-test, `pixel_hits`,
  `plan_pixel_to_change_set(doc, plan, mode, brushes)`, `EraserSession` с `&dyn BrushResolver`,
  фрагменты/z-order/counter restore.
- Modify: `plugins/brush-eraser/**` (`plugin.toml` version `0.2.0`, `src/lib.rs`
  `supports_pixel`/`plan_pixel`, `Cargo.toml` при необходимости зависимость `fastform-math`).
- Modify: `contracts/wit/*.wit` (все 7: package `1.1.0`; `document.wit` — общий
  `types.tool-error`; `eraser.wit`; `selection.wit` — удалить локальный `tool-error` и
  импортировать общий; `brush.wit`, `host.wit`, `panel.wit`, `import-export.wit` — только
  package-версия).
- Modify: `crates/fastform-ffi/src/tool.rs` — `FfToolParamsV2` (32 B, align 4),
  `ff_tool_begin_v2`, накопление пути/hits, `end_failed`, guard `resource_active`/`tool_active`,
  `pub(crate) unsafe extern "C"` **без** `#[unsafe(no_mangle)]`; module-local `#[cfg(test)]`.
- Modify: `crates/fastform-ffi/src/lib.rs` — **не** трогать (кроме ничего; `mod tool;` уже есть).
- Create: `crates/fastform-conformance/tests/wit_contract.rs` — WIT↔Rust контрактные тесты
  (`tooling: M5 WIT contract`).
- Tests: inline `crates/fastform-core/src/tools/eraser.rs`, `crates/fastform-core/src/apply.rs`
  (pixel-undo тесты; файл — `commit`-запись Task 0, Task 1 пере-записывает `red_commit` из
  своего red-коммита; Task 2 идёт после Task 1), `crates/fastform-api/src/tools.rs`,
  `crates/fastform-ffi/src/tool.rs`, `plugins/brush-eraser/src/lib.rs`;
  `crates/fastform-conformance/tests/wit_contract.rs`; manifests.

**Interfaces (exact):**

```rust
pub trait Eraser: Send + Sync + 'static {
    fn id(&self) -> EraserId;
    fn hit_test(&self, doc: &dyn DocView, probe: Probe) -> Vec<Hit>;
    fn plan(&self, hits: &[Hit], mode: EraseMode) -> EditPlan;
    fn supports_pixel(&self, mode: EraseMode) -> bool { false }
    fn plan_pixel(&self, doc: &dyn DocView, hits: &[Hit], path: &[Sample],
                  mode: EraseMode, radius: f32) -> Result<EditPlan, ToolError> {
        let _ = (doc, hits, path, mode, radius);
        Err(ToolError::Unsupported)
    }
}
```

```c
typedef struct FfToolParamsV2 {
    uint32_t struct_version;   /* 1 */
    uint32_t selection_mode;   /* FfSelectMode; eraser -> 0 */
    uint32_t eraser_mode;      /* 0 object | 1 split | 2 mask */
    float    eraser_strength;  /* pixel: 1.0±0.001; object: 0.0 */
    float    eraser_radius;    /* pixel: 0 -> 8.0, иначе [0.5,128] pt; object/selection: 0.0 */
    float    tolerance;        /* selection/object: 0 -> 8.0, (0,128] pt; pixel: 0.0 */
    uint32_t reserved[2];      /* 0,0 */
} FfToolParamsV2;              /* 32 bytes, align 4 */

FfStatus ff_tool_begin_v2(FfDoc* doc, enum FfToolKind kind,
                          const FfToolParamsV2* params, FfTool** out);
```

- Модель (`design/50 §5.1`): world-space coverage; `W = world_transform_for(doc,id)`,
  `world_scale = max(||(a,c)||, ||(b,d)||)` через `Vec2::length()`;
  `r = eraser_radius + 0.5 * style.size * world_scale`; `W` non-finite или `world_scale == 0`
  → цель пропускается. `Mask`: сэмпл покрыт, если `min` по сегментам пути
  `point_segment_distance(world(sample_i), seg) <= r` (путь из 1 точки — точечная дистанция);
  удалить покрытые индексы, фрагменты — максимальные непрерывные пробеги непокрытых `[a,b)`;
  полное покрытие → только `Op::Remove`. `Split`: сегмент `i` разрезан, если `segment_segment_distance
  <= r`; сэмплы не удаляются, границы `k = i + 1`, `t_k = (k as f32)/((n-1) as f32)` exact
  bits, дубликаты схлопываются побитово, сортировка по `k`, фрагменты `[0,k1)…[km,n)`;
  `n < 2` или `path.len() < 2` или нет разрезов → no-op. Hard erase: `strength` non-finite или
  вне `[0,1]` → `InvalidArgument`; не `1.0±0.001` → `Unsupported`.
- Валидация `ff_tool_begin_v2` до handle: `params/out != null`, `struct_version == 1`,
  `reserved == [0,0]`; selection: `eraser_mode == 0`, strength/radius 0, валидный
  `selection_mode`, `tolerance` finite `0→8.0` иначе `(0,128]` (отрицательное/NaN/Inf/>128 →
  `InvalidArgument`); object: `selection_mode == 0`, strength/radius 0, `tolerance` так же;
  pixel (mode 1/2): `selection_mode == 0`, `tolerance == 0.0` точно, radius finite `0→8.0`
  иначе `[0.5,128]`, strength non-finite/вне `[0,1]` → `InvalidArgument`, не `1.0±0.001` →
  `Unsupported`, `supports_pixel(mode) == false` → `Unsupported`; `eraser_mode >= 3` →
  `InvalidArgument`; `ff_tool_begin` (M4) не меняется (`eraser_mode != 0` → `InvalidArgument`).
- Лимиты (`§5.6`): путь ≤4096 сэмплов (`MAX_PIXEL_PATH`); hits cap 256, topmost-first
  (`(pos, actor, counter)`, обратный порядок отрисовки); >256 hits → `ff_tool_end` `LimitExceeded`;
  ≤256 cuts/ranges на штрих; ≤64 фрагментов на объект; ≤256 объектов на жест; ChangeSet ≤4096
  ops/1 МиБ. Ошибка `update` атомарна: путь/hits не меняются, preview `valid = 0`.
- `ff_tool_end`: size-query (`cs == NULL`/`cap < needed`) → `BufferFull` + `written=required`,
  хендл жив; успех пишет CBOR, потребляет; ошибка планирования/построения ставит
  `end_failed = true` (`written = 0`, хендл только для `ff_tool_cancel`; update/end/geometry
  после → `Protocol`). `ff_tool_cancel` потребляет из Active/`end_failed`, повторный на
  retired — no-op. `out_selection` для eraser опционален (non-null → пустая `FfSelection`).
- WIT: `variant tool-error { invalid-argument, limit-exceeded, unsupported, internal }`;
  `eraser.wit`: `use types.{obj-id, sample, tool-error}; use document.{document-view}`,
  `record hit { id: obj-id }`, `record cut { t: f32 }`, `record range { start: u32, end: u32 }`,
  `supports-pixel: func(mode: erase-mode) -> bool`, `plan-pixel: func(doc:
  borrow<document-view>, hits: list<hit>, path: list<sample>, mode: erase-mode, radius: f32) ->
  result<edit-plan, tool-error>`; `selection.wit` использует `types.tool-error`; `bad-params`/
  `internal(u32)` удалены.
- Mapping кодов: `InvalidArgument ↔ invalid-argument`, `LimitExceeded ↔ limit-exceeded`,
  `Unsupported ↔ unsupported`, `Internal ↔ internal` (коды 2/4/3/5). ChangeSet: `Op::Remove`
  исходного + `Op::Add` фрагментов (`id = Document::alloc_id()`, копии `parent/transform/brush/
  seed/style/ext/unknown`, `samples` срез, `bounds` копия исходного parent-space, z-order
  непрерывный блок в позиции исходного, при ошибке `restore_local_actor_counter`,
  `Origin::User`); инварианты I-M5-P1…P6.

**Named tests and assertions (35):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `pixel_split_cuts_centerline_segments_and_partitions_samples` | `crates/fastform-core/src/tools/eraser.rs` | core | M4: Unsupported | один `Remove`+`Add`; фрагменты — разбиение всех индексов; пересечённые сегменты исчезают |
| `pixel_mask_removes_covered_ranges_and_partitions_uncovered` | `crates/fastform-core/src/tools/eraser.rs` | core/prop | M4: Unsupported | покрытые индексы удалены; фрагменты — разбиение непокрытых; полное покрытие → только `Remove` |
| `pixel_mask_single_tap_covers_samples_within_radius` | `crates/fastform-core/src/tools/eraser.rs` | core | M4: Unsupported | путь из 1 точки: покрыты сэмплы в радиусе `r` (точечная дистанция); остальные сохранены |
| `pixel_split_single_tap_is_noop` | `crates/fastform-core/src/tools/eraser.rs` | core | M4: Unsupported | путь из 1 точки или `n < 2` → пустой план, штрих не меняется |
| `pixel_split_mask_partition_property` | `crates/fastform-core/src/tools/eraser.rs` | prop (proptest) | — | случайные сэмплы/пути: без дублей/потерь, порядок, bounds = original, атомарность |
| `pixel_split_and_mask_are_distinct_for_crossing_trail` | `crates/fastform-core/src/tools/eraser.rs` | core | — | перпендикулярный trail: Split режет, Mask без покрытых сэмплов не меняет |
| `pixel_split_cut_t_boundary_mapping_is_exact_bits` | `crates/fastform-core/src/tools/eraser.rs` | core | — | `k ↔ bits(k/(n-1))`; дубликаты/порядок; `n < 2` |
| `pixel_split_cut_t_rejects_noncanonical_t` | `crates/fastform-core/src/tools/eraser.rs` | core | — | не-канонический/NaN `t` → ошибка без мутации |
| `pixel_sparse_and_fast_path_does_not_skip_objects` | `crates/fastform-core/src/tools/eraser.rs` | core | M4: batched probes/AABB | один длинный сегмент пути пересекает 2 удалённых объекта — оба в hits и в плане |
| `pixel_crossing_trail_splits_multiple_times` | `crates/fastform-core/src/tools/eraser.rs` | core | — | зигзаг пути даёт несколько разрезов/кусков |
| `pixel_eraser_world_space_rotation_nonuniform_scale_groups` | `crates/fastform-core/src/tools/eraser.rs` | core/golden | — | штрих в группе с translate/rotate/non-uniform scale: `r` и сэмплы в world; результат = эквивалентному world-штриху |
| `pixel_eraser_fragment_bounds_are_parent_space` | `crates/fastform-core/src/tools/eraser.rs` | core | — | bounds фрагмента = bounds исходного (parent coords); world — `rect_under(parent_world_for)` |
| `pixel_split_preserves_z_order` | `crates/fastform-core/src/tools/eraser.rs` | core | — | фрагменты — непрерывный блок на месте исходного; соседи не сдвинуты |
| `pixel_eraser_undo_redo_restores_exact_bytes` | `crates/fastform-core/src/apply.rs` | core | — | undo байт-в-байт исходный штрих; redo — те же id/байты |
| `pixel_eraser_undo_redo_property` | `crates/fastform-core/src/apply.rs` | prop | — | случайные последовательности split/mask/undo/redo сходятся к детерминированному состоянию |
| `pixel_eraser_limit_exceeded_leaves_document_unchanged` | `crates/fastform-core/src/tools/eraser.rs` | core | — | >64 фрагментов/объект, >256 объектов, >4096 ops → `LimitExceeded`, generation/id counter не сдвинуты |
| `pixel_eraser_limit_atomicity_property` | `crates/fastform-core/src/tools/eraser.rs` | prop (proptest) | — | случайные входы, часть превышает лимиты: при ошибке документ/счётчик/история байт-в-байт прежние |
| `pixel_plan_failed_build_restores_id_counter` | `crates/fastform-core/src/tools/eraser.rs` | core | — | ошибка после `alloc_id` возвращает `next_counter` (через `pub(crate)` `local_actor_counter`/`restore_local_actor_counter` из Task 0) |
| `pixel_eraser_skips_non_stroke_and_missing_brush` | `crates/fastform-core/src/tools/eraser.rs` | core | — | Image/Group/Embedded/missing brush (fake resolver → false) не мутируют и не попадают в hits; пустой план → no-op |
| `pixel_plan_requires_resolved_brush` | `crates/fastform-core/src/tools/eraser.rs` | core | — | `plan_pixel_to_change_set` с резолвером, отклоняющим кисть названного планом штриха, → `Err(Unsupported)`, без мутации/аллокации ChangeSet (точное сравнение статуса) |
| `pixel_eraser_is_deterministic_across_targets` | `crates/fastform-core/src/tools/eraser.rs` | golden | — | одинаковый ChangeSet/байты на x86_64/aarch64/wasm32 |
| `pixel_eraser_hit_candidates_use_swept_path_radius` | `crates/fastform-core/src/tools/eraser.rs` | core | M4: batch/AABB | быстрый trail и большой радиус не теряют/не добавляют ложных кандидатов; topmost-first; cap 256 |
| `eraser_plan_pixel_default_returns_unsupported` | `crates/fastform-api/src/tools.rs` | api | default возвращает пустой план | default `plan_pixel` → `Err(Unsupported)`; `supports_pixel` → false |
| `eraser_begin_pixel_mode_requires_supports_pixel` | `crates/fastform-ffi/src/tool.rs` | ffi | — | fake eraser без pixel → `ff_tool_begin_v2` → `Unsupported` |
| `pixel_eraser_skips_missing_brush_in_ffi` | `crates/fastform-ffi/src/tool.rs` | ffi | — | документ со штрихом неизвестной кисти: hit-test/end пропускают его через `RegistryBrushResolver`; документ и generation целы |
| `eraser_empty_plan_confidence_is_one` | `plugins/brush-eraser/src/lib.rs` | plugin | — | валидный no-op → `Ok`, confidence 1.0 |
| `tool_error_wit_matches_rust_contract` | `crates/fastform-conformance/tests/wit_contract.rs` | conformance | selection.wit расходится с Rust | общий `types.tool-error` = `ToolError { InvalidArgument, LimitExceeded, Unsupported, Internal }` без payload; переобъявления нет; тип объявлен только в `types` |
| `eraser_wit_matches_rust_contract` | `crates/fastform-conformance/tests/wit_contract.rs` | conformance | WIT расходится | hit/cut/range/supports-pixel/plan-pixel/erase-mode/erase-op/plan совпадают с Rust; использует общий `tool-error`; package `1.1.0` |
| `selection_wit_uses_shared_tool_error` | `crates/fastform-conformance/tests/wit_contract.rs` | conformance | M4: локальный variant | selection.wit импортирует `types.tool-error`; `bad-params`/payload'ов нет |
| `wit_package_version_is_1_1_0` | `crates/fastform-conformance/tests/wit_contract.rs` | conformance | все WIT 1.0.0 | `package fastform:api@1.1.0;` во всех 7 `contracts/wit/*.wit` |
| `tool_begin_v2_rejects_invalid_eraser_values` | `crates/fastform-ffi/src/tool.rs` | ffi/abi | функции нет | mode≥3, radius вне [0.5,128], tolerance≠0 в pixel, strength≠1±0.001, reserved≠0, version≠1 → нужный код; selection/object с отрицательным/NaN/Inf/>128 tolerance → `InvalidArgument`; selection с eraser-полями → `InvalidArgument` |
| `tool_begin_v2_borrows_document_and_blocks_mutations` | `crates/fastform-ffi/src/tool.rs` | ffi | — | v2-сессия → `Protocol` для apply/undo/redo/edit/stroke_finish/save/scene/hit_test/clone/resource_read; чистые чтения разрешены; `ff_resource_add_begin` не вызывается (символ появится в Task 3; блокировка tool-сессией проверяется в Task 3 `tool_session_blocks_resource_add_begin`) |
| `tool_end_v2_size_query_does_not_consume` | `crates/fastform-ffi/src/tool.rs` | ffi | — | `cs=NULL`/малый cap → `BufferFull` + required; хендл жив; retry успешен |
| `tool_end_v2_error_sets_end_failed_blocks_update` | `crates/fastform-ffi/src/tool.rs` | ffi | M4 не ставит флаг | после end-ошибки update/geometry/end → `Protocol`; cancel потребляет |
| `tool_update_path_limit_is_atomic` | `crates/fastform-ffi/src/tool.rs` | ffi | — | 4097-й сэмпл → `LimitExceeded`, путь не вырос, preview valid=0, документ цел |

- [ ] **Step 1: Red-only commit (stub + named tests, `--no-verify`)** Stub `supports_pixel`/`plan_pixel` default, `FfToolParamsV2`/`ff_tool_begin_v2` (компилируемый `pub(crate)` с `Err(Unsupported)`/`InvalidArgument`), WIT-тесты, plugin/core тесты в `crates/fastform-core/src/tools/eraser.rs`, `crates/fastform-core/src/apply.rs` (**cross-task последовательно после Task 0**: файл уже имеет `red_commit` от Task 0 — перезаписать его red-коммитом Task 1 через `generate`+`record` в Step 2; Task 2 стартует только после Task 1), `crates/fastform-api/src/tools.rs`, `crates/fastform-ffi/src/tool.rs`, `plugins/brush-eraser/src/lib.rs`; новый tooling `crates/fastform-conformance/tests/wit_contract.rs` (WIT-тесты). `cargo fmt --all`; `.config/test-manifest.toml` не стейджить; `git commit --no-verify -m "test(m5): red — пиксельный ластик и WIT 1.1.0"`; запомнить `<red-sha>`.

- [ ] **Step 2: Red evidence + manifest (до реализации)** `cargo nextest run -p fastform-core --lib tools::eraser` (FAIL); `cargo nextest run -p fastform-api --lib tools`; `cargo nextest run -p fastform-plugin-brush-eraser`; `cargo nextest run -p fastform-ffi --lib tool`; `cargo test -p fastform-conformance --test wit_contract` (FAIL). Пока рабочее дерево равно red-блоба: `red-check --test <path> --parent <red-sha> --out target/red/<name>.json` для `core/src/tools/eraser.rs`, `core/src/apply.rs`, `api/src/tools.rs`, `ffi/src/tool.rs`, `plugins/brush-eraser/src/lib.rs` → `accepted: true`; `cargo run -q -p xtask -- test-manifest generate`; `record` только для записей с `red_status = "commit"` (новые файлы и пере-запись `core/apply.rs`; существующие `not-applicable` записи `ffi/lib.rs`/`query.rs`/`scene.rs`/`stroke.rs`, `plugins/brush-eraser/tests/contract.rs` не трогать). Для `crates/fastform-conformance/tests/wit_contract.rs`: `cargo run -q -p xtask -- test-manifest mark-contract --test crates/fastform-conformance/tests/wit_contract.rs --reason "tooling: M5 WIT contract"` (файл уже существует).

- [ ] **Step 3: Implement** `Eraser` trait defaults → WIT 1.1.0/общий `tool-error` → `brush-eraser 0.2.0` (`plugin.toml` + `supports_pixel`/`plan_pixel`) → core swept hit-test/`pixel_hits`/`plan_pixel_to_change_set` → `ffi/tool.rs` v2/end_failed/guard. `tool.rs` только `pub(crate)` без `no_mangle`; `m4_abi` не должен измениться.

- [ ] **Step 4: Verify (pre-commit)** `cargo run -q -p xtask -- test-manifest generate` (refresh sha256) и `test-manifest check`; `cargo nextest run -p fastform-core -p fastform-api -p fastform-plugin-brush-eraser -p fastform-ffi` → PASS; `cargo check --workspace --all-targets --locked`; `cargo test -p fastform-conformance --test wit_contract`; `cargo test -p fastform-conformance --test m4_abi` → зелёный; `cargo run -q -p xtask -- verify --only wit` (WIT validate `wasm-tools component wit contracts/wit`); `git add` кода+`.config/test-manifest.toml`; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6).

- [ ] **Step 5: Commit** `test(m5): red — пиксельный ластик и WIT 1.1.0` (red-only, `--no-verify`) + `feat(m5): пиксельный ластик Split/Mask, brush-eraser 0.2.0 и ff_tool_begin_v2 (test-change)` — финальный HEAD содержит `test-change` (Task 1 меняет записанные `core/apply.rs`/`ffi` файлы; не-bootstrap база) + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** world-space coverage, `Cut.t` exact bits и atomic
counter restore — контракт golden (Task 8) и ABI; ошибка ломает детерминизм cross-target.
`eraser.wit`/`selection.wit` — единственный WP, меняющий WIT. Откат — до Task 3; после —
через новый design/ADR (стоп-правило).

---

### Task 2 (WP M5a-03, T-0064): Restyle штрихов и read/builder стиля

**Files:**
- Modify: `crates/fastform-core/src/edit.rs` — `StrokeExtra`, `StrokeStyleUpdate`,
  `Document::edit_restyle(...)`, формула bounds `rect_under(record.transform, local_bounds)`
  (parent-space).
- Modify: `crates/fastform-core/src/apply.rs` — тест undo/redo restyle (inline; **строго после Task 1**:
  один файл/одна `commit`-запись, Task 2 пере-записывает `red_commit` из своего red-коммита;
  параллельная работа с Task 1 запрещена).
- Modify: `crates/fastform-ffi/src/edit.rs` — `ff_edit_restyle` (`pub(crate)` без `no_mangle`),
  replay-callback через `fastform_api::replay_stroke`, retry `BufferFull` до
  `MAX_REPLAY_VERTICES = 1_048_576`, module-local тесты.
- Modify: `crates/fastform-ffi/src/brush.rs` — `ff_brush_params_load` (`pub(crate)` без
  `no_mangle`), module-local тесты.
- Create: `crates/fastform-ffi/src/style.rs` — `FfStrokeStyle` (40 B, align 8),
  `FfStrokeStyleView` (24 B, align 4), `ff_doc_stroke_style`, size-query/retry, module-local
  тесты (`pub(crate)` без `no_mangle`).
- Modify: `crates/fastform-ffi/src/lib.rs` — **только** приватная строка `mod style;` (без
  `pub use`/версии/header; serialized до M5a-05).
- Tests: inline в `core/edit.rs`, `core/apply.rs`, `ffi/edit.rs`, `ffi/brush.rs`,
  `ffi/style.rs`; manifests, `red-check` для новых тестов существующих файлов.

**Interfaces (exact):**

```rust
pub enum StrokeExtra { Preserve, Replace(Vec<u8>) }
pub struct StrokeStyleUpdate { pub size: f32, pub opacity: f32, pub color: Color, pub extra: StrokeExtra }
impl Document {
    pub fn edit_restyle(
        &mut self,
        ids: &[ObjId],
        update: &StrokeStyleUpdate,
        brushes: &dyn BrushResolver,
        replay_bounds: &mut dyn FnMut(&ObjectRecord, &StrokePayload, &StrokeStyle)
            -> Result<Rect, ApplyError>,
    ) -> Result<ChangeSet, ApplyError>;
}
```

```c
typedef struct FfStrokeStyle {
    uint32_t struct_version;  /* 1 */
    float    size;            /* finite, 0 < size <= 1024 pt */
    float    opacity;         /* finite, 0.0..=1.0 */
    uint32_t color;           /* RGBA8 */
    const uint8_t* extra;     /* borrowed; may be NULL when extra_len == 0 */
    size_t   extra_len;       /* <= 4096 */
    uint32_t reserved;        /* must be 0 */
} FfStrokeStyle;              /* 40 bytes, align 8 */

FfStatus ff_edit_restyle(FfDoc* doc, const FfObjId* ids, size_t count,
                         const FfStrokeStyle* style, FfEdit** out);

typedef struct FfStrokeStyleView {
    uint32_t struct_version;  /* 1 */
    float    size;
    float    opacity;
    uint32_t color;
    uint32_t extra_len;       /* actual extra length, 0..4096 */
    uint32_t reserved;        /* 0 */
} FfStrokeStyleView;          /* 24 bytes, align 4 */

FfStatus ff_doc_stroke_style(FfDoc* doc, FfObjId id,
                             FfStrokeStyleView* out,
                             uint8_t* extra_buf, size_t extra_cap,
                             size_t* extra_written);

FfStatus ff_brush_params_load(const FfBrushId* id,
                              const uint8_t* extra, size_t extra_len,
                              FfBrushParamsBuilder** out);
```

- Restyle (`design/50 §6.1–6.2`): меняет только `StrokeStyle { size, opacity, color, extra }`;
  `brush`, `seed`, `samples`, `transform`, `parent`, `pos`, `ext` не меняются. **M5 не вызывает
  `BrushStroke::restyle`**; replay: `create(common{size, opacity, color, _reserved:0},
  extra, seed = stroke.seed)` → `push` сэмплов чанками `replay_chunk_size(engine.cost_hint())`
  → `push(&[])` flush → `finish` → `BrushResult.bounds` (local); на ошибке `abort`. Retry
  `BufferFull(required)` с capacity `max(2*current, required)` до `MAX_REPLAY_VERTICES`;
  иначе `LimitExceeded`; retry не меняет bounds. Один `Modify` на объект с
  `Patch { fields: [FieldPatch::StrokeStyle(new_style), FieldPatch::Bounds(new_bounds)] }`;
  `new_bounds = rect_under(record.transform, local_bounds)` (parent-space, не world);
  `FieldPatch::Bounds` всегда включён. `ids`: dedup по порядку, `1..=256`; все цели одной
  кисти; missing brush → `Unsupported` без частичного ChangeSet; mixed brush → `InvalidArgument`;
  missing id → `NotFound`; не Stroke → `Unsupported`; `edit_restyle` не выделяет `ObjId`.
- `FfStrokeStyle.extra`: `NULL && len == 0` → preserve; non-NULL && len == 0 → clear (пустой
  Vec); non-NULL && len > 0 → replace валидным canonical CBOR ≤4096, прошедшим
  `params_schema`; `NULL && len > 0`, `reserved != 0`, `struct_version != 1` → `InvalidArgument`.
  `ff_doc_stroke_style`: `doc/out/extra_written` обязательны; active session → `Protocol`;
  missing → `NotFound`; не Stroke → `Unsupported`; непустой extra: `extra_buf == NULL` или
  `cap < extra_len` → `BufferFull`, `*out` заполнены style/`extra_len`, `*extra_written =
  extra_len`, в буфер ничего не пишется; пустой extra → `Ok`, `*extra_written = 0` (не
  `BufferFull`); `extra_buf == NULL && extra_cap > 0` → `InvalidArgument`; чтение не меняет
  generation. `ff_brush_params_load`: `extra == NULL && len == 0` → пустая карта explicit;
  непустой — canonical CBOR map по `params_schema`; ошибка → `InvalidArgument`/`NotFound`;
  common defaults кисти; `set_*` меняют значения; `finish` возвращает common + пересобранный
  canonical CBOR; `free` освобождает.
- Лимиты: `count 1..=256`; `size` `(0,1024]` finite; `opacity [0,1]` finite; `extra <= 4096`;
  `MAX_REPLAY_VERTICES = 1_048_576`; ChangeSet ≤4096 ops/1 МиБ/≤16 полей Patch.
- До M5a-05 все символы/типы `pub(crate)` без `#[unsafe(no_mangle)]`; `style.rs` компилируется
  через приватный `mod style;`.

**Named tests and assertions (20):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `restyle_changes_style_and_bounds_in_one_modify` | `crates/fastform-core/src/edit.rs` | core | метода нет | один `Modify` с `StrokeStyle`+`Bounds` на объект; generation +1 после commit |
| `restyle_bounds_parent_space_under_transform` | `crates/fastform-core/src/edit.rs` | core | — | translated/rotated/scaled/grouped штрих: bounds = `rect_under(record.transform, local)` (parent-space); world отдельно = `rect_under(parent_world_for, bounds)` |
| `restyle_replay_matches_canonical_replay` | `crates/fastform-ffi/src/edit.rs` + `fastform-api::replay_stroke` | ffi/core | — | replay через общий `replay_stroke` (чанки `max_samples_per_call.max(1)`, flush, finish) даёт те же байты/границы; live-батчинг не эталон |
| `restyle_replay_chunks_at_480_for_pencil_and_1_for_zero_hint` | `crates/fastform-ffi/src/edit.rs` | ffi/unit | — | fake-brush hint 480 → чанки ≤480 для >480 сэмплов; hint 0 → чанки по 1; 5k replay не превышает max |
| `restyle_does_not_use_brush_restyle` | `crates/fastform-ffi/src/edit.rs` | ffi | — | fake brush с `restyle -> Err(Unsupported)` всё равно restyle'ится через replay |
| `restyle_missing_brush_rejected_via_resolver` | `crates/fastform-core/src/edit.rs` | core | — | fake resolver → false: `Unsupported`, ни один объект не затронут |
| `restyle_size_only_preserves_extra_bytes` | `crates/fastform-core/src/edit.rs` | core | — | `extra == NULL && len == 0`: байты extra и схема неизменны, меняются size+bounds |
| `restyle_extra_replace_validates_schema_and_canonical_cbor` | `crates/fastform-ffi/src/edit.rs` | ffi | — | invalid schema/non-canonical/>4096 → ошибка без мутации |
| `restyle_extra_clear_and_null_preserve_semantics` | `crates/fastform-ffi/src/edit.rs` | ffi | — | non-null/len=0 очищает; null/len>0 → `InvalidArgument`; null/len=0 сохраняет |
| `brush_params_load_preserves_extra_and_rejects_bad_schema` | `crates/fastform-ffi/src/brush.rs` | ffi | функции нет | load existing → change one key → finish сохраняет остальные; плохой CBOR/schema → `InvalidArgument` |
| `restyle_undo_restores_style_and_bounds` | `crates/fastform-core/src/apply.rs` | core | — | undo возвращает style/bounds байт-в-байт; redo — новые |
| `restyle_property_bounds_and_geometry_roundtrip` | `crates/fastform-core/src/edit.rs` | prop | — | случайные стили/ids/трансформы: bounds покрывают сэмплы, undo/redo идемпотентны, ошибки атомарны |
| `restyle_limit_exceeded_atomicity_property` | `crates/fastform-core/src/edit.rs` | prop (proptest) | — | случайные наборы/стили, часть превышает лимит: при `LimitExceeded`/`InvalidArgument` стиль/bounds/history/generation не меняются |
| `restyle_limits_and_invalid_style_rejected_without_mutation` | `crates/fastform-ffi/src/edit.rs` | ffi | — | count>256, empty, size≤0/NaN/>1024, opacity вне [0,1], extra>4096 → ошибка, документ цел |
| `restyle_mixed_brushes_rejected_all_or_nothing` | `crates/fastform-core/src/edit.rs` | core | — | разные brush id/version → `InvalidArgument`, ни один объект не затронут |
| `restyle_missing_id_or_non_stroke_is_atomic` | `crates/fastform-core/src/edit.rs` | core | — | `NotFound`/`Unsupported` без частичного ChangeSet |
| `stroke_style_size_is_40` | `crates/fastform-ffi/src/style.rs` | abi | — | `size_of::<FfStrokeStyle>() == 40`, align 8 |
| `stroke_style_view_size_is_24` | `crates/fastform-ffi/src/style.rs` | abi | — | `size_of::<FfStrokeStyleView>() == 24`, align 4 |
| `stroke_style_view_size_query_contract` | `crates/fastform-ffi/src/style.rs` | ffi | — | BufferFull ничего не пишет; пустой extra → Ok/0; null/cap mismatch → `InvalidArgument`; missing → `NotFound`; не Stroke → `Unsupported`; active session → `Protocol` |
| `ff_doc_stroke_style_reads_extra_and_handles_errors` | `crates/fastform-ffi/src/style.rs` | ffi | — | style+extra после commit совпадают; active session → `Protocol`; не мутирует generation |

- [ ] **Step 1: Red-only commit (stub + named tests, `--no-verify`)** Stub `edit_restyle` (возврат `Err(Unsupported)`/пустой ChangeSet), `ff_edit_restyle`, `ff_doc_stroke_style`, `ff_brush_params_load`, `style.rs` с `mod style;` (компилируется). Тесты: `crates/fastform-core/src/edit.rs`, `crates/fastform-core/src/apply.rs` (**cross-task последовательно после Task 1**: файл записан Task 0 и дополнен Task 1 — re-record `red_commit` из этого red-коммита; Task 2 не параллелен Task 1), `crates/fastform-ffi/src/edit.rs`, `crates/fastform-ffi/src/brush.rs`, новый `crates/fastform-ffi/src/style.rs`. `cargo fmt --all`; `.config/test-manifest.toml` не стейджить; `git commit --no-verify -m "test(m5): red — restyle, replay и чтение стиля"`; запомнить `<red-sha>`.

- [ ] **Step 2: Red evidence + manifest (до реализации)** `cargo nextest run -p fastform-core --lib edit` (FAIL); `cargo nextest run -p fastform-ffi --lib` (FAIL, поведенчески, не компиляция; `--lib` нельзя повторять — при желании отдельные команды `--lib edit`, `--lib brush`, `--lib style`); `cargo nextest run -p fastform-core --lib apply` (restyle undo тест FAIL). Пока рабочее дерево равно red-блоба: `red-check` по `crates/fastform-core/src/edit.rs`, `apply.rs`, `crates/fastform-ffi/src/edit.rs`, `brush.rs`, `style.rs` → `accepted: true`; `test-manifest generate`; `record` для записей с `red_status = "commit"` (новые `core/edit.rs`, `ffi/{edit,brush,style}.rs` и пере-запись `core/apply.rs` из этого red-коммита); `not-applicable` записи не трогать.

- [ ] **Step 3: Implement** `StrokeExtra`/`StrokeStyleUpdate`/`edit_restyle` в core с callback; replay в FFI через `replay_stroke` + retry; `ff_edit_restyle`; `style.rs` read API; `ff_brush_params_load` в `brush.rs`. `lib.rs` — только `mod style;`. `core/edit.rs`/`ffi/edit.rs` не переопределяют общие хелперы Task 0.

- [ ] **Step 4: Verify (pre-commit)** `test-manifest generate` (refresh sha) + `test-manifest check`; `cargo nextest run -p fastform-core -p fastform-ffi` → PASS; `cargo check --workspace --all-targets --locked`; `cargo test -p fastform-conformance --test m4_abi` → зелёный; `cargo run -q -p xtask -- verify --only imports`; `git add` кода+`.config/test-manifest.toml`; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6).

- [ ] **Step 5: Commit** `test(m5): red — restyle, replay и чтение стиля` (red-only, `--no-verify`) + `feat(m5): restyle через replay_stroke, ff_edit_restyle и read/builder стиля (test-change)` — финальный HEAD содержит `test-change` (Task 2 меняет записанные `core/apply.rs` и др. относительно не-bootstrap базы); + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** `restyle` не должен вызывать `BrushStroke::restyle`,
терять `extra` или считать bounds в world; replay chunking — общий с prediction/scene.
Откат — до Task 3/4; после — формула и правило чанкования не меняются без ADR.

---

### Task 3 (WP M5a-04, T-0065): Ресурсы, resource-add и вставка Image/Embedded

**Files:**
- Modify: `crates/fastform-core/src/edit.rs` — `edit_insert_image`, `edit_insert_embedded`
  (один `Op::Add`, `id=alloc_id`, `parent=ROOT`, `pos=next_pos_after(ROOT)`, `transform=identity`,
  `bounds=frame_xywh`, `ext` пуст).
- Modify: `crates/fastform-core/src/document.rs` — тест roundtrip + `resource_add_path_hashes_once`
  (core-часть, общий hook Task 0).
- Modify: `crates/fastform-ffi/src/resource.rs` — `FfResourceAdd` opaque, `ff_resource_add_begin/
  write/finish/abort` (`pub(crate)` без `no_mangle`), state machine, prealloc
  `try_reserve_exact(expected_size)`, `base_generation`, guard, retired writers; module-local
  `#[cfg(test)]`.
- Modify: `crates/fastform-ffi/src/edit.rs` — `ff_edit_insert_image`,
  `ff_edit_insert_embedded`, `FfEmbeddedInsert` (172 B, align 4), проверки, `pub(crate)` без
  `no_mangle`; module-local тесты.
- Modify: `crates/fastform-ffi/Cargo.toml` — dev-dependency `fastform-api` с feature
  `test-hooks` (`fastform-api` уже в `[dependencies]`, поэтому lock обычно не меняется; если
  `cargo` обновит `Cargo.lock` — коммит сериализованно и `cargo check --workspace --all-targets
  --locked`).
- Modify: `crates/fastform-ffi/src/scene.rs` — `classify`/`item_texture`: `Image` → texture по
  `resource` (placeholder если ресурс отсутствует), `Embedded` с `poster` → texture poster,
  `Embedded` без poster → placeholder всегда (удалить M4 fallback poster→main resource);
  textures только для referenced ресурсов; тесты inline.
- Modify: `crates/fastform-ffi/tests/ffi_scene_v2.rs` — дополнения сцены.
- Modify: `crates/fastform-api/src/cbor/container.rs` — named test
  `resource_id_matches_container_hash_check` (после Task 0; production-код container.rs не
  меняется. Файл — **`commit`-запись, созданная Task 0**, не `not-applicable`: Task 3
  добавляет тест отдельным red-only коммитом, делает `red-check` и пере-записывает
  `red_commit` записи из этого red-коммита через `generate`+`record`).
- Tests: inline `crates/fastform-core/src/{edit,document}.rs`,
  `crates/fastform-api/src/cbor/container.rs`, `crates/fastform-ffi/src/{resource,edit,scene}.rs`;
  manifests.

**Interfaces (exact):**

```c
typedef struct FfResourceAdd FfResourceAdd;   /* opaque; borrows FfDoc */

FfStatus ff_resource_add_begin(FfDoc* doc,
                               const uint8_t* media_type, size_t media_type_len,
                               uint64_t expected_size,
                               FfResourceAdd** out);
FfStatus ff_resource_add_write(FfResourceAdd* writer,
                               const uint8_t* bytes, size_t len);
FfStatus ff_resource_add_finish(FfResourceAdd* writer, uint8_t out_id[32]);
void     ff_resource_add_abort(FfResourceAdd* writer);

FfStatus ff_edit_insert_image(FfDoc* doc,
                              const uint8_t resource_id[32],
                              const uint32_t natural_wh[2],
                              const float frame_xywh[4],
                              uint32_t sampling,      /* 0 nearest | 1 linear | 2 mipmap */
                              FfObjId* out_id,        /* optional */
                              FfEdit** out);

typedef struct FfEmbeddedInsert {
    uint32_t struct_version;   /* 1 */
    uint8_t  media_type[64];   uint32_t media_type_len;  /* 1..=64, valid MediaType */
    uint8_t  resource_id[32];  uint32_t has_resource;    /* must be 1 */
    uint8_t  poster_id[32];    uint32_t has_poster;      /* 0|1 */
    uint32_t natural_wh[2];
    float    frame_xywh[4];
    uint32_t reserved;         /* must be 0 */
} FfEmbeddedInsert;            /* 172 bytes, align 4 */

FfStatus ff_edit_insert_embedded(FfDoc* doc, const FfEmbeddedInsert* spec,
                                 FfObjId* out_id, FfEdit** out);
```

- `ff_resource_add_begin`: media_type валидный `MediaType` (`type/subtype`, lowercase, ≤64 B),
  иначе `InvalidArgument`; `expected_size` `1..=64 МиБ` (0 → `InvalidArgument`, >cap →
  `LimitExceeded`); `out != null` (иначе `InvalidArgument`, `*out = null` при ошибке); active
  session/`tool_active` → `Protocol`; writer заимствует doc, помнит `base_generation`/owner
  thread; резервирует ровно `expected_size` (`try_reserve_exact`; нехватка → `LimitExceeded`,
  handle не создаётся, документ не меняется); generation не меняется; байты не читаются до
  `write`.
- `write`: `len == 0` → `Ok` no-op (даже `bytes == null`); `bytes == null && len > 0` →
  `InvalidArgument`, состояние не меняется; `written + len > expected_size` или >cap →
  `LimitExceeded` и writer → `Failed`; иначе копирует в preallocated буфер (без реаллокаций).
- `finish`: **сначала** `out_id == NULL` → `InvalidArgument`, handle остаётся в текущем
  состоянии (Active/Failed; retry разрешён; Retired → `Protocol`; Poisoned → `Poisoned`).
  Active: `written < expected_size` → `InvalidArgument`; `written == expected` → проверка
  `generation == base_generation` (иначе `Conflict`), вызов
  `Document::add_resource(media_type, mem::take(buffer))` (один BLAKE3 внутри, лимиты →
  `LimitExceeded`/`InvalidArgument`), `Ok(id)` пишет 32 байта id в `out_id`; на любой ошибке
  `out_id` не пишется. Failed с валидным `out_id` → `Protocol`. `finish` с валидным `out_id`
  всегда потребляет Active/Failed (retire). Повторный finish/write → `Protocol`. Ресурс виден
  сразу после `Ok`; generation/history не меняются.
- `abort`: void; null — no-op; Active/Failed → освобождает буфер, retire, ничего не пишет;
  retired → no-op; документ не меняется. Retired-хендлы в
  `DocHandle.retired_resource_writers: Vec<Box<dyn Any>>` (Task 0).
- Writer Active/Failed: `Protocol` для всех status-возвращающих `FfDoc*`/`FfEdit*`/`FfTool*`/
  `ff_stroke_finish`/`ff_resource_meta/read`/`ff_scene_*`, кроме write/finish/abort; разрешены
  `ff_doc_generation`/`ff_doc_object_count`; `ff_doc_free` — нарушение контракта.
- `ff_edit_insert_image`: resource существует (`NotFound`), media `image/png|image/webp`
  (иначе `Unsupported`), `natural_wh ∈ 1..=65535`, `frame_xywh` finite, `w,h > 0`, side ≤
  `MAX_INSERT_SIDE_PT = 8192`, area ≤ `MAX_INSERT_AREA_PT2 = 16_777_216`, `sampling <= 2`,
  `out != null`; ошибка не создаёт `FfEdit`/`out_id`; `ImagePayload { resource, natural,
  sampling }`; `out_id` заполняется только при успехе конструктора (до commit).
- `ff_edit_insert_embedded`: `struct_version == 1`, `has_resource == 1`, `has_poster ∈ {0,1}`,
  `reserved == 0`, media валиден; resource существует (`NotFound`); poster при `has_poster==1`
  существует (`NotFound`), media `image/png|image/webp`, `size <= 1_048_576` (иначе
  `Unsupported`/`LimitExceeded`); natural/frame как image; `provider = None`, `settings = []`,
  `poster = has_poster ? Some : None`; один `Op::Add`. `Insert → File` в UI disabled (D14).
- Undo/redo: undo удаляет объект (`Op::Remove`), ресурс остаётся (сирота); redo — тот же id;
  повторный commit → `Protocol`; повторный импорт дедуплицирует blob. Textures только для
  referenced (`Image`/`Embedded.poster`); orphan доступен meta/read, но не в scene textures.
- Format: I-M5-R1 — M5-конструкторы требуют существующий ресурс; raw `apply` терпим к legacy;
  `format_version`/`container_version`/`ChangeSet.schema` = 1; roundtrip байт-в-байт.

**Named tests and assertions (18):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `resource_add_writes_meta_and_bytes_and_is_idempotent` | `crates/fastform-ffi/src/resource.rs` | ffi | функций нет | finish → id = BLAKE3 (из `add_resource`); повтор → тот же id без дубля; meta/read отдают данные |
| `resource_add_path_hashes_once` | `crates/fastform-ffi/src/resource.rs` + `crates/fastform-core/src/document.rs` | unit | M4/v2: два BLAKE3 | общий hook `fastform_api::test_hooks`: `Document::add_resource` → ровно 1; `ff_resource_add_finish → add_resource` → ровно 1; прямого хеша в finish нет; модули сериализуют hook локальным `Mutex` |
| `resource_add_blocks_doc_calls_while_active` | `crates/fastform-ffi/src/resource.rs` | ffi | — | writer Active/Failed: apply/undo/redo/edit/tool/stroke/save/scene/hit_test/resource_meta/resource_read/resource_add_begin → `Protocol`; `generation`/`object_count` чисты; после abort/finish снова разрешены |
| `tool_session_blocks_resource_add_begin` | `crates/fastform-ffi/src/resource.rs` | ffi | — | активная tool-сессия (`ff_tool_begin`/`ff_tool_begin_v2`) → `ff_resource_add_begin` = `Protocol`, handle не создаётся (`*out == null`), generation не меняется; после `ff_tool_cancel` разрешён |
| `resource_add_finish_conflict_when_generation_advances_internal` | `crates/fastform-ffi/src/resource.rs` (`#[cfg(test)]`) | ffi/white-box | — | защитный `Conflict` при приватной мутации `DocHandle`; публичного seam нет |
| `resource_add_writer_state_machine_transitions` | `crates/fastform-ffi/src/resource.rs` | ffi | — | таблица §8.2: Active/Failed/Retired/Poisoned; `out_id == NULL` → `InvalidArgument` и handle остаётся Active/Failed (retry успешен); finish с валидным `out_id` потребляет всегда; out_id только на Ok; prealloc expected |
| `resource_add_rejects_bad_args_and_limits` | `crates/fastform-ffi/src/resource.rs` | ffi | — | media_type, expected 0/>64 МиБ, write len > expected, finish short, `finish(out_id=null)` (Active сохраняется) → нужные коды; документ цел |
| `resource_add_abort_and_retired_handles_protocol` | `crates/fastform-ffi/src/resource.rs` | ffi | — | abort пустой → документ без ресурса; повторный write/finish → `Protocol`; abort retired → no-op |
| `resource_add_poisoned_handle` | `crates/fastform-ffi/src/resource.rs` | ffi | — | паника → `Poisoned`, abort безопасен |
| `insert_image_creates_one_add_change_set` | `crates/fastform-core/src/edit.rs` | core | — | один `Op::Add` Image; bounds = frame; commit generation +1 |
| `insert_image_undo_removes_object_keeps_resource_and_redo_restores_id` | `crates/fastform-ffi/src/edit.rs` | ffi | — | undo удаляет объект, ресурс остаётся; redo возвращает тот же id; дубля нет |
| `insert_image_rejects_missing_resource_and_bad_inputs` | `crates/fastform-ffi/src/edit.rs` | ffi | — | missing → `NotFound`; non-image media → `Unsupported`; wh/sampling/frame/limits → `InvalidArgument`; без мутации |
| `insert_embedded_flags_reserved_and_media_validation` | `crates/fastform-ffi/src/edit.rs` | ffi/abi | — | has_resource=0/2, has_poster=2, reserved≠0, version≠1, bad media → `InvalidArgument`; poster >1 МиБ/non-image → ошибка; `size_of::<FfEmbeddedInsert>() == 172`, align 4 |
| `insert_embedded_with_poster_and_roundtrip` | `crates/fastform-ffi/src/edit.rs` | ffi | — | Embedded с poster; info has_poster/has_resource; save/open сохраняет |
| `embedded_without_poster_renders_placeholder_not_texture` | `crates/fastform-ffi/src/scene.rs` | ffi/render | M4 fallback на main resource | Embedded без poster → placeholder; texture только при poster |
| `scene_textures_only_for_referenced_resources` | `crates/fastform-ffi/src/scene.rs` | ffi/render | — | Image/poster → texture; orphan resource не в textures, но доступен meta/read |
| `m5_document_with_imported_image_roundtrips_bytes` | `crates/fastform-core/src/document.rs` | golden | — | save→open→save байт-в-байт с resource-чанком |
| `resource_id_matches_container_hash_check` | `crates/fastform-api/src/cbor/container.rs` | api | — | encoder/decoder отвергают id ≠ BLAKE3(bytes) |

- [ ] **Step 1: Red-only commit (stub + named tests, `--no-verify`)** Stub `ff_resource_add_*`/insert/`Document::add_resource`-потребители; тесты в `crates/fastform-core/src/edit.rs` и `crates/fastform-core/src/document.rs` (**cross-task**: записи Task 2/0 — re-record из этого red-коммита), `crates/fastform-api/src/cbor/container.rs` (**`commit`-запись Task 0** — re-record из этого red-коммита, не `not-applicable`), `crates/fastform-ffi/src/{resource,edit,scene}.rs` (`resource.rs` — новая `commit`-запись; `edit.rs` записан Task 2 — re-record; `scene.rs` `not-applicable` — не record), `crates/fastform-ffi/tests/ffi_scene_v2.rs` (`not-applicable` — не record). `cargo fmt --all`; `.config/test-manifest.toml` не стейджить; `git commit --no-verify -m "test(m5): red — resource-add, вставка и scene poster"`; запомнить `<red-sha>`.

- [ ] **Step 2: Red evidence + manifest (до реализации)** `cargo nextest run -p fastform-core -p fastform-ffi` (целевые тесты FAIL); `cargo nextest run -p fastform-api --lib cbor::container` (FAIL). Пока рабочее дерево равно red-блоба: `red-check` для `crates/fastform-core/src/{edit,document}.rs`, `api/src/cbor/container.rs`, `crates/fastform-ffi/src/{resource,edit,scene}.rs` → `accepted: true`; `test-manifest generate`; `record` только для записей с `red_status = "commit"`: новая `ffi/resource.rs` и пере-запись `core/edit.rs`, `core/document.rs`, `ffi/edit.rs`, **`api/cbor/container.rs`** (запись Task 0); `not-applicable` (`ffi/scene.rs`, `ffi/tests/ffi_scene_v2.rs`) не трогать.

- [ ] **Step 3: Implement** core insert builders → resource writer state machine + `finish` без двойного хеша → insert FFI + валидации → scene poster/placeholder/textures. `ffi/Cargo.toml` dev-dep feature `test-hooks`. Никаких `no_mangle`/`pub` до Task 4.

- [ ] **Step 4: Verify (pre-commit)** `test-manifest generate` (refresh sha) + `test-manifest check`; `cargo nextest run -p fastform-core -p fastform-api -p fastform-ffi` → PASS; `cargo check --workspace --all-targets --locked`; `cargo test -p fastform-conformance --test m4_abi` → зелёный; `git add` кода+`.config/test-manifest.toml` (+ `Cargo.lock`, если изменился); `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6).

- [ ] **Step 5: Commit** `test(m5): red — resource-add, вставка и scene poster` (red-only, `--no-verify`) + `feat(m5): resource_add ABI, вставка Image/Embedded и placeholder без poster (test-change)` — финальный HEAD содержит `test-change` (cross-task изменения `core/edit.rs`, `document.rs`, `api/cbor/container.rs` и др. относительно не-bootstrap базы); + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** state machine writer (особенно `finish(out_id == NULL)`
без consumption) и один BLAKE3 — контракт ABI/памяти; ошибка даёт двойной хеш/копию или UB на
retired-хендле. Scene fallback `Embedded` без poster — регрессия M4. Откат — до Task 4;
после — через design/ADR.

---

### Task 4 (WP M5a-05, T-0066): FFI-интеграция и ABI v3

**Files:**
- Modify: `crates/fastform-ffi/src/lib.rs` — финальная интеграция: `pub use` всех новых
  символов/типов, `FF_API_VERSION = 3`, header-доки; guard plumbing (`Task 0`) и `mod style;`
  (`Task 2`) уже на месте.
- Modify: `crates/fastform-ffi/src/{tool,edit,brush,style,resource}.rs` — **только** promotion
  `pub(crate) → pub` + `#[unsafe(no_mangle)]` новых M5-символов/типов (после owners); без
  изменения поведения.
- Modify: `cbindgen.toml` — trailer static_assert: `sizeof(FfToolParamsV2) == 32`, align 4;
  `sizeof(FfStrokeStyle) == 40`, align 8; `sizeof(FfStrokeStyleView) == 24`, align 4;
  `sizeof(FfEmbeddedInsert) == 172`, align 4.
- Modify: `contracts/ffi/fastform.h` — генерируется:
  `cbindgen --config cbindgen.toml --crate fastform-ffi --output contracts/ffi/fastform.h`.
- Modify: `crates/fastform-ffi/tests/{ffi_abi_v2.rs,ffi_conformance.rs,c_smoke.c}` —
  test-change: версия 3, `c_smoke` (`ff_api_version() != 3`), новые M5 прототипы/static_asserts.
- Modify: `crates/fastform-conformance/tests/m4_abi.rs` — test-change: `OLD_FUNCTIONS` 23 +
  `NEW_FUNCTIONS` 47 + `M5_FUNCTIONS` 10 = **80 функций**; `M5_FUNCTIONS = ["ff_tool_begin_v2",
  "ff_edit_restyle", "ff_doc_stroke_style", "ff_brush_params_load", "ff_resource_add_begin",
  "ff_resource_add_write", "ff_resource_add_finish", "ff_resource_add_abort",
  "ff_edit_insert_image", "ff_edit_insert_embedded"]`; список M5 типов (`FfToolParamsV2`,
  `FfStrokeStyle`, `FfStrokeStyleView`, `FfResourceAdd`, `FfEmbeddedInsert` — все 5, включая
  opaque `FfResourceAdd`; тест не фильтрует opaque) в
  `header_types_match_ffi_pod_definitions`.
- Modify: `.config/test-manifest.toml` — `test-manifest generate` / `check` после test-change.
- Tests: named new tests — нет; существующие ABI-пины обновляются (см. test-change).

**Interfaces (exact):** новые C-символы/типы уже объявлены Tasks 1–3; здесь фиксируется
публичная поверхность (`pub`, `#[unsafe(no_mangle)]`, root `pub use`, header):
10 функций и 5 типов из Contract deltas; `ff_api_version()` возвращает **3**; plugin
`api_level` остаётся **1**; `abstract`/`FfResourceAdd` opaque не превращается в POD.
Правка документации «always 2» в `lib.rs`/header — только здесь.

**Test-change / pin updates (existing tests; не новые named tests):**

| Файл | Тест/артефакт | Было (M4) | Стало (M5) |
|---|---|---|---|
| `crates/fastform-ffi/tests/ffi_abi_v2.rs` | `api_version_is_two` → `api_version_is_three` | `FF_API_VERSION == 2`, `ff_api_version() == 2`, `c_smoke` содержит `ff_api_version() != 2` | `FF_API_VERSION == 3`, `ff_api_version() == 3`, `c_smoke` содержит `ff_api_version() != 3` |
| `crates/fastform-ffi/tests/ffi_conformance.rs` | `api_version_is_two_and_plugin_api_level_is_one` → `api_version_is_three_and_plugin_api_level_is_one` | ожидание 2 | ожидание 3, plugin `api_level == 1` |
| `crates/fastform-ffi/tests/ffi_conformance.rs` | `every_new_pod_matches_design_49_size` (расширить) | только M4 POD | + M5 POD размеры/align (`FfToolParamsV2` 32/4, `FfStrokeStyle` 40/8, `FfStrokeStyleView` 24/4, `FfEmbeddedInsert` 172/4) |
| `crates/fastform-ffi/tests/ffi_conformance.rs` | `c_smoke_covers_edit_tool_brush_scene_boot_resource` / PROTOTYPES | M4-символы | + M5 прототипы/static_asserts (новые символы присутствуют в header и c_smoke) |
| `crates/fastform-ffi/tests/c_smoke.c` | версия/сценарии | `ff_api_version() != 2` | `ff_api_version() != 3`; сценарии `ff_tool_begin_v2`, restyle/style read, resource_add, insert image/embedded, негативные статусы |
| `crates/fastform-conformance/tests/m4_abi.rs` | `header_functions_match_exported_ffi_symbols` | 70 функций (23+47) | 80 функций (23+47+10) |
| `crates/fastform-conformance/tests/m4_abi.rs` | `m4_symbol_additions_preserve_old_symbols` | exact 23+47 | exact 23+47+10; старые 23 сохранены |
| `crates/fastform-conformance/tests/m4_abi.rs` | `header_types_match_ffi_pod_definitions` | M4 типы | + 5 M5 `Ff*` типов, **включая opaque `FfResourceAdd`**; тест сравнивает все `Ff*` из header с `pub struct`/`pub enum`/`pub type` в `crates/fastform-ffi/src` и не фильтрует opaque; `FfResourceAdd` становится `pub` в Step 3 promotion (до этого `source_ffi_types` его не видит) |
| `.config/test-manifest.toml` | записи затронутых файлов | 113 записей | `test-manifest generate`; `test-manifest check` |

- [ ] **Step 1: Test-change commit (red на старом ABI)** Обновить `ffi_abi_v2.rs`, `ffi_conformance.rs`, `c_smoke.c`, `m4_abi.rs` под версию 3 и M5-наборы; `cargo run -q -p xtask -- test-manifest generate` (существующие записи `ffi_abi_v2.rs`/`ffi_conformance.rs` — `not-applicable`: только sha; `m4_abi.rs` tooling — sha); stage manifest; commit `test(m5): test-change — ABI 2→3 pins и M5 symbol/type sets` (pre-commit L1 проходит: staged manifest актуален; test-diff-guard смотрит HEAD этого коммита — маркер есть).

- [ ] **Step 2: Verify red** `cargo test -p fastform-conformance --test m4_abi` → FAIL (на старом header/экспортах: нет 10 функций/5 типов); `cargo test -p fastform-ffi --test ffi_abi_v2 --test ffi_conformance` → FAIL (версия 2). Это ожидаемая красная фаза test-change (red-check не применяется).

- [ ] **Step 3: Implement** Promotion в `{tool,edit,brush,style,resource}.rs`; `pub use` в `lib.rs`; `FF_API_VERSION = 3`; `cbindgen.toml` static_assert; перегенерировать `contracts/ffi/fastform.h`; проверить `c_smoke.c` (static_assert + негативные сценарии). `cargo run -q -p xtask -- test-manifest generate` (refresh `ffi/src/lib.rs` `not-applicable` sha и др.) и `test-manifest check`.

- [ ] **Step 4: Verify (pre-commit)** `cargo test -p fastform-conformance --test m4_abi` → PASS; `cargo nextest run -p fastform-ffi` → PASS; `cargo check --workspace --all-targets --locked`; `cargo run -q -p xtask -- codegen --check` → header byte-identical; `mise run ffi-smoke` → PASS (`ff_api_version() == 3`, static_assert, негативные сценарии); `git add` кода+`.config/test-manifest.toml`; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6).

- [ ] **Step 5: Commit** `feat(m5): ABI v3 — promotion M5-символов, exports, header и c_smoke (test-change)` — финальный HEAD **обязан** содержать `test-change` (test-diff-guard читает только HEAD; маркер в Step 1-коммите не засчитывается); manifest refresh в этом же коммите; + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** единственный WP, меняющий `FF_API_VERSION`, root exports
и header; до него `m4_abi` зелёный. Неизвестный/неполный promotion ловится exact sets в
`m4_abi` и `codegen --check`. Откат — до Task 5; после — через ABI-ADR.

---

### Task 5 (WP M5a-06, T-0067): Swift contracts/FFI и test-инфраструктура

**Files:**
- Modify: `apps/ios/Sources/Shared/Contracts/**` — новые `ControlValue.swift`,
  `ValueResolving.swift`, `ExportFrameState.swift`, `ExportDialogState.swift`,
  `ExportDocumentSource.swift` (перенос протокола из `Features/Export/ExportPresenter.swift`;
  только `RectRef`/`CanvasFrame`), `RestyleDraftState.swift`, `StrokeStyleDraft.swift`,
  `StrokeStyleReading.swift`, `PencilEvent.swift`, `ImageImportContracts.swift`; обновления
  `UiState.swift`, `EditIntent.swift`, `Leaf.swift`, `DTOs.swift` (`CommandId` enum +2:
  `exportFrameEdit`=`export.frame.edit`, `exportFrameReset`=`export.frame.reset`, `builtInCases`
  и raw values; 46→48), `StrokeSummary.swift`.
- Modify: `apps/ios/Sources/Shared/Commands/{UiAction.swift,CommandId.swift}` — `UiAction`:
  `setControlValue(ref: ValueRef, value: ControlValue)`, `controlEnded(ref: ValueRef)`,
  `setExportFrameEditing(Bool)`, `updateObjectCount(Int)`; комментарий `CommandId.swift`
  «46»→«48».
- Modify: `apps/ios/Sources/Shared/State/**` — `ValueResolver.swift` (новый,
  `StateValueResolver`), `CommandDispatcher.swift` (`HostControlSink`), `EffectApplier.swift`,
  `UiStateStore.swift` — без FFI-типов.
- Modify: `apps/ios/Sources/Shared/FFI/**` — `FfiMapping.swift`,
  `DocumentEditingAdapter.swift`, `Edit.swift`, `Tool.swift`, новые
  `ExportDocumentSourceAdapter.swift` (`extension FastForm: ExportDocumentSource` — перенос из
  ExportPresenter; `bounds()`/`buildScene(viewport:)`), `ResourceAdd.swift`,
  `StrokePreviewScratch.swift`, `StrokeStyleAdapter.swift` — единственное место `Ff*`/`ff_*` и
  все FFI-границы M5.
- Modify: `apps/ios/Sources/Features/Export/ExportPresenter.swift` — **только** механическое
  удаление `protocol ExportDocumentSource` и `extension FastForm: ExportDocumentSource` (их
  перенос в `Shared/Contracts/ExportDocumentSource.swift` и
  `Shared/FFI/ExportDocumentSourceAdapter.swift`); никаких UI/export-frame изменений — они в
  Task 6. После этого файл не содержит объявлений `protocol ExportDocumentSource`/`extension
  FastForm` и FFI-токенов (`FastFormError`, `Ff*`, `ff_*`, `Shared/FFI`); ссылки на
  контрактный `ExportDocumentSource` (свойство/init/attach/isEnabled, строки ~153–173)
  остаются и допустимы, файл проходит скоупный arch-check.
- Modify: `apps/ios/Sources/Shared/Platform/DocumentPicker.swift` — реальный протокол
  `DocumentPickerPresenting` (production-адаптер над `.fileImporter`, host stub сохраняется).
- Create: `apps/ios/Sources/Shared/Platform/ImageImportNormalizer.swift` — ImageIO, utility
  queue, security-scoped access, лимиты до декода, EXIF→PNG без метаданных, natural = oriented
  dims; ошибки `import.unsupported_type`/`import.too_large`/`import.decode_failed`/
  `import.cancelled`.
- Modify: `apps/ios/Sources/Entities/**` — кроме `Entities/Tool/ToolState.swift` (Task 6);
  в частности `Entities/Tool/EraserMode.swift`: `EraserMode` Swift `.object = 0`, `.split = 1`,
  `.mask = 2`, `wireValue`, `pixelModesAvailable = true` (default остаётся `.object`).
- Modify: `xtask/src/test_diff_guard.rs` — расширить на `apps/ios/test-manifest.toml`:
  сравнение записей `(file, name)` + `sha256` на `--base`/HEAD; изменённая/удалённая запись
  без `test-change` в HEAD → violation; новые записи с assertion разрешены; bootstrap без
  базового манифеста — skip.
- Modify: `xtask/src/ios.rs` — скоупный arch-check: `Features/Inspector/**` + новые M5-файлы
  (`Features/Tools/ImportPresenter.swift`, `Features/Export/ExportPresenter.swift` — после
  переноса `ExportDocumentSource`/`FastForm` conformance в этом же Task, `Features/Export/ExportFrameOverlay.swift`,
  `Features/Tools/ToolOptionsPresenter.swift`) без `Shared/FFI`/`FastForm`/`FastFormError`/`Ff*`/`ff_*`;
  legacy-allowlist (`LibraryPresenter`, `BrushPanelPresenter`, `RecoveryPresenter`,
  `CanvasPresenter`, `EraserPresenter`, `SelectionPresenter`, `Features/Drawing/Platform/**`);
  masked-scan (комментарии/строки игнорируются; `ChangeSetProposal` не запрещён); `Shared/Contracts`
  не импортирует `Shared/FFI`. Реальные FFI-ссылки в `Features/**` по текущему коду: только
  legacy-allowlist + переносимый `ExportPresenter` extension; `SelectionOverlay`/`ToolOptionsPresenter`
  упоминают `ff_*` лишь в комментариях (masked). Ссылки на контрактный `ExportDocumentSource`
  из `Shared/Contracts` в `Features/Export/ExportPresenter.swift` (property/init/attach/isEnabled)
  разрешены и не считаются FFI-ссылками; строковый литерал `kCGPDFContextCreator: "FastForm"`
  маскируется сканером.
- Modify: `xtask/tests/{ios_arch.rs,test_diff_guard.rs}` — новые seeded-тесты; `test-change`.
  `ios_arch.rs` — существующая `not-applicable` запись в `.config/test-manifest.toml` (sha
  обновляется `generate`); `test_diff_guard.rs` — unlisted tooling-файл (в манифесте его нет;
  `generate` запись не создаёт; защищён `tooling_changes`/`test-change` в HEAD).
- Create: `apps/ios/Tests/ImportNormalizerTests.swift` — host proxy-тест нормализатора.
- Modify: `apps/ios/test-manifest.toml` — вручную добавить `[[test]]` (`target =
  "FastFormDemoTests"`, `file = "apps/ios/Tests/ImportNormalizerTests.swift"`, `name =
  "testImportNormalizerStripsMetadataAndOrientation"`), затем `xtask ios test-guard --record` и
  `xtask ios test-guard`.
- Tests: Swift `ImportNormalizerTests.swift`; xtask tests (tooling); manifests.
- Move-only check (только объявления/FFI-токены, не ссылки на контрактный тип):
  `rg -n 'protocol ExportDocumentSource|extension FastForm|FastFormError|\bFf[A-Z][A-Za-z0-9_]*|\bff_[a-z0-9_]+|Shared\.FFI' apps/ios/Sources/Features/Export/ExportPresenter.swift`
  → пусто; `rg -n 'ExportDocumentSource' apps/ios/Sources/Features/Export/ExportPresenter.swift`
  → только ссылки property/init/attach/isEnabled (~строки 153/156/164/173), без объявления;
  `rg -n 'protocol ExportDocumentSource' apps/ios/Sources/Shared/Contracts/ExportDocumentSource.swift`
  и `rg -n 'extension FastForm: ExportDocumentSource' apps/ios/Sources/Shared/FFI/ExportDocumentSourceAdapter.swift`
  → найдены. Строка `kCGPDFContextCreator: "FastForm"` (литерал) и ссылки на
  `ExportDocumentSource` из `Shared/Contracts` — допустимы; masked-сканер arch-check их не
  считает FFI.

**Interfaces (exact):**

```swift
// Shared/Contracts/ControlValue.swift
enum ControlValue: Equatable, Codable, Sendable {
    case string(String), number(Double), integer(Int), bool(Bool)
}

// Shared/Contracts/ValueResolving.swift
protocol ValueResolving {
    func value(for ref: ValueRef) -> ControlValue?
    func isEnabled(_ ref: ValueRef) -> Bool
    func isSelected(_ option: SegmentedValue, for ref: ValueRef) -> Bool
}
protocol ControlEventSink { func send(_ event: ControlEvent) }
enum ControlEvent: Equatable, Sendable {
    case setControlValue(ref: ValueRef, value: ControlValue)
    case controlEnded(ref: ValueRef)
}

// Shared/Contracts/ExportDocumentSource.swift (перенос из ExportPresenter)
protocol ExportDocumentSource: AnyObject {
    var objectCount: Int { get }
    func exportBounds() throws -> RectRef
    func exportSceneFrame(viewport: RectRef) throws -> CanvasFrame
}

// Shared/Contracts/UiState.swift
struct UiState: Equatable, Sendable {
    // существующие поля не удаляются
    var objectCount: Int                // живой ff_doc_object_count; documentEmpty == (objectCount == 0)
    var exportFrame: ExportFrameState
    var exportDialog: ExportDialogState
    var exportFrameEditing: Bool
    var restyleDraft: RestyleDraftState?
    var importing: Bool
    var pencil: PencilPresentationState
}

// Shared/Contracts/ExportFrameState.swift
enum ExportFrameMode: String, Equatable, Sendable { case content, custom }
struct ExportFrameState: Equatable, Sendable {
    var mode: ExportFrameMode
    var frame: RectRef?
}

// Shared/Contracts/ExportDialogState.swift
enum ExportArea: String, CaseIterable, Equatable, Hashable, Sendable { case content, custom }
struct ExportDialogState: Equatable, Sendable {
    var format: String          // "png"|"pdf" = ExportFormat.rawValue
    var scale: Int              // 1|2|3 = ExportScale.rawValue
    var background: String      // "canvas"|"white" = ExportBackground.rawValue
    var area: ExportArea
    var hasCustomFrame: Bool
    var enabled: Bool
    var disabledReasonKey: I18nKey?
}

// Shared/Contracts/StrokeStyleReading.swift
struct StrokeStyleInfo: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extraPresent: Bool
    var extraFields: [String: ControlValue]
    var enabled: Bool
    var disabledReasonKey: I18nKey?
}
enum StrokeStyleReadResult: Equatable, Sendable {
    case single(StrokeStyleInfo), mixed, unsupported
}
protocol StrokeStyleReading {
    func readStrokeStyle(_ ids: [ObjIdRef]) throws -> StrokeStyleReadResult
}
struct BrushRef: Equatable, Hashable, Sendable { var id: String; var version: String }
protocol BrushParamsDrafting {
    func draftExtra(brush: BrushRef, fields: [String: ControlValue]) throws -> Data
    func decodeExtra(brush: BrushRef, extra: Data) throws -> [String: ControlValue]
}
enum ExtraPatch: Equatable, Sendable { case preserve, clear, bytes(Data) }
struct StrokeStylePatch: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extra: ExtraPatch
}

// Shared/Contracts/RestyleDraftState.swift + StrokeStyleDraft.swift
struct StrokeStyleDraft: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extra: [String: ControlValue]
    var enabled: Bool
    var disabledReasonKey: I18nKey?
}
struct RestyleDraftState: Equatable, Sendable {
    var style: StrokeStyleDraft
    var targetIds: [ObjIdRef]
}

// Shared/Contracts/ImageImportContracts.swift
struct ResourceIdRef: Equatable, Hashable, Sendable { var bytes: [UInt8] /* 32-byte BLAKE3 */ }
struct ImageInsertSpec: Equatable, Sendable {
    var resourceId: ResourceIdRef
    var naturalWidth: UInt32
    var naturalHeight: UInt32
    var frame: RectRef
    var sampling: Int          // 0 nearest | 1 linear | 2 mipmap
}
struct EmbeddedInsertSpec: Equatable, Sendable {
    var resourceId: ResourceIdRef
    var posterId: ResourceIdRef?
    var mediaType: String
    var naturalWidth: UInt32
    var naturalHeight: UInt32
    var frame: RectRef
}
enum ImageImportError: Error, Equatable, Sendable {
    case unsupportedType, tooLarge, decodeFailed, cancelled
}
protocol DocumentPickerPresenting {
    @MainActor func pickImage() async throws -> URL
}
protocol ImageImportNormalizing {
    func normalize(inputURL: URL) throws -> Data      // PNG без метаданных; host-testable
    func naturalSize(ofPNG data: Data) throws -> (width: UInt32, height: UInt32)
}

// Shared/Contracts/EditIntent.swift
enum EditIntent: Equatable, Sendable {
    // существующие case delete/transform/reorder/group/ungroup
    case restyle(ids: [ObjIdRef], style: StrokeStylePatch)
    case insertImage(ImageInsertSpec)
    case insertEmbedded(EmbeddedInsertSpec)
}
protocol DocumentResourceAdding {
    func addResource(mediaType: String, data: Data, expectedSize: Int) async throws -> ResourceIdRef
}

// Shared/Contracts/PencilEvent.swift
enum PencilPreferredAction: Int, Equatable, Sendable {
    case ignore = 0, switchEraser = 1, switchPrevious = 2, showColorPalette = 3
    case showInkAttributes = 4, showContextualPalette = 5, runSystemShortcut = 6
    case unknown = -1
    init(sdkRawValue: Int) // 0…6 -> case, иначе .unknown; UIKit-independent
}
enum PencilPhase: Equatable, Sendable { case began, changed, ended, cancelled, unknown }
enum PencilEvent: Equatable, Sendable {
    case doubleTap(action: PencilPreferredAction)
    case squeeze(action: PencilPreferredAction, phase: PencilPhase)
    case barrelRoll(deltaRadians: Double)
}
struct PencilPresentationState: Equatable, Sendable {
    var predictionEnabled: Bool = true
    var palettePresented: Bool = false
    var inkAttributesPresented: Bool = false
}
```

- `StrokeStyleReading`/`BrushParamsDrafting` реализуются `StrokeStyleAdapter` в `Shared/FFI`
  (вызывает `ff_doc_stroke_style`, `ff_brush_params_load/set/finish`); `Features/Inspector`
  получает протоколы инъекцией и FFI не вызывает.
- `ImageImportNormalizer` лимиты: вход ≤ `MAX_IMPORT_INPUT_BYTES = 16 МиБ`, сторона ≤
  `MAX_IMPORT_SIDE = 8192`, пиксели ≤ `MAX_IMPORT_PIXELS = 4_000_000`, выход PNG ≤
  `MAX_IMPORT_PNG_BYTES = 24 МиБ`; тип по содержимому
  (`CGImageSourceCreateWithData`/`CGImageSourceGetType`), вход PNG/JPEG/HEIC/WebP; декод с
  EXIF-ориентацией; re-encode PNG (`UTType.png`) без EXIF/GPS/ICC; natural = oriented dims;
  temp-файлы не остаются; сеть не используется.
- `ValueResolving` семантика (`design/50 §10.1`): `export.area|format|scale|background` из
  `UiState.exportDialog` (`area.rawValue`, `format`, `.integer(scale)`, `background`);
  `inspector.style.size|opacity|color` из `restyleDraft.style` (draft/`StrokeStyleInfo`);
  `inspector.style.extra.<key>` из draft/`StrokeStyleInfo.extraFields`; `document.empty` →
  `objectCount == 0`; `document.hasObjects` → `objectCount > 0`; `exportFrame.custom` →
  `mode == .custom && validFrame != nil`; `inspector.style.editable` →
  `restyleDraft?.style.enabled == true`; reason-refs `inspector.restyle.*` → `.bool(true)`; legacy
  `selection.nonempty|selection.single|selection.multi|tool.brush|tool.eraser|tool.select|
  history.can_undo|history.can_redo|document.saved|document.save_failed|library.empty|
  recovery.active` резолвятся по `UiState`; неизвестный ref → `nil`/`false` (fail-closed).
- `UiState.documentEmpty` больше не использует `generation`/`selection`; `objectCount`
  обновляется после каждого commit/undo/redo/open/delete-all (`CanvasPresenter` уже читает
  `bridge.objectCount`).
- `PencilEvent.swift` не импортирует UIKit; `PencilPreferredAction(sdkRawValue:)` host-компилируем.
- `ExportDocumentSource` переносится без изменения сигнатур; `extension FastForm:
  ExportDocumentSource` в `Shared/FFI/ExportDocumentSourceAdapter.swift` использует
  `try bounds()`/`try buildScene(viewport:)` (существующие методы `FastForm`). `Shared/Contracts`
  не импортирует `Shared/FFI` (`RectRef`/`CanvasFrame` уже в `Shared/Contracts`).

**Named tests and assertions (3):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `testImportNormalizerStripsMetadataAndOrientation` | `apps/ios/Tests/ImportNormalizerTests.swift` | swift (host proxy) | файла/типа нет | EXIF orientation применена; EXIF/GPS/ICC/metadata отброшены; лимиты до декода (16 МиБ/8192/4M px); `natural` = oriented dims; fake picker protocol компилируется на host; `[Д]` только simulator/device-путь |
| `testArchCheckAllowsNewFilesAndBlocksFeaturesFFI` | `xtask/tests/ios_arch.rs` | xtask | Features→Shared/FFI разрешён в M4 | скоупный запрет: новый Inspector/Import-файл и seeded `Features/Export/ExportPresenter.swift` с `ff_*`/`Ff*`/`FastForm`/`FastFormError` → violation; legacy-allowlist → ok; комментарий/строка с `ff_*` и `ChangeSetProposal` → ok; `Shared/FFI/ExportDocumentSourceAdapter.swift` (`FastForm` conformance) → ok; `Shared/Contracts` не импортирует Shared/FFI; ссылки на контрактный `ExportDocumentSource` (из `Shared/Contracts`) в `Features/Export/ExportPresenter.swift` → ok; новые файлы в FSD-границах |
| `testSwiftTestDiffGuardRequiresTestChange` | `xtask/tests/test_diff_guard.rs` | xtask | guard не смотрит `apps/ios/test-manifest.toml` | изменённая/удалённая Swift-запись без `test-change` в сообщении **HEAD**-коммита → violation; с `test-change` в HEAD → ok; новая запись с assertion → ok; bootstrap без базового манифеста → skip |

**Test-change / pin updates (existing tooling tests):**
- `xtask/tests/ios_arch.rs` — добавить seeded-кейсы к существующим; `test-change`; запись
  `not-applicable` в `.config/test-manifest.toml` → sha обновляется `test-manifest generate`.
- `xtask/tests/test_diff_guard.rs` — добавить Swift-manifest кейсы; `test-change`; файл
  **не в манифесте** (unlisted tooling): `generate` его не добавляет и sha не обновляет;
  защищён `tooling_changes`/`test-change` в HEAD.
- `xtask/src/ios.rs`, `xtask/src/test_diff_guard.rs` — protected paths → `gate-change`,
  `cargo run -q -p xtask -- doctor --write-policy`; `.config/test-manifest.toml` `generate/check`
  (только `ios_arch.rs`).

- [ ] **Step 1: Red / test-change** Добавить компилируемые Swift DTO/protocols/заглушки адаптеров/нормализатора и новые xtask-тесты в существующие `xtask/tests/{ios_arch,test_diff_guard}.rs`; `cargo run -q -p xtask -- test-manifest generate` обновляет sha256 только записанной `not-applicable` записи `ios_arch.rs` (`test_diff_guard.rs` unlisted — `generate` его не добавляет и не обновляет) и застейджить манифест. Commit `test(m5): test-change — arch-check scope и Swift test-diff-guard` (L1 проходит; test-diff-guard видит `test-change` в HEAD). Swift `ImportNormalizerTests.swift` — новый файл; его `[[test]]`-запись добавить вручную в `apps/ios/test-manifest.toml` в Step 3 (Step 1 без `--record`: тело может ещё не компилироваться/тест красный). Зафиксировать red-состояние: xtask-тесты FAIL (seeded violation не ловится), Swift не собирается/тест красный.

- [ ] **Step 2: Run and verify failure** `cargo test -p xtask --test ios_arch --test test_diff_guard` → FAIL по новым кейсам; `mise run ios-build --sdk simulator` / `xcodebuild build-for-testing` — компиляция Swift (host proxy или simulator build; **не** запуск тестов: CoreSimulator runtime отсутствует, Swift runtime-тесты `[Д]`). `cargo run -q -p xtask -- ios test-guard` → FAIL до `--record` нового теста.

- [ ] **Step 3: Implement** Contracts/Commands/State/FFI DTO и адаптеры; **перенос `ExportDocumentSource`**: `Shared/Contracts/ExportDocumentSource.swift`, `Shared/FFI/ExportDocumentSourceAdapter.swift`, удалить оба блока из `Features/Export/ExportPresenter.swift` (move-only); `CommandId` 48 в Swift-источнике; нормализатор; `DocumentPickerPresenting`; arch-check scope + test-diff-guard Swift; добавить `[[test]]` для `ImportNormalizerTests.swift` и выполнить `xtask ios test-guard --record`; `cargo run -q -p xtask -- test-manifest generate` после финальных правок xtask-файлов; `cargo run -q -p xtask -- doctor --write-policy`. Никаких UI-изменений `Features/**` (кроме move-only ExportPresenter), `Shared/UI/**`, `entities/Tool/ToolState.swift` (Task 6).

- [ ] **Step 4: Verify (pre-commit)** `cargo run -q -p xtask -- test-manifest check`; `cargo test -p xtask --test ios_arch --test test_diff_guard` → PASS; `cargo run -q -p xtask -- ios arch-check`; `cargo run -q -p xtask -- ios test-guard`; move-only `rg`-команды (выше) → пусто/ожидаемые ссылки; `mise run ios-build --sdk simulator` → BUILD SUCCEEDED; `git add` кода+`.config/test-manifest.toml`+`apps/ios/test-manifest.toml`; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6). Swift unit tests: `[Д]` (CoreSimulator) кроме host-компилируемого `testImportNormalizerStripsMetadataAndOrientation` (host proxy, если харнесс доступен).

- [ ] **Step 5: Commit** `test(m5): test-change — arch-check scope и Swift test-diff-guard` + `feat(m5): Swift contracts M5, FFI-адаптеры, перенос ExportDocumentSource и ImageIO-нормализатор (gate-change, test-change)` — финальный HEAD содержит `gate-change` (коммит с `.config/policy.blake3` re-pin) и `test-change` (изменены `xtask/tests/{ios_arch,test_diff_guard}.rs`); Swift manifest `--record` staged; + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** Swift не строит CBOR/ChangeSet и не напитывает `Ff*` в
DTO; `CommandId` уже 48 в источнике, старые Swift-пины 46 обновляются в Task 6 (`design/50`
допускает); новые Swift-тесты без XCTest assertion отклоняются `ios test-guard`. Откат — до
Task 6; после — через `test-change`.

---

### Task 6 (WP M5a-07, T-0068): UI, state bindings, presenters, export frame, import, Pencil

**Files:**
- Modify: `apps/ios/Sources/Shared/UI/{Render,Slots}/**` — `SlotEnvironment.values/events`
  (default `EmptyValueResolver`/no-op sink), `LeafViews` интерактивные bindings (slider/toggle/
  color-swatch/segmented), `DescriptorRenderer` value binding без изменения закрытых `LeafKind`.
- Modify: `apps/ios/Sources/Entities/Tool/ToolState.swift` — `imageImportAllowed = true`,
  `eraserPixelControlsAvailable = true`, `insert.image` enabled (`.insertImage`), `insert.file`
  disabled `insert.disabled.later`, `pasteboardImportAllowed`/`dragDropImportAllowed = false`.
- Modify/Create: `apps/ios/Sources/Features/Export/{ExportPresenter.swift,ExportFrameOverlay.swift}`
  — `ExportPresenter.swift` уже очищен от объявлений `protocol ExportDocumentSource`/`extension
  FastForm` в Task 5 (move-only); ссылки на контрактный `ExportDocumentSource` из
  `Shared/Contracts` (property/init/attach/isEnabled) остаются;
  здесь `dialogNode(state:)`, `selectArea/beginFrameEditing/commitFrame/cancelFrameEditing/
  resetFrame/selectFormat/Scale/Background/export`, совместимая перегрузка
  `dialogNode(request:enabled:)` (делегирует в state-версию), `frame(for:)` по world bounds
  (`RectRef(x: b.x - 24, y: b.y - 24, w: b.w + 48, h: b.h + 48)`), persistence
  `canvas.exportFrame.<docRef>.{x,y,w,h,set,mode}`, лимиты §7.2, `ExportDeviceLimits`
  (production `MTLDevice.maxTextureSize2D`/bitmap check; fake в тестах), overlay-guide 8 ручек
  44×44 pt (host-only, не `UiNode`/descriptor/golden); FFI-вызовов нет.
- Modify: `apps/ios/Sources/Features/Inspector/InspectorPresenter.swift` — `inspector.style.*`
  контролы (size/opacity/color/extra по схеме), `StrokeStyleReading`/`BrushParamsDrafting`
  инъекция, `applyControl(ref,value)` → `restyleDraft`, `commitDraft()` → `EditIntent.restyle`,
  disabled причины `inspector.restyle.readonly|mixed|nonstroke|missing_brush`, сброс draft при
  смене выделения/инструмента.
- Modify/Create: `apps/ios/Sources/Features/Tools/{EraserPresenter.swift,ToolOptionsPresenter.swift,ImportPresenter.swift}`
  — eraser segmented `Object|Split|Mask` (`valueRef: tool.eraser.mode`, 0/1/2), slider
  `tool.eraser.radius` 0.5…128 default 8, Strength disabled 100%; `EraserMode` уже обновлён
  в Task 5 (`Entities/Tool/EraserMode.swift`); `ImportPresenter` через `DocumentPickerPresenting`/
  `ImageImportNormalizer`/`DocumentResourceAdding`, `UiState.importing`/ошибки `import.*`,
  сериализация импортов, read-only disabled.
- Modify: `apps/ios/Sources/Features/Drawing/**` — `GestureRouter.process(_ event: PencilEvent)`
  / `onPencilEvent` seam; prediction setting/
  scratch-preview seam (`Shared/FFI/StrokePreviewScratch.swift` уже в Task 5), `CanvasPresenter`
  wiring; создать `Features/Drawing/Platform/PencilInteractionAdapter.swift` —
  единственное место UIKit-маппинга `UIPencilInteraction.preferredTapAction/
  preferredSqueezeAction` → `PencilEvent`, `UITouch.rollAngle`/`UIHoverGestureRecognizer` →
  `.barrelRoll`; `delegate` только для `phase == .ended`.
- Modify: `apps/ios/Sources/Features/Settings/SettingsPresenter.swift` — `settings.pencil_prediction`
  On/Off (default On, Off в `UserDefaults`, en/ru).
- Modify: `apps/ios/Sources/Shared/Localization/{Strings.en.swift,Strings.ru.swift}` — ключи
  `export.frame.*`, `export.too_large`, `import.*`, `tool.eraser.*`, `inspector.style.*`,
  `inspector.restyle.*`, `settings.pencil_prediction`, a11y-метки.
- Modify: `apps/ios/Sources/Screens/**` — `CanvasScreen.swift` wiring presenters/overlays/commands;
  `LibraryScreen.swift` при необходимости; `Features/Recovery`/`Screens/Recovery` не меняются.
- Modify: `contracts/ui/ui-node.schema.json` — `$defs.CommandId.enum` (закрытый string-enum,
  строка ~162) 46→48 (+ `export.frame.edit`, `export.frame.reset`).
- Modify: `contracts/ui/slot-contract.schema.json` — **второй дублированный** закрытый enum:
  `$defs.CommandId.oneOf[0].enum` (строка ~166; `oneOf[1]` — plugin-pattern) 46→48 и
  `$defs.CommandRouteRegistryFixture.properties.host_commands.minItems`/`.maxItems`
  (строки ~2304–2305) 46→48.
- Modify: `contracts/ui/fixtures/slot/command-route-registry.json` — +2 host commands.
- Modify: `contracts/ui/fixtures/**` — переписать `state-export-dialog.json` под presenter IDs
  (`export.dialog.*`, area/format/scale/background/frame.edit/frame.reset/actions/confirm/
  cancel; confirm `enabled: "document.hasObjects"`, reset `enabled: "exportFrame.custom"`);
  создать `state-export-frame.json`, `state-restyle.json`, `state-import-error.json`.
- Modify: `xtask/src/codegen.rs` — `builtin_command_ids`: `commands.len() != 46` → 48 (только
  это; меняется в **Step 3 implementation**, не в red/test-change-коммите; `gate-change`).
- `xtask/tests/codegen.rs` — **не меняется**: в нём нет ожидания 46/48; существующий
  `codegen_accepts_the_repository` — красная фаза (schema 48 при константе 46) и зелёная
  после Step 3.
- Modify: `apps/ios/Tests/Conformance/{platform-matrix.json,snapshot-matrix.json}` — states
  18→21 (+ `state-export-frame`, `state-restyle`, `state-import-error`), slots/snapshot.
- Modify: `apps/ios/Tests/Conformance/descriptor-goldens/*.json` — регенерировать агентом из
  fixtures (не human bless).
- Tests: `apps/ios/Tests/{ExportTests,ImportTests,UiBindingTests,PredictionTests,EffectAtomicityTests}.swift`
  (`ImportTests`, `UiBindingTests`, `PredictionTests` — новые; `EffectAtomicityTests` — существующий,
  добавить `testEffectApplierAtomicRestyleAndInsert`), `GestureRouterTests.swift`,
  `ToolOptionsTests.swift` (test-change image), `CommandRouteTests.swift`, `UiNodeTests.swift`,
  `RendererTests.swift`, `DescriptorFixturesTests.swift`, `RendererConformanceTests.swift`,
  `ConformanceSupport.swift`; `apps/ios/test-manifest.toml` — вручную записи новых тестов/
  файлов (включая `EffectAtomicityTests`) + `--record` (obsolete записи в Task 6 не удаляются).

**Interfaces (exact):**
- `ExportPresenter` ID-набор `export.dialog.root|title|area|format|scale|background|frame.edit|
  frame.reset|actions|confirm|cancel`; формат/scale/background/area — `segmented` с `valueRef`
  (`export.area|format|scale|background`), выбор через `UiAction.setControlValue(ref:value:)`;
  `Edit frame` → `.exportFrameEdit` (закрывает диалог, `exportFrameEditing = true`); `Reset
  frame` → `.exportFrameReset` (enabled `exportFrame.custom`); `Export` → `export.confirm`
  (enabled `document.hasObjects`); `Cancel` → `export.cancel`.
- Export limits: `EXPORT_MAX_SIDE_PT = 8192`, `EXPORT_MAX_AREA_PT2 = 1_800_000`,
  `EXPORT_MAX_RASTER_PIXELS = 16_777_216`, `EXPORT_MAX_RASTER_SIDE_PX = 16384`,
  `EXPORT_MAX_FILE_BYTES = 64 * 1024 * 1024`, `EXPORT_MIN_FRAME_PT = 16`; clamp side→area при
  сохранении ≥16; pre-render checks до scene/bitmap/записи: `ceil(w*scale)*ceil(h*scale) ≤
  16_777_216`, `max(ceil(w*scale), ceil(h*scale)) ≤ min(16384, deviceLimit)`, `pixels*4 ≤
  64 МиБ`, файл ≤64 МиБ; иначе `LimitExceeded`/`export.too_large`; PNG scale 1/2/3, PDF page =
  frame pt, raster 2×; theme-independent; `.content` = `ExportPresenter.frame(for: bounds) =
  RectRef(x: bounds.x - 24, y: bounds.y - 24, w: bounds.w + 48, h: bounds.h + 48)` (+24 pt с
  каждой стороны, итого +48 pt по каждой оси); пустой документ (`objectCount == 0`) → Export
  disabled `export.disabled.empty`
  даже с custom frame; custom frame не меняет generation/undo/scene/`markMutated`; Reset
  удаляет ключи и возвращает `.content`; `.custom` без валидной frame → frame-editing; Fit не
  добавляет CommandId.
- `LeafViews`: slider `Slider(value: binding(leaf.valueRef, default: range.lowerBound), in:
  range, step: step, onEditingChanged: { if !$0 { events.send(.controlEnded(ref)) } })`;
  toggle `Toggle(isOn: binding)`; color-swatch → `.setControlValue(ref:.string(hex)/
  .integer(rgba))`; segmented: option string == closed `CommandId` → dispatch `CommandId`
  (M4-путь), иначе `.setControlValue(ref:, option.value)`; `.constant` запрещён; disabled по
  `enabled` → no-op; порядок: value change только draft/descriptor, commit на `controlEnded`.
- `CommandDispatcher.dispatch(_:host:controlSink:)` + `HostControlSink`; `EffectApplier` ≤1
  `applyEdit` за транзакцию, откат UI при ошибке commit.
- Pencil actions (`PencilPreferredAction`): squeeze `.showContextualPalette`/
  `.showInkAttributes`/`.showColorPalette` → палитра/панель; `.switchEraser`/`.switchPrevious`
  → инструмент; `.ignore`/`.runSystemShortcut`/`.unknown` → no-op; только `phase == .ended`;
  во время активного штриха игнорируется; double-tap: `.switchEraser` toggle с возвратом
  previous, `.switchPrevious`, палитры, остальные no-op; barrel roll — seam-событие без
  изменения `Sample`/документа/ChangeSet; prediction: tail ≤16, `PREDICTION_MAX_SAMPLES = 2000`,
  sanitize finite/sorted/`_reserved=0`, `.pencil` only, Off → M4-путь, >2000 → tail off,
  scratch `FfStroke` never `finish`/`apply`, `ff_stroke_push` чанкует 480.
- `ToolOptionsTests.testToolOptionsPopoverIs320By220` test-change: `imageImportAllowed == true`,
  `insert.image` enabled `.insertImage` (command не nil, enabled/reason отсутствуют? — enabled
  без disabled reason), `insert.file` disabled `insert.disabled.later`, pasteboard/drag-drop
  false. `testToolOptionsPopoverIs320By220` obновляется в M5a-07 (не в M5a-08).
- `UiState`/`UiAction`: `replaceState`/`updateObjectCount` обновляют `objectCount`;
  `document.empty`/`document.hasObjects` из `objectCount`.
- Swift test targets: `ExportTests.swift` (существует), `ImportTests.swift`, `UiBindingTests.swift`,
  `PredictionTests.swift` (новые), `GestureRouterTests.swift` (существует), `ToolOptionsTests.swift`,
  `CommandRouteTests.swift`, `UiNodeTests.swift`, `RendererTests.swift`,
  `DescriptorFixturesTests.swift`, `RendererConformanceTests.swift`, `ConformanceSupport.swift`.
  M5a-07 **не** редактирует `EraserTests.swift`, `InspectorTests.swift` и eraser-часть
  `ToolOptionsTests.swift` (Task 7). `A11yConformanceTests` остаются без test-change благодаря
  совместимой перегрузке `dialogNode(request:enabled:)`.

**Named tests and assertions (53):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `testExportFrameDefaultsToContentBoundsPlus24` | `apps/ios/Tests/ExportTests.swift` | swift (host proxy, если pure) | — | `.content` → `RectRef(x: bounds.x - 24, y: bounds.y - 24, w: bounds.w + 48, h: bounds.h + 48)` (+24 pt с каждой стороны, итого +48 pt по каждой оси) |
| `testExportContentFrameUsesWorldBoundsOfGroupedStrokes` | `apps/ios/Tests/ExportTests.swift` | swift/core | M4 bounds не композирует | frame для группы с transform = world union, расширенный на 24 pt с каждой стороны (`x-24,y-24,w+48,h+48`); identity-parent + не-identity child transform не удваивает transform |
| `testExportUsesCustomFrameForPngAndPdf` | `apps/ios/Tests/ExportTests.swift` | swift | — | PNG `ceil(frame×scale)`, PDF page = frame pt/2× raster |
| `testExportFramePersistsPerDocumentId` | `apps/ios/Tests/ExportTests.swift` | swift | — | сохранение/восстановление по `DocumentId`; другой документ независим |
| `testExportFrameDoesNotChangeDocumentOrGeneration` | `apps/ios/Tests/ExportTests.swift` | swift | — | frame/area/reset не меняют generation/undo/scene/`markMutated` |
| `testExportFrameEmptyOrInvalidFallsBackToContent` | `apps/ios/Tests/ExportTests.swift` | swift | — | w/h≤0, NaN/Inf, отсутствующая → content frame `x-24,y-24,w+48,h+48` |
| `testExportEmptyDocumentStillDisabledWithCustomFrame` | `apps/ios/Tests/ExportTests.swift` | swift | — | `objectCount == 0` + custom → disabled `export.disabled.empty` |
| `testExportFrameClampsToLimits` | `apps/ios/Tests/ExportTests.swift` | swift | — | clamp side ≤8192, area ≤1.8M, min 16 |
| `testExportFramePixelLimitCheckedBeforeRenderAtAllScales` | `apps/ios/Tests/ExportTests.swift` | swift | — | pixel cap проверяется до рендера для 1×/2×/3× и PDF 2×; `LimitExceeded` |
| `testExportRejectsRasterSideAboveDeviceLimitAt3x` | `apps/ios/Tests/ExportTests.swift` | swift | — | side >16384/3 pt при 3× → `LimitExceeded`/`export.too_large` до bitmap; fake `ExportDeviceLimits` с меньшим limit тоже отклоняется; 1×/2× не блокируются без причины |
| `testExportRasterBytesWithinCap` | `apps/ios/Tests/ExportTests.swift` | swift | — | `pixels*4 ≤64 МиБ`; превышение → отказ до записи; PNG/PDF файл ≤64 МиБ |
| `testExportFrameThemeIndependent` | `apps/ios/Tests/ExportTests.swift` | swift | — | light/dark байты равны с custom frame |
| `testExportFrameGuideDoesNotEnterDescriptorOrGolden` | `apps/ios/Tests/ExportTests.swift` | swift | — | overlay-guide не попадает в descriptor/canvas golden |
| `testExportFrameResetReturnsToContent` | `apps/ios/Tests/ExportTests.swift` | swift | — | Reset удаляет ключи, mode content, dialog обновлён |
| `testExportAreaCustomWithoutFrameEntersEditMode` | `apps/ios/Tests/ExportTests.swift` | swift | — | Custom без frame → frame editing; с frame → switch mode |
| `testExportDialogFixtureIdsMatchPresenter` | `apps/ios/Tests/DescriptorFixturesTests.swift` | fixture | drift в M4 | fixture и presenter имеют одинаковый набор `export.dialog.*` и leaf kinds; confirm enabled = `document.hasObjects` |
| `testExportAreaAndFrameCommandsRoute` | `apps/ios/Tests/CommandRouteTests.swift` | swift | команд нет | `export.frame.edit/reset` в закрытом реестре (48) и маршрутизируются; Reset enabled только при `exportFrame.custom` |
| `testExportDialogValuesBindFromUiState` | `apps/ios/Tests/UiBindingTests.swift` | swift | — | format/scale/background/area segmented показывают текущие значения и эмитят `setControlValue(ref:value:)` |
| `testImportNormalizesToPngAndStripsMetadata` | `apps/ios/Tests/ImportTests.swift` | swift | нет импорта | JPEG/HEIC с EXIF/GPS → PNG без метаданных, natural = oriented dims |
| `testImportTypeDetectedByContent` | `apps/ios/Tests/ImportTests.swift` | swift | — | расширение врёт, тип по ImageIO; неподдерживаемое → ошибка |
| `testImportRejectsOversizedAndUnsupported` | `apps/ios/Tests/ImportTests.swift` | swift | — | >16 МиБ, >4M px, сторона >8192, PNG >24 МиБ → локализованная ошибка, документ цел |
| `testImportMemoryAccountingWithinCap` | `apps/ios/Tests/ImportTests.swift` | swift | — | бюджет-калькулятор/трекинг буферов ≤96 МиБ; writer expected == png_len |
| `testImportRunsPreprocessingOffMainAndBlocksDocWhileWriting` | `apps/ios/Tests/ImportTests.swift` | swift | — | декод/кодирование не на main; на owner-thread только begin/write/finish + insert; UI modal |
| `testImportPickerSeamUsesRealProtocol` | `apps/ios/Tests/ImportTests.swift` | swift | — | fake `DocumentPickerPresenting` драйвит сценарий; production adapter за протоколом |
| `testInsertImageCreatesOneUndoWithoutGeneratingChangeSetInSwift` | `apps/ios/Tests/ImportTests.swift` | swift | — | Swift не имеет ChangeSet/CBOR-символов; undo один |
| `testImportDuplicateContentDeduplicatesResource` | `apps/ios/Tests/ImportTests.swift` | swift | — | повтор того же PNG → один ресурс, второй объект ссылается на тот же id |
| `testImportReadOnlyRecoveryDisabled` | `apps/ios/Tests/ImportTests.swift` | swift | — | read-only → команда disabled, `DocumentEditingError.readOnly` |
| `testImportCancelLeavesNoTempOrResource` | `apps/ios/Tests/ImportTests.swift` | swift | — | отмена picker/ошибка до begin не оставляет temp/ресурса |
| `testInsertFileRemainsDisabledUntilM6` | `apps/ios/Tests/ToolOptionsTests.swift` | swift | — | `insert.file` disabled с причиной; `insert.image` enabled (`.insertImage`) при D14; pasteboard/drag-drop false; добавлен вместе с test-change `testToolOptionsPopoverIs320By220` |
| `testResourceImportTasksAreSerialized` | `apps/ios/Tests/ImportTests.swift` | swift | — | второй импорт во время активного отклоняется/ждёт; нет параллельных writer'ов |
| `testPredictedTailNeverEntersSamplesOrDocument` | `apps/ios/Tests/PredictionTests.swift` | swift | — | сохранённый документ с prediction on/off байт-в-байт; undo/экспорт без tail |
| `testPredictionScratchStrokeIsNeverFinishedOrApplied` | `apps/ios/Tests/PredictionTests.swift` | swift | — | scratch хендл abort/free; generation/objectCount не меняются |
| `testPredictionScratchPushAcceptsBatchAbove480` | `apps/ios/Tests/PredictionTests.swift` | swift | M4: push без чанкования | scratch с 2000 сэмплами (delivered+tail) не возвращает ошибку; геометрия совпадает с чанкованной (480) |
| `testPredictedTailClearedOnLiftAndRebuildMatchesDelivered` | `apps/ios/Tests/PredictionTests.swift` | swift | — | на end tail снят; геометрия = доставленные |
| `testPredictionOnlyForPencilNotFinger` | `apps/ios/Tests/PredictionTests.swift` | swift | — | `.direct` не получает tail |
| `testPredictionSanitizesSamples` | `apps/ios/Tests/PredictionTests.swift` | swift | — | NaN/Inf/не-сортировка/>16 → усечение/отброс; `_reserved = 0` |
| `testPredictionSettingPersistsAndDisables` | `apps/ios/Tests/PredictionTests.swift` | swift | — | Off → M4-путь; persist после relaunch |
| `testPredictionDisabledAboveSampleCap` | `apps/ios/Tests/PredictionTests.swift` | swift | — | >2000 сэмплов → tail не строится/не рисуется; бюджет signpost |
| `testPencilInteractionAdapterMapsPreferredActionRawValues` | `apps/ios/Tests/PredictionTests.swift` | swift (host proxy, без UIKit) | DTO/маппинга нет | `PencilPreferredAction(sdkRawValue:)`: 0…6 = SDK `UIPencilPreferredAction` (`Ignore…RunSystemShortcut`), 99 → `.unknown`; `PencilEvent.swift` не импортирует UIKit; delegate-вызов остаётся `[Д]` |
| `testSqueezeRespectsPreferredSqueezeAction` | `apps/ios/Tests/GestureRouterTests.swift` | swift | M4: нет squeeze | все известные `PencilPreferredAction` + unknown через seam: палитры/панель без мутации; switchEraser/switchPrevious → инструмент; ignore/runSystemShortcut/unknown → no-op; только `.ended` |
| `testSqueezeShowsPaletteOnlyWhenIdleAndNeverMutates` | `apps/ios/Tests/GestureRouterTests.swift` | swift | — | idle → палитра/панель; во время штриха → no-op; документ не меняется |
| `testDoubleTapRoutingMatchesPreferredAction` | `apps/ios/Tests/GestureRouterTests.swift` | swift | M4: маппинга нет | все 7 значений + unknown через seam: switchEraser toggle с возвратом previous, switchPrevious, палитры/ink attributes, ignore/runSystemShortcut no-op; активный штрих игнорирует |
| `testBarrelRollHasNoDocumentEffectAndSeamIsExercised` | `apps/ios/Tests/GestureRouterTests.swift` | swift | — | seam доставляет roll (delta от `rollAngle`); документ/`Sample`/`ChangeSet` не меняются; событие учтено (counter=1) |
| `testLeafSliderToggleUseBoundValuesNotConstants` | `apps/ios/Tests/UiBindingTests.swift` | swift | M4 `.constant` | slider/toggle читают `ValueResolving` и эмитят `setControlValue(ref:value:)`; нет `.constant` в исходнике |
| `testLeafSegmentedEmitsControlValueOrCommand` | `apps/ios/Tests/UiBindingTests.swift` | swift | M4: только command | option-command → `CommandId`; иначе `setControlValue(ref:value:)`; disabled по `enabled` |
| `testValueResolverResolvesExportFrameInspectorAndDocumentRefs` | `apps/ios/Tests/UiBindingTests.swift` | swift | резолвера нет | `document.empty`/`document.hasObjects` ← `objectCount`; `exportFrame.custom` ← mode+valid frame; `inspector.style.*`/`inspector.restyle.mixed`; неизвестный ref → nil/disabled |
| `testUiActionSetControlValueRoutesByRef` | `apps/ios/Tests/CommandRouteTests.swift` | swift | `UiAction` без value | export/inspector refs маршрутизируются в presenter; `controlEnded(ref:)` коммитит один intent |
| `testEffectApplierAtomicRestyleAndInsert` | `apps/ios/Tests/EffectAtomicityTests.swift` | swift | — | ≤1 applyEdit; commit error откатывает UI; документ не меняется |
| `testDocumentEmptyTracksLiveObjectCountAfterDeleteAllAndUndo` | `apps/ios/Tests/UiBindingTests.swift` | swift | M4: `generation==0 && selection.isEmpty` | после delete-all (`objectCount==0`) `documentEmpty==true`, `confirm` disabled; после undo (`objectCount>0`) `documentEmpty==false`, `confirm` enabled; generation/selection не используются |
| `testDescriptorGoldensMatchFixtures` | `apps/ios/Tests/DescriptorFixturesTests.swift` | fixture | goldens старые | descriptor goldens совпадают с fixtures после регенерации агентом |
| `testPlatformMatrixListsM5States` | `apps/ios/Tests/DescriptorFixturesTests.swift` | fixture | — | `platform-matrix.json`/`snapshot-matrix.json` содержат все M5 fixtures (21 state); у UI-fixture-гейта собственное имя, milestone-гейт `plan_m5_numbers_cite_existing_artifacts` не переиспользуется |
| `testExportDialogCompatibilityOverloadMatchesStateBuilder` | `apps/ios/Tests/ExportTests.swift` | swift | — | старый `dialogNode(request:enabled:)` делегирует в `dialogNode(state:)` и даёт тот же UiNode; `A11yConformanceTests` компилируются без изменений |
| `testStrokeStyleAdapterReadsAndDraftsExtra` | `apps/ios/Tests/UiBindingTests.swift` | swift | адаптера нет | `StrokeStyleAdapter` читает style/extra через `ff_doc_stroke_style`, собирает extra через `ff_brush_params_load/set/finish`; `Features/Inspector` не вызывает FFI |

**Test-change / pin updates (M5a-07; отдельный `test-change`-коммит):**

| Файл/артефакт | Изменение |
|---|---|
| `apps/ios/Tests/UiNodeTests.swift` | `CommandId.allCases.count == 46` → 48; unique rawValue 46→48 |
| `apps/ios/Tests/CommandRouteTests.swift` | `allCases.count == 46`→48; `router.routes.count == 46`→48; после plugin `routes.count == 47`→**49**; `testCommandRouteRegistryAssignsExactlyOneRoute` обновлён; + `testExportAreaAndFrameCommandsRoute` |
| `apps/ios/Tests/RendererTests.swift` | `CommandId.allCases.count == 46`→48; `CommandRegistry.count == 46`→48 |
| `contracts/ui/ui-node.schema.json` | `$defs.CommandId.enum` 46→48 (+ `export.frame.edit`, `export.frame.reset`) |
| `contracts/ui/slot-contract.schema.json` | `$defs.CommandId.oneOf[0].enum` 46→48 (второй enum); `$defs.CommandRouteRegistryFixture.properties.host_commands.minItems`/`.maxItems` 46→48 |
| `contracts/ui/fixtures/slot/command-route-registry.json` | +2 host commands (`export.frame.edit`, `export.frame.reset`) |
| `contracts/ui/fixtures/*.json` | `state-export-dialog.json` переписан; + `state-export-frame`, `state-restyle`, `state-import-error` |
| `apps/ios/Tests/DescriptorFixturesTests.swift` | `DescriptorState.allCases.count == 18`→21; `matrixNames.count == 18`→21; новые состояния; `testDescriptorMatrixHasAllStates` и `testExportDialogFixtureIdsMatchPresenter` |
| `apps/ios/Tests/RendererConformanceTests.swift`, `ConformanceSupport.swift` | `semanticStates.count == 18`→21; ожидания 18→21; матрицы |
| `apps/ios/Tests/Conformance/{platform-matrix.json,snapshot-matrix.json}` | states 18→21; slots/snapshot обновлены |
| `apps/ios/Tests/Conformance/descriptor-goldens/*.json` | регенерировать под новые fixtures (агент, не human bless) |
| `apps/ios/Tests/ToolOptionsTests.swift` | `testToolOptionsPopoverIs320By220`: `imageImportAllowed == true`; `insert.image` enabled с `.insertImage` (без reason); `insert.file` disabled `insert.disabled.later`; pasteboard/drag-drop false |
| `xtask/src/codegen.rs` (implementation Step 3) | `commands.len() != 46`→48; меняется в Step 3, а не в Step 1; `xtask/tests/codegen.rs` не редактируется и в `.config/test-manifest.toml` отсутствует (unlisted tooling); `gate-change` в коммите с `.config/policy.blake3` re-pin |
| `apps/ios/test-manifest.toml` | вручную `[[test]]` для новых файлов/тестов (включая `EffectAtomicityTests.swift`); изменённые существующие записи (`ToolOptionsTests`, `CommandRouteTests`, `UiNodeTests`, `RendererTests`, `DescriptorFixturesTests`, `RendererConformanceTests`, `ConformanceSupport`, `ExportTests`, `GestureRouterTests`) обновляются `xtask ios test-guard --record`; obsolete-блоков в Task 6 нет; `xtask ios test-guard` |

- [ ] **Step 1: Red / test-change** Сначала `test(m5): test-change — CommandId 46→48, ToolOptions insert-image и M5 fixtures`: обновить пины/схемы (`ui-node.schema.json#/$defs/CommandId/enum`; `slot-contract.schema.json#/$defs/CommandId/oneOf/0/enum` и `#/$defs/CommandRouteRegistryFixture/properties/host_commands/minItems|maxItems`)/fixtures/матрицы/Swift-пины; `xtask/src/codegen.rs` и `xtask/tests/codegen.rs` в этом коммите **не меняются**; `.config/test-manifest.toml` Task 6 не меняет (Rust-записанных тестов нет; `xtask/tests/codegen.rs` unlisted, `generate` его не добавляет). Вручную добавить `[[test]]`-записи новых Swift-тестов (включая `EffectAtomicityTests`) в `apps/ios/test-manifest.toml`; `testToolOptionsPopoverIs320By220` и другие существующие записи пока не пере-пинены — `--record` будет в Step 3. Stub-компиляция Swift-кода для новых типов/presenters (без реализации поведения) фиксирует красную фазу (Swift red-check не применяется; runtime-тесты `[Д]` до simulator runtime).

- [ ] **Step 2: Verify failure** `cargo run -q -p xtask -- codegen --check` → FAIL (схема/фикстуры уже 48, а `xtask/src/codegen.rs` ещё ждёт 46); `cargo test -p xtask --test codegen` → FAIL (`codegen_accepts_the_repository`, та же причина; ожидание 46/48 в тесте отсутствует); `mise run ios-build --sdk simulator` + `xcodebuild build-for-testing` (компиляция; **не** запуск unit-тестов из-за отсутствия CoreSimulator runtime); `xtask ios test-guard` → FAIL до `--record`/новых тел тестов. Host-proxy pure-тесты (если харнесс доступен) — FAIL поведенчески; UIKit/XCUITest `[Д]`.

- [ ] **Step 3: Implement** `xtask/src/codegen.rs` (`commands.len() != 46`→48) → `SlotEnvironment`/`LeafViews`/`DescriptorRenderer` bindings → presenters/callbacks/overlays → `ToolState`/`EraserMode`/Pencil adapter/ImportPresenter → localization/screens → fixtures/goldens регенерация → `cargo run -q -p xtask -- doctor --write-policy`, `xtask ios test-guard --record` (обновляет существующие записи и новые объявленные), `xtask ios test-guard`. Не редактировать `xtask/tests/codegen.rs`, `EraserTests`/`InspectorTests`/eraser-часть `ToolOptionsTests` (Task 7); совместимую перегрузку `dialogNode(request:enabled:)` сохранить.

- [ ] **Step 4: Verify (pre-commit)** `cargo test -p xtask --test codegen` → PASS; `cargo run -q -p xtask -- codegen --check` → PASS; `cargo check --workspace --all-targets --locked`; `xtask ios arch-check`; `xtask ios test-guard`; `mise run ios-build --sdk simulator`; `cargo test -p fastform-conformance --test m4_abi` (не затронут); `git add` кода+`apps/ios/test-manifest.toml` (`.config/test-manifest.toml` не меняется); `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6). Swift runtime tests — `[Д]` (CoreSimulator 1174.21.0 vs 1215.3.0); host proxy только pure.

- [ ] **Step 5: Commit** `test(m5): test-change — CommandId 46→48, ToolOptions insert-image и M5 fixtures` + `feat(m5): export frame, интерактивный инспектор/ластик, импорт и Pencil-события` + `chore(m5): fixtures/goldens, codegen 48, policy re-pin (gate-change, test-change)` — **финальный HEAD-коммит** несёт `gate-change` (коммит с `.config/policy.blake3`) и `test-change` (изменены Swift-записи; `xtask/tests/codegen.rs` не менялся; guard смотрит только HEAD); + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** `CommandId` 46→48 должен совпасть во всех пинах (Swift
enum/схемы/два schema enum/registry/codegen/routes 47→49); drift ломает codegen/route tests.
Export pre-render checks и `.constant`-запрет — контракт безопасности/UX. Pencil UIKit-адаптер
изолирован; prediction не мутирует документ. Откат — до Task 7; после — `test-change`.

---

### Task 7 (WP M5a-08, T-0069): Swift test-change — Eraser/Inspector/ToolOptions и bless pin

**Files:**
- Modify: `apps/ios/Tests/EraserTests.swift` — заменить `testEraserModeIsObjectOnly`,
  `testEraserHasNoPixelMaskUi` на M5-тесты; добавить pixel-тесты.
- Modify: `apps/ios/Tests/ToolOptionsTests.swift` — только eraser pixel-часть (после Task 6).
- Modify: `apps/ios/Tests/InspectorTests.swift` — заменить
  `testInspectorStrokeParametersAreReadOnly` на интерактивные restyle-тесты.
- Modify: `apps/ios/Tests/ExportAcceptanceTests.swift` — добавить
  `testCanvasGoldenBlessMatchesRecordedHumanDecision` (до bless ожидает `pending`).
- Modify: `apps/ios/test-manifest.toml` — вручную **удалить** obsolete-блоки
  `testEraserModeIsObjectOnly` и `testEraserHasNoPixelMaskUi` (оба `file =
  "apps/ios/Tests/EraserTests.swift"`) и `testInspectorStrokeParametersAreReadOnly` (`file =
  "apps/ios/Tests/InspectorTests.swift"`) **до** `--record`, добавить `[[test]]` для новых
  тестов, затем `xtask ios test-guard --record`/`test-guard`.
- Report: список замен — в `plan/milestones/M5.md` (раздел WP-отчёта)/отчёте задачи.

**Interfaces (exact):**
- `EraserMode` Swift: `.object = 0`, `.split = 1`, `.mask = 2`; `EraserMode.allCases` = 3;
  default `.object`; `EraserPresenter`/`ToolOptionsPresenter` segmented Object/Split/Mask,
  radius slider 0.5…128 default 8, Strength disabled 100%; wire mode в `FfToolParamsV2`;
  preview меняет только `hit_ids`, end → один ChangeSet/один undo.
- Inspector: `InspectorPresenter` для выделения штрихов одной кисти показывает интерактивные
  size/opacity/color/extra; draft из `StrokeStyleReading` (fake/адаптер) совпадает с
  `ff_doc_stroke_style`; commit по release/ended → один `EditIntent.restyle`; size-only →
  extra preserve (`NULL/0`), Swift не строит CBOR; disabled причины mixed/readonly/nonstroke/
  missing_brush; M4-дефолт «без выбранного штриха секции нет» сохраняется.
- Bless pin: `canvas-golden-ios.json` остаётся `human_bless: pending`; тест требует `pending`;
  после human bless (Task 13) отдельным `test-change` переводится на `blessed`; агент
  `canvas-golden-ios.json`/`golden/**` не меняет.

**Named tests and assertions (13):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `testEraserModeHasObjectSplitMask` | `apps/ios/Tests/EraserTests.swift` | swift (simulator/runtime `[Д]`) | M4: allCases=[object] | wire 0/1/2; default object; вытесняет `testEraserModeIsObjectOnly` |
| `testEraserDefaultsToObjectMode` | `apps/ios/Tests/EraserTests.swift` | swift | — | новый ToolState/сессия без выбора → `.object` (сохранённый M4-дефолт) |
| `testEraserPixelControlsAppearForSplitAndMask` | `apps/ios/Tests/ToolOptionsTests.swift` | swift | M4: «нет pixel UI» | segmented Object/Split/Mask + radius slider 0.5…128 (default 8) + Strength disabled 100%; вытесняет `testEraserHasNoPixelMaskUi` |
| `testEraserObjectModeHasNoPixelControls` | `apps/ios/Tests/ToolOptionsTests.swift` | swift | — | в режиме Object pixel-контролов нет |
| `testEraserPixelPreviewDoesNotMutate` | `apps/ios/Tests/EraserTests.swift` | swift | — | update меняет только `hit_ids`; generation/undo не меняются |
| `testEraserPixelCommitIsOneUndo` | `apps/ios/Tests/EraserTests.swift` | swift | — | end → один ChangeSet/один undo |
| `testEraserPixelRadiusValidationAndDisabledStrength` | `apps/ios/Tests/EraserTests.swift` | swift | — | UI clamp/disabled и ошибки FFI маппятся в ключи |
| `testInspectorRestyleCommitsOnRelease` | `apps/ios/Tests/InspectorTests.swift` | swift | M4: read-only | slider/color меняют draft без apply; end/release → один restyle intent; байты документа без скрытых мутаций без commit |
| `testInspectorStrokeRestyleControlsAreInteractive` | `apps/ios/Tests/InspectorTests.swift` | swift | M4 read-only rows | выбранный штрих одной кисти → интерактивные size/opacity/color/extra; вытесняет `testInspectorStrokeParametersAreReadOnly` |
| `testInspectorRestyleDisabledForMixedSelection` | `apps/ios/Tests/InspectorTests.swift` | swift | — | mixed brush/read-only/non-stroke/missing brush → disabled с причиной |
| `testInspectorRestyleSizeOnlyPreservesExtraAppearance` | `apps/ios/Tests/InspectorTests.swift` | swift | — | смена только size передаёт extra preserve (NULL/0), не строит CBOR в Swift |
| `testInspectorRestyleSeedsStyleFromFFI` | `apps/ios/Tests/InspectorTests.swift` | swift | — | draft строится из `StrokeStyleReading` (fake/адаптер), значения совпадают с `ff_doc_stroke_style` |
| `testCanvasGoldenBlessMatchesRecordedHumanDecision` | `apps/ios/Tests/ExportAcceptanceTests.swift` | swift | M4: pinned pending | до bless требует `pending`; после human bless и `reports/ios/golden-bless.json` — отдельный `test-change` коммит переводит на `blessed`; агент не меняет |

**Test-change / pin updates (obsolete-записи удаляются вручную до `--record`):**
- `EraserTests.swift`: удалить/заменить тела `testEraserModeIsObjectOnly`,
  `testEraserHasNoPixelMaskUi`; **удалить из `apps/ios/test-manifest.toml` блоки**
  `[[test]]` с `name = "testEraserModeIsObjectOnly"` (file `apps/ios/Tests/EraserTests.swift`)
  и `name = "testEraserHasNoPixelMaskUi"` (file `apps/ios/Tests/EraserTests.swift`).
- `ToolOptionsTests.swift`: eraser-часть (после M5a-07 image-части) — заменить пины на
  segmented/radius/disabled Strength; сохранить image assertions Task 6; существующая запись
  `testToolOptionsPopoverIs320By220` остаётся (пере-пинится `--record`).
- `InspectorTests.swift`: заменить `testInspectorStrokeParametersAreReadOnly` на
  `testInspectorStrokeRestyleControlsAreInteractive` + `testInspectorRestyleDisabledForMixedSelection`
  + `testInspectorRestyleSeedsStyleFromFFI`; **удалить из `apps/ios/test-manifest.toml` блок**
  `name = "testInspectorStrokeParametersAreReadOnly"` (file `apps/ios/Tests/InspectorTests.swift`);
  M4 «нет секции без выделения» сохраняется.
- `ExportAcceptanceTests.swift`: только добавить pending-тест (до bless).
- `apps/ios/test-manifest.toml`: удалить 3 obsolete-блока + новые `[[test]]` + `--record`
  (только после удаления: `record_test_manifest` итерирует объявленные записи и падает
  `test '<name>' not found`, если тело удалено, а блок остался); `ios test-guard`.
- Коммит(ы): `test(m5): test-change — Eraser/Inspector/ToolOptions semantics + canvas bless pin`
  (финальный HEAD-коммит содержит `test-change`; + Co-Authored-By).

- [ ] **Step 1: Red / test-change** Написать/заменить Swift-тесты (stub-состояния для presenter уже из Task 6); вручную удалить obsolete-блоки `testEraserModeIsObjectOnly`, `testEraserHasNoPixelMaskUi` (`EraserTests.swift`) и `testInspectorStrokeParametersAreReadOnly` (`InspectorTests.swift`) из `apps/ios/test-manifest.toml`; вручную добавить `[[test]]` для новых тестов; убедиться, что новые тела содержат XCTest assertions. Проверка: `grep -n 'testEraserModeIsObjectOnly\|testEraserHasNoPixelMaskUi\|testInspectorStrokeParametersAreReadOnly' apps/ios/Tests/{EraserTests,InspectorTests}.swift apps/ios/test-manifest.toml` → пусто. Отметить `[Д]` для simulator/UIKit-тестов (запуск только при наличии runtime).

- [ ] **Step 2: Verify failure** `cargo run -q -p xtask -- ios test-guard` → FAIL до `--record` (sha не совпал/не объявлен; `ios-test-weakened`/`ios-test-unlisted`), но **не** `test '<name>' not found` — obsolete-записи уже удалены. Host-proxy pure-часть (если доступна) FAIL поведенчески; `xcodebuild build-for-testing` компилирует; `mise run ios-test` недоступен (CoreSimulator 1174.21.0).

- [ ] **Step 3: Implement / replace tests** Выполнить замены (без изменения production-кода вне Tasks 6; если тест выявил баг Task 6 — исправить в Task 6-зоне отдельным коммитом с `test-change`). Только после удаления obsolete-блоков и добавления новых записей: `xtask ios test-guard --record` (пересчитывает sha256 объявленных записей; отсутствующих тел нет); `xtask ios test-guard`.

- [ ] **Step 4: Verify (pre-commit)** `cargo run -q -p xtask -- ios test-guard` → ok; `grep` obsolete-имён по `apps/ios/test-manifest.toml`/`EraserTests.swift`/`InspectorTests.swift` → пусто; `cargo run -q -p xtask -- ios arch-check`; `mise run ios-build --sdk simulator`; `git add` Swift+manifest; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6); Swift runtime tests `[Д]` (не заявляются прогнанными агентом); отчёт о заменах (все три удалённые записи + новые) — в отчёте задачи/M5.md.

- [ ] **Step 5: Commit** `test(m5): test-change — Eraser/Inspector/ToolOptions semantics + canvas bless pin` (финальный HEAD содержит `test-change`; manifest записан; + Co-Authored-By).

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** старые M4-пины вытесняются явно и только `test-change`;
M4-дефолты (object default, recovery read-only, empty export disabled) сохраняются под
тестами. Bless pin не может обещать blessed до человека. Откат — `test-change`-коммит
целиком до Task 8/13.

---

### Task 8 (WP M5a-09, T-0070): Golden-документы D1–D3 вне `golden/`

**Files:**
- Modify: `crates/fastform-conformance/Cargo.toml` — dev-deps `fastform-ffi`,
  `fastform-plugin-brush-eraser`; `Cargo.lock` обновляется (dev-dep список
  `fastform-conformance` меняется) и коммитится сериализованно (перегенерация поверх
  актуального HEAD; без ручного merge; `cargo check --workspace --all-targets --locked`).
- Create: `crates/fastform-conformance/tests/golden_documents.rs` — декодировать/пере-кодировать
  и/или воспроизводить кандидатов D1–D3, печатать `DOCUMENT target=<t> fixture=<name>
  digest=<hex>`; candidate-режим до bless (`FASTFORM_GOLDEN_CANDIDATES=1`) и strict после;
  тесты `golden_documents_match_across_targets`,
  `golden_documents_candidates_are_outside_blessed_tree`.
- Modify: `crates/fastform-conformance/src/**` — хелперы (если нужны).
- Modify: `xtask/src/golden_cross.rs` — `--suite geometry|documents|all` (default `geometry`),
  `TEST_NAME`/line prefix per suite; передача `FASTFORM_GOLDEN_CANDIDATES` дочерним тестам;
  fail-closed при пустом каталоге/отсутствии target/tool; `--suite all` падает при пустом
  geometry.
- Modify: `xtask/tests/golden_cross.rs` — test-change: suite-тесты; `gate-change`.
- Create: `reports/rc/golden-candidates/documents/*.fastform` (3 документа: `split_mask.fastform`,
  `restyle_style_extra.fastform`, `import_image_resource.fastform`) + `documents.blake3`
  (по строке `<blake3>  <filename>`, sorted).
- `golden/documents/**`, `golden/manifest.blake3` — **не трогать агентом** (человек M5b-H).
- `.config/test-manifest.toml` — `mark-contract` для нового conformance test-файла
  (`tooling: M5 golden documents`), `generate/check` (sha `golden_cross.rs` — существующая
  `not-applicable` запись); policy re-pin. Запись манифеста и `Cargo.lock` сериализованы:
  коммит после Task 5 (5 → 8 для `.config/test-manifest.toml`) и поверх уже влитого
  lock-коммита; ручной merge запрещён.

**Interfaces (exact):**
- CLI: `FASTFORM_GOLDEN_CANDIDATES=1 cargo run -q -p xtask -- golden-cross --suite documents`;
  strict: `cargo run -q -p xtask -- golden-cross --suite documents` (fail-closed без
  `golden/documents/*.fastform`); `--suite geometry` — прежнее поведение; `--suite all` —
  обе suites, только после документированного human geometry bless.
- Каждый golden-документ — канонический `.fastform` (container v1), декодируется и
  пере-кодируется/воспроизводит операцию; digest одинаков на aarch64/x86_64/wasm32; missing
  target/tool = violation, не skip.
- Кандидаты лежат в `reports/rc/golden-candidates/documents/`, не в `golden/`; `golden
  compare` зелёный без них (лишний файл в `golden/` валит compare).
- Содержимое кандидатов: D1 — split/mask пиксельного ластика (из Task 1); D2 — restyle
  style+extra+bounds (из Task 2); D3 — импортированный `Image`/resource-чанк (из Task 3).
- `documents.blake3` — BLAKE3 кандидатов; human bless переносит одобренные в `golden/documents/`,
  запускает `GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless` и создаёт
  `reports/ios/golden-bless.json` (`fastform.golden-bless/1`).

**Named tests and assertions (5):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `golden_documents_match_across_targets` | `crates/fastform-conformance/tests/golden_documents.rs` | conformance/golden | теста нет | одинаковый `DOCUMENT ... digest` на aarch64/x86_64/wasm32; candidate-режим до bless, strict после; missing target/fixture → violation |
| `golden_documents_candidates_are_outside_blessed_tree` | `crates/fastform-conformance/tests/golden_documents.rs` | conformance/golden | — | кандидаты в `reports/rc/golden-candidates/documents/`; `golden/` не содержит кандидатов; `golden compare` зелёный |
| `golden_cross_documents_suite_requires_human_bless` | `xtask/tests/golden_cross.rs` | xtask | — | `--suite documents` fail-closed без blessed-файлов и без candidate-флага; `--suite all` включает обе и fail-closed при пустом geometry |
| `golden_cross_candidates_use_documents_suite_only` | `xtask/tests/golden_cross.rs` | xtask | — | acceptance M5a-09 запускает `--suite documents` с `FASTFORM_GOLDEN_CANDIDATES=1`, не `--suite all` |
| `golden_cross_geometry_suite_unchanged` | `xtask/tests/golden_cross.rs` | xtask | — | дефолтный geometry-прогон и его матрица не изменились |

**Test-change / pin updates:**
- `xtask/tests/golden_cross.rs` — существующие тесты сохраняют поведение default geometry;
  новые suite-тесты; `test-change` + `gate-change`.
- `crates/fastform-conformance/tests/golden_documents.rs` — новый tooling-файл:
  `test-manifest mark-contract --test crates/fastform-conformance/tests/golden_documents.rs
  --reason "tooling: M5 golden documents"`; после `generate` — sha256.
- `xtask/src/golden_cross.rs` — policy re-pin (`doctor --write-policy`).

- [ ] **Step 1: Red — named tests + stub** Создать `golden_documents.rs` (stub/парсинг + тесты), suite-заглушки в `golden_cross.rs`, `xtask/tests/golden_cross.rs` кейсы; `#[ignore]`/CMD-вызов теста не должен компилировать пустой suite. Добавить dev-deps в `crates/fastform-conformance/Cargo.toml` и обновить `Cargo.lock` (`cargo metadata`/`cargo check -p fastform-conformance --tests`). Манифест/lock-часть выполняется сериализованно: после manifest-коммита Task 5 (код Task 8 может разрабатываться параллельно); для нового conformance-файла: `cargo run -q -p xtask -- test-manifest mark-contract --test crates/fastform-conformance/tests/golden_documents.rs --reason "tooling: M5 golden documents"`; `cargo run -q -p xtask -- test-manifest generate` (обновляет sha `xtask/tests/golden_cross.rs` — записанной `not-applicable` tooling-записи; `golden_documents.rs` сохраняется) и застейджить манифест вместе с `Cargo.lock` (regenerate поверх HEAD; ручной merge запрещён). Кандидаты: сгенерировать детерминированно (тест/генератор) после реализации D1–D3 (Task 1–3 уже в базе).

- [ ] **Step 2: Run and verify failure** `cargo test -p xtask --test golden_cross` → FAIL (нет `--suite`/кандидатов); `cargo test -p fastform-conformance --test golden_documents` (host, candidates mode) → FAIL до генерации кандидатов/реализации хелперов. Red-check к tooling conformance/xtask тестам не применяется (они `not-applicable`/`tooling:`); новые файлы — `mark-contract`; изменённый существующий `xtask/tests/golden_cross.rs` требует `test-change` в финальном HEAD-коммите.

- [ ] **Step 3: Implement** Suite routing в `golden_cross.rs`; `golden_documents` с кандидатами/строгим режимом; сгенерировать 3 кандидата + `documents.blake3`; проверить, что `golden/` не тронут; `cargo run -q -p xtask -- test-manifest generate` (refresh sha `golden_cross.rs` tooling-записи и нового conformance entry) + `cargo run -q -p xtask -- doctor --write-policy` (xtask protected).

- [ ] **Step 4: Verify (pre-commit)** `FASTFORM_GOLDEN_CANDIDATES=1 cargo run -q -p xtask -- golden-cross --suite documents` → одинаковые digest на aarch64/x86_64/wasm32; `cargo run -q -p xtask -- golden-cross` (default geometry) → без регрессии (ожидаемо fail-closed при пустом geometry, как до M5); `cargo run -q -p xtask -- golden compare` → зелёный (кандидаты не в `golden/`); `cargo test -p xtask --test golden_cross`; `cargo test -p fastform-conformance --test golden_documents` (candidate mode); `cargo check --workspace --all-targets --locked`; `test-manifest check`; `git add` кода+`Cargo.lock`+`.config/test-manifest.toml`; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6).

- [ ] **Step 5: Commit** `test(m5): golden-документы D1–D3 — кандидаты и suite documents` + `feat(m5): golden-cross --suite documents (gate-change, test-change)` — коммит с `.config/policy.blake3` несёт `gate-change`, **финальный HEAD** — `gate-change` и `test-change` (`xtask/tests/golden_cross.rs` изменён); + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** агент не благословляет golden; `golden compare` падает на
любом лишнем файле в `golden/`; `--suite all` до geometry bless — стоп. Кандидаты — только
`reports/rc/golden-candidates/`. Откат — до Task 9/10; после — через human bless.

---

### Task 9 (WP M5b-01, T-0071): Crash log C10 — схема, словарь, Swift writer

**Files:**
- Create: `crates/fastform-diagnostics/Cargo.toml` — `std`, без UIKit, без writer, без C ABI,
  без workspace-зависимостей (только `serde`, `serde_json`, `schemars`; workspace lints);
  `#![forbid(unsafe_code)]`.
- Create: `crates/fastform-diagnostics/src/{lib.rs,code.rs,validate.rs}` — типы `CrashRecord`,
  `CrashKind`, `CrashPlatform`, `CrashPhase`, `CrashTool`, `CrashCode`; генерация/валидация
  схемы `fastform.crash/1`; закрытый словарь; фикстуры в `crates/fastform-diagnostics/fixtures/`.
- Modify: `Cargo.lock` — новый пакет `fastform-diagnostics` (+ `xtask` dependency), `schemars`/`serde` (коммитится; `--locked`). Сериализованный общий файл: перегенерировать поверх актуального HEAD (если lock-коммит Task 8 уже влит), без ручного merge; `cargo check --workspace --all-targets --locked`.
- Create/generated: `contracts/schema/crash.json` — `schemars` из Rust-типов; `xtask codegen
  --check` сравнивает байты.
- Modify: `xtask/Cargo.toml` — dependency `fastform-diagnostics` (tooling).
- Modify: `xtask/src/codegen.rs` — минимальная регистрация генерации/сравнения
  `contracts/schema/crash.json` (**только после Task 6**, `test-change`, `gate-change`).
- Modify: `xtask/tests/codegen.rs` — test-change: кейс `crash_schema_generated_matches_codegen` (файл **unlisted tooling** — в `.config/test-manifest.toml` отсутствует; `test-manifest generate` его не добавляет; защищён `tooling_changes`/`test-change` в HEAD; `mark-contract` не требуется).
- Create: `apps/ios/Sources/Shared/Diagnostics/CrashLog.swift` — единственный writer
  (`CrashLogWriter`, serial `DispatchQueue`, `enqueue(record, completion?)`, ротация temp+fsync+
  rename, file protection, marker/exception reader, MetricKit/Poisoned/exception capture hooks).
- Create: `apps/ios/Sources/Shared/Diagnostics/CrashSchema.swift` — Swift-словарь (`CrashCode`,
  `CrashKind`, `CrashPlatform`, `CrashPhase`, `CrashTool`), сверяется тестом с
  `contracts/schema/crash.json` (gen/parity; без ручного расхождения).
- Create: `apps/ios/Tests/CrashLogTests.swift` — Swift-тесты всех путей захвата/ротации/маркера.
- Modify: `apps/ios/test-manifest.toml` — вручную записи `CrashLogTests.swift` + `--record`
  (только после Task 7; сериализация Swift-манифеста).
- Modify: `.config/test-manifest.toml` — новые Rust-тесты `generate/record/check`; новые записи `crates/fastform-diagnostics/**` получают `red_status = "commit"` + `red_commit` через `red-check` + `record` (крейт НЕ в `NEW_CRATES`; greenfield-exemption не применяется).

**Interfaces (exact):**
- Rust-типы (сериализация JSON): `CrashRecord { schema: "fastform.crash/1", kind: CrashKind,
  at_unix: i64, app: CrashApp { version, build, api_version }, os: CrashOs { platform,
  version }, state: Option<CrashState { phase, tool, document_bucket }>, code: CrashCode }`;
  `additionalProperties: false`; `required: ["schema","kind","at_unix","app","os","state","code"]`;
  запись ≤ `MAX_CRASH_RECORD_BYTES = 2048`.
- `CrashCode` закрытый enum: `crash.unclean`, `crash.metrickit`, `crash.exception`,
  `crash.unknown`, `ffi.poisoned`, `save.failed`, `store.open_failed`, `store.format_too_new`,
  `store.limit_exceeded`, `import.decode_failed`, `import.too_large`, `export.render_failed`;
  `CrashCode::normalize(token)` любой неизвестный/непроверенный токен → `crash.unknown`.
- `CrashKind`: `unclean_exit|os_crash|panic|exception`; `CrashPlatform`: `ios|ipados|macos|
  android|windows|linux|web|unknown` (неизвестная строка → `unknown`); `os.version` regex
  `^[0-9]+(\.[0-9]+)*$` ≤32 символа (иначе `unknown`); `app.version` `^[0-9]+\.[0-9]+\.[0-9]+$`
  (`0.5.0`), `app.build` `^[0-9]+$`, `api_version` integer ≥0 (`3`); `state`: `phase`
  startup/idle/drawing/saving/exporting/importing/recovery; `tool` none/brush/eraser/select;
  `document_bucket` empty/1-100/101-1000/1001-10000/10001+; все опциональны; без id/содержимого/
  путей/PII.
- Marker `$APP_DATA/diagnostics/session.json`: `{state: active|backgrounded|clean, boot_id,
  at_unix}`; создаётся только при открытой документной сессии (open/new); нет документа →
  marker отсутствует/удаляется при закрытии. Переходы: open/new → `active` (atomic
  temp+rename); `sceneDidEnterBackground`: **сначала** попытка save pending-изменений, затем
  **независимо от результата** marker `backgrounded` (save failed → отдельная запись
  `save.failed`, marker не зависит); `sceneWillEnterForeground`/`didBecomeActive` → `active`;
  `willTerminate` → после попытки финального save marker `clean`; на следующем запуске:
  `clean` → записи нет, marker → `active`/удаляется; `active` → одна запись `kind:
  unclean_exit, code: crash.unclean`; `backgrounded` → **не** unclean; повреждённый/нечитаемый
  marker при прошлой сессии → `unclean_exit`/`crash.unclean`; отсутствующий без сессии —
  ничего. Инъектируемые `LifecycleEvents`/`FixedClock`/save-hook.
- MetricKit (`MXMetricManager`/`MXCrashDiagnostic`) → `kind: os_crash, code: crash.metrickit`,
  payload/стек/строки не сохраняются. `FfStatus == Poisoned` → `kind: panic, code:
  ffi.poisoned` без сообщений паники. NSException — предварительно выделенный fixed-size
  marker (`exception_marker.bin`, фиксированный C-буфер), запись async-signal-safe (write в
  заранее открытый fd, без malloc/ObjC/Swift/блокировок); на следующем запуске reader →
  `kind: exception, code: crash.exception` только для класс-токена из закрытого словаря, иначе
  `crash.unknown`; поля класса строками не хранятся; если signal-safe запись не гарантируется
  — событие не пишется (полагаемся на MetricKit).
- Writer: `$APP_DATA/diagnostics/crashes.jsonl` (одна компактная JSON-запись + `\n`), каталог
  `0700`, файл `0600`, `NSFileProtectionCompleteUntilFirstUserAuthentication`; все записи через
  один `CrashLogWriter` с serial `DispatchQueue`; API `enqueue(record, completion?)`
  потокобезопасен; ротация под той же очередью/локом: ≤`MAX_CRASH_RECORDS = 32` записей,
  файл ≤`MAX_CRASH_FILE_BYTES = 64 КиБ` (ring FIFO, отбрасывается самая старая; atomic
  temp+fsync+rename); ошибка ФС/прав → silent fail + `os_log` без PII, старт/UI не блокируются;
  только локально, без сети/crash SDK/UI-экрана; store/boot/document/`.fastform`/PNG/PDF не
  трогаются; C ABI для crash log не добавляется, Rust-writer'а нет.

**Named tests and assertions (18):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `crash_schema_validates_records_and_rejects_unknown_fields` | `crates/fastform-diagnostics/src/lib.rs` | unit/rust | crate нет | схема валидирует эталоны; лишнее поле/неизвестный code → ошибка |
| `crash_code_dictionary_is_closed_and_normalizes_unknown` | `crates/fastform-diagnostics/src/code.rs` | unit | — | только закрытый enum; неизвестный → `crash.unknown`; Swift-словарь = схеме (parity в Swift-тесте) |
| `crash_schema_generated_matches_codegen` | `xtask/tests/codegen.rs` + `xtask codegen --check` | xtask | — | `contracts/schema/crash.json` байт-в-байт из `schemars`; `codegen --check` ловит drift |
| `crash_record_never_contains_pii_or_paths_all_paths` | `fastform-diagnostics` validator + `apps/ios/Tests/CrashLogTests.swift` | unit/swift | M4 нет | каждый capture path (unclean/MetricKit/Poisoned/exception marker) с «враждебными» входами (пути/имена) → запись без `/`, `@`, UUID, строк документа; валидна схемой |
| `testCrashLogRotationBoundsRecordsAndBytes` | `apps/ios/Tests/CrashLogTests.swift` | swift | writer нет | >32 записей/>64 КиБ → старые отброшены; запись ≤2 КиБ; атомарная ротация |
| `testCrashLogConcurrentWritesAreSerialized` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | N потоков пишут одновременно через serial writer → валидный JSONL, лимиты, без гонок ротации |
| `testCrashWriterFailureDoesNotCrashOrBlock` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | ошибка ФС/прав → no-op + `os_log`; старт не падает; UI не блокируется |
| `testCrashSwiftDictionaryMatchesJsonSchema` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | `CrashCode`/`CrashKind`/`CrashPlatform`/`CrashPhase`/`CrashTool` токены = `contracts/schema/crash.json` |
| `testUncleanMarkerStateTransitions` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | launch/open→active; background→backgrounded; foreground→active; terminate→clean |
| `testUncleanMarkerBackgroundedKillIsNotUnclean` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | background kill → нет `unclean_exit`; clean только explicit |
| `testUncleanMarkerActiveKillIsUnclean` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | active marker на прошлом boot → `unclean_exit/crash.unclean` |
| `testUncleanMarkerNoDocumentDoesNotCreateRecord` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | без документа marker не создаётся; фон/убийство → записи нет |
| `testCleanWrittenOnlyOnExplicitTermination` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | `background` ≠ clean; marker `clean` пишется только на `willTerminate` (после попытки финального save) |
| `testBackgroundAlwaysWritesBackgroundedEvenWhenSaveFails` | `apps/ios/Tests/CrashLogTests.swift` | swift | M4/v2: только после успешного save | failed save → marker всё равно `backgrounded`; отдельная запись `save.failed`; ложного `unclean` нет |
| `testExceptionMarkerIsFixedSizeAndSignalSafe` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | marker фиксированного размера; reader без строк; неизвестный класс → `crash.unknown` |
| `testMetricKitCaptureStoresNoPayload` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | запись `os_crash/crash.metrickit`, без payload/стека |
| `testPoisonedStatusWritesPanicCodeWithoutStrings` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | `Poisoned` → `kind=panic`, `code=ffi.poisoned`, без сообщения паники |
| `testCrashLogDoesNotTouchStoreBootOrDocument` | `apps/ios/Tests/CrashLogTests.swift` | swift | — | `boot.json`/trial/документ/`.fastform`/PNG/PDF не меняются |

**Test-change / pin updates:**
- `xtask/tests/codegen.rs` — test-change (`crash_schema_generated_matches_codegen`; unlisted tooling:
  в `.config/test-manifest.toml` не записан и `generate` его не добавляет); `gate-change`.
- Новые xtask/conformance tooling tests (если появятся) — `test-manifest mark-contract --reason
  "tooling: ..."`; продуктовые `fastform-diagnostics` тесты — red-check + `test-manifest record`.
  `xtask/tests/codegen.rs` (существующий unlisted) — без `mark-contract`/манифест-записи.
- Swift `apps/ios/test-manifest.toml` — вручную `[[test]]` для `CrashLogTests.swift`, затем
  `xtask ios test-guard --record`/`test-guard` (после Task 7).

- [ ] **Step 1: Red-only commit (Rust skeleton + stub + named tests, `--no-verify`)** Создать `fastform-diagnostics` с компилируемыми stub-типами/функциями и тестами `crash_schema_validates_records_and_rejects_unknown_fields`, `crash_code_dictionary_is_closed_and_normalizes_unknown` (новые файлы `src/lib.rs`, `src/code.rs` — новые `commit`-записи); `cargo fmt --all`; `.config/test-manifest.toml` не стейджить; `git commit --no-verify -m "test(m5): red — crash schema и словарь"`; запомнить `<red-sha>`. Для xtask `codegen.rs`/`tests/codegen.rs` — только после Task 6; Swift `CrashLogTests.swift` — stub + записи манифеста после Task 7.

- [ ] **Step 2: Red evidence + manifest (до реализации)** `cargo nextest run -p fastform-diagnostics` → FAIL поведенчески; пока дерево равно red-блоба: `cargo run -q -p xtask -- red-check --test crates/fastform-diagnostics/src/lib.rs --parent <red-sha> --out target/red/crash_lib.json` (и `code.rs`) → `accepted: true`; `cargo run -q -p xtask -- test-manifest generate` (новые `commit`-записи); `cargo run -q -p xtask -- test-manifest record --test <path> --evidence target/red/<name>.json` для каждой новой `commit`-записи. В codegen-фазе (после Task 6) новый кейс `crash_schema_generated_matches_codegen` в `xtask/tests/codegen.rs` (unlisted tooling; без записи в манифесте) делает `cargo test -p xtask --test codegen` → FAIL до регистрации crash schema в `xtask/src/codegen.rs`; `test-change` в финальном HEAD. Swift `ios test-guard` → FAIL до `--record`.

- [ ] **Step 3: Implement** Rust-типы/словарь/валидатор/схема → codegen-фаза (после Task 6): добавить кейс `crash_schema_generated_matches_codegen` в `xtask/tests/codegen.rs` (unlisted tooling), `xtask/src/codegen.rs` регистрация + generated `contracts/schema/crash.json` → `CrashSchema.swift`/`CrashLog.swift` (serial writer, marker transitions, MetricKit, Poisoned, exception fixed marker) → `test-manifest generate` (refresh sha только записанных продуктовых/tooling-записей; `xtask/tests/codegen.rs` не добавляет) + `test-manifest mark-contract` для новых xtask/conformance tooling-файлов (если появились; не для `codegen.rs`) + `doctor --write-policy` (xtask protected) → Swift manifest `[[test]]` записи (новые) + `xtask ios test-guard --record`/`test-guard`.

- [ ] **Step 4: Verify (pre-commit)** `cargo nextest run -p fastform-diagnostics` → PASS; `cargo test -p xtask --test codegen` → PASS; `cargo run -q -p xtask -- codegen --check`; `cargo check --workspace --all-targets --locked`; `cargo clippy --workspace --all-targets` (новый крейт без unsafe); `cargo run -q -p xtask -- ios test-guard`; `cargo run -q -p xtask -- test-manifest check`; `git add` кода+`Cargo.lock`+manifest; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6). Swift runtime-тесты `[Д]` (или host proxy, если pure-часть без UIKit); C ABI не меняется (`m4_abi` зелёный).

- [ ] **Step 5: Commit** `test(m5): red — crash schema и словарь` (red-only, `--no-verify`) + `feat(m5): crash log — схема fastform.crash/1, словарь и Swift CrashLogWriter (gate-change, test-change)` — серия: Rust-часть, codegen, Swift-часть; коммит с `.config/policy.blake3` несёт `gate-change`, финальный HEAD — `test-change` (изменён `xtask/tests/codegen.rs` и др.); `Cargo.lock` сериализован; + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** единственный writer — Swift; Rust не пишет файлы и не
добавляет C ABI; marker `backgrounded` пишется всегда после попытки save; без документа marker
не создаётся; никаких PII/путей/строк; fixed-size exception marker без malloc/ObjC/Swift.
Ошибка маркера даёт ложный `unclean`/safe mode. Откат — до Task 10; после — через design/ADR.

---

### Task 10 (WP M5b-02, T-0072): Host-бенчи, acceptance probes и CSV

**Files:**
- Create: `crates/fastform-conformance/src/rc_bench.rs` — host-бенчи/CSV writer; Modify
  `crates/fastform-conformance/src/lib.rs` — `pub mod rc_bench;`.
- Create: `crates/fastform-conformance/tests/rc_bench.rs` — ignored host-тест
  `rc_bench_writes_all_host_artifact_schemas` + schema/построители; использует dev-deps из
  Task 8 (`fastform-ffi`, `fastform-plugin-brush-eraser`).
- Create: `reports/rc/{w2,t0_batch,restyle_replay,preview_replay,import_finish,memory_host}.csv`
  — агент, все помечены `proxy`/`scope=proxy`; committed как доказательство.
- Create: `apps/ios/Sources/Shared/Diagnostics/AcceptanceProbe.swift` — probes/signposts с
  инъектируемым временем/событиями (W1-A, W8, restyle, preview replay, import finish, memory).
- Modify: `apps/ios/Sources/Shared/Diagnostics/Signposts.swift` — новые `SignpostMetric` с
  `rawValue` = точное CSV-имя (`metrics.csv`): `w1aLatency = "w1a.latency"`,
  `w8ColdStart = "w8.cold_start"`, `w8Activation = "w8.activation"`,
  `w8FirstStroke = "w8.first_stroke"`, `editRestyle = "edit.restyle"`,
  `strokePreviewReplay = "stroke.preview_replay"`,
  `importResourceFinish = "import.resource.finish"`; `signpostName: StaticString` — отдельное
  диагностическое имя (`acceptance.w1a`, `app.launch`, `app.activation`, `stroke.first_ink`,
  `edit.restyle`, `stroke.preview_replay`, `import.resource.finish`). M4-метрики включая
  `canvas.frame`, `scene.build` сохраняются (`rawValue == signpostName`). `app.first_frame` —
  diagnostic event/interval (новый `Signposts.event(named: "app.first_frame")`/`DiagnosticMetric`
  или отдельный case вне `SignpostMetric`, **не** CSV metric); `PerformanceMetricsRecorder.record`
  продолжает писать `metric.rawValue` (= CSV).
- Modify: `apps/ios/Sources/Shared/Diagnostics/PushLog.swift` — только при необходимости
  новых scope/метрик; заголовок `run,target,stroke,push,samples,duration_ns` не меняется.
- Modify/Create: `apps/ios/Tests/AcceptanceProbeTests.swift` (новый), `PerformanceTests.swift`
  (только если нужны новые scope/метрики; device-only).
- Modify: `apps/ios/test-manifest.toml` — вручную записи `AcceptanceProbeTests.swift` + `--record`
  (после Task 9; Swift-коммит после M5b-01).
- Modify: `.config/test-manifest.toml` — `mark-contract` для `rc_bench.rs` (`tooling:
  conformance host bench`) / `generate/check`.

**Interfaces (exact):**
- CSV-схемы (`design/50 §12.1`, каждая строка — своя схема, не generic):
  - `reports/ios/metrics.csv`: `run,target,metric,scope,sample,duration_ns`; `metric` ∈
    `w1a.latency`, `w8.cold_start`, `w8.activation`, `w8.first_stroke`, `canvas.frame`,
    `scene.build`, `scene.rebuild`, `edit.incremental`, `selection.preview`, `hit_test`,
    `tool.update`, `doc.save`, `doc.open`, `edit.restyle`, `stroke.preview_replay`,
    `import.resource.finish`, `export`; `scope` = `strokes=10000`, `strokes=1000`,
    `samples=2000`, `samples=5000`, `import`, W1-A/W8 документированные; device-гейты только
    `target=device`.
  - `reports/ios/push.csv`: `run,target,stroke,push,samples,duration_ns` (формат `PushLog`;
    device gate строки `samples=480`).
  - `reports/ios/rc-size.csv`: `run,kind,target,metric,value,unit,provenance`; `kind=footprint`
    (`metric=phys_footprint`, bytes, `target=device`, `provenance=instruments:<trace>`);
    `kind=archive` (`metric=app_bytes|ipa_bytes`, bytes, `target=archive|ios`,
    `provenance=sha256:<64hex>;path=<repo-relative>`); duration/сэмплов нет.
  - `reports/rc/w2.csv`: `run,metric,scope,sample,duration_ns` (`scope=proxy`, C ABI ≤1 мкс).
  - `reports/rc/t0_batch.csv`: `run,brush,samples,push,duration_ns` (`samples=480`, p99 ≤0.8 мс;
    не W3).
  - `reports/rc/restyle_replay.csv`: `run,samples,scope,sample,duration_ns` (`samples=5000`,
    `scope=proxy`, p95 ≤16.7 мс; replay чанками 480).
  - `reports/rc/preview_replay.csv`: `run,samples,scope,sample,duration_ns` (`samples=2000`,
    `scope=proxy`, p95 ≤4 мс; через чанкованный `ff_stroke_push`).
  - `reports/rc/import_finish.csv`: `run,png_bytes,scope,sample,duration_ns` (`scope=proxy`,
    p95 ≤16.7 мс; один BLAKE3 + move).
  - `reports/rc/memory_host.csv`: `run,phase,peak_bytes,scope` (`phase` ∈
    `off_main|owner|finish|baseline`, `peak_bytes` int, `scope=proxy`; пик ≤96 МиБ incremental).
- `AcceptanceProbe` интервалы и явный маппинг diagnostic signpost → CSV metric:
  `app.launch` (process start→first frame) → `w8.cold_start`; `app.first_frame` → diagnostic
  only (no CSV row; промежуточная отметка внутри launch); `app.activation` → `w8.activation`;
  `stroke.first_ink` → `w8.first_stroke`; `acceptance.w1a` (delivered touch time →
  `CAMetalLayer.presentedTime`; 30 штрихов cold/warm) → `w1a.latency`; `edit.restyle` →
  `edit.restyle`; `stroke.preview_replay` (≤2000 samples) → `stroke.preview_replay`;
  `import.resource.finish` → `import.resource.finish`. `PerformanceMetricsRecorder` (`metrics.csv`)
  пишет `SignpostMetric.rawValue` (CSV-имя), `PushLog` (`push.csv`) уже существует;
  `target=device` только на устройстве.
- Device-гейты (человек `[Д]`): W1-A p95 ≤55/p99 ≤60 мс; W8 cold start ≤400 мс, первый штрих
  ≤500 мс от активации; W4/M4: rebuild/incremental/preview ≤16.7 мс 10k, hit ≤1 мс, tool ≤2 мс,
  save ≤16.7 мс/1k и ≤100 мс/10k, open ≤100 мс 10k; память footprint ≤250 МиБ, `.ipa`/`.app`
  ≤50 МБ; import finish p95 ≤16.7 мс, footprint ≤96 МиБ; T0 batch p99 ≤0.8 мс; preview p95
  ≤4 мс; restyle 5k p95 ≤16.7 мс. W3 — **не измеряется в M5** (open/M6 при D15); W1-AΔ —
  `inherited`, не новый gate.
- Host-команда генерации CSV: `cargo test --release -q -p fastform-conformance --test
  rc_bench -- --ignored --nocapture rc_bench_writes_all_host_artifact_schemas` (пишет
  `reports/rc/*.csv`); проверка схем: `cargo test -p fastform-conformance --test rc_bench`.
- `testAcceptanceCsvSchemaMatchesReportReader` (Swift-часть M5b-02) сверяет writer и
  зафиксированную таблицу схем §12.1 (scope-строки producer'ов `strokes=10000`/`strokes=1000`/
  `samples=2000`/`samples=5000`/`import`, метрики `canvas.frame`/`scene.build` наряду с M5);
  xtask-reader проверяется в Task 12 `release_check_validates_artifact_schemas_per_file` на тех
  же committed CSV.

**Named tests and assertions (5):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `testLatencyProbeEmitsCsvSchemaWithInjectedTimes` | `apps/ios/Tests/AcceptanceProbeTests.swift` | swift (host proxy) | probe нет | probe пишет строки схемы `run,target,metric,scope,sample,duration_ns`; `metric` — точные CSV-имена `w1a.latency`, `w8.cold_start`, `w8.activation`, `w8.first_stroke`, `edit.restyle`, `stroke.preview_replay`, `import.resource.finish`; diagnostic-имена `app.launch`/`app.first_frame`/`app.activation`/`stroke.first_ink`/`acceptance.w1a` в CSV **отсутствуют**; `target=device` только в device-режиме |
| `testStartupProbeMeasurementsAndSignposts` | `apps/ios/Tests/AcceptanceProbeTests.swift` | swift (host proxy) | — | diagnostic signpost-имена `app.launch`/`app.first_frame`/`app.activation`/`stroke.first_ink` и интервалы/значения по инъекции; CSV-маппинг на `w8.cold_start`/`w8.activation`/`w8.first_stroke`; `w8.cold_start` = launch interval, `app.first_frame` не создаёт CSV-строку |
| `testAcceptanceCsvSchemaMatchesReportReader` | `apps/ios/Tests/AcceptanceProbeTests.swift` + таблица §12.1 | swift/xtask | — | writer и reader согласны по схеме; reader принимает `scope` producer'ов (`strokes=10000`/`strokes=1000`/`samples=2000`/`samples=5000`/`import`) и **точные** metric-имена (`w1a.latency`, `w8.cold_start`, `w8.activation`, `w8.first_stroke`, `canvas.frame`, `scene.build`, `scene.rebuild`, `edit.incremental`, `selection.preview`, `hit_test`, `tool.update`, `doc.save`, `doc.open`, `edit.restyle`, `stroke.preview_replay`, `import.resource.finish`, `export`), отвергает diagnostic-имена (`acceptance.w1a`, `app.launch`, `app.activation`, `stroke.first_ink`, `app.first_frame`); см. Решённое противоречие 4 |
| `testPushLogHeaderAndRows` | `apps/ios/Tests/AcceptanceProbeTests.swift` | swift | — | `PushLog.header == "run,target,stroke,push,samples,duration_ns"`; reader принимает формат для `push.csv` |
| `rc_bench_writes_all_host_artifact_schemas` | `crates/fastform-conformance/tests/rc_bench.rs` | rust (host proxy, ignored) | бенча нет | w2/t0_batch/restyle_replay/preview_replay/import_finish/memory_host CSV имеют схемы §12.1; proxy-скоуп; 2000-сэмпловый preview и 5k restyle идут чанкованно; все 6 файлов committed с N>0 |

**Test-change / pin updates:**
- Новые tooling-тесты `crates/fastform-conformance/tests/rc_bench.rs` — `test-manifest
  mark-contract --test ... --reason "tooling: M5 rc host bench"`; `generate/check`.
- Swift `apps/ios/test-manifest.toml` — вручную `[[test]]` для `AcceptanceProbeTests.swift`,
  `--record`/`test-guard` (Swift-коммит после M5b-01).

- [ ] **Step 1: Red — stub + named tests** Создать `rc_bench.rs`/`tests/rc_bench.rs` (stub writer с пустыми файлами/схемой) и `AcceptanceProbe.swift`/`AcceptanceProbeTests.swift` (stub времени), `Signposts` новые CSV-случаи + diagnostic `signpostName`/`app.first_frame`; `cargo run -q -p xtask -- test-manifest mark-contract --test crates/fastform-conformance/tests/rc_bench.rs --reason "tooling: M5 rc host bench"`; Swift `[[test]]` entries для `AcceptanceProbeTests.swift` — вручную после Task 9 (новые записи; `--record` в Step 3; `PerformanceTests` не менять, если новые scope/метрики не нужны; при его изменении существующие записи требуют `test-change` в HEAD).

- [ ] **Step 2: Run and verify failure** `cargo test -p fastform-conformance --test rc_bench` → FAIL (нет CSV/схем); `cargo test --release -q -p fastform-conformance --test rc_bench -- --ignored --nocapture` → FAIL до реализации; Swift host proxy/compile — FAIL, simulator/device `[Д]`.

- [ ] **Step 3: Implement** Host-бенчи/CSV writer (w2 C ABI, T0 batch 480 через pencil push, restyle replay 5k, preview replay 2000, import finish один BLAKE3, memory accounting phases) → прогнать ignored-тест → committed `reports/rc/*.csv` с proxy-скоупом → AcceptanceProbe/Signposts/PerformanceMetricsRecorder/PushLog (CSV metric = `SignpostMetric.rawValue`; `signpostName` отдельно; `app.first_frame` только diagnostic) → Swift `[[test]]` записи для `AcceptanceProbeTests.swift` + `xtask ios test-guard --record` → `cargo run -q -p xtask -- test-manifest generate`/`check` (новый `rc_bench` tooling-entry).

- [ ] **Step 4: Verify (pre-commit)** `cargo test -p fastform-conformance --test rc_bench` → PASS; ignored-прогон пишет все 6 CSV (заголовки/колонки §12.1, N>0, `proxy`); `cargo check --workspace --all-targets --locked`; `cargo run -q -p xtask -- ios test-guard` (Sw); `cargo run -q -p xtask -- test-manifest check`; `git add` кода+manifest; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6). Device-прогон W1-A/W8/W4/память/import — протокол `reports/ios/README.md`, человек `[Д]` (Task 13), агент не выдумывает числа.

- [ ] **Step 5: Commit** `test(m5): host-бенчи W2/T0/restyle/preview/import/memory` + `feat(m5): acceptance probes, signposts и CSV-метрики` (+ Co-Authored-By; `test-manifest` обновлён; финальный HEAD несёт `test-change`, если изменён существующий `PerformanceTests.swift`/записанные Swift-записи, иначе новые записи разрешены; Swift-манифест — после Task 9).

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** host-числа — только `proxy`, не W3 и не device p95; T0
native-бенчи не переименовываются в W3; preview 2000 и restyle 5k обязаны идти чанкованно;
память/размер — device `[Д]`. При превышении порога — стоп/отчёт, не fallback-обман. Откат —
до Task 11; после — через решение человека.

---

### Task 11 (WP M5b-03, T-0073): Документы, версия 0.5.0, privacy и черновик M5.md

**Files:**
- Create: `RELEASING.md` — версия/build, privacy manifest, export compliance, signing/Team,
  archive/export/upload, `release-check`, TestFlight checklist, rollback, incident log;
  ссылка на `golden/README.md`/`reports/ios/README.md` и `golden-bless.json`.
- Create: `docs/incidents.md` — шаблон (правила: только коды/версии/даты, без PII/путей/строк
  документа; запись при первом реальном инциденте/серии crash-записей).
- Create: `CHANGELOG.md` — запись `0.5.0 — M5` (состав M5a/M5b, ограничения, W3/W1-AΔ статус,
  scope defaults); сверяется с Info.plist.
- Create: `apps/ios/Support/PrivacyInfo.xcprivacy` — `NSPrivacyTracking = false`, нет
  собираемых типов данных; required-reason API: только реально используемые категории, включая
  `NSPrivacyAccessedAPICategoryUserDefaults` reason `CA92.1` (камера/export frame/settings);
  crash log локален.
- Modify: `apps/ios/project.yml` — `MARKETING_VERSION = 0.5.0`, `CURRENT_PROJECT_VERSION = 5`;
  добавить `Support/PrivacyInfo.xcprivacy` в ресурсы бандла (сейчас только `Sources`,
  `Bridging`, `Assets.xcassets`); bundle id не менять до решения человека (M5-D7).
- Modify: `apps/ios/Support/Info.plist` — `CFBundleShortVersionString = $(MARKETING_VERSION)`,
  `CFBundleVersion = $(CURRENT_PROJECT_VERSION)`, `ITSAppUsesNonExemptEncryption = false`
  (стандартные API, честно).
- Modify: `apps/ios/README.md`, `reports/ios/README.md` — новые метрики/CSV (`push.csv`,
  `rc-size.csv`, `golden-bless.json` schema/поля), M5-сценарий/протокол device-прогона
  (10 cold launches, 30 strokes/cell, trace+png, `devicectl`), порядок human bless.
- Modify: `reports/ios/device-checklist.md` — шаблон: 12 пунктов §7.4 + M5-сценарий (pixel
  erase, restyle, import, export frame, double-tap/squeeze/barrel roll), SHA артефактов; все
  пункты `pending` до человека.
- Modify: `golden/README.md` — документировать `reports/ios/golden-bless.json` (корневой `golden/README.md` — документация, не golden-данные: `xtask golden compare` исключает только `<root>/README.md`; `golden/manifest.blake3`/`golden/documents/**` не трогаются)
  (`schema: fastform.golden-bless/1`, `blessed_by: human`, ISO дата, `manifest_blake3`,
  `documents`, `canvas_human_bless: blessed`, `canvas_golden_sha256`) и порядок human bless. Правка `golden/README.md` не меняет `golden/manifest.blake3` и проходит `xtask golden compare` (root README exempt; вложенные README — нет).
- Create: `plan/milestones/M5.md` — черновик: `status: review`, цель/scope, WP/ссылки,
  **tracked раздел scope-confirmation** (M5-D15: M5a/M5b split, P7b/`DocumentQueue` excluded,
  W3→M6, TestFlight (b); agent-proposed на go-ahead 2026-12-20, требует явного подтверждения
  человека с датой в этом файле; gitignored `.superpowers` не доказательство), Числа
  (ссылки на существующие committed артефакты), go/no-go шаблон, «Сделано/Не сделано»,
  человеческие гейты pending; **не** заявляет M3/M4 signed.

**Interfaces / checks:**
- `PrivacyInfo.xcprivacy` — валидный plist; `NSPrivacyTracking=false`; аудит реально
  используемых required-reason API (UserDefaults `CA92.1`; не добавлять категории без
  использования); crash log без сети/сбора.
- Версия: `Info.plist` использует `$(MARKETING_VERSION)`/`$(CURRENT_PROJECT_VERSION)`;
  `CHANGELOG.md` и `Info.plist` = `0.5.0`/build `5`; `ITSAppUsesNonExemptEncryption = false`.
- `M5.md` черновик пригоден для `milestone_m5` (Task 12): заголовок таблиц, ссылки
  существуют, scope-confirmation записан как agent-proposed/неподписанный, статус M3/M4 не
  signed.
- Документы не подменяют device-артефакты; строки TestFlight не «deferred» без подтверждения.

**Gate checks (no new named tests):**
- [ ] **Step 1: Verify absence/baseline** `test ! -f RELEASING.md`; `test ! -f docs/incidents.md`; `test ! -f CHANGELOG.md`; `test ! -f apps/ios/Support/PrivacyInfo.xcprivacy`; `grep -q 'MARKETING_VERSION' apps/ios/project.yml` → не найдено; `grep -q '1.0' apps/ios/Support/Info.plist`; `test ! -f plan/milestones/M5.md` → ожидаемо отсутствуют (red-документальная фаза, без `red-check`).

- [ ] **Step 2: Draft documents** Написать документы/черновик M5.md; сохранить `pending` в checklist/canvas golden; никаких device-чисел/TestFlight-строк.

- [ ] **Step 3: Implement config/generated metadata** `project.yml` (версия/privacy resource) → `Info.plist` variables/compliance → `PrivacyInfo.xcprivacy`; `xcodegen generate` (если нужен локальный `.xcodeproj`, не коммитится/генерируется заново).

- [ ] **Step 4: Verify (pre-commit)** `plutil -lint apps/ios/Support/Info.plist apps/ios/Support/PrivacyInfo.xcprivacy` → OK; `xmllint --noout apps/ios/Support/PrivacyInfo.xcprivacy`; `mise run ios-build --sdk simulator` → BUILD SUCCEEDED (version/resources в бандле); `cargo run -q -p xtask -- agents check`; `cargo run -q -p xtask -- codegen --check`; `mise run verify`.

- [ ] **Step 5: Commit** `docs(m5): RELEASING, incidents, CHANGELOG, PrivacyInfo, версия 0.5.0 и черновик M5.md` (+ Co-Authored-By).

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** версия/`PrivacyInfo`/export compliance — вход `release-check`
(M5b-04); неверные ключи/отсутствие resources ломают сборку/подпись; TestFlight/бандл id не
менять без человека; M5.md не должен заявлять signed/deferred. Откат — до Task 12; после —
`release-check` ловит.

---

### Task 12 (WP M5b-04, T-0074): `xtask release-check`, `milestone_m5`, `mise`

**Files:**
- Create: `xtask/src/release_check.rs` — `Args` (`root`, `#[arg(long)] ci_unsigned: bool`),
  strict (default) и `--ci-unsigned`; проверки 1–10 `design/50 §12.4`; чтение только указанных
  путей/схем; отчёты NO-GO; без сети/подписи/загрузки/изменения артефактов.
- Modify: `xtask/src/lib.rs` — `pub mod release_check;`.
- Modify: `xtask/src/main.rs` — `ReleaseCheck(xtask::release_check::Args)` + dispatch
  `xtask::release_check::run(&args)`.
- Create: `xtask/tests/release_check.rs` — 13 named tests (fixtures/temp roots).
- Create: `xtask/tests/milestone_m5.rs` — 6 named tests (M5 package gates, review-фаза).
- Modify: `mise.toml` — `[tasks.release-check]` (`run = "cargo run -q -p xtask -- release-check"`
  или с аргументами; `--ci-unsigned` через extra args).
- Modify: `plan/milestones/M5.md` — Числа/ссылки, актуальные для review-фазы (numbers cite
  committed artifacts; human gates pending; scope-confirmation remains unconfirmed).
- Modify: `.config/test-manifest.toml` — `mark-contract` для новых xtask tooling-файлов:
  `cargo run -q -p xtask -- test-manifest mark-contract --test xtask/tests/release_check.rs
  --reason "tooling: M5 release-check gate"` и `... --test xtask/tests/milestone_m5.rs
  --reason "tooling: M5 milestone package gates"`, затем `generate/check`; policy re-pin
  (`doctor --write-policy`). Новые файлы — additions (tooling_changes их разрешает); если
  существующий записанный xtask-тест не меняется, `test-change` не требуется.

**Interfaces (exact):**
- `release-check` (L4/local, не заменяет `verify`/`verify-l2`):
  1. **Машинные гейты:** `verify-l2` (включая `ios arch-check`, `ios test-guard`, расширенный
     `test-diff-guard`), `cargo nextest run --workspace --locked`, `cargo test --workspace
     --doc`, `xtask codegen --check`, `xtask test-manifest check`, `xtask agents check`,
     `xtask tasks check`.
  2. **ABI/версии:** `ff_api_version() == 3`; `ffi-smoke`; static_asserts; WIT validate +
     `tool_error_wit_matches_rust_contract` + `eraser_wit_matches_rust_contract` (+ selection);
     WIT package `1.1.0`; `crash.json` codegen; `format_version`/`container_version` без
     изменений.
  3. **Milestone/числа:** `plan/milestones/M5.md` существует, `status: review|signed` (только
     канонические; `accepted` не принимается); Числа ссылаются только на существующие
     committed артефакты (`plan_m5_numbers_cite_existing_artifacts`, не переиспользует имя
     M4-гейта для UI); кандидаты не в `golden/` без bless.
  4. **Device-артефакты (схема на файл):** `reports/ios/metrics.csv` — header
     `run,target,metric,scope,sample,duration_ns`, metric из полного списка M4+M5 probes
     (включая `canvas.frame`/`scene.build`), scope producer'ов (`strokes=10000`,
     `strokes=1000`, `samples=2000`, `samples=5000`, `import`, W1-A/W8 документированные);
     `reports/ios/push.csv` — header `PushLog`, gate-строки `samples=480`; `reports/ios/rc-size.csv`
     — `run,kind,target,metric,value,unit,provenance`, отдельные `kind=footprint`
     (`target=device`, `phys_footprint`, bytes) и `kind=archive` (`app_bytes|ipa_bytes`, bytes,
     provenance `sha256:<64hex>;path=<repo-relative>`); все гейтовые строки `target=device`;
     `proxy|simulator|host|ci` отклоняются для device-гейтов; пороги pinned M5-D8; для каждой
     метрики — порог/факт/вердикт/N/артефакт/sha256; W3/W1-AΔ не принимаются как закрытые.
  5. **Host-артефакты (all six):** `reports/rc/{w2,t0_batch,restyle_replay,preview_replay,
     import_finish,memory_host}.csv` существуют, проверяются по своим схемам §12.1, помечены
     `proxy`-скоупом (T0 batch p99 ≤0.8 мс; preview ≤4 мс для 2000; restyle 5k ≤16.7; import
     finish ≤16.7; memory ≤96 МиБ); proxy не смешивается с device.
  6. **Человеческие гейты:** `reports/ios/device-checklist.md` без `pending`; подпись и
     sha256 совпадают с `reports/ios/*`; canvas golden `human_bless == "blessed"` **и**
     tracked `reports/ios/golden-bless.json` (`schema: "fastform.golden-bless/1"`,
     `blessed_by: "human"`, ISO дата, `manifest_blake3 == BLAKE3(golden/manifest.blake3)`,
     `documents ==` записи `golden/documents/*` манифеста, `canvas_human_bless == "blessed"`,
     `canvas_golden_sha256 == SHA-256(canvas-golden-ios.json)`); `golden/documents/*.fastform`
     присутствуют и соответствуют манифесту; `plan/milestones/{M3,M4}.md` `status: signed`
     (не `accepted`) — иначе NO-GO.
  7. **Scope override (M5-D15):** обязательна явная запись человека в **tracked**
     `plan/milestones/M5.md` с датой для трёх отклонений от `design/43`: W3→M6, TestFlight
     deferral (D7=b), P7b/`DocumentQueue` excluded; gitignored `.superpowers/...` не читается;
     без подтверждения строки scope deviation и TestFlight = NO-GO (не «ok»); при D7=b
     (подтверждённом) строка TestFlight — `deferred (D7=b, confirmed <date>)`, при D7=a —
     принятая сборка; молчаливый deferred → fail.
  8. **Сборка/подпись:** `mise run ios-ffi` собирает release `libfastform_ffi.a`
     (`aarch64-apple-ios`); `xcodebuild archive` (scheme FastFormDemo, generic/platform=iOS);
     strict требует `.xcarchive`/`.app` с валидной подписью: `codesign --verify --deep
     --strict`, `codesign -dv` (TeamIdentifier, не ad-hoc), `Info.plist`
     `CFBundleShortVersionString` = `0.x.y` (0.5.0), `CFBundleVersion` numeric,
     `PrivacyInfo.xcprivacy` в бандле и `NSPrivacyTracking == false`,
     `ITSAppUsesNonExemptEncryption` задан, совпадение с `CHANGELOG.md`; `--ci-unsigned`
     допускает `CODE_SIGNING_ALLOWED=NO` compile-check, но выставляет sign/TestFlight gates
     `UNSIGNED` и **завершается NO-GO (ненулевой exit)**, никогда не считая unsigned подписанным.
  9. **Мутанты L3:** `cargo mutants --in-diff` для строгих крейтов (`api`/`math`/`core`/
     `xtask`); отчёт парсится (существующий `mutants` модуль/`mutants-gate`); любой
     untriaged мутант (не в allowlist с причиной) → L3 fail и `release-check` fail.
  10. **Честность/происхождение:** проверяет наличие/схему/подпись/хеши, но не может доказать
      авторство артефактов; это явно фиксируется в отчёте; go/no-go подписывает человек;
      текстовые утверждения без артефакта не доказательство.
- `release-check` не подписывает, не загружает в TestFlight, не заполняет device-артефакты,
  не благословляет golden, не запускает W3, не снижает лимиты.
- `milestone_m5.rs` (review-фаза): M5.md перечисляет WP/ссылки (все ссылки существуют);
  Числа цитируют существующие committed артефакты (мера: `rows`, `percentile:<column>:<p>`,
  `files`, `json-len:<pointer>`, `toml-array:<key>`; header таблицы как M4); M3/M4 не signed;
  P7b/`DocumentQueue` отсутствуют; W3 open/M6 отдельно от T0; scope override записан как
  agent-proposed/требует подтверждения в tracked M5.md, не подписан; задача M5b-H обновит
  ожидания `status: signed` и строки scope-confirmation после подписи (`test-change`).
- Real `mise run release-check` до M5b-H **честно завершается NO-GO** (нет device-артефактов,
  golden bless, подписей, scope-confirmation); это ожидаемое поведение, а не баг реализации.

**Named tests and assertions (19):**

| Test | Target/file | Kind | Red | Assertion / expected |
|---|---|---|---|---|
| `release_check_rejects_proxy_and_simulator_rows` | `xtask/tests/release_check.rs` | xtask | команды нет | device-гейт падает при `target != device` (metrics/push/rc-size footprint); `proxy`/`simulator`/`host`/`ci` отклоняются |
| `release_check_validates_artifact_schemas_per_file` | `xtask/tests/release_check.rs` | xtask | — | `push.csv` по header `PushLog`; `metrics.csv` принимает `strokes=10000`/`strokes=1000` и `canvas.frame`/`scene.build`, отвергает неизвестные metric/scope; `rc-size.csv` разделяет footprint vs archive и проверяет provenance/sha256; generic-заголовок отклоняется |
| `release_check_checks_pinned_thresholds_and_artifact_schema` | `xtask/tests/release_check.rs` | xtask | — | отсутствующий/битый CSV, превышение порога (включая T0 p99 >0.8 мс), несовпадение sha → fail |
| `release_check_verifies_signed_app_and_rejects_unsigned_strict` | `xtask/tests/release_check.rs` | xtask | — | strict проверяет codesign/Info.plist/PrivacyInfo/CHANGELOG; unsigned → fail |
| `release_check_validates_all_host_artifacts` | `xtask/tests/release_check.rs` | xtask | v2: preview_replay/memory_host не проверялись | все шесть host CSV (`w2`, `t0_batch`, `restyle_replay`, `preview_replay`, `import_finish`, `memory_host`) обязательны; отсутствие любого → fail |
| `release_check_unsigned_ci_mode_marks_no_go` | `xtask/tests/release_check.rs` | xtask | — | `--ci-unsigned` не падает на сборке, но выдаёт NO-GO/ненулевой exit; unsigned не считается подписанным |
| `release_check_fails_on_untriaged_mutants` | `xtask/tests/release_check.rs` | xtask | — | untriaged mutant → L3 fail; allowlist с причиной проходит |
| `release_check_requires_human_gates` | `xtask/tests/release_check.rs` | xtask | — | checklist pending/golden pending/M3-M4 `status: review` → NO-GO list; после подписи требует `status: signed` |
| `release_check_requires_golden_bless_record` | `xtask/tests/release_check.rs` | xtask | — | наличие `golden/documents/*` + manifest без `reports/ios/golden-bless.json` → fail; record с неверным `manifest_blake3`/`canvas_golden_sha256`/`blessed_by != human` → fail |
| `release_check_rejects_accepted_status` | `xtask/tests/release_check.rs` | xtask | — | `plan/milestones/{M3,M4}.md` со `status: accepted` (не `signed`) не считается подписью → NO-GO |
| `release_check_requires_explicit_scope_override_signoff` | `xtask/tests/release_check.rs` | xtask | — | без явного подтверждения M5-D15 в tracked `plan/milestones/M5.md` (W3→M6, TestFlight (b), P7b/DocumentQueue excluded) → NO-GO; с подтверждением — строки активны; gitignored `.superpowers/...` не принимается |
| `release_check_rejects_silent_testflight_deferral` | `xtask/tests/release_check.rs` | xtask | — | `deferred` без подтверждённого D7=b → fail; D7=a требует принятой сборки |
| `release_check_does_not_accept_w3_or_w1ad_proxy` | `xtask/tests/release_check.rs` | xtask | — | W3/W1-AΔ нельзя закрыть host/proxy; строка W3 = open (M6) только при подтверждённом D15 |
| `m5_milestone_lists_tasks_and_links` | `xtask/tests/milestone_m5.rs` | xtask | — | пакет M5 перечисляет WP/ссылки; ссылки существуют (таблица `T-NNNN` проверяется, когда добавлена Task 14) |
| `plan_m5_numbers_cite_existing_artifacts` | `xtask/tests/milestone_m5.rs` | xtask | — | таблица чисел ссылается только на committed артефакты с N>0 по мере; имя не переиспользует M4-гейт |
| `m5_does_not_claim_m3_or_m4_signed` | `xtask/tests/milestone_m5.rs` | xtask | — | M3/M4 без подписи не signed; override старта не подпись; M5b-H `test-change` обновляет ожидания под `status: signed` после подписи |
| `m5_does_not_include_p7b_or_document_queue` | `xtask/tests/milestone_m5.rs` | xtask | — | P7b/DocumentQueue отсутствуют в M5-пакете, коде и тестах |
| `m5_w3_remains_open_and_separate` | `xtask/tests/milestone_m5.rs` | xtask | — | W3 указан open/M6; T0-бенчи не названы W3 |
| `m5_scope_override_recorded_without_claiming_signature` | `xtask/tests/milestone_m5.rs` | xtask | — | M5.md цитирует tracked M4 addendum (2026-12-20), фиксирует scope defaults как agent-proposed/требующие подтверждения в tracked M5.md (не `.superpowers`), не заявляет signed |

**Test-change / pin updates:**
- Новые `xtask/tests/{release_check,milestone_m5}.rs` — tooling:
  `test-manifest mark-contract --test xtask/tests/release_check.rs --reason "tooling: M5
  release-check gate"` и то же для `milestone_m5.rs`; затем `test-manifest generate/check`.
- `xtask/tests/milestone_m4.rs` не трогается до M5b-H.
- `xtask/src/{lib,main}.rs` + `mise.toml` — protected: `doctor --write-policy` + `gate-change`.
- `.config/test-manifest.toml` — `test-manifest generate` после новых записей.

- [ ] **Step 1: Red — stub + named tests** Создать `xtask/src/release_check.rs` с компилируемым stub (`run` возвращает NO-GO/ошибку или фиктивный pass, но не проверяет), `Args`; подключить `pub mod release_check;` в `lib.rs` и `ReleaseCheck` в `main.rs`; создать оба новых tooling-теста с кейсами на temp-фикстурах (`--root`/временное дерево с артефактами). Добавить `mise`-задачу. `mark-contract` для обоих новых тестов (файлы уже существуют); `cargo run -q -p xtask -- test-manifest generate` и застейджить манифест.

- [ ] **Step 2: Run and verify failure** `cargo test -p xtask --test release_check --test milestone_m5` → FAIL (нет проверок/нет M5.md/expected gates). `cargo run -q -p xtask -- release-check` → stub/NO-GO.

- [ ] **Step 3: Implement** Reader/схемы артефактов (все 9 CSV + release-check/archive), пороги D8, human gates, golden-bless record, M3/M4 статус, scope-confirmation parser (tracked M5.md), codesign/Info.plist/PrivacyInfo/CHANGELOG, mutants L3 (существующий `mutants` модуль), NO-GO отчёт; `milestone_m5` тесты + M5.md Числа/ссылки; `lib.rs`/`main.rs` wiring; `mise.toml`; `cargo run -q -p xtask -- test-manifest generate`/`check` (sha tooling-записей); `cargo run -q -p xtask -- doctor --write-policy`.

- [ ] **Step 4: Verify (pre-commit)** `cargo test -p xtask --test release_check` → PASS; `cargo test -p xtask --test milestone_m5` → PASS; `cargo run -q -p xtask -- tasks check`; `cargo run -q -p xtask -- codegen --check`; `cargo run -q -p xtask -- test-manifest check`; `cargo check --workspace --all-targets --locked`; `git add` кода+manifest; `mise run verify`; `mise run verify-l2` (предпроверка; финальный HEAD-гейт — Step 6); `mise run release-check` в реальном репозитории до M5b-H → **ожидаемый NO-GO** (перечень человеческих гейтов; зафиксировать в отчёте, не «озеленять»); `mise run release-check -- --ci-unsigned` → NO-GO/ненулевой exit. Policy re-pin + `gate-change` в коммите, меняющем `.config/policy.blake3`.

- [ ] **Step 5: Commit** `test(m5): release-check fixtures и milestone_m5 gates` + `feat(m5): xtask release-check, mise и wiring (gate-change)` — финальный HEAD содержит `gate-change` (коммит с `.config/policy.blake3`); `test-change` добавляется только если изменён существующий записанный тест (новые tooling-файлы — additions); + Co-Authored-By.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; `mise run release-check` на HEAD до M5b-H → ожидаемый NO-GO (человеческие гейты); при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** `release-check` не должен принимать proxy/simulator/unsigned,
`accepted`, молчаливый deferred или отсутствие `golden-bless.json`; fail-closed на отсутствии
любого артефакта; тесты — только temp-фикстуры (никаких выдуманных device-чисел в repo).
Strict `release-check` до M5b-H честно NO-GO. Откат — до M5b-H; после — только через
решение человека (гейт не ослабляется).

---

### Task 13 (WP M5b-H, T-0075): Человеческие гейты и go/no-go

Этот task не добавляет новых named tests; он закрывает человеческие гейты и выполняет
follow-up `test-change` после подписи/блесса. Агент **не** выдумывает device-числа,
TestFlight-строки или подписи.

**Files (кто меняет):**
- Человек `[Д]`: `reports/ios/{metrics.csv,push.csv,rc-size.csv,*.trace,*.png,device-checklist.md}`;
  `reports/ios/golden-bless.json`; `golden/documents/**` (перенос одобренных кандидатов) +
  `golden/manifest.blake3` (`GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless`);
  `apps/ios/Tests/Conformance/canvas-golden-ios.json` (`human_bless: blessed`);
  `plan/milestones/{M3,M4}.md` (`status: signed` после подписи; или отдельное явное решение);
  `plan/milestones/M5.md` (tracked подтверждение M5-D15 с датой, подтверждение D7/bundle id,
  go/no-go подпись).
- Агент после human bless/signoff (отдельные `test-change`-коммиты):
  `apps/ios/Tests/ExportAcceptanceTests.swift` —
  `testCanvasGoldenBlessMatchesRecordedHumanDecision` (`pending` → `blessed`);
  `apps/ios/Tests/RendererConformanceTests.swift` — `testCanvasGoldenPerBackend` (`pending` →
  `blessed`); `xtask/tests/milestone_m4.rs` — ожидания `status: review`/запрет `signed` →
  `status: signed` (включая `m4_does_not_claim_m3_signed` и
  `p7a_gate_recorded_as_accepted_or_pinned` при подписи M3);
  `xtask/tests/milestone_m5.rs` — ожидания `signed`/scope-confirmation после подтверждения;
  `apps/ios/test-manifest.toml` (`xtask ios test-guard --record` после Swift-правок);
  `.config/test-manifest.toml` (`generate`/`check` после xtask-правок); `doctor --write-policy`.

**Human gates (exact, §16 `design/50`):**
1. **M5-D15 (до go/no-go):** явное подтверждение в tracked `plan/milestones/M5.md` с датой:
   M5a/M5b split и пересмотренный объём/ориентир; P7b/`DocumentQueue` excluded; W3→M6;
   TestFlight default (b) no-payment fallback. Запись в `M4.md` addendum 2026-12-20 и
   `.superpowers` — не поимённое подтверждение. Без подтверждения — NO-GO по `design/43`
   (W3 измеряется, TestFlight принимается).
2. **M5-D7:** при D7=a — явное одобрение $99, App Store Connect record, выбор bundle id
   (`dev.fastform.spike` или новый) до создания записи, distribution cert/profile, upload,
   internal testing, установка на iPad; при D7=b — явное подтверждение deferral в M5.md
   (`deferred (D7=b, confirmed <date>)`), RC — подписанный free-team архив на устройстве.
3. **Device-прогон** после M5b-03/04 по `reports/ios/README.md`: `metrics.csv` (W1-A p95 ≤55/
   p99 ≤60 мс; W8 cold start ≤400, первый штрих ≤500 мс; W4/M4 бюджеты; `edit.restyle`,
   `stroke.preview_replay`, `import.resource.finish`; `export`), `push.csv` (samples=480),
   `rc-size.csv` (`kind=footprint` `phys_footprint` ≤250 МиБ; `kind=archive` `.app`/`.ipa`
   ≤50 МБ с provenance), `*.trace`, `*.png`, checklist §7.4 12/12 + M5-сценарий (pixel erase,
   restyle, import, export frame, double-tap/squeeze/barrel roll), sha256 артефактов;
   import footprint ≤96 МиБ; 10 холодных запусков; 30 штрихов cold/warm.
4. **Golden/canvas bless:** ревью `reports/rc/golden-candidates/documents/*.fastform`;
   перенос одобренных в `golden/documents/`; `GOLDEN_BLESS=human cargo run -q -p xtask --
   golden bless`; создать tracked `reports/ios/golden-bless.json` (`schema:
   "fastform.golden-bless/1"`, `blessed_by: "human"`, ISO `blessed_at`, `manifest_blake3` =
   BLAKE3 bytes `golden/manifest.blake3`, `documents` map, `canvas_human_bless: "blessed"`,
   `canvas_golden_sha256` = SHA-256 `canvas-golden-ios.json`); canvas golden SSIM ≥0.995,
   `human_bless: blessed`; агент `golden/documents/**`/`golden/manifest.blake3`/canvas не трогает (корневой `golden/README.md` — Task 11).
5. **M3/M4 signatures:** `plan/milestones/{M3,M4}.md` `status: signed` (канонический статус;
   `accepted` не принимается) либо явное отдельное решение об отказе; P7b не входит в M5 при
   любом решении; M4 human gates (checklist/p95/golden) закрыты или явно переоформлены.
6. **Go/no-go:** все активные строки таблицы `design/50 §12.5` — «ok»; при подтверждённых
   D15/D7=b допустимы `W3: open (M6)` и `TestFlight: deferred (D7=b, confirmed <date>)`; иначе
   NO-GO с перечнем. D8 thresholds/import cap изменения — только отдельным решением человека
   до прогона (не правка задним числом).

- [ ] **Step 1: Human actions and evidence collection** Человек выполняет пп. 1–6 выше; агент проверяет наличие/схемы/хеши (не выдумывает): `ls reports/ios/*.csv reports/ios/*.trace reports/ios/*.png reports/ios/golden-bless.json`; `grep -c 'pending' reports/ios/device-checklist.md` → 0; `cargo run -q -p xtask -- golden compare` → ok; `head -1 golden/manifest.blake3`/BLAKE3 vs `golden-bless.json`; `jq`/json-валидация `golden-bless.json`; `grep '^status:' plan/milestones/{M3,M4}.md` → `signed`; `grep` scope-confirmation в tracked `plan/milestones/M5.md`. Если чего-то нет — стоп и сообщить человеку; NO-GO.

- [ ] **Step 2: Verify failure/go-no-go before follow-up** `mise run release-check` (strict) до follow-up `test-change` может быть NO-GO из-за pending-ожиданий `ExportAcceptanceTests`/`RendererConformanceTests` и `milestone_m4/m5` — зафиксировать список, затем выполнить follow-up. Убедиться, что device-пороги не нарушены; при нарушении save/open — стоп и ADR (не `DocumentQueue`); при import — стоп, фиксировать число, снижение cap только человеком.

- [ ] **Step 3: Agent follow-up `test-change` commits** После human bless/подписи:
  - `ExportAcceptanceTests.swift`: `pending` → `blessed` (ожидание сверяется с `reports/ios/golden-bless.json` и `canvas-golden-ios.json`);
  - `RendererConformanceTests.swift`: `testCanvasGoldenPerBackend` `pending` → `blessed`;
  - `xtask/tests/milestone_m4.rs`: `status: review`/запрет signed → проверки `status: signed` (M4/M3), `p7a_gate_recorded_as_accepted_or_pinned` при M3 signed;
  - `xtask/tests/milestone_m5.rs`: ожидания `status: signed`/scope-confirmation/D7 после подтверждения;
  - `apps/ios/test-manifest.toml`: записи не удаляются (имена тестов прежние), `xtask ios test-guard --record` (обновляет sha только объявленных) + `xtask ios test-guard`;
  - `.config/test-manifest.toml`: `cargo run -q -p xtask -- test-manifest generate` + `test-manifest check` (sha `xtask/tests/milestone_m4.rs`/`milestone_m5.rs`, `not-applicable` сохраняется);
  - `cargo run -q -p xtask -- doctor --write-policy` (xtask/protected);
  - коммиты: коммит с `.config/policy.blake3` несёт `gate-change`; **финальный HEAD** follow-up-серии обязан содержать `test-change` (Swift-записи и `xtask/tests/*.rs` изменены; guard читает только HEAD); + Co-Authored-By.
- [ ] **Step 4: Verify go/no-go** `mise run release-check` (strict) → **exit 0** при всех закрытых гейтах; `mise run release-check -- --ci-unsigned` → NO-GO (не принимается как релиз); `cargo test -p xtask --test milestone_m4 --test milestone_m5` → PASS; `mise run verify-l2`; `cargo nextest run --workspace --locked`; `cargo test --workspace --doc`; `xtask ios test-guard`; `xtask codegen --check`; `xtask test-manifest check`; `golden compare`. Записать `reports/rc/release-check.txt` (вывод strict) и `reports/rc/archive.txt` (вывод сборки/подписи — человек дополняет ключами/подписью); числа/факты — только из артефактов.

- [ ] **Step 5: Commit / report** `docs(m5): человеческие гейты M5b-H, подписи и go/no-go` (для follow-up — отдельные `test(m5): test-change — canvas golden/pending→blessed и milestone status signed`; коммит с `.config/policy.blake3` содержит `gate-change`, финальный HEAD follow-up-серии — `test-change`; + Co-Authored-By). Если go/no-go = NO-GO — записать перечень в `plan/milestones/M5.md`/отчёт, не объявлять релиз.

- [ ] **Step 6: Post-commit HEAD-гейт** После финального коммита follow-up/док-серии (чистое дерево): `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest` → PASS на HEAD; `mise run release-check` (strict) на HEAD → **exit 0** при закрытых гейтах (иначе NO-GO); при нехватке `test-change`/`gate-change` в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** человеческие артефакты не подменяются; `golden/documents/**`,
`golden/inputs/**`, `golden/manifest.blake3`, `golden-bless.json`, `canvas-golden-ios.json` меняет только человек (корневой `golden/README.md` — Task 11);
`status: accepted` — не подпись; молчаливый TestFlight deferred запрещён; D8/import cap —
только решение человека. Откат — только переоформлением решения человека; гейты не
ослабляются.

---

### Task 14 (финальный пакет M5, T-0076): `plan/milestones/M5.md`, задачи, отчёт

**Files:**
- Create/Modify: `plan/milestones/M5.md` — финальный пакет `status: review` (не signed;
  подпись — человек): цель/scope, решения M5-D1…D15 (D15/D7 — статус подтверждения),
  WP/task table (Task 0…14 ↔ WP ↔ T-0062…T-0076 ↔ коммиты), Приёмка (команды контура),
  Числа (порог/факт/вердикт/артефакт/N/мера/подтверждение человека; только committed
  артефакты), Сделано/Не сделано (device, golden, signatures, TestFlight, W3/W1-AΔ),
  Agent vs human, риски/следующий шаг, подписи (исполнитель/ревьюер/человек).
- Create: `tasks/T-0062.md` … `tasks/T-0076.md` — по одному на Task 0…14; YAML frontmatter:
  `id`, `milestone: M5`, `status` (`review` для пакета/`done`/`review` по факту с
  `report.md`/`review.md`), `owner`, `depends_on` (T-0062… по графу), `touches` (зоны),
  `contracts` (ABI/WIT/UI/C10/D5/D6/D8), `acceptance` (команда); тело — цель, не-цели, приёмка,
  зависимости/границы, доказательство (коммиты, проверки, существо, отчёт/ревью).
- Modify: `tasks/index.md` — `cargo run -q -p xtask -- tasks index` (не руками).
- Create: `.superpowers/sdd/60-m5-release/report.md` (gitignored) — команды, прогоны, числа
  test counts/skipped, отклонения, ссылки на доказательства; task-отчёты `tasks/T-00xx/report.md`
  и `review.md` для закрытых задач (по `tasks/README.md`).
- Modify: `.config/test-manifest.toml` — только если финальный прогон требует `generate/check`
  (без изменения тестов); `.config/policy.blake3` не меняется без protected-путей.

**Interfaces / package rules:**
- `M5.md` — «обещано/сделано», демо, Числа «порог/факт/вердикт/артефакт/N/мера/подтверждение
  человека», контракты/версии (`ff_api_version = 3`, WIT `1.1.0`, `fastform.crash/1`),
  человеческие гейты (device, golden, signatures, D15/D7), риски, следующий шаг.
  Каждое число разрешается в существующий committed артефакт; device-числа — только из
  артефактов человека; proxy помечен; M3/M4 signed только если человек подписал (иначе
  `review`); W3 — open/M6 только при подтверждённом D15; P7b/`DocumentQueue` отсутствуют.
- Task cards `T-0062…T-0076`: `tasks/T-0062.md`=Task 0 (M5a-01), `T-0063`=Task 1 (M5a-02),
  `T-0064`=Task 2 (M5a-03), `T-0065`=Task 3 (M5a-04), `T-0066`=Task 4 (M5a-05),
  `T-0067`=Task 5 (M5a-06), `T-0068`=Task 6 (M5a-07), `T-0069`=Task 7 (M5a-08),
  `T-0070`=Task 8 (M5a-09), `T-0071`=Task 9 (M5b-01), `T-0072`=Task 10 (M5b-02),
  `T-0073`=Task 11 (M5b-03), `T-0074`=Task 12 (M5b-04), `T-0075`=Task 13 (M5b-H),
  `T-0076`=Task 14 (пакет).
- Новых named tests нет; `milestone_m5` (Task 12) и `milestone_m4` (Task 13) остаются
  зелёными; Task 14 не меняет тесты (если формат M5.md требует правки `milestone_m5.rs` —
  это отдельный `test-change`-коммит с `gate-change`, согласованный с Task 12/Task 13).

- [ ] **Step 1: Package preconditions** Убедиться, что Tasks 0–13 зафиксированы (коммиты существуют, manifest/ABI/test-guard обновлены), human gates отражены (Task 13), M5.md содержит актуальные Числа/ссылки и статус `review`. `cargo test -p xtask --test milestone_m5 --test milestone_m4` → FAIL до появления task cards/таблицы (если тест требует `T-NNNN`).

- [ ] **Step 2: Write package and task cards** Создать `tasks/T-0062.md`…`T-0076.md` с frontmatter/доказательствами; обновить `plan/milestones/M5.md` (таблица задач, ссылки, Числа, статусы, подписи); сгенерировать `tasks/index.md`; отчёт `.superpowers/sdd/60-m5-release/report.md` + task-отчёты. Не заявлять M5 signed — только `status: review` до подписи человека.

- [ ] **Step 3: Verify full contour** `mise run verify` (L1); `mise run verify-l2`; `cargo nextest run --workspace --locked`; `cargo test --workspace --doc`; `cargo run -q -p xtask -- tasks check`; `cargo run -q -p xtask -- tasks index`; `cargo run -q -p xtask -- codegen --check`; `cargo run -q -p xtask -- test-manifest check`; `cargo run -q -p xtask -- agents check`; `cargo test -p xtask --test milestone_m5 --test milestone_m4`; `cargo run -q -p xtask -- ios arch-check`; `cargo run -q -p xtask -- ios test-guard`; `mise run ios-build --sdk simulator` (BUILD SUCCEEDED); `mise run ffi-smoke`; `mise run golden` (`golden compare`); `mise run release-check` — записать честный результат (go/no-go по человеческим гейтам; strict exit 0 только если все закрыты; иначе NO-GO перечень). Swift unit/XCUITest на этой машине `[Д]` (CoreSimulator 1174.21.0 vs 1215.3.0).

- [ ] **Step 4: Review / evidence** Зафиксировать в отчёте число Rust/Swift тестов, skipped/`[Д]`, отклонения, ссылки на коммиты/артефакты; проверить, что каждый named test из `design/50` имеет ровно одну строку владения в `plan/60-m5-release.md`; проверить, что `golden/documents/**`/`golden/inputs/**`/`golden/manifest.blake3`/Подписи не тронуты агентом вопреки правилам (корневой `golden/README.md` — допустимая Task 11 docs-правка).

- [ ] **Step 5: Commit** `docs(m5): пакет M5 — release candidate, задачи T-0062…T-0076 и отчёт` (+ Co-Authored-By; `tasks/index.md` сгенерирован; `plan/milestones/M5.md status: review`).

- [ ] **Step 6: Post-commit HEAD-гейт (финальный HEAD)** После финального коммита (чистое дерево): `mise run verify`, `mise run verify-l2`, `cargo run -q -p xtask -- test-diff-guard --base main`, `cargo run -q -p xtask -- verify --only policy_digest`, `cargo nextest run --workspace --locked`, `cargo test --workspace --doc`, `cargo run -q -p xtask -- test-manifest check`, `cargo run -q -p xtask -- codegen --check`, `cargo test -p xtask --test milestone_m5 --test milestone_m4`, `mise run release-check` (честный go/no-go; NO-GO при открытых человеческих гейтах) → на HEAD; при нехватке маркера в сообщении HEAD — `git commit --amend` и повтор.

**High-stakes / risks / rollback:** пакет не является подписью; нельзя заявлять device-числа,
W3, TestFlight или signed без артефактов/решений человека; `golden/documents/**`/`golden/inputs/**`/`golden/manifest.blake3` — только человек (`golden/README.md` — Task 11).
Откат — только docs/пакетным коммитом; код и гейты не меняются.

---

## Приёмка: команды по задачам, манифесты и финальный контур

### Матрица команд по задачам

| Task | WP | Основные команды приёмки |
|---|---|---|
| 0 | M5a-01 | `cargo nextest run -p fastform-math -p fastform-api -p fastform-core -p fastform-compose -p fastform-ffi`; `cargo test -p fastform-conformance --test m4_abi`; `xtask test-manifest check`; `mise run verify` |
| 1 | M5a-02 | `cargo nextest run -p fastform-core -p fastform-api -p fastform-plugin-brush-eraser -p fastform-ffi`; `cargo test -p fastform-conformance --test wit_contract --test m4_abi`; `xtask verify --only wit` |
| 2 | M5a-03 | `cargo nextest run -p fastform-core -p fastform-ffi`; `cargo test -p fastform-conformance --test m4_abi`; `xtask verify --only imports` |
| 3 | M5a-04 | `cargo nextest run -p fastform-core -p fastform-api -p fastform-ffi`; `cargo test -p fastform-conformance --test m4_abi`; `xtask test-manifest check` |
| 4 | M5a-05 | `cargo test -p fastform-conformance --test m4_abi`; `cargo nextest run -p fastform-ffi`; `xtask codegen --check`; `mise run ffi-smoke`; `xtask test-manifest check` |
| 5 | M5a-06 | `cargo test -p xtask --test ios_arch --test test_diff_guard`; `xtask ios arch-check`; `xtask ios test-guard`; `mise run ios-build --sdk simulator`; `mise run verify` |
| 6 | M5a-07 | `cargo test -p xtask --test codegen`; `xtask codegen --check`; `xtask ios arch-check`; `xtask ios test-guard`; `mise run ios-build --sdk simulator`; `mise run verify-l2` |
| 7 | M5a-08 | `xtask ios test-guard`; `xtask ios arch-check`; `mise run ios-build --sdk simulator`; `mise run verify` |
| 8 | M5a-09 | `FASTFORM_GOLDEN_CANDIDATES=1 cargo run -q -p xtask -- golden-cross --suite documents`; `cargo run -q -p xtask -- golden compare`; `cargo test -p xtask --test golden_cross`; `cargo test -p fastform-conformance --test golden_documents` |
| 9 | M5b-01 | `cargo nextest run -p fastform-diagnostics`; `cargo test -p xtask --test codegen`; `xtask codegen --check`; `xtask ios test-guard`; `cargo test -p fastform-conformance --test m4_abi` |
| 10 | M5b-02 | `cargo test -p fastform-conformance --test rc_bench`; `cargo test --release -q -p fastform-conformance --test rc_bench -- --ignored --nocapture`; `xtask ios test-guard` |
| 11 | M5b-03 | `plutil -lint apps/ios/Support/{Info,PrivacyInfo}.plist`; `mise run ios-build --sdk simulator`; `xtask agents check`; `xtask codegen --check`; `mise run verify` |
| 12 | M5b-04 | `cargo test -p xtask --test release_check --test milestone_m5`; `mise run release-check` (ожидаемый NO-GO до M5b-H); `xtask tasks check`; `xtask codegen --check`; `mise run verify-l2` |
| 13 | M5b-H | `mise run release-check` (strict → exit 0 только после всех гейтов); `cargo test -p xtask --test milestone_m4 --test milestone_m5`; `mise run verify-l2`; `golden compare` |
| 14 | пакет | `mise run verify`; `mise run verify-l2`; `cargo nextest run --workspace --locked`; `cargo test --workspace --doc`; `xtask tasks check`; `xtask tasks index`; `xtask codegen --check`; `xtask test-manifest check`; `xtask agents check`; `cargo test -p xtask --test milestone_m5 --test milestone_m4`; `xtask ios arch-check`; `xtask ios test-guard`; `mise run ios-build --sdk simulator`; `mise run ffi-smoke`; `mise run golden`; `mise run release-check` (честный статус) |

### Манифесты и test-change: точная последовательность

1. **Rust red-фаза (продуктовые тесты — новый файл или новые тесты в файле).** (a) Red-only commit: компилируемые stub + новые/изменённые тесты (+ необходимый dev-dep в `Cargo.toml`, например `proptest` для `fastform-math` в Task 0), `cargo fmt --all`, `.config/test-manifest.toml` **не** стейджить; `git commit --no-verify -m "test(m5): red — ..."` (единственный разрешённый `--no-verify`; L1 staged `test_manifest` иначе отверг бы unrecorded/unrecorded-red записи); запомнить `<red-sha>`. (b) Целевой `cargo nextest run ...` вручную → поведенческий FAIL (не compile error). (c) Пока дерево равно red-блоба: `cargo run -q -p xtask -- red-check --test <repo-relative.rs> --parent <red-sha> --out target/red/<name>.json` → `accepted: true`; `cargo run -q -p xtask -- test-manifest generate`; для каждой записи с `red_status = "commit"` (новая — включая `crates/fastform-api/src/cbor/container.rs` Task 0 — или пере-записанная cross-task) — `cargo run -q -p xtask -- test-manifest record --test <path> --evidence target/red/<name>.json`; записи `red_status = "not-applicable"` (все 113 M4-записей и записанные tooling-записи) **не** записывать (`record_red` → `test-not-applicable-record`), `generate` лишь обновит sha уже записанных файлов. (d) Реализация; перед `feat` ещё раз `test-manifest generate` (refresh sha256, `red_commit`/`red_status`/`reason` сохраняются) + `test-manifest check`; stage `.config/test-manifest.toml` (+ `Cargo.lock`, если менялся) вместе с кодом; `feat(...)` проходит pre-commit L1 и `mise run verify`. (e) Новые файлы `xtask/tests/**` и `crates/fastform-conformance/tests/**` — tooling: `test-manifest mark-contract --test <path> --reason "tooling: ..."` (не `record`), затем `generate`/`check`; существующие unlisted tooling-файлы (`xtask/tests/test_diff_guard.rs`, `xtask/tests/codegen.rs`) `generate` не добавляет — их правки идут с `test-change` в HEAD. (f) При замене/удалении Rust-теста — тот же red-коммит/`--no-verify` для нового stub-состояния либо тест-change-коммит; тело существующего теста не переписывается без `test-change`.
2. **Rust test-change и финальный HEAD (фактическая семантика guard).** `xtask test-diff-guard` читает **только сообщение HEAD-коммита** (`git log -1 --format=%B`) и сравнивает HEAD с манифестом на `--base` (`main`): изменённый/удалённый записанный продукт-тест (`changed_entries`) и изменённый/удалённый `xtask/tests/*.rs` (`tooling_changes`, включая unlisted `test_diff_guard.rs`/`codegen.rs`) требуют `test-change` в **финальном HEAD-коммите**; `post_red_changes` требует `test-change` в любом коммите после `red_commit`, меняющем тестовые строки/интеграционный файл; `new_tests` требует новый продукт-тест в HEAD-манифесте с точным sha. Поэтому: обновить ожидания; `test-manifest generate`; `test-manifest check`; **финальный HEAD-коммит WP** (на котором гоняется `verify-l2`/`ci`) включает `test-change`, если WP затронул любой записанный файл/`xtask/tests/*.rs` (маркер в отдельном более раннем коммите не засчитывается на не-bootstrap базе); `test-diff-guard --base main` зелёный. Cross-task additions идут последовательно: `core/apply.rs` Task0→Task1→Task2 (Task 2 не параллелен Task 1), `api/cbor/container.rs` Task0→Task3, `core/edit.rs`/`core/document.rs` Task0/2→Task3; каждая пере-записывает `red_commit` из своего red-коммита (для `commit`-записей) и несёт `test-change` в финальном HEAD-коммите; `not-applicable` записи не пере-записываются. Списки замен: ABI (Task 4), xtask arch/test-diff-guard (Task 5), Swift UI pins (Task 6; `xtask/tests/codegen.rs` не меняется), golden_cross (Task 8), codegen crash (Task 9, unlisted `xtask/tests/codegen.rs`), milestone/ExportAcceptance (Task 13). Сейчас `main` без `.config/test-manifest.toml` (bootstrap), но правила выше обязательны для не-bootstrap базы. HEAD-гейты (`test-diff-guard`, `policy_digest`) проверяются **после** финального коммита (Step 6 каждого WP): `mise run verify-l2`, `xtask test-diff-guard --base main`, `xtask verify --only policy_digest`; при нехватке маркера — `git commit --amend`.
3. **Swift (новые тесты/файлы).** Вручную добавить `[[test]]` (`target = "FastFormDemoTests"`, `file`, `name`) в `apps/ios/test-manifest.toml`; затем `xtask ios test-guard --record` (только пересчёт sha256 уже объявленных записей; новых записей не создаёт) и `xtask ios test-guard`. Порядок коммитов, меняющих Swift-манифест: **5 (M5a-06) → 6 (M5a-07) → 7 (M5a-08) → 9 (M5b-01) → 10 (M5b-02) → 13 (M5b-H)** — строго последовательно, без параллельной записи.
4. **Swift test-change (изменённые/удалённые записи).** После расширения `test-diff-guard` (Task 5) изменённая/удалённая Swift-запись требует `test-change` в сообщении **HEAD**-коммита; новые записи с assertion разрешены. Для obsolete-тестов (Task 7: `testEraserModeIsObjectOnly`, `testEraserHasNoPixelMaskUi`, `testInspectorStrokeParametersAreReadOnly`) их `[[test]]`-блоки удаляются из `apps/ios/test-manifest.toml` **до** `ios test-guard --record` (иначе `record` падает `test '<name>' not found`, `test-guard` — `ios-test-removed`); запись не удаляет и не добавляет. Затем `--record`/`test-guard`. Замены: M5a-07 image/ToolOptions + CommandId-пины; M5a-08 Eraser/Inspector/ToolOptions eraser; M5b-H pending→blessed (имена прежние, записи не удаляются). Финальный HEAD-коммит WP с изменёнными/удалёнными Swift-записями содержит `test-change`.
5. **Golden/подписи (M5b-H).** `golden/documents/**`/`golden/manifest.blake3`/`golden-bless.json`/`canvas-golden-ios.json` — только человек (Task 11 правит лишь корневой `golden/README.md`, который `golden compare` исключает); после bless агент отдельным `test-change` переводит pinned `pending` → `blessed` и `milestone_m4/m5` ожидания на `status: signed` + `test-manifest generate` (`gate-change` в коммите с policy re-pin, `test-change` в финальном HEAD).
6. **Policy/gate-change.** Любой коммит, меняющий `xtask/**`, `mise.toml`, корневой `Cargo.toml` и др. `PROTECTED`, требует пере-пина `.config/policy.blake3` (`cargo run -q -p xtask -- doctor --write-policy`); **коммит, меняющий `.config/policy.blake3`, содержит `gate-change`**; изменения записанных тестов дополнительно требуют `test-change` в финальном HEAD-коммите.

### Итоговые счётчики named tests (для Self-Review)

- **208 новых именованных тестов** (208 различных тел: 122 Rust/xtask + 85 Swift + 1
  cross-language `crash_record_never_contains_pii_or_paths_all_paths`, который имеет
  Rust-validator и Swift-часть; при двойном счёте по языкам — 123 Rust-side и 86 Swift-side).
  Плюс 1 строка-алиас `restyle_raw_apply_rejects_invalid_style` (Task 0, не отдельное тело;
  всего 209 именованных строк владения); сохранённый без нового владения
  `testRecoveryHasNoActionButtonsUnderD5a` (`—`, recovery read-only) не входит в 208. Итог по WP:
  - Task 0 / M5a-01 — 19 (+1 alias); Task 1 / M5a-02 — 35 (включая `wit_package_version_is_1_1_0`);
    Task 2 / M5a-03 — 20; Task 3 / M5a-04 — 18 (включая `tool_session_blocks_resource_add_begin`);
    Task 4 / M5a-05 — 0 новых (ABI test-change); Task 5 / M5a-06 — 3; Task 6 / M5a-07 — 53;
    Task 7 / M5a-08 — 13; Task 8 / M5a-09 — 5; Task 9 / M5b-01 — 18 (включая
    `testCleanWrittenOnlyOnExplicitTermination` из §11.2); Task 10 / M5b-02 — 5;
    Task 11 / M5b-03 — 0; Task 12 / M5b-04 — 19; Task 13 / M5b-H — 0; Task 14 / пакет — 0.
    Сумма 19+35+20+18+3+53+13+5+18+5+19 = 208.
- Все именованные тесты `design/50` (таблицы §4.6/…/§12.8 + проза §5.4/§11.2/§12.2) имеют
  ровно одного владельца в таблицах выше; алиасы (`restyle_raw_apply_rejects_invalid_style`,
  `release_check_verifies_signed_app`) отмечены и не создают второго тела.

## Human decisions and gates (сводно)

| Гейт/решение | Условие/артефакт | Кто | Когда |
|---|---|---|---|
| **M5-D15 scope** | явное подтверждение в tracked `plan/milestones/M5.md` с датой: M5a/M5b split и объём/ориентир; P7b/`DocumentQueue` excluded; W3→M6; TestFlight (b). Без подтверждения действует `design/43` → NO-GO | человек | до go/no-go (граница M5b-H) |
| **M5-D7 TestFlight/bundle id/$99** | явное решение: (a) $99 + App Store Connect record + bundle id (`dev.fastform.spike` или новый) до создания записи + cert/profile/upload/приёмка; или (b) явное подтверждение deferral (`deferred (D7=b, confirmed <date>)`) + подписанный free-team архив | человек | до M5b-H; платёж без решения — стоп |
| **Device-прогон §7.4 + M5-сценарий** | `reports/ios/{metrics.csv,push.csv,rc-size.csv,*.trace,*.png,device-checklist.md}` (12/12 + pixel erase/restyle/import/export frame/double-tap/squeeze/barrel roll); W1-A/W8/W4/memory/size/import; sha256 | человек `[Д]` | после M5b-03/04, M5b-H |
| **Golden bless + canvas** | ревью кандидатов → перенос в `golden/documents/` → `GOLDEN_BLESS=human ... golden bless` → `reports/ios/golden-bless.json` (`fastform.golden-bless/1`, `manifest_blake3`, `documents`, `canvas_human_bless: blessed`, `canvas_golden_sha256`) + canvas `human_bless: blessed`, SSIM ≥0.995 | человек `[Д]` | M5b-H |
| **M3/M4 signatures** | `plan/milestones/{M3,M4}.md` `status: signed` (не `accepted`) или отдельное явное решение об отказе; `test-change` в `milestone_m4.rs` после подписи | человек | M5b-H (до go/no-go) |
| **D8 thresholds/import cap** | изменение pinned порогов/лимитов (включая снижение import cap или изменение правил импорта) — только отдельным решением человека до прогона; при превышении — стоп/ADR (save/open), фиксация числа (import) | человек | до соответствующего гейта |
| **W3 / W1-AΔ** | W3 не измеряется в M5; `open (M6)` допустим только при подтверждённом D15; W1-AΔ — `inherited`; T0-бенчи не W3 | человек (scope) | M5b-H |
| **Go/no-go** | все активные строки `design/50 §12.5` «ok»; strict `release-check` exit 0; иначе NO-GO с перечнем | человек + агент | M5b-H / финальный пакет |
| **Подпись пакета M5** | `plan/milestones/M5.md` `status: review` → `signed` после подписи человека; агент не подписывает | человек | после Task 14 |

## Out of scope

Скопировано из `design/50 §0.2/§13`; реализация, тянущая не-цель, отклоняется:

- Recovery actions **P7b / `ff_store_action` / `ff_store_open_rw` / `FfStoreActionRequest/View`**
  — вне M5 (D5(a) read-only; отдельный security-срез после M5 и подписи M3); кнопок действий
  нет, `testRecoveryHasNoActionButtonsUnderD5a` сохраняется.
- **`DocumentQueue`** — исключён из M5 (owner-thread `FfDoc`/синхронный `DocumentEditing`
  остаются); при нарушении device p95 save/open — стоп и ADR, не импровизированный async;
  queue-тесты не пишутся.
- **W3 (WASM interpreter gate: wasmi/Pulley)** — не измеряется/не закрывается в M5; отложен
  на M6 (requires M5-D15 confirmation); T0 native-бюджеты не переименовываются в W3.
  **W1-AΔ** не измеряется в M5-приложении (WASM-плагинов нет); наследуемые артефакты —
  `inherited`, не новый gate.
- Текст, слои, страницы, таблицы, диаграммы, scenes/views cleaner — этап 2/M6+.
- WASM-рантайм (Wasmtime/wasmi), реальные `CapabilityToken`-гранты, сторонние плагины,
  marketplace, WIT/CBOR slot adapter — M6.
- Интерактивный PDF/3D viewer, surface/portal API, импорт PDF как плагин — M6.
- macOS/web/Android/Windows, вторая платформа, web-рендер — M7.
- Векторный PDF/SVG (PDF в M4–M5 raster; SVG — этап 2).
- iCloud, share link, сеть, CRDT/OT, удалённый undo — M6+; Presence/network extension —
  M6 ADR (`PresenceSource` остаётся локальным stub).
- Soft/alpha-стирание («сила» < 1.0), маска `Image`/`Embedded` — требуют нового поля формата/
  пер-сэмпл альфы; не M5.
- Barrel roll как вход кисти (`Sample._reserved`/контракт кисти) — M6+ через ADR.
- Загрузка crash log в сеть, crash-reporting SDK — не M5 (локально, без сети); UI-экрана
  crash log нет; post-commit crash streak в store (design/47 C-D-01) — M6.
- Удаление/GC ресурсов, изменение `poster` существующего `Embedded` — M6.
- `Insert → File` живой импорт/вьюер — disabled до M6 (D14).
- Новый `CommandId` «Fit frame», tiling для 3× export, async resource-add/`DocumentQueue` —
  вне M5.

## Self-Review

**Покрытие `design/50` (раздел → Task/тест).**
- §0 (объём/не-цели/анти-цели/устройство/что есть) → Goal/Prerequisites/Out of scope/Global
  Constraints; §0.5 table → Prerequisites.
- §1 (WP-таблица, владение, one-writer, TDD/red-check/test-change/manifests, бюджет/стоп) →
  Task map, File structure, Pre-flight conflicts, Global Constraints, шаги задач.
- §2 (M5-D1…D15) → Human decisions table + Human gates; D1/D13 → Task 1; D2 → Task 0/3;
  D3 → Task 5/6; D4/D12/D15 → Human gates/Out of scope; D5/D6 → Task 5/6; D7 → Human gates;
  D8 → Tasks 6/10/12/13; D9 → Task 6; D10 → Task 2; D11 → Task 9; D14 → Task 3/6.
- §3 (версии/ABI/сессии/потоки/M4-пины) → Contract deltas, Tasks 0–5, test-change tables.
- §4 (bounds, style/bounds инварианты, format-лимиты, math, replay/BrushResolver, тесты) →
  Task 0 (19 тестов + alias).
- §5 (pixel eraser, hit-test, ChangeSet/limits, plugin/WIT, ABI v2, budgets, тесты) →
  Task 1 (35 тестов; 35 строк в таблице) + Task 7 (7 Swift-тестов).
- §6 (restyle replay/bounds, ABI/builder/style read, budgets, UI, тесты) → Task 2 (20) +
  Task 6 (`testStrokeStyleAdapterReadsAndDraftsExtra`) + Task 7 (5 Inspector).
- §7 (export frame модель/лимиты/PNG-PDF/диалог, тесты) → Task 6 (18) + Task 7 bless pin.
- §8 (ресурсы/импорт/insert, state machine, нормализация, память, тесты) → Task 0
  (`add_resource`, limits), Task 3 (18), Task 5 (1 normalizer), Task 6 (12 import Swift).
- §9 (Pencil prediction/squeeze/double-tap/barrel, тесты) → Task 5 (DTO/mapper) + Task 6
  (13 тестов).
- §10 (contracts/UI bindings/presenters/FSD arch/test-change план/UI-тесты) → Task 5 (3),
  Task 6 (9 UI/plumbing + test-change), Task 7 (13), Task 4/9/13 test-change.
- §11 (crash schema/marker/writer/limits/тесты) → Task 9 (18 строк в таблице, включая cross-language validator+Swift).
- §12 (артефакты/схемы, измерения/golden/W3, probes, release-check, go/no-go, docs,
  agent vs human, тесты) → Tasks 8, 10, 11, 12, 13, 14; Human gates.
- §13/§14 (исключённое/лимиты) → Out of scope, Global Constraints/limits.
- §15 (риски) → Review Focus (20 классов).
- §16 (что требуется от человека) → Human gates table/Task 13.
- §17 (источники) → Prerequisites/Spec pin; локальные факты сверены по репозиторию.

**Named-test ownership.** Пересчёт по таблицам задач: Task0 19 (+1 alias) + Task1 35 + Task2 20 +
Task3 17 + Task4 0 + Task5 3 + Task6 53 + Task7 13 + Task8 5 + Task9 18 + Task10 5 + Task11 0 +
Task12 19 + Task13 0 + Task14 0 = **208**; 208 различных новых named tests; каждая строка именованной таблицы
`design/50 §4.6/§5.7/§6.6/§7.5/§8.5/§9.3/§10.6/§11.5/§12.8 + §12.2` имеет ровно одну строку
в таблицах задач; ни один тест не дублируется между задачами. Алиасы:
`restyle_raw_apply_rejects_invalid_style` (Task 0, внутри
`raw_apply_rejects_invalid_style_and_bounds`) и `release_check_verifies_signed_app` (алиас
имени `release_check_verifies_signed_app_and_rejects_unsigned_strict`). Сохранённый
`testRecoveryHasNoActionButtonsUnderD5a` не новый и остаётся в `RecoveryTests.swift`.
Именованные strings `testEraser...`/`testInspector...` принадлежат Task 7 (M5a-08), хотя
production-код к ним — Task 6 (M5a-07), как в `design/50 §1.1/§10.5`; Task 6 не редактирует
эти файлы. Все новые Swift-тела обязаны иметь XCTest assertion (`ios test-guard`); все
Rust-продуктовые тесты — red-check evidence; tooling-тесты — `mark-contract` с `tooling:`.
Vакуумных тестов нет: assertion-строки содержат конкретные ожидаемые значения/коды.

**Type consistency.**
- Rust: `parent_world_for`/`world_transform_for` (`api::docview`), `rect_under`/
  `point_segment_distance`/`segment_segment_distance` (`fastform-math`), `BrushResolver`/
  `replay_stroke`/`replay_chunk_size` (`api::brush`), `RegistryBrushResolver`
  (`fastform-compose`), `Document::add_resource`/`bounds` (`core`), `Eraser` trait
  (`api::tools`), `StrokeExtra`/`StrokeStyleUpdate`/`edit_restyle` (`core::edit`), `CrashRecord`/
  `CrashKind`/`CrashPlatform`/`CrashPhase`/`CrashTool`/`CrashCode` (`fastform-diagnostics`).
- C ABI: `FfToolParamsV2` 32/4, `FfStrokeStyle` 40/8, `FfStrokeStyleView` 24/4, `FfEmbeddedInsert`
  172/4, `FfResourceAdd` opaque; 10 функций — единственные новые; 80 функций в header;
  `FF_API_VERSION = 3`; plugin `api_level = 1`; WIT package 1.1.0 + общий `types.tool-error`.
- Swift (конкретные типы из Task 5 Interfaces): `ControlValue`, `ValueResolving`,
  `ControlEventSink`/`ControlEvent`, `ExportDocumentSource` (`Shared/Contracts`),
  `ExportDocumentSourceAdapter` (`Shared/FFI`), `ExportFrameState`/`ExportFrameMode`,
  `ExportDialogState`/`ExportArea`, `RestyleDraftState`, `StrokeStyleDraft`, `StrokeStyleInfo`
  (`size: Float`, `opacity: Float`, `color: UInt32`, `extraPresent`, `extraFields`, `enabled`,
  `disabledReasonKey`), `StrokeStyleReading`, `BrushParamsDrafting`/`BrushRef`, `ExtraPatch`,
  `StrokeStylePatch`, `ResourceIdRef`, `ImageInsertSpec`, `EmbeddedInsertSpec`,
  `DocumentResourceAdding`, `ExportDeviceLimits`, `PencilPreferredAction`, `PencilEvent`,
  `PencilPhase`, `PencilPresentationState`, `DocumentPickerPresenting`, `ImageImportNormalizing`,
  `ImageImportError`; `ImageImportContracts` (`Shared/Contracts`/`Shared/FFI`/`Shared/State`);
  `UiState.objectCount`/`exportFrame`/`exportDialog`/`exportFrameEditing`/`restyleDraft`/
  `importing`/`pencil`; `UiAction.setControlValue`/`controlEnded`/`setExportFrameEditing`/
  `updateObjectCount`; `EraserMode` `.object/.split/.mask`; `CrashLogWriter`/`CrashSchema` в
  `Shared/Diagnostics`. Ни один тип не определяется в двух местах; FFI-типы `Ff*` не протекают
  в `Shared/Contracts`.

**Dependency order / граф.** `0 → 1 → 2 → 3 → 4 → 5 → 6 → 7`; `1,2,3,4 → 8`, и `5 → 8` только
для сериализованного коммита `.config/test-manifest.toml`/`Cargo.lock` (код Task 8 может идти
параллельно 5–7); `0 → 9` (Rust-часть; `xtask/src/codegen.rs`/`tests/codegen.rs` — только
после 6; Swift-часть после 7; `Cargo.lock` сериализован); `5,6,8,9 → 10`; `9,10 → 11`;
`7,8,9,10,11 → 12`; `7,8,10,11,12 → 13`; `все → 14`.
Циклов нет: `codegen.rs` series 6→9; Swift manifest series 5→6→7→9→10→13; `.config`
manifest series: Task 0–5 последовательно, 5→8 (M5a), 9→10→12→13 (M5b); `Cargo.lock`:
Task 0 → Task 8/9 (сериализованно, без ручного merge); `lib.rs` series 0→2→4; `scene.rs` 0→3;
`core/apply.rs` 0→1→2; `core/edit.rs`/`ffi/edit.rs` 0→2→3; `resource.rs` 0→3;
`api/cbor/container.rs` 0→3 (commit-запись); `contracts/wit` только 1; `contracts/ui`/goldens
только 6; `golden/documents/**`, `golden/manifest.blake3`, `golden-bless.json`, canvas — только
человек 13; `golden/README.md` — Task 11 (root doc, исключён из golden compare). Параллельные
пары: Task 8 (код) ∥ Task 5–7 (после 1–4; manifest/lock-коммит сериализован после Task 5);
Rust-часть Task 9 ∥ Task 1–2 (после 0, без `codegen.rs`; lock-коммит сериализован); максимум
2–3 worktree, один writer на файл. Task 1 ∥ Task 2 **не параллельны** (общий `core/apply.rs`).

**File ownership consistency.** Таблица «File structure» и `design/50 §1.1–1.2` согласованы:
каждый файл имеет одного текущего владельца в момент времени; исключения — строго
последовательные цепочки (`lib.rs`, `scene.rs`, `edit.rs`, `apply.rs` Task0→1→2, `resource.rs`,
`cbor/container.rs` Task0→3, `codegen.rs` 6→9, `Features/Export/ExportPresenter.swift` Task5
move-only → Task6 UI, `apps/ios/test-manifest.toml`, `.config/test-manifest.toml` Task5→8,
`Cargo.lock` 0→8/9 сериализованно, `plan/milestones/M5.md`). `ExportDocumentSource` —
`Shared/Contracts/ExportDocumentSource.swift` (Task 5), `FastForm` conformance —
`Shared/FFI/ExportDocumentSourceAdapter.swift` (Task 5); ссылки на контрактный
`ExportDocumentSource` в `ExportPresenter.swift` (property/init/attach/isEnabled) остаются и
разрешены. `xtask/tests/codegen.rs` не меняется в Task 6 и принадлежит Task 9 (unlisted
tooling); `xtask/tests/test_diff_guard.rs` — Task 5 (unlisted tooling).
`apps/ios/Sources/Entities/**` —
Task 5 (кроме `ToolState.swift` — Task 6); `EraserMode.swift` явно в Task 5. `xtask/src/ios.rs`
и `test_diff_guard.rs` — Task 5; `golden_cross.rs` — Task 8; `codegen.rs` — Tasks 6→9;
`lib.rs`/`main.rs`/`release_check.rs`/`mise.toml` — Task 12; `milestone_m4.rs` — Task 13;
`fastform-diagnostics/**` — Task 9; `fastform-conformance/Cargo.toml` — Task 8; `rc_bench.rs` —
Task 10; `fastform-ffi/Cargo.toml` — Task 3; `fastform-math/Cargo.toml` (dev-dep `proptest`),
`fastform-api/Cargo.toml`/`fastform-core/Cargo.toml` — Task 0; `contracts/ffi/fastform.h` и
корневой `cbindgen.toml` (root, не `contracts/`) — Task 4; `Cargo.lock` — сериализованные
изменения Task 0/8/9 (перегенерация поверх HEAD). `golden/documents/**`, `golden/inputs/**`, `golden/manifest.blake3`,
`reports/ios/golden-bless.json`, `canvas-golden-ios.json` — только человек; корневой
`golden/README.md` — Task 11 (исключён из `xtask golden compare`).

**Test-change sequencing.** §10.5 `design/50` покрыт: ABI 2→3 (Task 4), CommandId 46→48 +
ToolOptions image + fixtures/state 18→21 (Task 6; `xtask/src/codegen.rs` 48 — implementation
с `gate-change`, `xtask/tests/codegen.rs` не меняется), Eraser/Inspector/ToolOptions
eraser + bless pin (Task 7), golden/status pending→blessed/signed (Task 13), плюс cross-task
`test-change` для записанных Rust-файлов в Tasks 0–3 (последовательно: `apply.rs`
0→1→2, `container.rs` 0→3) и tooling `test-change` в Tasks 5/8/9 (`test_diff_guard.rs`/
`codegen.rs` — unlisted, без записи в манифесте).
Guard читает сообщение **HEAD**-коммита: финальный HEAD каждого WP с изменёнными записями
несёт `test-change`; `post_red_changes` — `test-change` в коммите после `red_commit`; коммит с
`.config/policy.blake3` несёт `gate-change`. HEAD-гейты (`test-diff-guard`/`policy_digest`)
проверяются после финального коммита (Step 6 каждого WP), а не только до него. Новые
Rust-тесты — red-check (red-only `--no-verify`, `generate`+`record` до реализации;
`not-applicable` не записываются, новые `commit`-записи включая `container.rs` записываются),
новые tooling-файлы — `mark-contract`; unlisted tooling — только `tooling_changes`/`test-change`;
новые Swift-записи — вручную `[[test]]` + `--record`; obsolete Swift-записи (Task 7) удаляются
до `--record`.

**Замечания/остаточные неоднозначности (честно, без выдумывания).**
- `testAcceptanceCsvSchemaMatchesReportReader` в `design/50` указывает одновременно WP M5b-02
  и «xtask reader», а xtask-reader живёт в `release_check.rs` (WP M5b-04). Трактовка (Pre-flight
  п. 4): Swift-часть проверяет таблицу §12.1, M5b-04 проверяет reader на тех же CSV. Это
  единственное место, где две WP делят один named test; при желании ревьюер может вместо
  этого перенести весь тест в M5b-04 — но тогда нарушится WP-колонка `design/50 §12.8`.
- `release_check_verifies_signed_app` (§12.4 проза) vs `release_check_verifies_signed_app_and_rejects_unsigned_strict`
  (§12.8 таблица) — выбрано имя из таблицы; алиас отмечен.
- `restyle_raw_apply_rejects_invalid_style` (§6.6) дублирует M5a-01 (§4.6) — одно тело/
  алиас, владелец Task 0.
- M5a-07 не редактирует Eraser/Inspector/eraser-часть ToolOptionsTests (это M5a-08), поэтому
  до Task 7 старые Swift-семантические тесты могут не соответствовать новому UI; в этом
  окружении они всё равно `[Д]` из-за CoreSimulator; порядок 6→7 обязателен и не параллелится.
- В `design/50` не задан формат таблицы «Числа» M5.md; план использует формат M4
  (`plan_m4_numbers_cite_existing_artifacts`) с мерами `rows/percentile/files/json-len/
  toml-array` и стабильными именами тестов `plan_m5_numbers_cite_existing_artifacts`.
- `fastform-diagnostics` не добавляется в `NEW_CRATES`; используется обычная red-фаза на
  stub-коммите (`--no-verify` red-only, `red-check` + `generate` + `record` до реализации; не
  greenfield-exemption). Если `test-manifest check` потребует tooling/greenfield-политику для
  нового крейта — это изменение `xtask/src/manifest.rs` (стоп/ADR, не попутная правка).
- Корневой `cbindgen.toml` не входит в `PROTECTED` `policy_digest`, но меняется Task 4 вместе
  с header; `gate-change` для него не требуется (policy digest не изменится), но `codegen
  --check` обязателен.
- Текущая база `main` (`4ac577a`) не содержит `.config/test-manifest.toml`: L2
  `test-diff-guard` идёт в bootstrap-режиме; план исполняет не-bootstrap правила (`test-change`
  в финальном HEAD), проверяемые после появления манифеста на базе.
- `design/50` изменён только минимальными review-consistency правками, перечисленными в Spec
  pin (новая blob-сумма `32bd1cea…`, 1397 строк); при коммите эти правки должны попасть в один
  docs-коммит с планом.
- `ff_resource_add_begin` не существует до Task 3: проверки «активная tool-сессия блокирует
  resource-add» отложены в Task 3 и покрыты существующим named-тестом
  в Task 3 отдельным тестом `tool_session_blocks_resource_add_begin` (и writer-сторона — в
  `resource_add_blocks_doc_calls_while_active`), счётчик обновлён до 208. `resource_active`-флаг
  в `DocHandle` вводится Task 0 и взводится только Task 3.
- `xtask/tests/codegen.rs` не содержит ожидания 46/48; Task 6 меняет только константу
  `commands.len()!=46`→48 в `xtask/src/codegen.rs` (implementation Step 3, `gate-change`), а
  существующий `codegen_accepts_the_repository` служит красной/зелёной фазой. `xtask/tests/codegen.rs`
  изменяется только в Task 9 (`crash_schema_generated_matches_codegen`, unlisted tooling).
- `Cargo.lock` после добавления `proptest` в `fastform-math` (Task 0) и dev-deps
  `fastform-conformance` (Task 8) перегенерируется `cargo`; ручной merge запрещён, коммиты
  сериализованы, обязательна проверка `cargo check --workspace --all-targets --locked`.

**Что осталось человеку.** M5-D15, M5-D7, device-артефакты/checklist §7.4 + M5-сценарий,
golden/canvas bless и `reports/ios/golden-bless.json`, подписи M3/M4 (`status: signed`),
изменение любых pinned порогов/дефолтов (включая D8/import cap), финальная подпись M5. Ни один
агентский шаг не подменяет эти гейты.

## Next plan

M6 — WASM runtime (Wasmtime/wasmi, W3 gate, реальные `CapabilityToken`-гранты и
WIT/CBOR slot adapter), вторая платформа/shared renderer conformance, marketplace/сторонние
панели, network/CRDT, P7b/`ff_store_action` отдельным security-срезом после подписи M3,
удаление/GC ресурсов и смена poster, post-commit crash streak, barrel roll как вход кисти
(ADR контракта кисти), soft/alpha-стирание и текстовые/слойные объекты. M6 начинается после
подписи M5 и M5-D15/D7-решений; ABI v3, WIT 1.1.0, `fastform.crash/1` и golden-документы
уже зафиксированы.
