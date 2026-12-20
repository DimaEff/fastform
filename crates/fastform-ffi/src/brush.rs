//! The brush ABI (`design/48 §1.6`, §4.2, `design/49 §5`): registry
//! metadata, the committed schema/defaults and the typed parameter builder.
//!
//! All brush metadata comes from `fastform-compose` (`BrushEngine::info` and
//! its `params_schema`); this module only copies it through the C buffers and
//! validates builder keys against that schema. The final `extra` map is
//! encoded by Rust as canonical CBOR, never by the host.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;
use std::thread::{self, ThreadId};

use fastform_api::{
    CommonBrushParams, ErrorCode, MAX_OPAQUE_BYTES, PluginId, PluginIdRef, PluginRef, PrefixVersion,
};
use fastform_compose::{
    brush_api_level, brush_capabilities, brush_default_common, brush_defaults, brush_engine,
    brush_info, brush_list, brush_schema, brush_version,
};

use crate::{FfBrushParams, FfStatus, FfVersion, catch_status};

/// Capability bit: the brush exposes the common `size` control.
pub const FF_BRUSH_SIZE: u32 = 1;

/// Capability bit: the brush exposes the common `opacity` control.
pub const FF_BRUSH_OPACITY: u32 = 2;

/// Capability bit: the brush exposes the common `color` control.
pub const FF_BRUSH_COLOR: u32 = 4;

/// The longest plugin id, matching `FfBrushId.id`.
const MAX_BRUSH_ID: usize = 96;

/// The exact `i64::MIN` as `f64` (`-2^63`).
const I64_MIN_F64: f64 = -9_223_372_036_854_775_808.0;

/// The smallest `f64` strictly above `i64::MAX` (`2^63`).
const I64_MAX_EXCLUSIVE_F64: f64 = 9_223_372_036_854_775_808.0;

/// A brush identifier in the C ABI: UTF-8 plugin id plus version, 108 bytes
/// (`design/49 §5`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfBrushId {
    /// UTF-8 bytes of the plugin id; valid up to `id_len`.
    pub id: [u8; 96],
    /// Authoritative length of `id`, at most 96.
    pub id_len: u32,
    /// The exact plugin version.
    pub version: FfVersion,
}

/// Static metadata of one brush, 144 bytes (`design/49 §5`).
///
/// The byte lengths describe the separate size-query functions
/// [`ff_brush_name`], [`ff_brush_icon_png`], [`ff_brush_params_schema`] and
/// [`ff_brush_defaults`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfBrushInfo {
    /// The brush id and version.
    pub id: FfBrushId,
    /// UTF-8 byte length of the display name.
    pub name_len: u32,
    /// Byte length of the `PNG` icon.
    pub icon_len: u32,
    /// Byte length of the `JSON Schema`.
    pub schema_len: u32,
    /// Byte length of the canonical-CBOR defaults.
    pub defaults_len: u32,
    /// Bit flags: `FF_BRUSH_SIZE=1`, `FF_BRUSH_OPACITY=2`, `FF_BRUSH_COLOR=4`.
    pub capabilities: u32,
    /// Default stroke width.
    pub default_size: f32,
    /// Default opacity in `0.0..=1.0`.
    pub default_opacity: f32,
    /// Default opaque colour as `RGBA8`.
    pub default_color: u32,
    /// The exact plugin API level.
    pub api_level: u32,
}

/// The opaque parameter-builder handle.
///
/// Like `FfDoc` it has no `#[repr(C)]`: it only crosses the ABI behind a
/// pointer, so cbindgen emits a forward declaration.
pub struct FfBrushParamsBuilder {
    /// Keeps the type zero-sized and non-constructible from C.
    _private: [u8; 0],
}

impl std::fmt::Debug for FfBrushParamsBuilder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FfBrushParamsBuilder")
    }
}

/// The supported `JSON Schema` parameter types for the typed setters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParamType {
    /// `number`.
    Number,
    /// `integer`.
    Integer,
    /// `boolean`.
    Boolean,
    /// `string`.
    String,
}

/// One parsed parameter rule from the brush's `params_schema`.
#[derive(Clone, Debug)]
struct SchemaRule {
    /// The declared JSON type.
    kind: ParamType,
    /// Inclusive lower bound (`minimum`).
    minimum: Option<f64>,
    /// Inclusive upper bound (`maximum`).
    maximum: Option<f64>,
    /// Exclusive lower bound (`exclusiveMinimum`).
    exclusive_minimum: Option<f64>,
    /// Exclusive upper bound (`exclusiveMaximum`).
    exclusive_maximum: Option<f64>,
    /// Allowed values (`enum`), when the schema declares one.
    enum_values: Option<Vec<serde_json::Value>>,
}

/// One live builder: brush provenance, schema rules and the explicit map.
struct BuilderHandle {
    /// The brush identity recorded at creation (`design/49 §5`).
    #[allow(
        dead_code,
        reason = "the builder keeps the PluginRef as provenance for the brush it validates"
    )]
    plugin: PluginRef,
    /// Parsed schema rules used to validate every key and value.
    schema: BTreeMap<String, SchemaRule>,
    /// The current common parameters.
    common: CommonBrushParams,
    /// The explicit `extra` values; an empty map encodes as zero bytes.
    values: BTreeMap<String, cbor2::Value>,
    /// The schema defaults applied by `ff_brush_params_defaults`.
    defaults: BTreeMap<String, cbor2::Value>,
    /// The default common parameters applied by `ff_brush_params_defaults`.
    defaults_common: CommonBrushParams,
    /// Set when a panic was caught on the boundary.
    poisoned: bool,
    /// The thread that created the handle.
    owner: ThreadId,
}

impl BuilderHandle {
    /// Rejects a call from a thread other than the creating one.
    fn ensure_thread(&self) {
        assert!(
            self.owner == thread::current().id(),
            "FfBrushParamsBuilder called from a different thread"
        );
    }
}

/// Converts a resolved id/version into the C POD.
fn make_brush_id(id: &str, version: PrefixVersion) -> Result<FfBrushId, ErrorCode> {
    let bytes = id.as_bytes();
    if bytes.len() > MAX_BRUSH_ID {
        return Err(ErrorCode::Internal);
    }
    let id_len = u32::try_from(bytes.len()).map_err(|_| ErrorCode::Internal)?;
    let mut out = FfBrushId {
        id: [0; 96],
        id_len,
        version: FfVersion {
            major: version.major,
            minor: version.minor,
            patch: version.patch,
            _pad: 0,
        },
    };
    out.id[..bytes.len()].copy_from_slice(bytes);
    Ok(out)
}

/// Resolves a C brush id to its registered plugin id and exact version.
fn resolve_brush(raw: *const FfBrushId) -> Result<(String, PrefixVersion), ErrorCode> {
    if raw.is_null() {
        return Err(ErrorCode::InvalidArgument);
    }
    // SAFETY: the caller guarantees a readable `FfBrushId`.
    let id = unsafe { ptr::read(raw) };
    let length = usize::try_from(id.id_len).map_err(|_| ErrorCode::InvalidArgument)?;
    if length > MAX_BRUSH_ID {
        return Err(ErrorCode::InvalidArgument);
    }
    let text = std::str::from_utf8(&id.id[..length]).map_err(|_| ErrorCode::InvalidArgument)?;
    let engine = brush_engine(PluginIdRef(text)).ok_or(ErrorCode::NotFound)?;
    let version = brush_version(PluginIdRef(text)).ok_or(ErrorCode::NotFound)?;
    let requested = PrefixVersion::new(id.version.major, id.version.minor, id.version.patch);
    if requested != version {
        return Err(ErrorCode::NotFound);
    }
    Ok((String::from(engine.id().as_str()), version))
}

/// Writes the full brush list into `out`.
///
/// `*count` always receives the full brush count, including on
/// [`ErrorCode::BufferFull`]; when `out` is null or `cap` is too small
/// nothing is written and the host can retry with the reported count.
///
/// # Safety
///
/// `out` must be null or point to `cap` writable [`FfBrushId`]s; `count`
/// must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_list(
    out: *mut FfBrushId,
    cap: usize,
    count: *mut usize,
) -> FfStatus {
    catch_status(|| {
        if count.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `count` is writable by the contract above.
        unsafe { *count = 0 };
        let brushes = brush_list();
        let needed = brushes.len();
        // SAFETY: `count` is writable by the contract above.
        unsafe { *count = needed };
        if needed == 0 {
            return Ok(());
        }
        if out.is_null() || cap < needed {
            return Err(ErrorCode::BufferFull);
        }
        for (index, engine) in brushes.iter().enumerate() {
            let id = engine.id().as_str();
            let version = brush_version(PluginIdRef(id)).ok_or(ErrorCode::Internal)?;
            let entry = make_brush_id(id, version)?;
            // SAFETY: `out` has `cap >= needed` writable slots and `index` is
            // below that count.
            unsafe { out.add(index).write(entry) };
        }
        Ok(())
    })
}

/// Writes the fixed metadata block of the brush into `out`.
///
/// Unknown or missing brushes return [`ErrorCode::NotFound`] and leave `out`
/// unchanged.
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`] and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_info(id: *const FfBrushId, out: *mut FfBrushInfo) -> FfStatus {
    catch_status(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let (brush_id, version) = resolve_brush(id)?;
        let key = PluginIdRef(&brush_id);
        let info = brush_info(key).ok_or(ErrorCode::NotFound)?;
        let defaults = brush_defaults(key).ok_or(ErrorCode::Internal)?;
        let capabilities = brush_capabilities(key).ok_or(ErrorCode::NotFound)?;
        let common = brush_default_common(key).ok_or(ErrorCode::NotFound)?;
        let api_level = brush_api_level(key).ok_or(ErrorCode::NotFound)?;
        let view = FfBrushInfo {
            id: make_brush_id(&brush_id, version)?,
            name_len: u32::try_from(info.name.len()).map_err(|_| ErrorCode::LimitExceeded)?,
            icon_len: u32::try_from(info.icon.len()).map_err(|_| ErrorCode::LimitExceeded)?,
            schema_len: u32::try_from(info.params_schema.len())
                .map_err(|_| ErrorCode::LimitExceeded)?,
            defaults_len: u32::try_from(defaults.len()).map_err(|_| ErrorCode::LimitExceeded)?,
            capabilities,
            default_size: common.size,
            default_opacity: common.opacity,
            default_color: common.color,
            api_level,
        };
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, view) };
        Ok(())
    })
}

/// Copies one selected byte payload with the size-query/retry contract.
fn write_brush_bytes(
    id: *const FfBrushId,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
    select: impl FnOnce(PluginIdRef<'_>) -> Option<Vec<u8>>,
) -> Result<(), ErrorCode> {
    if written.is_null() {
        return Err(ErrorCode::InvalidArgument);
    }
    // SAFETY: `written` is writable by the contract above.
    unsafe { *written = 0 };
    let (brush_id, _version) = resolve_brush(id)?;
    let bytes = select(PluginIdRef(&brush_id)).ok_or(ErrorCode::NotFound)?;
    let needed = bytes.len();
    // SAFETY: `written` is writable by the contract above.
    unsafe { *written = needed };
    if needed == 0 {
        return Ok(());
    }
    if buf.is_null() || cap < needed {
        return Err(ErrorCode::BufferFull);
    }
    // SAFETY: `buf` points to at least `cap >= needed` writable bytes.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf, needed) };
    Ok(())
}

/// Copies the UTF-8 display name of the brush into `buf`.
///
/// `*written` receives the required byte length, including on
/// [`ErrorCode::BufferFull`]. Unknown brushes return
/// [`ErrorCode::NotFound`].
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`]; `buf` must be null or point
/// to `cap` writable bytes; `written` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_name(
    id: *const FfBrushId,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    catch_status(|| {
        write_brush_bytes(id, buf, cap, written, |key| {
            fastform_compose::brush_name(key).map(|name| name.as_bytes().to_vec())
        })
    })
}

/// Copies the `PNG` icon bytes of the brush into `buf`.
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`]; `buf` must be null or point
/// to `cap` writable bytes; `written` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_icon_png(
    id: *const FfBrushId,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    catch_status(|| {
        write_brush_bytes(id, buf, cap, written, |key| {
            fastform_compose::brush_icon(key).map(<[u8]>::to_vec)
        })
    })
}

/// Copies the `JSON Schema` of the brush's `extra` parameters into `buf`.
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`]; `buf` must be null or point
/// to `cap` writable bytes; `written` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_schema(
    id: *const FfBrushId,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    catch_status(|| {
        write_brush_bytes(id, buf, cap, written, |key| {
            brush_schema(key).map(|schema| schema.as_bytes().to_vec())
        })
    })
}

/// Copies the canonical-CBOR schema defaults of `extra` into `buf`.
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`]; `buf` must be null or point
/// to `cap` writable bytes; `written` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_defaults(
    id: *const FfBrushId,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    catch_status(|| write_brush_bytes(id, buf, cap, written, brush_defaults))
}

/// Validates canonical `extra` bytes against the brush's `params_schema`.
///
/// Empty bytes are the empty map. Non-empty bytes must be one canonical CBOR
/// map with text keys, no duplicate keys, and every key/value matching a
/// declared schema rule.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) fn validate_extra_bytes(
    schema: &str,
    bytes: &[u8],
) -> Result<BTreeMap<String, cbor2::Value>, ErrorCode> {
    if bytes.len() > MAX_OPAQUE_BYTES {
        return Err(ErrorCode::LimitExceeded);
    }
    if bytes.is_empty() {
        return Ok(BTreeMap::new());
    }
    if !fastform_api::is_canonical_cbor(bytes) {
        return Err(ErrorCode::InvalidArgument);
    }
    let value: cbor2::Value = cbor2::from_slice(bytes).map_err(|_| ErrorCode::InvalidArgument)?;
    let cbor2::Value::Map(entries) = value else {
        return Err(ErrorCode::InvalidArgument);
    };
    let rules = parse_schema(schema).map_err(|()| ErrorCode::Internal)?;
    let mut values = BTreeMap::new();
    for (key, value) in entries {
        let cbor2::Value::Text(key) = key else {
            return Err(ErrorCode::InvalidArgument);
        };
        if values.contains_key(&key) {
            return Err(ErrorCode::InvalidArgument);
        }
        let rule = rules.get(&key).ok_or(ErrorCode::InvalidArgument)?;
        validate_param_value(rule, &value)?;
        values.insert(key, value);
    }
    Ok(values)
}

/// Checks one decoded CBOR value against a schema rule.
#[allow(
    clippy::cast_precision_loss,
    reason = "schema bounds are JSON numbers compared in f64; integer parameters are small"
)]
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn validate_param_value(rule: &SchemaRule, value: &cbor2::Value) -> Result<(), ErrorCode> {
    let valid = match rule.kind {
        ParamType::Number => match value {
            cbor2::Value::Float(number) => number.is_finite() && check_bounds(rule, *number),
            cbor2::Value::Integer(integer) => {
                let number = i128::from(*integer) as f64;
                number.is_finite() && check_bounds(rule, number)
            }
            _ => false,
        },
        ParamType::Integer => match value {
            cbor2::Value::Integer(integer) => {
                let raw = i128::from(*integer);
                let number = raw as f64;
                if !number.is_finite() || !check_bounds(rule, number) {
                    false
                } else if rule.enum_values.is_none() {
                    true
                } else {
                    i64::try_from(raw).is_ok_and(|integer| integer_in_enum(rule, integer))
                }
            }
            _ => false,
        },
        ParamType::Boolean => matches!(value, cbor2::Value::Bool(_)),
        ParamType::String => matches!(value, cbor2::Value::Text(_)),
    };
    if valid && value_in_enum(rule, value) {
        Ok(())
    } else {
        Err(ErrorCode::InvalidArgument)
    }
}

/// True when `value` is allowed by the rule's optional `enum`.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
fn value_in_enum(rule: &SchemaRule, value: &cbor2::Value) -> bool {
    let Some(choices) = &rule.enum_values else {
        return true;
    };
    if choices.is_empty() {
        return false;
    }
    choices.iter().any(|choice| match value {
        cbor2::Value::Text(text) => choice.as_str() == Some(text.as_str()),
        cbor2::Value::Bool(flag) => choice.as_bool() == Some(*flag),
        cbor2::Value::Integer(integer) => {
            let raw = i128::from(*integer);
            choice
                .as_i64()
                .is_some_and(|candidate| i128::from(candidate) == raw)
                || choice
                    .as_u64()
                    .is_some_and(|candidate| i128::from(candidate) == raw)
        }
        cbor2::Value::Float(number) => choice.as_f64() == Some(*number),
        _ => false,
    })
}

/// Parses the brush's `params_schema` into key rules.
fn parse_schema(schema: &str) -> Result<BTreeMap<String, SchemaRule>, ()> {
    let root: serde_json::Value = serde_json::from_str(schema).map_err(|_| ())?;
    let properties = root
        .as_object()
        .and_then(|object| object.get("properties"))
        .and_then(serde_json::Value::as_object)
        .ok_or(())?;
    let mut rules = BTreeMap::new();
    for (key, property) in properties {
        let object = property.as_object().ok_or(())?;
        let kind = match object.get("type").and_then(serde_json::Value::as_str) {
            Some("number") => ParamType::Number,
            Some("integer") => ParamType::Integer,
            Some("boolean") => ParamType::Boolean,
            Some("string") => ParamType::String,
            _ => return Err(()),
        };
        let bound = |name: &str| -> Result<Option<f64>, ()> {
            match object.get(name) {
                None => Ok(None),
                Some(value) => value.as_f64().map(Some).ok_or(()),
            }
        };
        let enum_values = match object.get("enum") {
            None => None,
            Some(value) => Some(value.as_array().ok_or(())?.clone()),
        };
        rules.insert(
            key.clone(),
            SchemaRule {
                kind,
                minimum: bound("minimum")?,
                maximum: bound("maximum")?,
                exclusive_minimum: bound("exclusiveMinimum")?,
                exclusive_maximum: bound("exclusiveMaximum")?,
                enum_values,
            },
        );
    }
    Ok(rules)
}

/// Decodes a canonical-CBOR map into string-keyed values.
fn decode_extra(bytes: &[u8]) -> Result<BTreeMap<String, cbor2::Value>, ErrorCode> {
    if bytes.is_empty() {
        return Ok(BTreeMap::new());
    }
    let value: cbor2::Value = cbor2::from_slice(bytes).map_err(|_| ErrorCode::Internal)?;
    let cbor2::Value::Map(entries) = value else {
        return Err(ErrorCode::Internal);
    };
    let mut values = BTreeMap::new();
    for (key, value) in entries {
        let cbor2::Value::Text(key) = key else {
            return Err(ErrorCode::Internal);
        };
        if values.insert(key, value).is_some() {
            return Err(ErrorCode::Internal);
        }
    }
    Ok(values)
}

/// Encodes explicit parameter values as canonical CBOR.
///
/// An empty map encodes to zero bytes: the plugin then applies its own
/// defaults, so `ff_brush_params_finish` reports `written = 0`.
fn encode_extra(values: &BTreeMap<String, cbor2::Value>) -> Result<Vec<u8>, ErrorCode> {
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let entries: Vec<(cbor2::Value, cbor2::Value)> = values
        .iter()
        .map(|(key, value)| (cbor2::Value::from(key.as_str()), value.clone()))
        .collect();
    cbor2::to_canonical_vec(&cbor2::Value::Map(entries)).map_err(|_| ErrorCode::Internal)
}

/// Starts a parameter builder for the brush.
///
/// `*out` is set to null on any failure. The caller owns the handle and must
/// release it with [`ff_brush_params_free`].
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`] and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_new(
    id: *const FfBrushId,
    out: *mut *mut FfBrushParamsBuilder,
) -> FfStatus {
    catch_status(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `out` is writable by the contract above.
        unsafe { *out = ptr::null_mut() };
        let (brush_id, version) = resolve_brush(id)?;
        let plugin_id = PluginId::new(&brush_id).ok_or(ErrorCode::NotFound)?;
        let key = PluginIdRef(&brush_id);
        let schema = brush_schema(key).ok_or(ErrorCode::NotFound)?;
        let schema = parse_schema(schema).map_err(|()| ErrorCode::Internal)?;
        let defaults = brush_defaults(key).ok_or(ErrorCode::Internal)?;
        let defaults = decode_extra(&defaults)?;
        let common = brush_default_common(key).ok_or(ErrorCode::NotFound)?;
        let defaults_common = CommonBrushParams {
            size: common.size,
            opacity: common.opacity,
            color: common.color,
            _reserved: 0,
        };
        let handle = Box::new(BuilderHandle {
            plugin: PluginRef {
                id: plugin_id,
                version,
            },
            schema,
            common: defaults_common,
            values: BTreeMap::new(),
            defaults,
            defaults_common,
            poisoned: false,
            owner: thread::current().id(),
        });
        // SAFETY: `out` is writable by the contract above.
        unsafe { *out = Box::into_raw(handle).cast::<FfBrushParamsBuilder>() };
        Ok(())
    })
}

/// Loads a parameter builder seeded from existing canonical `extra` bytes.
///
/// `extra == NULL && extra_len == 0` starts an explicit empty map; otherwise
/// the bytes must be one canonical CBOR map accepted by the brush's
/// `params_schema`. `*out` is set to null on any failure.
///
/// # Safety
///
/// `id` must point to a readable [`FfBrushId`]; `extra` must point to
/// `extra_len` readable bytes (or be null when the length is zero); `out`
/// must be writable.
#[allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_brush_params_load(
    id: *const FfBrushId,
    extra: *const u8,
    extra_len: usize,
    out: *mut *mut FfBrushParamsBuilder,
) -> FfStatus {
    catch_status(|| {
        if out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `out` is writable by the contract above.
        unsafe { *out = ptr::null_mut() };
        if extra_len > MAX_OPAQUE_BYTES {
            return Err(ErrorCode::LimitExceeded);
        }
        if extra.is_null() && extra_len > 0 {
            return Err(ErrorCode::InvalidArgument);
        }
        let (brush_id, version) = resolve_brush(id)?;
        let plugin_id = PluginId::new(&brush_id).ok_or(ErrorCode::NotFound)?;
        let key = PluginIdRef(&brush_id);
        let schema_text = brush_schema(key).ok_or(ErrorCode::NotFound)?;
        let schema = parse_schema(schema_text).map_err(|()| ErrorCode::Internal)?;
        let defaults = brush_defaults(key).ok_or(ErrorCode::Internal)?;
        let defaults = decode_extra(&defaults)?;
        let common = brush_default_common(key).ok_or(ErrorCode::NotFound)?;
        let defaults_common = CommonBrushParams {
            size: common.size,
            opacity: common.opacity,
            color: common.color,
            _reserved: 0,
        };
        let values = if extra_len == 0 {
            BTreeMap::new()
        } else {
            // SAFETY: `extra` points to `extra_len` readable bytes by contract.
            let bytes = unsafe { slice::from_raw_parts(extra, extra_len) };
            validate_extra_bytes(schema_text, bytes)?
        };
        let handle = Box::new(BuilderHandle {
            plugin: PluginRef {
                id: plugin_id,
                version,
            },
            schema,
            common: defaults_common,
            values,
            defaults,
            defaults_common,
            poisoned: false,
            owner: thread::current().id(),
        });
        // SAFETY: `out` is writable by the contract above.
        unsafe { *out = Box::into_raw(handle).cast::<FfBrushParamsBuilder>() };
        Ok(())
    })
}

/// Sets the common stroke width; the value must be finite and positive.
///
/// # Safety
///
/// `builder` must be a live handle from [`ff_brush_params_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_set_size(
    builder: *mut FfBrushParamsBuilder,
    size: f32,
) -> FfStatus {
    with_builder(builder, |handle| {
        if !size.is_finite() || size <= 0.0 {
            return Err(ErrorCode::InvalidArgument);
        }
        handle.common.size = size;
        Ok(())
    })
}

/// Sets the common opacity; the value must be finite in `0.0..=1.0`.
///
/// # Safety
///
/// `builder` must be a live handle from [`ff_brush_params_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_set_opacity(
    builder: *mut FfBrushParamsBuilder,
    opacity: f32,
) -> FfStatus {
    with_builder(builder, |handle| {
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(ErrorCode::InvalidArgument);
        }
        handle.common.opacity = opacity;
        Ok(())
    })
}

/// Sets the common `RGBA8` colour.
///
/// # Safety
///
/// `builder` must be a live handle from [`ff_brush_params_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_set_color(
    builder: *mut FfBrushParamsBuilder,
    rgba: u32,
) -> FfStatus {
    with_builder(builder, |handle| {
        handle.common.color = rgba;
        Ok(())
    })
}

/// Sets one schema number or integer key from the typed `f32` value.
///
/// Keys absent from the brush's `params_schema`, values outside its bounds
/// and non-finite or non-integral values for an integer key return
/// [`ErrorCode::InvalidArgument`].
///
/// # Safety
///
/// `builder` must be a live handle; `key` must point to `key_len` readable
/// bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_set_f32(
    builder: *mut FfBrushParamsBuilder,
    key: *const u8,
    key_len: usize,
    value: f32,
) -> FfStatus {
    with_builder(builder, |handle| {
        // SAFETY: the caller guarantees `key`/`key_len` readable by contract.
        let key = unsafe { key_str(key, key_len) }?;
        set_f32_value(handle, key, value)
    })
}

/// Sets one schema `boolean` key; `value` must be `0` or `1`.
///
/// # Safety
///
/// `builder` must be a live handle; `key` must point to `key_len` readable
/// bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_set_bool(
    builder: *mut FfBrushParamsBuilder,
    key: *const u8,
    key_len: usize,
    value: u32,
) -> FfStatus {
    with_builder(builder, |handle| {
        // SAFETY: the caller guarantees `key`/`key_len` readable by contract.
        let key = unsafe { key_str(key, key_len) }?;
        set_bool_value(handle, key, value)
    })
}

/// Sets one schema `enum` key from its UTF-8 variant text.
///
/// # Safety
///
/// `builder` must be a live handle; `key` and `value` must point to their
/// declared readable lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_set_enum(
    builder: *mut FfBrushParamsBuilder,
    key: *const u8,
    key_len: usize,
    value: *const u8,
    value_len: usize,
) -> FfStatus {
    with_builder(builder, |handle| {
        // SAFETY: the caller guarantees `key`/`key_len` readable by contract.
        let key = unsafe { key_str(key, key_len) }?;
        // SAFETY: the caller guarantees `value`/`value_len` readable.
        let value = unsafe { bytes(value, value_len) }?;
        set_enum_value(handle, key, value)
    })
}

/// Resets the builder to the schema defaults and default common parameters.
///
/// # Safety
///
/// `builder` must be a live handle from [`ff_brush_params_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_defaults(builder: *mut FfBrushParamsBuilder) -> FfStatus {
    with_builder(builder, |handle| {
        handle.common = handle.defaults_common;
        handle.values.clone_from(&handle.defaults);
        Ok(())
    })
}

/// Finishes the parameter build with size-query/retry semantics.
///
/// A small `extra` buffer (or a null one) returns [`ErrorCode::BufferFull`],
/// reports the required size in `*written` and writes neither `out_common`
/// nor `extra`. An empty `extra` map returns `Ok` with `written = 0` and
/// writes `out_common`. On `Ok` both `out_common` and the canonical-CBOR
/// `extra` bytes are written. `out_common = null` is
/// [`ErrorCode::InvalidArgument`].
///
/// # Safety
///
/// `builder` must be live; `written` must be writable; `extra` must be null
/// or point to `cap` writable bytes; `out_common` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_finish(
    builder: *mut FfBrushParamsBuilder,
    out_common: *mut FfBrushParams,
    extra: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    with_builder(builder, |handle| {
        if out_common.is_null() || written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is writable by the contract above.
        unsafe { *written = 0 };
        let bytes = encode_extra(&handle.values)?;
        let needed = bytes.len();
        // SAFETY: `written` is writable by the contract above.
        unsafe { *written = needed };
        if needed == 0 {
            // SAFETY: `out_common` is non-null and writable per contract.
            unsafe { ptr::write(out_common, common_to_c(&handle.common)) };
            return Ok(());
        }
        if extra.is_null() || cap < needed {
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `extra` has at least `needed` writable bytes.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), extra, needed) };
        // SAFETY: `out_common` is non-null and writable per contract.
        unsafe { ptr::write(out_common, common_to_c(&handle.common)) };
        Ok(())
    })
}

/// Frees a parameter builder; passing null is a no-op.
///
/// # Safety
///
/// `builder` must be null or a handle from [`ff_brush_params_new`] that has
/// not been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_brush_params_free(builder: *mut FfBrushParamsBuilder) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if builder.is_null() {
            return;
        }
        // SAFETY: the caller guarantees a live boxed `BuilderHandle`; the box
        // owns it again and drops it exactly once.
        let _ = unsafe { Box::from_raw(builder.cast::<BuilderHandle>()) };
    }));
}

/// Validates one `f32` setter against its parsed schema rule.
#[allow(
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "integrality and the bounded f32-to-i64 narrowing are exact checks for schema parameters"
)]
fn set_f32_value(handle: &mut BuilderHandle, key: &str, value: f32) -> Result<(), ErrorCode> {
    let rule = handle.schema.get(key).ok_or(ErrorCode::InvalidArgument)?;
    let widened = f64::from(value);
    match rule.kind {
        ParamType::Number => {
            if !value.is_finite() || !check_bounds(rule, widened) {
                return Err(ErrorCode::InvalidArgument);
            }
            handle
                .values
                .insert(String::from(key), cbor2::Value::Float(widened));
            Ok(())
        }
        ParamType::Integer => {
            if !value.is_finite()
                || value.fract() != 0.0
                || !check_bounds(rule, widened)
                || widened < I64_MIN_F64
                || widened >= I64_MAX_EXCLUSIVE_F64
            {
                return Err(ErrorCode::InvalidArgument);
            }
            let integer = value as i64;
            if !integer_in_enum(rule, integer) {
                return Err(ErrorCode::InvalidArgument);
            }
            handle
                .values
                .insert(String::from(key), cbor2::Value::from(integer));
            Ok(())
        }
        ParamType::Boolean | ParamType::String => Err(ErrorCode::InvalidArgument),
    }
}

/// Validates one `boolean` setter against its parsed schema rule.
fn set_bool_value(handle: &mut BuilderHandle, key: &str, value: u32) -> Result<(), ErrorCode> {
    let rule = handle.schema.get(key).ok_or(ErrorCode::InvalidArgument)?;
    if rule.kind != ParamType::Boolean || value > 1 {
        return Err(ErrorCode::InvalidArgument);
    }
    handle
        .values
        .insert(String::from(key), cbor2::Value::Bool(value == 1));
    Ok(())
}

/// Validates one `enum` setter against its parsed schema rule.
fn set_enum_value(handle: &mut BuilderHandle, key: &str, value: &[u8]) -> Result<(), ErrorCode> {
    let rule = handle.schema.get(key).ok_or(ErrorCode::InvalidArgument)?;
    let choices = rule
        .enum_values
        .as_ref()
        .filter(|choices| !choices.is_empty())
        .ok_or(ErrorCode::InvalidArgument)?;
    if value.is_empty() {
        return Err(ErrorCode::InvalidArgument);
    }
    let text = std::str::from_utf8(value).map_err(|_| ErrorCode::InvalidArgument)?;
    let encoded = match rule.kind {
        ParamType::String => {
            let matched = choices
                .iter()
                .filter_map(serde_json::Value::as_str)
                .find(|choice| *choice == text)
                .ok_or(ErrorCode::InvalidArgument)?;
            cbor2::Value::from(matched)
        }
        ParamType::Integer => {
            let parsed = text
                .parse::<i64>()
                .map_err(|_| ErrorCode::InvalidArgument)?;
            if !integer_in_enum(rule, parsed) {
                return Err(ErrorCode::InvalidArgument);
            }
            cbor2::Value::from(parsed)
        }
        ParamType::Number | ParamType::Boolean => return Err(ErrorCode::InvalidArgument),
    };
    handle.values.insert(String::from(key), encoded);
    Ok(())
}

/// Checks all declared numeric bounds of `rule`.
fn check_bounds(rule: &SchemaRule, value: f64) -> bool {
    if !value.is_finite() {
        return false;
    }
    if rule.minimum.is_some_and(|minimum| value < minimum) {
        return false;
    }
    if rule.maximum.is_some_and(|maximum| value > maximum) {
        return false;
    }
    if rule
        .exclusive_minimum
        .is_some_and(|minimum| value <= minimum)
    {
        return false;
    }
    if rule
        .exclusive_maximum
        .is_some_and(|maximum| value >= maximum)
    {
        return false;
    }
    true
}

/// True when `integer` is allowed by the rule's optional `enum`.
fn integer_in_enum(rule: &SchemaRule, integer: i64) -> bool {
    let Some(choices) = &rule.enum_values else {
        return true;
    };
    choices.iter().any(|choice| {
        choice.as_i64() == Some(integer)
            || choice.as_u64().and_then(|value| i64::try_from(value).ok()) == Some(integer)
    })
}

/// Reads a non-empty UTF-8 key from the C buffer.
unsafe fn key_str<'a>(key: *const u8, key_len: usize) -> Result<&'a str, ErrorCode> {
    let bytes = unsafe { bytes(key, key_len) }?;
    std::str::from_utf8(bytes).map_err(|_| ErrorCode::InvalidArgument)
}

/// Borrows a non-empty C byte slice.
unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> Result<&'a [u8], ErrorCode> {
    if len == 0 || ptr.is_null() {
        return Err(ErrorCode::InvalidArgument);
    }
    // SAFETY: the caller guarantees `len` readable bytes.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

/// Maps the common parameters into the C POD with zero reserved field.
const fn common_to_c(common: &CommonBrushParams) -> FfBrushParams {
    FfBrushParams {
        size: common.size,
        opacity: common.opacity,
        color: common.color,
        reserved: 0,
    }
}

/// Runs a status-returning builder body with thread and panic rules.
fn with_builder(
    builder: *mut FfBrushParamsBuilder,
    body: impl FnOnce(&mut BuilderHandle) -> Result<(), ErrorCode>,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `builder` is null or a live handle by the caller's contract.
        let Some(handle) = (unsafe { builder_handle_mut(builder) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        body(handle)
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            if !builder.is_null() {
                // SAFETY: the pointer was valid inside the guarded closure.
                unsafe { (*builder.cast::<BuilderHandle>()).poisoned = true };
            }
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Returns the handle behind `builder`, or `None` for null.
///
/// # Safety
///
/// `builder` must be null or a live handle created by
/// [`ff_brush_params_new`].
unsafe fn builder_handle_mut<'a>(
    builder: *mut FfBrushParamsBuilder,
) -> Option<&'a mut BuilderHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { builder.cast::<BuilderHandle>().as_mut() }
}

#[cfg(test)]
mod tests {
    use super::{
        FfBrushId, FfBrushParamsBuilder, ff_brush_params_free, ff_brush_params_load,
        ff_brush_params_set_f32,
    };
    use crate::{FfBrushParams, FfStatus, FfVersion};
    use fastform_api::{ErrorCode, MAX_OPAQUE_BYTES, PluginIdRef};
    use std::ptr;

    const OK: FfStatus = 0;
    const INVALID_ARGUMENT: FfStatus = 2;
    const LIMIT_EXCEEDED: FfStatus = 4;
    const NOT_FOUND: FfStatus = 8;
    const PENCIL_ID: &str = "com.fastform.brush.pencil";

    fn pencil_id() -> FfBrushId {
        let mut id = FfBrushId {
            id: [0; 96],
            id_len: u32::try_from(PENCIL_ID.len()).expect("id fits u32"),
            version: FfVersion {
                major: 0,
                minor: 1,
                patch: 0,
                _pad: 0,
            },
        };
        id.id[..PENCIL_ID.len()].copy_from_slice(PENCIL_ID.as_bytes());
        id
    }

    fn canonical_map(entries: &[(&str, cbor2::Value)]) -> Vec<u8> {
        let map = cbor2::Value::Map(
            entries
                .iter()
                .map(|(key, value)| (cbor2::Value::Text((*key).to_owned()), value.clone()))
                .collect(),
        );
        cbor2::to_canonical_vec(&map).expect("canonical map encodes")
    }

    fn decode_map(bytes: &[u8]) -> cbor2::Value {
        cbor2::from_slice(bytes).expect("extra decodes")
    }

    fn finish(builder: *mut FfBrushParamsBuilder) -> (FfBrushParams, Vec<u8>) {
        let mut common = FfBrushParams {
            size: -1.0,
            opacity: -2.0,
            color: 0xDEAD_BEEF,
            reserved: 0xABCD,
        };
        let mut needed = 0_usize;
        // SAFETY: the builder is live and all pointers are valid.
        let status = unsafe {
            super::ff_brush_params_finish(
                builder,
                &raw mut common,
                ptr::null_mut(),
                0,
                &raw mut needed,
            )
        };
        if needed == 0 {
            assert_eq!(status, OK);
            return (common, Vec::new());
        }
        assert_eq!(status, ErrorCode::BufferFull as FfStatus);
        let mut extra = vec![0_u8; needed];
        let mut written = 0_usize;
        // SAFETY: the builder is live and the buffer has `needed` bytes.
        let status = unsafe {
            super::ff_brush_params_finish(
                builder,
                &raw mut common,
                extra.as_mut_ptr(),
                extra.len(),
                &raw mut written,
            )
        };
        assert_eq!(status, OK);
        extra.truncate(written);
        (common, extra)
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one named test covers load-preserve and every rejected schema/CBOR case"
    )]
    fn brush_params_load_preserves_extra_and_rejects_bad_schema() {
        let id = pencil_id();
        let defaults = fastform_compose::brush_default_common(PluginIdRef(PENCIL_ID))
            .expect("pencil defaults exist");
        let expected_common = FfBrushParams {
            size: defaults.size,
            opacity: defaults.opacity,
            color: defaults.color,
            reserved: 0,
        };
        let extra = canonical_map(&[
            ("w_min_ratio", cbor2::Value::from(0.5_f32)),
            ("spacing_ratio", cbor2::Value::from(0.2_f32)),
        ]);

        // Existing extra loads, one key changes, and the other key survives.
        let mut builder = ptr::null_mut();
        // SAFETY: the id, extra and out pointers are valid.
        let status = unsafe {
            ff_brush_params_load(&raw const id, extra.as_ptr(), extra.len(), &raw mut builder)
        };
        assert_eq!(status, OK);
        assert!(!builder.is_null());
        let key = b"w_min_ratio";
        // SAFETY: the builder is live and the key is readable.
        assert_eq!(
            unsafe { ff_brush_params_set_f32(builder, key.as_ptr(), key.len(), 0.25) },
            OK
        );
        let (common, out) = finish(builder);
        assert_eq!(common, expected_common);
        let decoded = decode_map(&out);
        let cbor2::Value::Map(entries) = decoded else {
            panic!("extra map expected");
        };
        assert_eq!(entries.len(), 2);
        let find = |name: &str| {
            entries
                .iter()
                .find(|(key, _)| key.as_text() == Some(name))
                .map(|(_, value)| value.clone())
        };
        assert_eq!(find("w_min_ratio"), Some(cbor2::Value::Float(0.25)));
        assert_eq!(find("spacing_ratio"), Some(cbor2::Value::from(0.2_f32)));
        let canonical = cbor2::to_canonical_vec(&cbor2::Value::Map(entries)).expect("canonical");
        assert_eq!(out, canonical);
        // SAFETY: the builder is freed once.
        unsafe { ff_brush_params_free(builder) };

        // Empty extra is an explicit empty map with default common values.
        let mut builder = ptr::null_mut();
        // SAFETY: null extra with zero length is valid.
        assert_eq!(
            unsafe { ff_brush_params_load(&raw const id, ptr::null(), 0, &raw mut builder) },
            OK
        );
        let (common, out) = finish(builder);
        assert_eq!(common, expected_common);
        assert_eq!(out, Vec::<u8>::new());
        // SAFETY: the builder is freed once.
        unsafe { ff_brush_params_free(builder) };

        // Malformed CBOR, non-canonical bytes and schema violations.
        let bad_schema = canonical_map(&[("w_min_ratio", cbor2::Value::from(2.0_f32))]);
        let unknown_key = canonical_map(&[("not_a_pencil_param", cbor2::Value::from(1.0_f32))]);
        let non_canonical = vec![0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02];
        for bad in [vec![0xff_u8], bad_schema, unknown_key, non_canonical] {
            let mut builder = ptr::null_mut();
            // SAFETY: the id and out pointers are valid; bad bytes are readable.
            let status = unsafe {
                ff_brush_params_load(&raw const id, bad.as_ptr(), bad.len(), &raw mut builder)
            };
            assert_eq!(status, INVALID_ARGUMENT);
            assert!(builder.is_null(), "failed load leaves *out null");
        }
        let mut builder = ptr::null_mut();
        // SAFETY: null extra with positive length is invalid.
        assert_eq!(
            unsafe { ff_brush_params_load(&raw const id, ptr::null(), 1, &raw mut builder) },
            INVALID_ARGUMENT
        );
        assert!(builder.is_null());
        let mut wrong = pencil_id();
        wrong.version.patch = wrong.version.patch.saturating_add(1);
        let mut builder = ptr::null_mut();
        // SAFETY: valid pointers with an unregistered version.
        assert_eq!(
            unsafe {
                ff_brush_params_load(
                    &raw const wrong,
                    extra.as_ptr(),
                    extra.len(),
                    &raw mut builder,
                )
            },
            NOT_FOUND
        );
        assert!(builder.is_null());
        // SAFETY: null out is invalid.
        assert_eq!(
            unsafe { ff_brush_params_load(&raw const id, ptr::null(), 0, ptr::null_mut()) },
            INVALID_ARGUMENT
        );
        let oversize = vec![0_u8; MAX_OPAQUE_BYTES + 1];
        let mut builder = ptr::null_mut();
        // SAFETY: valid pointers and an oversized buffer.
        assert_eq!(
            unsafe {
                ff_brush_params_load(
                    &raw const id,
                    oversize.as_ptr(),
                    oversize.len(),
                    &raw mut builder,
                )
            },
            LIMIT_EXCEEDED
        );
        assert!(builder.is_null());
    }
}
