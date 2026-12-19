#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each named test keeps its fixture and assertions in one readable flow"
)]
#![allow(
    clippy::float_cmp,
    reason = "fixture defaults and byte-for-byte CBOR comparisons are exact"
)]

//! Behavioural tests of the Task 5 brush ABI (`design/48 §1.6`, §4.2,
//! `design/49 §5`): metadata from the registry, the committed pencil fixture,
//! schema-validated parameters and the canonical-CBOR builder.

use std::ptr;

use fastform_ffi as ffi;
use ffi::{
    FF_BRUSH_COLOR, FF_BRUSH_OPACITY, FF_BRUSH_SIZE, FfBrushId, FfBrushInfo, FfBrushParams,
    FfBrushParamsBuilder, FfStatus, FfVersion,
};

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const NOT_FOUND: FfStatus = 8;
const BUFFER_FULL: FfStatus = 11;

const PENCIL_ID: &str = "com.fastform.brush.pencil";
const SCHEMA_FIXTURE: &[u8] =
    include_bytes!("../../../contracts/fixtures/brush/pencil_schema.json");
const DEFAULTS_FIXTURE: &[u8] =
    include_bytes!("../../../contracts/fixtures/brush/pencil_defaults.cbor");

/// A zeroed version value.
fn zero_version() -> FfVersion {
    FfVersion {
        major: 0,
        minor: 0,
        patch: 0,
        _pad: 0,
    }
}

/// A zeroed brush id.
fn zero_id() -> FfBrushId {
    FfBrushId {
        id: [0; 96],
        id_len: 0,
        version: zero_version(),
    }
}

/// A zeroed brush info block.
fn zero_info() -> FfBrushInfo {
    FfBrushInfo {
        id: zero_id(),
        name_len: 0,
        icon_len: 0,
        schema_len: 0,
        defaults_len: 0,
        capabilities: 0,
        default_size: 0.0,
        default_opacity: 0.0,
        default_color: 0,
        api_level: 0,
    }
}

/// A sentinel common-parameter block that no valid builder produces.
fn sentinel_common() -> FfBrushParams {
    FfBrushParams {
        size: -1.0,
        opacity: -2.0,
        color: 0xDEAD_BEEF,
        reserved: 0xABCD,
    }
}

/// The valid id bytes of a returned brush id.
fn id_bytes(id: &FfBrushId) -> &[u8] {
    &id.id[..usize::try_from(id.id_len).expect("id_len fits usize")]
}

/// Reads every size-query buffer function with a retry.
fn read_brush_bytes(
    call: unsafe extern "C" fn(*const FfBrushId, *mut u8, usize, *mut usize) -> FfStatus,
    id: &FfBrushId,
) -> (FfStatus, Vec<u8>) {
    let mut needed = 0_usize;
    // SAFETY: `id` is a valid brush id and `needed` is writable.
    let status = unsafe { call(id, ptr::null_mut(), 0, &raw mut needed) };
    if status != BUFFER_FULL {
        return (status, Vec::new());
    }
    let mut buffer = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: `id` is live and the buffer has `needed` writable bytes.
    let status = unsafe { call(id, buffer.as_mut_ptr(), buffer.len(), &raw mut written) };
    buffer.truncate(written);
    (status, buffer)
}

/// Calls `ff_brush_list` for the full count and fills the returned ids.
fn list_brushes() -> Vec<FfBrushId> {
    let mut count = 0_usize;
    // SAFETY: `count` is writable; the null output is the size query.
    let status = unsafe { ffi::ff_brush_list(ptr::null_mut(), 0, &raw mut count) };
    assert_eq!(status, BUFFER_FULL, "the registry has at least one brush");
    assert!(count >= 1);
    let mut ids = vec![zero_id(); count];
    let mut filled = 0_usize;
    // SAFETY: `ids` has `count` writable slots.
    let status = unsafe { ffi::ff_brush_list(ids.as_mut_ptr(), ids.len(), &raw mut filled) };
    assert_eq!(status, OK);
    assert_eq!(filled, count);
    ids
}

/// The registered pencil brush id.
fn pencil_id() -> FfBrushId {
    list_brushes()
        .into_iter()
        .find(|id| id_bytes(id) == PENCIL_ID.as_bytes())
        .expect("the T0 pencil is registered")
}

/// A valid-looking id that is not registered.
fn unknown_id() -> FfBrushId {
    let bytes = b"com.fastform.brush.unknown";
    let mut id = zero_id();
    id.id[..bytes.len()].copy_from_slice(bytes);
    id.id_len = u32::try_from(bytes.len()).expect("the fixture id fits u32");
    id.version = FfVersion {
        major: 0,
        minor: 1,
        patch: 0,
        _pad: 0,
    };
    id
}

/// Reads the brush metadata block, asserting success.
fn info_of(id: &FfBrushId) -> FfBrushInfo {
    let mut info = zero_info();
    // SAFETY: `id` is valid and `info` is writable.
    assert_eq!(unsafe { ffi::ff_brush_info(id, &raw mut info) }, OK);
    info
}

/// An owned builder guard that frees on drop.
struct Builder(*mut FfBrushParamsBuilder);

impl Builder {
    /// Starts a fresh builder for `id`.
    fn new(id: &FfBrushId) -> Self {
        let mut pointer = ptr::null_mut();
        // SAFETY: `id` is valid and `pointer` is writable.
        let status = unsafe { ffi::ff_brush_params_new(id, &raw mut pointer) };
        assert_eq!(status, OK);
        assert!(!pointer.is_null());
        Self(pointer)
    }
}

impl Drop for Builder {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one builder handle.
        unsafe { ffi::ff_brush_params_free(self.0) };
    }
}

/// Starts the common size of `builder`.
fn set_size(builder: *mut FfBrushParamsBuilder, value: f32) -> FfStatus {
    // SAFETY: the builder handle is live.
    unsafe { ffi::ff_brush_params_set_size(builder, value) }
}

/// Starts the common opacity of `builder`.
fn set_opacity(builder: *mut FfBrushParamsBuilder, value: f32) -> FfStatus {
    // SAFETY: the builder handle is live.
    unsafe { ffi::ff_brush_params_set_opacity(builder, value) }
}

/// Starts the common colour of `builder`.
fn set_color(builder: *mut FfBrushParamsBuilder, value: u32) -> FfStatus {
    // SAFETY: the builder handle is live.
    unsafe { ffi::ff_brush_params_set_color(builder, value) }
}

/// Sets a schema `number` key on `builder`.
fn set_f32(builder: *mut FfBrushParamsBuilder, key: &str, value: f32) -> FfStatus {
    // SAFETY: the key bytes and the builder handle are live.
    unsafe { ffi::ff_brush_params_set_f32(builder, key.as_ptr(), key.len(), value) }
}

/// Sets a schema `boolean` key on `builder`.
fn set_bool(builder: *mut FfBrushParamsBuilder, key: &str, value: u32) -> FfStatus {
    // SAFETY: the key bytes and the builder handle are live.
    unsafe { ffi::ff_brush_params_set_bool(builder, key.as_ptr(), key.len(), value) }
}

/// Sets a schema `enum` key on `builder`.
fn set_enum(builder: *mut FfBrushParamsBuilder, key: &str, value: &[u8]) -> FfStatus {
    // SAFETY: the key/value bytes and the builder handle are live.
    unsafe {
        ffi::ff_brush_params_set_enum(
            builder,
            key.as_ptr(),
            key.len(),
            value.as_ptr(),
            value.len(),
        )
    }
}

/// Calls `ff_brush_params_finish` and returns the status and reported size.
fn finish(
    builder: *mut FfBrushParamsBuilder,
    out_common: *mut FfBrushParams,
    extra: *mut u8,
    cap: usize,
) -> (FfStatus, usize) {
    let mut written = 0_usize;
    // SAFETY: the builder and writable pointers follow the caller's layout.
    let status =
        unsafe { ffi::ff_brush_params_finish(builder, out_common, extra, cap, &raw mut written) };
    (status, written)
}

#[test]
fn brush_list_size_query_returns_count() {
    let mut count = 0_usize;
    // SAFETY: `count` is writable; null/0 is the size query.
    let status = unsafe { ffi::ff_brush_list(ptr::null_mut(), 0, &raw mut count) };
    assert_eq!(status, BUFFER_FULL);
    assert!(count >= 1);

    let mut ids = vec![zero_id(); count + 1];
    let mut filled = 0_usize;
    // SAFETY: `ids` has more than enough writable slots.
    let status = unsafe { ffi::ff_brush_list(ids.as_mut_ptr(), ids.len(), &raw mut filled) };
    assert_eq!(status, OK);
    assert_eq!(filled, count);
    assert_eq!(ids[count], zero_id(), "only `count` entries are written");
    assert!(
        ids.iter()
            .take(count)
            .any(|id| id_bytes(id) == PENCIL_ID.as_bytes())
    );

    let mut short = zero_id();
    let mut short_count = 0_usize;
    // SAFETY: `short` has zero capacity, so this is another size query.
    let status = unsafe { ffi::ff_brush_list(&raw mut short, 0, &raw mut short_count) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(short_count, count);
    assert_eq!(short, zero_id());
}

#[test]
fn brush_info_reports_capabilities_and_defaults() {
    let id = pencil_id();
    let info = info_of(&id);

    assert_eq!(info.id, id);
    assert_ne!(info.capabilities & FF_BRUSH_SIZE, 0);
    assert_ne!(info.capabilities & FF_BRUSH_OPACITY, 0);
    assert_ne!(info.capabilities & FF_BRUSH_COLOR, 0);
    assert_eq!(
        info.capabilities & !(FF_BRUSH_SIZE | FF_BRUSH_OPACITY | FF_BRUSH_COLOR),
        0
    );
    assert!(info.default_size.is_finite() && info.default_size > 0.0);
    assert!(
        info.default_opacity.is_finite()
            && info.default_opacity > 0.0
            && info.default_opacity <= 1.0
    );
    assert_ne!(info.default_color, 0);
    assert_eq!(info.api_level, 1);
    assert!(info.name_len > 0);
    assert!(info.schema_len > 0);
    assert!(info.defaults_len > 0);

    let (status, name) = read_brush_bytes(ffi::ff_brush_name, &id);
    assert_eq!(status, OK);
    assert_eq!(
        usize::try_from(info.name_len).expect("name_len fits"),
        name.len()
    );
    let name = std::str::from_utf8(&name).expect("the name is UTF-8");
    assert_ne!(name, "");

    let (status, icon) = read_brush_bytes(ffi::ff_brush_icon_png, &id);
    assert_eq!(status, OK);
    assert_eq!(
        usize::try_from(info.icon_len).expect("icon_len fits"),
        icon.len()
    );
}

#[test]
fn brush_schema_and_defaults_match_fixture() {
    let id = pencil_id();
    let info = info_of(&id);

    let (status, schema) = read_brush_bytes(ffi::ff_brush_params_schema, &id);
    assert_eq!(status, OK);
    assert_eq!(schema, SCHEMA_FIXTURE);
    assert_eq!(
        usize::try_from(info.schema_len).expect("schema_len fits"),
        schema.len()
    );

    let (status, defaults) = read_brush_bytes(ffi::ff_brush_defaults, &id);
    assert_eq!(status, OK);
    assert_eq!(defaults, DEFAULTS_FIXTURE);
    assert_eq!(
        usize::try_from(info.defaults_len).expect("defaults_len fits"),
        defaults.len()
    );

    let parsed: serde_json::Value =
        serde_json::from_slice(&schema).expect("the committed schema is JSON");
    assert_eq!(
        parsed["properties"].as_object().map(serde_json::Map::len),
        Some(11)
    );
}

#[test]
fn params_builder_rejects_unknown_key() {
    let id = pencil_id();
    let builder = Builder::new(&id);

    assert_eq!(
        set_f32(builder.0, "not_a_pencil_param", 1.0),
        INVALID_ARGUMENT
    );
    assert_eq!(
        set_bool(builder.0, "not_a_pencil_param", 1),
        INVALID_ARGUMENT
    );
    assert_eq!(
        set_enum(builder.0, "not_a_pencil_param", b"x"),
        INVALID_ARGUMENT
    );
    // A known key with an out-of-schema value is rejected too.
    assert_eq!(set_f32(builder.0, "w_min_ratio", 2.0), INVALID_ARGUMENT);
    assert_eq!(set_f32(builder.0, "w_min_ratio", 0.5), OK);

    // A null key is invalid, never a panic.
    // SAFETY: `builder.0` is live; the null key is deliberately invalid.
    assert_eq!(
        unsafe { ffi::ff_brush_params_set_f32(builder.0, ptr::null(), 4, 1.0) },
        INVALID_ARGUMENT
    );
}

#[test]
fn params_finish_buffer_full_does_not_write_common() {
    let id = pencil_id();
    let builder = Builder::new(&id);
    assert_eq!(set_size(builder.0, 6.0), OK);
    assert_eq!(set_f32(builder.0, "w_min_ratio", 0.25), OK);

    let mut common = sentinel_common();
    let mut extra = [0xAA_u8; 2];
    let (status, written) = finish(builder.0, &raw mut common, extra.as_mut_ptr(), extra.len());
    assert_eq!(status, BUFFER_FULL);
    assert!(written > extra.len());
    assert_eq!(common, sentinel_common(), "BufferFull leaves out_common");
    assert_eq!(extra, [0xAA_u8; 2], "BufferFull leaves extra untouched");
}

#[test]
fn params_finish_empty_extra_is_ok() {
    let id = pencil_id();
    let info = info_of(&id);
    let builder = Builder::new(&id);

    let mut common = sentinel_common();
    let mut extra = [0xAA_u8; 1];
    let (status, written) = finish(builder.0, &raw mut common, extra.as_mut_ptr(), extra.len());
    assert_eq!(status, OK);
    assert_eq!(written, 0);
    assert_eq!(
        common,
        FfBrushParams {
            size: info.default_size,
            opacity: info.default_opacity,
            color: info.default_color,
            reserved: 0,
        }
    );
    assert_eq!(extra, [0xAA_u8; 1], "empty extra writes no bytes");
}

#[test]
fn params_finish_requires_out_common() {
    let id = pencil_id();
    let builder = Builder::new(&id);

    let mut extra = [0_u8; 256];
    let (status, _) = finish(builder.0, ptr::null_mut(), extra.as_mut_ptr(), extra.len());
    assert_eq!(status, INVALID_ARGUMENT);

    let (status, _) = finish(builder.0, ptr::null_mut(), ptr::null_mut(), 0);
    assert_eq!(status, INVALID_ARGUMENT);
}

#[test]
fn unknown_brush_is_not_found() {
    let unknown = unknown_id();

    let mut info = zero_info();
    // SAFETY: `unknown` is a valid pointer and `info` is writable.
    assert_eq!(
        unsafe { ffi::ff_brush_info(&raw const unknown, &raw mut info) },
        NOT_FOUND
    );
    assert_eq!(info, zero_info(), "NotFound leaves out unchanged");

    let mut written = 0_usize;
    // SAFETY: the id is valid; null buffer is a size query for an unknown id.
    assert_eq!(
        unsafe { ffi::ff_brush_name(&raw const unknown, ptr::null_mut(), 0, &raw mut written) },
        NOT_FOUND
    );

    let mut builder = ptr::null_mut();
    // SAFETY: `builder` is writable and starts null.
    assert_eq!(
        unsafe { ffi::ff_brush_params_new(&raw const unknown, &raw mut builder) },
        NOT_FOUND
    );
    assert!(builder.is_null());

    let mut wrong_version = pencil_id();
    wrong_version.version.patch = wrong_version.version.patch.saturating_add(1);
    let mut wrong_info = zero_info();
    // SAFETY: the id is valid and the output is writable.
    assert_eq!(
        unsafe { ffi::ff_brush_info(&raw const wrong_version, &raw mut wrong_info) },
        NOT_FOUND
    );
    assert_eq!(wrong_info, zero_info());
}

#[test]
fn params_defaults_resets_values() {
    let id = pencil_id();
    let info = info_of(&id);
    let builder = Builder::new(&id);

    assert_eq!(set_size(builder.0, 11.0), OK);
    assert_eq!(set_opacity(builder.0, 0.5), OK);
    assert_eq!(set_color(builder.0, 0x1122_3344), OK);
    assert_eq!(set_f32(builder.0, "w_min_ratio", 0.5), OK);

    // SAFETY: the builder handle is live.
    assert_eq!(unsafe { ffi::ff_brush_params_defaults(builder.0) }, OK);

    let mut common = sentinel_common();
    let mut needed = 0_usize;
    // SAFETY: the builder is live and `needed` is writable.
    let status = unsafe {
        ffi::ff_brush_params_finish(
            builder.0,
            &raw mut common,
            ptr::null_mut(),
            0,
            &raw mut needed,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(needed, DEFAULTS_FIXTURE.len());
    assert_eq!(common, sentinel_common(), "size query writes no common");

    let mut extra = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the builder is live and the buffer has `needed` bytes.
    let status = unsafe {
        ffi::ff_brush_params_finish(
            builder.0,
            &raw mut common,
            extra.as_mut_ptr(),
            extra.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, needed);
    assert_eq!(extra, DEFAULTS_FIXTURE);
    assert_eq!(
        common,
        FfBrushParams {
            size: info.default_size,
            opacity: info.default_opacity,
            color: info.default_color,
            reserved: 0,
        }
    );
}

#[test]
fn pencil_panel_fixture_is_three_common_eleven_extra() {
    let id = pencil_id();
    let info = info_of(&id);
    let common_controls = [FF_BRUSH_SIZE, FF_BRUSH_OPACITY, FF_BRUSH_COLOR]
        .into_iter()
        .filter(|bit| info.capabilities & bit != 0)
        .count();
    assert_eq!(common_controls, 3);

    let (status, schema) = read_brush_bytes(ffi::ff_brush_params_schema, &id);
    assert_eq!(status, OK);
    assert_eq!(schema, SCHEMA_FIXTURE);
    let parsed: serde_json::Value =
        serde_json::from_slice(&schema).expect("the committed schema is JSON");
    let properties = parsed["properties"]
        .as_object()
        .expect("the schema declares properties");
    let extra_controls = properties.len();
    assert_eq!(extra_controls, 11);
    for common_key in ["size", "opacity", "color"] {
        assert!(
            !properties.contains_key(common_key),
            "common `{common_key}` is host-owned and not a schema key"
        );
    }

    // 320x220 popover: `(220 - header 32 - padding 16) / row 44 = 3`.
    let max_visible = (220_usize - 32 - 16) / 44;
    assert_eq!(max_visible, 3);
    let visible_common = common_controls.min(max_visible);
    let slots_left = max_visible - visible_common;
    let visible_extra = extra_controls.min(slots_left);
    let more = (common_controls - visible_common) + (extra_controls - visible_extra);
    assert_eq!(visible_common, 3);
    assert_eq!(visible_extra, 0);
    assert_eq!(more, 11);
    assert_eq!(common_controls + extra_controls, 14);
}
