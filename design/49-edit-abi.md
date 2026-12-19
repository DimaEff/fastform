# 49. M4-pre: точный C ABI редактирования, инструментов, кистей, сцены и boot

Статус: **контракт Task 0 M4, 2026-12-19.** Фиксирует `#[repr(C)]`-формы,
размеры/выравнивания, `static_assert`, владение хендлов, UTF-8/truncation,
лимиты и версию C ABI. Семантика — `design/48 §1.3–1.12`; формы существующих
символов — `design/45 §4–6, §10–11`. Новые символы **аддитивны**: старые
сигнатуры и коды не меняются. Заголовок `contracts/ffi/fastform.h` генерирует
cbindgen; `xtask codegen --check` сравнивает его байты.

## 1. Версия и общие правила

- `ff_api_version()` возвращает **2** (`FF_API_VERSION: u32 = 2` в
  `fastform-ffi`); plugin `api_level` остаётся **1** (`design/48 §1.2`,
  `design/43 R4`). Это разные версии: первая — версия C ABI, вторая — уровень
  plugin API.
- `FfStatus = int32_t`: `0` — успех; `1..=14` — стабильные коды `ErrorCode`
  (`design/45 §11.2`); отрицательные зарезервированы. Коды 0–14 и i18n-ключи
  заморожены.
- Каждая `extern "C"`-функция обёрнута в `catch_unwind`; паника на границе →
  `Poisoned`, частичной мутации нет. Указатели валидируются до разыменования:
  null/неверный размер → `InvalidArgument` (если не оговорено `NotFound` или
  размерный запрос).
- `FfDoc`, `FfEdit`, `FfTool`, `FfStore` и `FfBrushParamsBuilder` — непрозрачные
  хендлы: в C только forward declaration, в Rust без `#[repr(C)]` (иначе
  cbindgen печатает zero-sized struct). Они не `Send`/`Sync`; все вызовы одного
  хендла — последовательно на потоке-владельце. Нарушение потока → паника на
  границе → `Poisoned`.
- Никаких Rust-типов, `bool`, `usize`-зависимых полей и колбэков в ABI: только
  `uint8_t/uint16_t/uint32_t/uint64_t`, `int32_t`, `float`, `size_t`, `void*` и
  явные POD. Enum-значения имеют фиксированные числовые discriminants.
- `FfSample`, `FfVertex`, `FfDrawBatch`, `FfBrushParams`, `FfObjId`,
  `FfGeometryView` остаются как в M2 (`design/46 §7.3`):
  `sizeof(FfSample)==32`, `sizeof(FfVertex)==24`, `sizeof(FfObjId)==16`,
  `sizeof(FfBrushParams)==16`, `sizeof(FfDrawBatch)==16`.

## 2. Read ABI (`design/48 §1.3`)

```c
typedef struct FfVersion { uint16_t major, minor, patch, _pad; } FfVersion; /* 8 */

typedef struct FfHistoryView {
    uint32_t can_undo, can_redo;
    uint64_t undo_depth, redo_depth, generation;
} FfHistoryView;

typedef struct FfObjInfo {
    uint32_t struct_version;  /* 1 */
    FfObjId id, parent;
    uint32_t kind;        /* 0 stroke | 1 image | 2 group | 3 embedded | 4 plugin | 5 unavailable */
    uint32_t flags;       /* bit 0 can_edit | 1 can_resize | 2 can_bind | 3 available |
                             4 missing_brush | 5 truncated */
    float bounds_parent[4];   /* x, y, w, h */
    float bounds_world[4];    /* x, y, w, h */
    float transform_parent[6];/* Mat2x3 in parent coordinates */
    uint8_t brush_id[96];     uint32_t brush_id_len;
    FfVersion brush_version;
    uint8_t provider_id[96];  uint32_t provider_id_len;
    FfVersion provider_version;
    uint8_t media_type[64];   uint32_t media_type_len;
    uint8_t type_id[128];     uint32_t type_id_len;
    uint8_t original_type[128]; uint32_t original_type_len;
    uint32_t unavailable_reason;
    uint32_t natural_wh[2];
    uint8_t resource_id[32];  uint32_t has_resource;
    uint8_t poster_id[32];    uint32_t has_poster;
    uint32_t schema;
} FfObjInfo;

FfStatus ff_doc_history(const FfDoc*, FfHistoryView* out);
FfStatus ff_doc_object_info(FfDoc*, FfObjId id, FfObjInfo* out);
FfStatus ff_doc_object_infos(FfDoc*, const FfObjId* ids, size_t count,
                             FfObjInfo* out, size_t cap, size_t* written,
                             size_t* missing);
FfStatus ff_doc_children(FfDoc*, FfObjId parent,
                         FfObjId* out, size_t cap, size_t* count);
FfStatus ff_doc_hit_test(FfDoc*, float x, float y, float tolerance,
                         FfObjId* out, size_t cap, size_t* count);
FfStatus ff_doc_selection_bounds(FfDoc*, const FfObjId* ids, size_t count,
                                 float out_aabb[4]);
```

- `bounds_parent` — `ObjectRecord.bounds`; `bounds_world` — композиция цепочки
  родителей; `transform_parent` — `Mat2x3` в координатах родителя. Swift
  цепочку не композирует.
- `flags`: `Stroke`/`Image`/`Group` — `can_edit|can_resize` (bit 0|1),
  `can_bind=false`; `Embedded`/`Plugin` — `can_edit=false` до провайдера;
  `Unavailable` — все флаги `false` (`available=false`). Если runtime
  предоставляет `ObjTypeDesc`, флаги выводятся из него (`design/48 §4.8`).
- `struct_version = 1`. Строки — фиксированные буферы + длина, UTF-8.
  `NUL` не обязателен; длина авторитетна. При переполнении строка режется по
  границе UTF-8 (`floor_char_boundary`) и выставляется флаг `truncated`
  (bit 5). Максимумы: `brush_id`/`provider_id` 96, `media_type` 64,
  `type_id`/`original_type` 128 байт.
- `ff_doc_history`: `can_undo/can_redo` — bool как `uint32_t` (`0|1`),
  `undo_depth/redo_depth` — глубины стеков, `generation` — текущее поколение.
  После reopen история пуста (`can_undo=0`, `undo_depth=0`).
- `ff_doc_object_info`: отсутствующий id → `NotFound`, `*out` не меняется.
  `ff_doc_object_infos`: пропускает отсутствующие, пишет `written` и `missing`,
  непрерывно заполняет `out[0..written]`; `BufferFull` при `cap < count` не
  пишет ничего и сообщает полный размер в `written`. `ff_doc_children`:
  дети в порядке `(pos, actor, counter)`; `ff_doc_hit_test`: topmost-first,
  допуск в pt (8 для тапа), `FfDoc*` (ленивый R-tree перестраивается).
  `ff_doc_selection_bounds`: all-or-nothing — любой отсутствующий id →
  `NotFound` и AABB не пишется.
- Size-query: `out=null`/`cap=0` → `BufferFull` (или `Ok` для пустого
  результата) + полный размер/количество в out-параметре.

## 3. Edit ABI (`design/48 §1.4`)

```c
typedef struct FfEdit FfEdit;

typedef struct FfTransform {
    uint32_t kind;      /* 0 translate | 1 scale | 2 rotate | 3 similarity */
    float dx, dy;       /* translate / similarity */
    float sx, sy;       /* scale (non-uniform) */
    float scale;        /* similarity (uniform) */
    float angle_rad;    /* rotate / similarity */
    float pivot_x, pivot_y;   /* world point (x,y), not a rect */
} FfTransform;

typedef enum FfArrange {
    FF_ARRANGE_FORWARD = 0, FF_ARRANGE_BACKWARD = 1,
    FF_ARRANGE_FRONT = 2,   FF_ARRANGE_BACK = 3
} FfArrange;

FfStatus ff_edit_delete(FfDoc*, const FfObjId* ids, size_t count, FfEdit** out);
FfStatus ff_edit_transform(FfDoc*, const FfObjId* ids, size_t count,
                           const FfTransform* transform, FfEdit** out);
FfStatus ff_edit_reorder(FfDoc*, const FfObjId* ids, size_t count,
                         FfArrange op, FfEdit** out);
FfStatus ff_edit_group(FfDoc*, const FfObjId* ids, size_t count,
                       FfObjId* out_group /* optional */, FfEdit** out);
FfStatus ff_edit_ungroup(FfDoc*, FfObjId group, FfEdit** out);

FfStatus ff_edit_change_set(const FfEdit*, uint8_t* buf, size_t cap,
                            size_t* written);  /* stable size query/retry */
FfStatus ff_edit_commit(FfEdit*);  /* applies; consumes on success */
void     ff_edit_cancel(FfEdit*);  /* consumes; no apply */
```

- `FfTransform.kind`: `0 translate` читает только `dx/dy`; `1 scale` — только
  `sx/sy`; `2 rotate` — только `angle_rad`; `3 similarity` —
  `dx/dy/scale/angle_rad`. Неиспользуемые поля обязаны быть `0` и
  игнорируются; `scale <= 0` или любое неиспользуемое/используемое значение
  non-finite → `InvalidArgument`. `pivot_x/pivot_y` — **world-точка**, не rect.
- `FfEdit` строит `ChangeSet` **один раз** в конструкторе и кеширует; повторный
  `ff_edit_change_set` возвращает те же байты (стабильный size query: при
  малом буфере `BufferFull` + требуемый размер, ничего не пишет). Байты —
  только диагностика: `ff_doc_apply` с ними → `Conflict`; единственный apply
  для `FfEdit` — `ff_edit_commit`.
- `FfEdit` заимствует `FfDoc` (документ обязан жить дольше хендла) и помнит
  `base_generation`. Мутация документа между конструктором и commit (включая
  чужой `ff_doc_apply`) → `Conflict`, набор не применяется, хендл остаётся
  валиден только для `ff_edit_cancel`/диагностики. Успешный `commit`
  применяет ровно один `ChangeSet` и **потребляет** хендл; повторный commit
  или commit после ошибки → `Protocol`. Отдельного `ff_edit_free` нет:
  `cancel` потребляет без применения.
- Selection нормализуется: дубликаты удаляются, потомки выбранных предков
  отбрасываются. Delete каскадный (дети → родитель) и all-or-nothing: любой
  отсутствующий id → `NotFound`. Group — в ближайшем общем родителе/`ROOT`,
  world-геометрия сохраняется. Ungroup композирует трансформацию группы в
  детей и удаляет группу. Reorder — только один родитель, блок сохраняет
  взаимный порядок; смешанные родители → `InvalidArgument`.
- Лимиты: ≤ 4096 `Op` на набор, ≤ 1 МиБ canonical CBOR; превышение →
  `LimitExceeded` без мутации.

## 4. Tool ABI (`design/48 §1.5`, helper PODs fixируются здесь)

```c
typedef struct FfTool FfTool;

typedef enum FfToolKind {
    FF_TOOL_ERASER = 0,
    FF_TOOL_SELECTION = 1
} FfToolKind;                                  /* int32_t-backed, 4 bytes */

typedef enum FfSelectMode {
    FF_SELECT_TAP = 0, FF_SELECT_MARQUEE = 1, FF_SELECT_LASSO = 2
} FfSelectMode;                                /* int32_t-backed, 4 bytes */

typedef struct FfToolParams {
    uint32_t selection_mode; /* FfSelectMode; ignored (must be 0) for eraser */
    uint32_t eraser_mode;    /* 0 = object (M4 only); other values InvalidArgument */
    float tolerance;         /* hit tolerance in pt; 0 = default 8.0 */
    uint32_t reserved;       /* must be 0 */
} FfToolParams;

typedef struct FfToolPreview {
    const FfSample* path;    /* borrowed; NULL/count=0 for eraser preview */
    size_t path_count;
    const FfObjId* hit_ids;  /* borrowed; hit-test ids */
    size_t hit_count;
    uint32_t valid;          /* 1 while the preview is current, else 0 */
    uint32_t reserved;       /* must be 0 */
} FfToolPreview;

typedef enum FfHandleKind {
    FF_HANDLE_N = 0, FF_HANDLE_NE = 1, FF_HANDLE_E = 2, FF_HANDLE_SE = 3,
    FF_HANDLE_S = 4, FF_HANDLE_SW = 5, FF_HANDLE_W = 6, FF_HANDLE_NW = 7
} FfHandleKind;                                /* int32_t-backed, 4 bytes */

typedef struct FfSelectionHandle {
    uint32_t kind;           /* FfHandleKind */
    uint32_t reserved;       /* must be 0 */
    float x, y;              /* world position */
} FfSelectionHandle;                           /* 16 bytes */

typedef struct FfSelection {
    uint32_t struct_version; /* 1 */
    uint32_t id_count;       /* <= 256 */
    FfObjId ids[256];
    uint32_t handle_count;   /* <= 8 */
    uint32_t reserved;       /* must be 0 */
    FfSelectionHandle handles[8];
    float bounds_world[4];   /* x, y, w, h world AABB */
    float transform[6];      /* Mat2x3: single selection OBB, identity for multi */
} FfSelection;

FfStatus ff_tool_begin(FfDoc*, FfToolKind kind, const FfToolParams* params,
                       FfTool** out);
FfStatus ff_tool_update(FfTool*, const FfSample* samples, size_t count,
                        FfToolPreview* out);   /* borrowed until next call */
FfStatus ff_tool_end(FfTool*, uint8_t* cs, size_t cap, size_t* written,
                     FfSelection* out_selection); /* consumes on success */
void     ff_tool_cancel(FfTool*);                /* consumes */

FfStatus ff_tool_geometry(const FfTool*, FfGeometryView* out); /* borrowed */
```

- `FfTool` заимствует `FfDoc` на всю сессию: документ живёт дольше; `FfDoc*`
  в `update` не передаётся. На документе допустима одна активная сессия; второй
  `ff_tool_begin`, а также `ff_doc_apply`/`ff_doc_undo`/`ff_doc_redo`/
  `ff_edit_*`/`ff_stroke_*` во время сессии → `Protocol`. Внешняя мутация,
  изменившая `generation` не через сессию, → `ff_tool_update`/`end` возвращают
  `Conflict`.
- `FfToolPreview` и `FfGeometryView` заимствованы: валидны до следующего
  `ff_tool_update`/`ff_tool_end`/`ff_tool_cancel` (для `geometry` — до
  следующей мутации сессии); хост не освобождает. После `end`/`cancel`
  `valid=0`; использовать указатели нельзя.
- `ff_tool_end`: для ластика `cs=null`/малый `cap` — size query (`BufferFull` +
  требуемый размер), хендл **не потребляется**; успешный вызов пишет
  `ChangeSet` и потребляет хендл. Для выделения `ChangeSet` нет: `written=0`,
  `FfSelection` заполняется (ids ≤ 256, handles ≤ 8, `struct_version=1`),
  хендл потребляется сразу. `ff_tool_cancel` потребляет без набора.
- Ластик: `Eraser::hit_test` + `plan` (`design/41 §6.2`), `EraseOp::Delete`,
  `EraseMode::Object`; `erase_mode != 0` → `InvalidArgument`. Выделение:
  `SelectionTool` (`design/41 §6.3`), режимы `Tap|Marquee|Lasso`. Толеранс по
  умолчанию 8 pt. `path` в `FfToolPreview` — до 512 samples (как
  `SelectionPreview`), `hit_ids` — до 256.

## 5. Brush ABI (`design/48 §1.6`)

```c
typedef struct FfBrushId { uint8_t id[96]; uint32_t id_len; FfVersion version; } FfBrushId;

typedef struct FfBrushInfo {
    FfBrushId id;
    uint32_t name_len, icon_len, schema_len, defaults_len;
    uint32_t capabilities;   /* FF_BRUSH_SIZE=1, OPACITY=2, COLOR=4 */
    float default_size, default_opacity;
    uint32_t default_color;  /* RGBA8 */
    uint32_t api_level;
} FfBrushInfo;

FfStatus ff_brush_list(FfBrushId* out, size_t cap, size_t* count);
FfStatus ff_brush_info(const FfBrushId*, FfBrushInfo* out);
FfStatus ff_brush_name(const FfBrushId*, uint8_t* buf, size_t cap, size_t* written);
FfStatus ff_brush_icon_png(const FfBrushId*, uint8_t* buf, size_t cap, size_t* written);
FfStatus ff_brush_params_schema(const FfBrushId*, uint8_t* buf, size_t cap, size_t* written);
FfStatus ff_brush_defaults(const FfBrushId*, uint8_t* buf, size_t cap, size_t* written);

typedef struct FfBrushParamsBuilder FfBrushParamsBuilder;
FfStatus ff_brush_params_new(const FfBrushId*, FfBrushParamsBuilder** out);
FfStatus ff_brush_params_set_size(FfBrushParamsBuilder*, float size);
FfStatus ff_brush_params_set_opacity(FfBrushParamsBuilder*, float opacity);
FfStatus ff_brush_params_set_color(FfBrushParamsBuilder*, uint32_t rgba);
FfStatus ff_brush_params_set_f32(FfBrushParamsBuilder*, const uint8_t* key,
                                 size_t key_len, float value);
FfStatus ff_brush_params_set_bool(FfBrushParamsBuilder*, const uint8_t* key,
                                  size_t key_len, uint32_t value);
FfStatus ff_brush_params_set_enum(FfBrushParamsBuilder*, const uint8_t* key,
                                  size_t key_len, const uint8_t* value,
                                  size_t value_len);
FfStatus ff_brush_params_defaults(FfBrushParamsBuilder*);
FfStatus ff_brush_params_finish(FfBrushParamsBuilder*, FfBrushParams* out_common,
                                uint8_t* extra, size_t cap, size_t* written);
void     ff_brush_params_free(FfBrushParamsBuilder*);
```

- `FfBrushId.id` — UTF-8, `id_len` авторитетна (≤ 96); `version` — версия
  плагина-кисти. `ff_brush_list`: `out=null,cap=0` → count; повтор — ровно
  count ids. Неизвестная кисть → `NotFound`.
- `ff_brush_info` — фиксированные поля и длины; байты строк/схемы/defaults
  читаются отдельными size-query функциями (`BufferFull` + required size).
  `params_schema` — JSON Schema; `defaults` — canonical CBOR для `extra`.
  `capabilities`: bit 0 `FF_BRUSH_SIZE`, bit 1 `FF_BRUSH_OPACITY`, bit 2
  `FF_BRUSH_COLOR`; отсутствующая capability скрывает контрол.
- `FfBrushParamsBuilder` принадлежит вызывающему; освобождается
  `ff_brush_params_free`. Ключи валидируются по схеме кисти в Rust; неизвестный
  ключ → `InvalidArgument`. `ff_brush_params_finish` — size query/retry:
  `extra=null/cap=0` → required size; пустой `extra` → `Ok`, `written=0`;
  малый `cap` → `BufferFull` и **`out_common` не пишется**; `Ok` пишет и
  `out_common`, и `extra`; `out_common=null` → `InvalidArgument`. CBOR кодирует
  Rust; Swift не кодирует `extra`.

## 6. Scene и resource (`design/48 §1.8–1.9`)

```c
typedef struct FfSceneItem {
    FfObjId object_id;
    uint32_t kind;        /* 0 drawn | 1 skipped_missing_brush | 2 placeholder | 3 unavailable */
    uint32_t pipeline;
    uint32_t texture_index; /* index into textures, or UINT32_MAX */
    uint32_t z;
    uint32_t vertex_start, vertex_count;
    uint32_t index_start, index_count;
    float bounds_world[4];
} FfSceneItem;

typedef struct FfResourceRef {
    uint8_t id[32];
    uint8_t media_type[64]; uint32_t media_type_len;
    uint32_t width, height;  /* 0 from core; host fills after decode */
} FfResourceRef;

typedef struct FfSceneView {
    const FfVertex* vertices; size_t vertex_count;
    const uint32_t* indices;  size_t index_count;
    const FfDrawBatch* batches; size_t batch_count;
    const FfSceneItem* items; size_t item_count;
    const FfResourceRef* textures; size_t texture_count;
    float bounds_xywh[4];
    uint64_t generation;
    uint32_t full_rebuild;   /* 1 = re-upload all items */
} FfSceneView;

FfStatus ff_scene_build_v2(FfDoc*, const float view_xywh[4], FfSceneView* out);
FfStatus ff_scene_dirty(FfDoc*, uint64_t since_generation,
                        FfObjId* out, size_t cap, size_t* count,
                        uint32_t* full_rebuild);
FfStatus ff_scene_build_selection(FfDoc*, const FfObjId* ids, size_t count,
                                  FfSceneView* out);

typedef struct FfResourceMeta {
    uint8_t id[32];
    uint8_t media_type[64]; uint32_t media_type_len;
    uint64_t size;
    uint32_t width, height;  /* 0 from core; host-derived after decode */
} FfResourceMeta;

FfStatus ff_resource_meta(const FfDoc*, const uint8_t id[32], FfResourceMeta* out);
FfStatus ff_resource_read(const FfDoc*, const uint8_t id[32],
                          uint64_t offset, uint8_t* buf, size_t cap,
                          size_t* written);
```

- `FfSceneView` заимствован и валиден до следующей мутации документа или
  следующего `ff_scene_build_v2`/`ff_scene_build_selection`; хост копирует
  массивы до возврата и никогда не освобождает их. Пустой документ/ids →
  нулевые длины, `bounds_xywh={0,0,0,0}`, `items/textures` могут быть `NULL`
  при count=0, `full_rebuild=0`. Отсутствующий id в selection пропускается
  (не `NotFound`).
- `ff_scene_dirty`: изменённые id с `since_generation`; структурная перестройка
  или слишком много изменений → `full_rebuild=1`. `skipped_missing_brush` —
  штрих с отсутствующей кистью; кадр жив.
- `ff_resource_meta`: `width/height` от core равны `0` (core не декодирует
  изображения); хост заполняет размеры в своей копии после ImageIO. Отсутствие
  → `NotFound`. `ff_resource_read` читает чанками ≤ 64 КиБ; `BufferFull` +
  required size (минимум cap и остатка) для size query; missing → `NotFound`.

## 7. Replica, clone и boot (`design/48 §1.7, §1.10`)

```c
typedef struct FfReplica {
    uint64_t actor;
    uint64_t next_seq;
    uint64_t next_op;
} FfReplica;

FfStatus ff_doc_create_ex(const uint8_t* bytes, size_t len,
                          const FfReplica* replica, FfDoc** out);
FfStatus ff_doc_replica(const FfDoc*, FfReplica* out);
FfStatus ff_doc_clone(const FfDoc*, const uint8_t new_document_id[16], FfDoc** out);

typedef struct FfStore FfStore;

FfStatus ff_store_open(const char* root_utf8, FfStore** out); /* read-only */
void     ff_store_close(FfStore*);
uint32_t ff_boot_report_schema(void);   /* 1 */
FfStatus ff_boot_report(FfStore*, uint8_t* buf, size_t cap, size_t* written);
```

- `ff_doc_create_ex` копирует `bytes`; `replica=null` → новый actor. Без
  sidecar счётчики `next_seq/next_op` начинаются с 1/2; `replica` обязан быть
  24-байтным POD. Некорректный sidecar (`actor==0`, нулевые/переполненные
  счётчики) → `InvalidArgument`, `*out=null`. `ff_doc_replica` возвращает
  текущие счётчики. `ff_doc_clone` перекодирует документ с новым
  `DocumentId[16]` и свежей репликой; объекты и ресурсы сохраняются, история
  пуста.
- `ff_store_open`: `root_utf8` — NUL-терминированная валидная UTF-8 строка
  длиной ≤ 4096 байт (включая NUL); ошибка → `InvalidArgument`/`Malformed`.
  Открытие только читает состояние и не активирует поколение. `FfStore` —
  read-only; `ff_store_close(null)` — no-op.
- `ff_boot_report_schema()` = 1. `ff_boot_report`: UTF-8 JSON схемы
  `fastform.boot-report/1` (`schema`, `outcome`, `reason`, `failed[]`,
  `pending[]`, `skipped[]`, `warnings[]`, `actions[]`, `diagnostics_path?`,
  `generation?`, `current?`, `last_good?`), size query/retry (`BufferFull` +
  required size), лимиты: ≤ 64 КиБ, массивы ≤ 256, строки ≤ 4 КиБ,
  truncation flag. `ff_store_action` в M4 отсутствует (P7b вне плана).
- `ff_doc_replica`/`ff_doc_clone`/`ff_doc_create_ex` не меняют формат
  документа; `replica.json` — host-side sidecar, не часть `.fastform`.

## 8. Размеры, выравнивания и `static_assert`

Следующие значения фиксированы и будут продублированы в trailer cbindgen
(статические asserts в `contracts/ffi/fastform.h`, добавляются задачами 1–7
вместе с символами; Task 0 фиксирует контракт):

| Тип | `sizeof` | `alignof` | Примечание |
|---|---:|---:|---|
| `FfVersion` | 8 | 2 | 4×`uint16_t` |
| `FfObjId` | 16 | 8 | `actor, counter` |
| `FfHistoryView` | 32 | 8 | |
| `FfObjInfo` | 744 | 8 | `struct_version=1` |
| `FfTransform` | 36 | 4 | 1×`uint32_t` + 8×`float` |
| `FfArrange` | 4 | 4 | C enum / `int32_t` |
| `FfReplica` | 24 | 8 | 3×`uint64_t` |
| `FfToolKind` | 4 | 4 | C enum / `int32_t` |
| `FfSelectMode` | 4 | 4 | C enum / `int32_t` |
| `FfToolParams` | 16 | 4 | |
| `FfToolPreview` | 40 | 8 | |
| `FfHandleKind` | 4 | 4 | C enum / `int32_t` |
| `FfSelectionHandle` | 16 | 4 | |
| `FfSelection` | 4280 | 8 | ids[256] + handles[8] inline |
| `FfBrushId` | 108 | 4 | |
| `FfBrushInfo` | 144 | 4 | |
| `FfBrushParams` | 16 | 4 | M2, не меняется |
| `FfSample` | 32 | 8 | M2, не меняется |
| `FfVertex` | 24 | 4 | M2, не меняется |
| `FfDrawBatch` | 16 | 4 | M2, не меняется |
| `FfGeometryView` | 64 | 8 | M2, не меняется |
| `FfSceneItem` | 64 | 8 | |
| `FfResourceRef` | 108 | 4 | |
| `FfSceneView` | 112 | 8 | |
| `FfResourceMeta` | 120 | 8 | |

```c
_Static_assert(sizeof(FfVersion) == 8, "FfVersion must be 8 bytes");
_Static_assert(sizeof(FfHistoryView) == 32, "FfHistoryView must be 32 bytes");
_Static_assert(sizeof(FfObjInfo) == 744, "FfObjInfo must be 744 bytes");
_Static_assert(sizeof(FfTransform) == 36, "FfTransform must be 36 bytes");
_Static_assert(sizeof(FfReplica) == 24, "FfReplica must be 24 bytes");
_Static_assert(sizeof(FfToolParams) == 16, "FfToolParams must be 16 bytes");
_Static_assert(sizeof(FfToolPreview) == 40, "FfToolPreview must be 40 bytes");
_Static_assert(sizeof(FfSelectionHandle) == 16, "FfSelectionHandle must be 16 bytes");
_Static_assert(sizeof(FfSelection) == 4280, "FfSelection must be 4280 bytes");
_Static_assert(sizeof(FfBrushId) == 108, "FfBrushId must be 108 bytes");
_Static_assert(sizeof(FfBrushInfo) == 144, "FfBrushInfo must be 144 bytes");
_Static_assert(sizeof(FfSceneItem) == 64, "FfSceneItem must be 64 bytes");
_Static_assert(sizeof(FfResourceRef) == 108, "FfResourceRef must be 108 bytes");
_Static_assert(sizeof(FfSceneView) == 112, "FfSceneView must be 112 bytes");
_Static_assert(sizeof(FfResourceMeta) == 120, "FfResourceMeta must be 120 bytes");
```

C и Rust (`size_of`/`align_of` на `x86_64-apple-darwin` и
`aarch64-apple-ios`, оба 64-bit little-endian) обязаны совпадать по каждому
POD. `FfStatus`/`FfArrange`/`FfToolKind`/`FfSelectMode`/`FfHandleKind` — 4
байта (`int32_t`), явные discriminants заморожены. Тест Task 8
`every_new_pod_matches_design_49_size` сверяет Rust-`size_of` с этой таблицей
и прогоняет `static_assert` в C-компиляторе.

## 9. Лимиты и инварианты

| Область | Лимит |
|---|---|
| `ChangeSet` / edit | ≤ 4096 ops, ≤ 1 МиБ canonical CBOR |
| `FfObjInfo` строки | `brush_id`/`provider_id` 96, `media_type` 64, `type_id`/`original_type` 128 байт |
| `ff_doc_object_infos` | `count` ≤ 4096 id за вызов (иначе `LimitExceeded`) |
| `FfSelection` | ≤ 256 ids, ≤ 8 handles |
| `FfToolPreview` | path ≤ 512 samples, hit_ids ≤ 256 |
| `ff_resource_read` | чанк ≤ 64 КиБ |
| `ff_boot_report` | ≤ 64 КиБ, массивы ≤ 256, строки ≤ 4 КиБ |
| `ff_store_open` root | ≤ 4096 байт с NUL, валидный UTF-8 |
| UI panel (`contracts/ui`) | ≤ 32 КиБ, ≤ 200 узлов, глубина ≤ 8 |

Нарушение любого лимита — код ошибки (`LimitExceeded`/`BufferFull`/
`InvalidArgument`), не паника и не частичная запись. UTF-8-строки в ABI не
обязаны иметь NUL; длина авторитетна, truncation не рвёт многобайтовый символ.
