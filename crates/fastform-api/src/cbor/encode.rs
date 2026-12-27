//! Canonical CBOR encoder for documents, change sets and their nested shapes.
//!
//! Every map is built through [`MapBuilder`], which encodes each key and value
//! separately, sorts entries by the encoded key bytes and rejects duplicates.
//! That is exactly the RFC 8949 §4.2.1 map order, and it is not the same as
//! sorting the key strings: a one-byte key always sorts before a two-byte key,
//! even when its text is larger.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use fastform_math::{Mat2x3, Rect};

use crate::Unknown;
use crate::changeset::{Base, ChangeRef, ChangeSet, Op, Origin, Precondition};
use crate::document::{
    ActorRecord, DocumentHeader, EmbeddedPayload, GroupPayload, ImagePayload, ObjStamp,
    ObjectRecord, Payload, PluginPayload, StrokePayload, Tombstone, UnavailablePayload,
    UnavailableReason,
};
use crate::geometry::{Sample, Sampling, StrokeStyle};
use crate::id::{ObjId, TxId};
use crate::patch::{Patch, PayloadPatch, SampleMode};
use crate::resource::ResourceMeta;
use crate::version::{InterfaceRef, PluginRef};
use crate::{MAX_CHANGESET_BYTES, MAX_OPAQUE_BYTES, MAX_OPS, MAX_PAYLOAD_BYTES};

use super::{CborError, DecodedDocument, validate_resource_metas};

/// The maximum number of live objects in one document.
const MAX_OBJECTS: usize = 1_000_000;

/// Canonicalises a document float: rejects non-finite values and turns
/// `-0.0` into `+0.0`. Denormals are preserved.
fn canonical_float(value: f32) -> Result<f32, CborError> {
    if !value.is_finite() {
        return Err(CborError::NonFiniteFloat);
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}

/// Returns the canonical `f16` bits of `value` when the conversion is exact.
pub(crate) fn f16_exact(value: f32) -> Option<u16> {
    let bits = value.to_bits();
    let sign = u16::try_from((bits >> 16) & 0x8000).ok()?;
    let exponent = i32::try_from((bits >> 23) & 0xff).ok()?;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0 {
        // `f32` subnormals are far below the `f16` subnormal range; only zero
        // (which never reaches this branch because `exponent == 0` covers zero
        // as well) could fit.
        return if mantissa == 0 { Some(sign) } else { None };
    }
    if exponent == 0xff {
        return None;
    }
    let unbiased = exponent - 127;
    if (-14..=15).contains(&unbiased) && mantissa.trailing_zeros() >= 13 {
        let half_exponent = u16::try_from(unbiased + 15).ok()?;
        let half_mantissa = u16::try_from(mantissa >> 13).ok()?;
        return Some(sign | (half_exponent << 10) | half_mantissa);
    }
    // `f16` subnormals: value = m * 2^-24. `f32` = sign * 2^23+mant * 2^(e-23),
    // so m = (2^23+mant) * 2^(e+1); it must be an integer in `1..=1023`.
    if (-24..=-15).contains(&unbiased) {
        let shift = u32::try_from(-(unbiased + 1)).ok()?;
        if mantissa.trailing_zeros() < shift {
            return None;
        }
        let significand = 0x0080_0000 | mantissa;
        let half_mantissa = u16::try_from(significand >> shift).ok()?;
        if half_mantissa == 0 || half_mantissa > 0x03ff {
            return None;
        }
        return Some(sign | half_mantissa);
    }
    None
}

/// A canonical CBOR writer.
#[derive(Debug, Default)]
pub(crate) struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    /// Creates an empty writer.
    pub(crate) fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// Consumes the writer and returns its bytes.
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    /// Writes a major-type head with the shortest argument form.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "each branch is guarded by a bound that makes the cast lossless"
    )]
    fn head(&mut self, major: u8, arg: u64) {
        let major = major << 0x05;
        if arg < 24 {
            self.buf.push(major | arg as u8);
        } else if u8::try_from(arg).is_ok() {
            self.buf.push(major | 0x18);
            self.buf.push(arg as u8);
        } else if u16::try_from(arg).is_ok() {
            self.buf.push(major | 0x19);
            self.buf.extend_from_slice(&(arg as u16).to_be_bytes());
        } else if u32::try_from(arg).is_ok() {
            self.buf.push(major | 0x1a);
            self.buf.extend_from_slice(&(arg as u32).to_be_bytes());
        } else {
            self.buf.push(major | 0x1b);
            self.buf.extend_from_slice(&arg.to_be_bytes());
        }
    }

    /// Writes an unsigned integer.
    pub(crate) fn uint(&mut self, value: u64) {
        self.head(0, value);
    }

    /// Writes a byte string.
    pub(crate) fn bytes(&mut self, value: &[u8]) {
        self.head(2, u64::try_from(value.len()).unwrap_or(u64::MAX));
        self.buf.extend_from_slice(value);
    }

    /// Writes a text string.
    pub(crate) fn text(&mut self, value: &str) {
        self.head(3, u64::try_from(value.len()).unwrap_or(u64::MAX));
        self.buf.extend_from_slice(value.as_bytes());
    }

    /// Writes an array head.
    pub(crate) fn array(&mut self, len: usize) -> Result<(), CborError> {
        let len = u64::try_from(len).map_err(|_| CborError::LimitExceeded)?;
        self.head(4, len);
        Ok(())
    }

    /// Writes a map head.
    pub(crate) fn map(&mut self, len: usize) -> Result<(), CborError> {
        let len = u64::try_from(len).map_err(|_| CborError::LimitExceeded)?;
        self.head(5, len);
        Ok(())
    }

    /// Writes a float in the shortest form that preserves the value.
    pub(crate) fn float32(&mut self, value: f32) -> Result<(), CborError> {
        let value = canonical_float(value)?;
        if let Some(bits) = f16_exact(value) {
            self.buf.push(0xf9);
            self.buf.extend_from_slice(&bits.to_be_bytes());
        } else {
            self.buf.push(0xfa);
            self.buf.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        Ok(())
    }

    /// Writes one canonical `f32` into a little-endian geometry buffer.
    pub(crate) fn f32_le(&mut self, value: f32) -> Result<(), CborError> {
        let value = canonical_float(value)?;
        self.buf.extend_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// Writes a little-endian `u64` into a geometry buffer.
    pub(crate) fn u64_le(&mut self, value: u64) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    /// Splices already-encoded CBOR bytes.
    pub(crate) fn raw(&mut self, value: &[u8]) {
        self.buf.extend_from_slice(value);
    }
}

/// Builds a map whose entries are sorted by their encoded key bytes.
#[derive(Debug, Default)]
struct MapBuilder {
    entries: Vec<(Vec<u8>, Vec<u8>)>,
}

impl MapBuilder {
    /// Creates an empty map.
    fn new() -> Self {
        Self::default()
    }

    /// Adds a known text key with an encoded value.
    fn put<F>(&mut self, key: &str, value: F) -> Result<(), CborError>
    where
        F: FnOnce(&mut Writer) -> Result<(), CborError>,
    {
        let mut key_writer = Writer::new();
        key_writer.text(key);
        let mut value_writer = Writer::new();
        value(&mut value_writer)?;
        self.entries
            .push((key_writer.into_bytes(), value_writer.into_bytes()));
        Ok(())
    }

    /// Adds a text key whose value is already encoded.
    fn put_raw(&mut self, key: &str, value: Vec<u8>) -> Result<(), CborError> {
        if cbor2::validate_slice(&value).is_err() {
            return Err(CborError::Malformed);
        }
        let mut key_writer = Writer::new();
        key_writer.text(key);
        self.entries.push((key_writer.into_bytes(), value));
        Ok(())
    }

    /// Adds the nested `"unknown"` map, if any.
    fn put_unknown(&mut self, unknown: &Unknown) -> Result<(), CborError> {
        if unknown.is_empty() {
            return Ok(());
        }
        let mut inner = Self::new();
        for (key, value) in unknown {
            inner.put_raw(key, value.clone())?;
        }
        self.put_raw("unknown", inner.into_bytes()?)
    }

    /// Sorts, rejects duplicate keys and returns the encoded map.
    fn into_bytes(mut self) -> Result<Vec<u8>, CborError> {
        self.entries.sort_by(|left, right| left.0.cmp(&right.0));
        if self.entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(CborError::Malformed);
        }
        let mut writer = Writer::new();
        writer.map(self.entries.len())?;
        for (key, value) in self.entries {
            writer.raw(&key);
            writer.raw(&value);
        }
        Ok(writer.into_bytes())
    }

    /// Encodes this map into `writer`.
    fn finish(self, writer: &mut Writer) -> Result<(), CborError> {
        let bytes = self.into_bytes()?;
        writer.raw(&bytes);
        Ok(())
    }
}

/// Encodes a logical document.
///
/// The writer sorts objects, tombstones, resources, actors, frontier and the
/// plugin/interface sets, so the bytes depend only on the values and not on
/// the order the caller stored them in.
///
/// # Errors
///
/// Returns [`CborError::NonFiniteFloat`] for a `NaN`/infinite document float,
/// [`CborError::LimitExceeded`] for an oversized payload or collection, and
/// [`CborError::Malformed`] for a negative bound, a non-zero reserved sample
/// field or an invalid unknown entry.
pub fn encode_document(document: &DecodedDocument) -> Result<Vec<u8>, CborError> {
    if document.objects.len() > MAX_OBJECTS {
        return Err(CborError::LimitExceeded);
    }
    validate_resource_metas(&document.resources)?;
    let mut map = MapBuilder::new();
    map.put("header", |writer| write_header(writer, &document.header))?;
    map.put("objects", |writer| {
        let mut objects: Vec<&ObjectRecord> = document.objects.iter().collect();
        objects.sort_by_key(|object| object.id);
        writer.array(objects.len())?;
        for object in objects {
            write_object(writer, object)?;
        }
        Ok(())
    })?;
    map.put("tombstones", |writer| {
        let mut tombstones: Vec<&Tombstone> = document.tombstones.iter().collect();
        tombstones.sort_by_key(|tombstone| tombstone.id);
        writer.array(tombstones.len())?;
        for tombstone in tombstones {
            write_tombstone(writer, tombstone)?;
        }
        Ok(())
    })?;
    map.put("resources", |writer| {
        let mut resources: Vec<&ResourceMeta> = document.resources.iter().collect();
        resources.sort_by_key(|resource| resource.id);
        writer.array(resources.len())?;
        for resource in resources {
            write_resource(writer, resource)?;
        }
        Ok(())
    })?;
    map.put_unknown(&document.unknown)?;
    map.into_bytes()
}

/// Encodes one change set.
///
/// # Errors
///
/// Returns the same errors as [`encode_document`], plus
/// [`CborError::LimitExceeded`] for more than [`MAX_OPS`] operations or an
/// encoded set above [`MAX_CHANGESET_BYTES`].
pub fn encode_change_set(change_set: &ChangeSet) -> Result<Vec<u8>, CborError> {
    if change_set.ops.len() > MAX_OPS {
        return Err(CborError::LimitExceeded);
    }
    let mut map = MapBuilder::new();
    map.put("schema", |writer| {
        writer.uint(u64::from(change_set.schema));
        Ok(())
    })?;
    map.put("doc", |writer| {
        writer.bytes(change_set.doc.as_bytes());
        Ok(())
    })?;
    map.put("tx", |writer| {
        writer.bytes(&tx_bytes(change_set.tx));
        Ok(())
    })?;
    map.put("lamport", |writer| {
        writer.uint(change_set.lamport);
        Ok(())
    })?;
    map.put("base", |writer| write_base(writer, &change_set.base))?;
    map.put("start_op", |writer| {
        writer.uint(change_set.start_op);
        Ok(())
    })?;
    map.put("origin", |writer| write_origin(writer, &change_set.origin))?;
    if let Some(gesture) = change_set.gesture {
        map.put("gesture", |writer| {
            writer.bytes(&tx_bytes(gesture));
            Ok(())
        })?;
    }
    map.put("pre", |writer| {
        writer.array(change_set.pre.len())?;
        for precondition in &change_set.pre {
            write_precondition(writer, precondition)?;
        }
        Ok(())
    })?;
    map.put("ops", |writer| {
        writer.array(change_set.ops.len())?;
        for op in &change_set.ops {
            write_op(writer, op)?;
        }
        Ok(())
    })?;
    map.put_unknown(&change_set.unknown)?;
    let bytes = map.into_bytes()?;
    // `design/45 §5`: one change set is at most 1 MiB of CBOR. Refuse to
    // write a set the reader would reject.
    if bytes.len() > MAX_CHANGESET_BYTES {
        return Err(CborError::LimitExceeded);
    }
    Ok(bytes)
}

/// Writes the 16-byte `actor.to_be || counter.to_be` object id.
fn obj_id_bytes(id: ObjId) -> [u8; 16] {
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&id.actor().get().to_be_bytes());
    bytes[8..].copy_from_slice(&id.counter().to_be_bytes());
    bytes
}

/// Writes the 16-byte `actor.to_be || seq.to_be` transaction id.
fn tx_bytes(tx: TxId) -> [u8; 16] {
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&tx.actor.get().to_be_bytes());
    bytes[8..].copy_from_slice(&tx.seq.to_be_bytes());
    bytes
}

/// Formats a plugin reference as `"id@major.minor.patch"`.
fn plugin_ref_string(plugin: &PluginRef) -> String {
    format!(
        "{}@{}.{}.{}",
        plugin.id.as_str(),
        plugin.version.major,
        plugin.version.minor,
        plugin.version.patch
    )
}

/// Formats an interface reference as `"name@version"`.
fn interface_ref_string(interface: &InterfaceRef) -> String {
    format!("{}@{}", interface.name.as_str(), interface.version)
}

/// Returns an order key as text; the alphabet is ASCII by construction.
fn order_key_str(key: &crate::order::OrderKey) -> Result<&str, CborError> {
    core::str::from_utf8(key.as_bytes()).map_err(|_| CborError::Malformed)
}

/// Writes the document header.
fn write_header(writer: &mut Writer, header: &DocumentHeader) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("format_version", |writer| {
        writer.uint(u64::from(header.format_version));
        Ok(())
    })?;
    map.put("data_schema", |writer| {
        writer.uint(u64::from(header.data_schema));
        Ok(())
    })?;
    map.put("document_id", |writer| {
        writer.bytes(header.document_id.as_bytes());
        Ok(())
    })?;
    map.put("generation", |writer| {
        writer.uint(header.generation);
        Ok(())
    })?;
    map.put("lamport", |writer| {
        writer.uint(header.lamport);
        Ok(())
    })?;
    map.put("frontier", |writer| {
        let mut frontier: Vec<&ChangeRef> = header.frontier.iter().collect();
        frontier.sort_by_key(|change| (change.tx.actor, change.tx.seq, change.lamport));
        writer.array(frontier.len())?;
        for change in frontier {
            write_change_ref(writer, change)?;
        }
        Ok(())
    })?;
    map.put("actors", |writer| {
        let mut actors: Vec<&ActorRecord> = header.actors.iter().collect();
        actors.sort_by_key(|actor| actor.id);
        writer.array(actors.len())?;
        for actor in actors {
            write_actor(writer, actor)?;
        }
        Ok(())
    })?;
    map.put("produced_by", |writer| {
        // The wire order is the bytewise order of the emitted strings, not the
        // derived `PluginRef` order: version `1.10.0` sorts before `1.2.3`.
        let mut plugins: Vec<String> = header.produced_by.iter().map(plugin_ref_string).collect();
        plugins.sort_unstable();
        plugins.dedup();
        writer.array(plugins.len())?;
        for plugin in &plugins {
            writer.text(plugin);
        }
        Ok(())
    })?;
    map.put("requires", |writer| {
        let mut interfaces: Vec<String> =
            header.requires.iter().map(interface_ref_string).collect();
        interfaces.sort_unstable();
        interfaces.dedup();
        writer.array(interfaces.len())?;
        for interface in &interfaces {
            writer.text(interface);
        }
        Ok(())
    })?;
    map.put_unknown(&header.unknown)?;
    map.finish(writer)
}

/// Writes one actor record.
fn write_actor(writer: &mut Writer, actor: &ActorRecord) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("id", |writer| {
        writer.uint(actor.id.get());
        Ok(())
    })?;
    if let Some(name) = &actor.name {
        map.put("name", |writer| {
            writer.text(name);
            Ok(())
        })?;
    }
    if let Some(color) = actor.color {
        map.put("color", |writer| {
            writer.uint(u64::from(color.0));
            Ok(())
        })?;
    }
    map.put("next_counter", |writer| {
        writer.uint(actor.next_counter);
        Ok(())
    })?;
    map.finish(writer)
}

/// Writes a lamport/actor stamp.
fn write_stamp(writer: &mut Writer, stamp: ObjStamp) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("lamport", |writer| {
        writer.uint(stamp.lamport);
        Ok(())
    })?;
    map.put("actor", |writer| {
        writer.uint(stamp.actor.get());
        Ok(())
    })?;
    map.finish(writer)
}

/// Writes one object record.
fn write_object(writer: &mut Writer, object: &ObjectRecord) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("id", |writer| {
        writer.bytes(&obj_id_bytes(object.id));
        Ok(())
    })?;
    map.put("parent", |writer| {
        writer.bytes(&obj_id_bytes(object.parent));
        Ok(())
    })?;
    map.put("pos", |writer| {
        writer.text(order_key_str(&object.pos)?);
        Ok(())
    })?;
    map.put("at", |writer| write_stamp(writer, object.at))?;
    map.put("transform", |writer| {
        write_transform(writer, object.transform)
    })?;
    map.put("bounds", |writer| write_bounds(writer, object.bounds))?;
    map.put("payload", |writer| write_payload(writer, &object.payload))?;
    if !object.ext.is_empty() {
        map.put("ext", |writer| {
            let mut ext = MapBuilder::new();
            for (namespace, bytes) in &object.ext {
                if bytes.len() > MAX_OPAQUE_BYTES {
                    return Err(CborError::LimitExceeded);
                }
                ext.put(namespace.as_str(), |writer| {
                    writer.bytes(bytes);
                    Ok(())
                })?;
            }
            ext.finish(writer)
        })?;
    }
    map.put_unknown(&object.unknown)?;
    map.finish(writer)
}

/// Writes the 24-byte `6 * f32 LE` transform.
fn write_transform(writer: &mut Writer, transform: Mat2x3) -> Result<(), CborError> {
    let mut bytes = Writer::new();
    for coefficient in transform.m {
        bytes.f32_le(coefficient)?;
    }
    let bytes = bytes.into_bytes();
    debug_assert_eq!(bytes.len(), 24);
    writer.bytes(&bytes);
    Ok(())
}

/// Writes the 16-byte `4 * f32 LE` bounds, rejecting a negative size.
fn write_bounds(writer: &mut Writer, bounds: Rect) -> Result<(), CborError> {
    if bounds.w < 0.0 || bounds.h < 0.0 {
        return Err(CborError::Malformed);
    }
    let mut bytes = Writer::new();
    for coefficient in [bounds.x, bounds.y, bounds.w, bounds.h] {
        bytes.f32_le(coefficient)?;
    }
    let bytes = bytes.into_bytes();
    debug_assert_eq!(bytes.len(), 16);
    writer.bytes(&bytes);
    Ok(())
}

/// Writes the 32-byte little-endian sample records.
#[allow(
    clippy::used_underscore_binding,
    reason = "`Sample::_reserved` is the frozen field name from `design/45 §3`"
)]
fn write_samples(writer: &mut Writer, samples: &[Sample]) -> Result<(), CborError> {
    let len = samples
        .len()
        .checked_mul(32)
        .ok_or(CborError::LimitExceeded)?;
    if len > MAX_PAYLOAD_BYTES {
        return Err(CborError::LimitExceeded);
    }
    let mut bytes = Writer::new();
    for sample in samples {
        if sample._reserved != 0.0 {
            return Err(CborError::Malformed);
        }
        for coefficient in [
            sample.x,
            sample.y,
            sample.pressure,
            sample.tilt_x,
            sample.tilt_y,
            sample._reserved,
        ] {
            bytes.f32_le(coefficient)?;
        }
        bytes.u64_le(sample.t_micros);
    }
    let bytes = bytes.into_bytes();
    debug_assert_eq!(bytes.len(), len);
    writer.bytes(&bytes);
    Ok(())
}

/// Writes a payload map after checking the 1 MiB payload limit.
fn write_payload(writer: &mut Writer, payload: &Payload) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    match payload {
        Payload::Stroke(stroke) => write_stroke(&mut map, stroke)?,
        Payload::Image(image) => write_image(&mut map, image)?,
        Payload::Group(group) => write_group(&mut map, group)?,
        Payload::Embedded(embedded) => write_embedded(&mut map, embedded)?,
        Payload::Plugin(plugin) => write_plugin(&mut map, plugin)?,
        Payload::Unavailable(unavailable) => write_unavailable(&mut map, unavailable)?,
    }
    let bytes = map.into_bytes()?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(CborError::LimitExceeded);
    }
    writer.raw(&bytes);
    Ok(())
}

/// Writes a stroke payload.
fn write_stroke(map: &mut MapBuilder, stroke: &StrokePayload) -> Result<(), CborError> {
    map.put("kind", |writer| {
        writer.text("stroke");
        Ok(())
    })?;
    map.put("brush", |writer| {
        writer.text(&plugin_ref_string(&stroke.brush));
        Ok(())
    })?;
    map.put("seed", |writer| {
        writer.uint(stroke.seed);
        Ok(())
    })?;
    map.put("samples", |writer| write_samples(writer, &stroke.samples))?;
    map.put("style", |writer| write_style(writer, &stroke.style))?;
    map.put_unknown(&stroke.unknown)
}

/// Writes a stroke style.
fn write_style(writer: &mut Writer, style: &StrokeStyle) -> Result<(), CborError> {
    if style.extra.len() > MAX_OPAQUE_BYTES {
        return Err(CborError::LimitExceeded);
    }
    let mut map = MapBuilder::new();
    map.put("size", |writer| writer.float32(style.size))?;
    map.put("color", |writer| {
        writer.uint(u64::from(style.color.0));
        Ok(())
    })?;
    map.put("opacity", |writer| writer.float32(style.opacity))?;
    map.put("extra", |writer| {
        writer.bytes(&style.extra);
        Ok(())
    })?;
    map.finish(writer)
}

/// Writes an image payload.
fn write_image(map: &mut MapBuilder, image: &ImagePayload) -> Result<(), CborError> {
    map.put("kind", |writer| {
        writer.text("image");
        Ok(())
    })?;
    map.put("resource", |writer| {
        writer.bytes(image.resource.as_bytes());
        Ok(())
    })?;
    map.put("natural", |writer| write_natural(writer, image.natural))?;
    map.put("sampling", |writer| {
        writer.text(sampling_str(image.sampling));
        Ok(())
    })?;
    map.put_unknown(&image.unknown)
}

/// Writes a group payload.
fn write_group(map: &mut MapBuilder, group: &GroupPayload) -> Result<(), CborError> {
    map.put("kind", |writer| {
        writer.text("group");
        Ok(())
    })?;
    map.put_unknown(&group.unknown)
}

/// Writes an embedded payload.
fn write_embedded(map: &mut MapBuilder, embedded: &EmbeddedPayload) -> Result<(), CborError> {
    if embedded.settings.len() > MAX_OPAQUE_BYTES {
        return Err(CborError::LimitExceeded);
    }
    map.put("kind", |writer| {
        writer.text("embedded");
        Ok(())
    })?;
    map.put("media_type", |writer| {
        writer.text(embedded.media_type.as_str());
        Ok(())
    })?;
    if let Some(provider) = &embedded.provider {
        map.put("provider", |writer| {
            writer.text(&plugin_ref_string(provider));
            Ok(())
        })?;
    }
    map.put("resource", |writer| {
        writer.bytes(embedded.resource.as_bytes());
        Ok(())
    })?;
    map.put("natural", |writer| write_natural(writer, embedded.natural))?;
    if let Some(poster) = embedded.poster {
        map.put("poster", |writer| {
            writer.bytes(poster.as_bytes());
            Ok(())
        })?;
    }
    map.put("settings", |writer| {
        writer.bytes(&embedded.settings);
        Ok(())
    })?;
    map.put_unknown(&embedded.unknown)
}

/// Writes a plugin payload.
///
/// `data` stays opaque: the core only checks its size and splices nothing
/// into it. A missing `provider` is simply absent from the map.
fn write_plugin(map: &mut MapBuilder, plugin: &PluginPayload) -> Result<(), CborError> {
    if plugin.schema == 0 || !plugin.type_id.is_valid() {
        return Err(CborError::Malformed);
    }
    if plugin.data.len() > MAX_PAYLOAD_BYTES {
        return Err(CborError::LimitExceeded);
    }
    map.put("kind", |writer| {
        writer.text("plugin");
        Ok(())
    })?;
    map.put("type_id", |writer| {
        let mut type_map = MapBuilder::new();
        type_map.put("plugin", |writer| {
            writer.text(plugin.type_id.plugin.as_str());
            Ok(())
        })?;
        type_map.put("name", |writer| {
            writer.text(&plugin.type_id.name);
            Ok(())
        })?;
        type_map.finish(writer)
    })?;
    map.put("schema", |writer| {
        writer.uint(u64::from(plugin.schema));
        Ok(())
    })?;
    if let Some(provider) = &plugin.provider {
        map.put("provider", |writer| {
            writer.text(&plugin_ref_string(provider));
            Ok(())
        })?;
    }
    map.put("data", |writer| {
        writer.bytes(&plugin.data);
        Ok(())
    })?;
    map.put_unknown(&plugin.unknown)
}

/// Writes an unavailable payload.
fn write_unavailable(
    map: &mut MapBuilder,
    unavailable: &UnavailablePayload,
) -> Result<(), CborError> {
    if unavailable.original_bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(CborError::LimitExceeded);
    }
    map.put("kind", |writer| {
        writer.text("unavailable");
        Ok(())
    })?;
    map.put("original_type", |writer| {
        writer.text(&unavailable.original_type);
        Ok(())
    })?;
    map.put("original_bytes", |writer| {
        writer.bytes(&unavailable.original_bytes);
        Ok(())
    })?;
    map.put("reason", |writer| {
        writer.text(unavailable_reason_str(unavailable.reason));
        Ok(())
    })?;
    map.put_unknown(&unavailable.unknown)
}

/// Writes a two-element natural size array.
fn write_natural(writer: &mut Writer, natural: [u32; 2]) -> Result<(), CborError> {
    writer.array(2)?;
    writer.uint(u64::from(natural[0]));
    writer.uint(u64::from(natural[1]));
    Ok(())
}

/// Writes one resource metadata record.
fn write_resource(writer: &mut Writer, resource: &ResourceMeta) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("id", |writer| {
        writer.bytes(resource.id.as_bytes());
        Ok(())
    })?;
    map.put("media_type", |writer| {
        writer.text(resource.media_type.as_str());
        Ok(())
    })?;
    map.put("size", |writer| {
        writer.uint(resource.size);
        Ok(())
    })?;
    map.put_unknown(&resource.unknown)?;
    map.finish(writer)
}

/// Writes one tombstone.
fn write_tombstone(writer: &mut Writer, tombstone: &Tombstone) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("id", |writer| {
        writer.bytes(&obj_id_bytes(tombstone.id));
        Ok(())
    })?;
    map.put("at", |writer| write_stamp(writer, tombstone.at))?;
    map.finish(writer)
}

/// Writes one `[tx, lamport]` change reference.
fn write_change_ref(writer: &mut Writer, change: &ChangeRef) -> Result<(), CborError> {
    writer.array(2)?;
    writer.bytes(&tx_bytes(change.tx));
    writer.uint(change.lamport);
    Ok(())
}

/// Writes the change-set base.
fn write_base(writer: &mut Writer, base: &Base) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    map.put("rev", |writer| {
        writer.uint(base.rev);
        Ok(())
    })?;
    map.put("deps", |writer| {
        let mut deps: Vec<&ChangeRef> = base.deps.iter().collect();
        deps.sort_by_key(|change| (change.tx.actor, change.tx.seq, change.lamport));
        writer.array(deps.len())?;
        for change in deps {
            write_change_ref(writer, change)?;
        }
        Ok(())
    })?;
    map.finish(writer)
}

/// Writes the change-set origin.
fn write_origin(writer: &mut Writer, origin: &Origin) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    match origin {
        Origin::User => map.put("k", |writer| {
            writer.text("user");
            Ok(())
        })?,
        Origin::Plugin(plugin) => {
            map.put("k", |writer| {
                writer.text("plugin");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.text(plugin.as_str());
                Ok(())
            })?;
        }
        Origin::Remote(actor) => {
            map.put("k", |writer| {
                writer.text("remote");
                Ok(())
            })?;
            map.put("actor", |writer| {
                writer.uint(actor.get());
                Ok(())
            })?;
        }
        Origin::Replay => map.put("k", |writer| {
            writer.text("replay");
            Ok(())
        })?,
        Origin::Derived => map.put("k", |writer| {
            writer.text("derived");
            Ok(())
        })?,
        Origin::Undo { of } => {
            map.put("k", |writer| {
                writer.text("undo");
                Ok(())
            })?;
            map.put("of", |writer| {
                writer.bytes(&tx_bytes(*of));
                Ok(())
            })?;
        }
        Origin::Redo { of } => {
            map.put("k", |writer| {
                writer.text("redo");
                Ok(())
            })?;
            map.put("of", |writer| {
                writer.bytes(&tx_bytes(*of));
                Ok(())
            })?;
        }
    }
    map.finish(writer)
}

/// Writes one precondition.
fn write_precondition(writer: &mut Writer, precondition: &Precondition) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    match precondition {
        Precondition::DocRev { rev } => {
            map.put("k", |writer| {
                writer.text("doc_rev");
                Ok(())
            })?;
            map.put("rev", |writer| {
                writer.uint(*rev);
                Ok(())
            })?;
        }
        Precondition::Exists { id } => {
            map.put("k", |writer| {
                writer.text("exists");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
        }
        Precondition::Absent { id } => {
            map.put("k", |writer| {
                writer.text("absent");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
        }
        Precondition::RecordAt { id, lamport, actor } => {
            map.put("k", |writer| {
                writer.text("record_at");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
            map.put("lamport", |writer| {
                writer.uint(*lamport);
                Ok(())
            })?;
            map.put("actor", |writer| {
                writer.uint(actor.get());
                Ok(())
            })?;
        }
        Precondition::Parent { id, parent } => {
            map.put("k", |writer| {
                writer.text("parent");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
            map.put("parent", |writer| {
                writer.bytes(&obj_id_bytes(*parent));
                Ok(())
            })?;
        }
    }
    map.finish(writer)
}

/// Writes one operation.
fn write_op(writer: &mut Writer, op: &Op) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    match op {
        Op::Add { object } => {
            map.put("k", |writer| {
                writer.text("add");
                Ok(())
            })?;
            map.put("object", |writer| write_object(writer, object))?;
        }
        Op::Remove { id } => {
            map.put("k", |writer| {
                writer.text("remove");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
        }
        Op::Modify { id, patch } => {
            map.put("k", |writer| {
                writer.text("modify");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
            map.put("patch", |writer| write_patch(writer, patch))?;
        }
        Op::Move { id, parent, pos } => {
            map.put("k", |writer| {
                writer.text("move");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
            map.put("parent", |writer| {
                writer.bytes(&obj_id_bytes(*parent));
                Ok(())
            })?;
            map.put("pos", |writer| {
                writer.text(order_key_str(pos)?);
                Ok(())
            })?;
        }
        Op::Ext {
            id,
            ns,
            before,
            after,
        } => {
            map.put("k", |writer| {
                writer.text("ext");
                Ok(())
            })?;
            map.put("id", |writer| {
                writer.bytes(&obj_id_bytes(*id));
                Ok(())
            })?;
            map.put("ns", |writer| {
                writer.text(ns.as_str());
                Ok(())
            })?;
            if let Some(before) = before {
                if before.len() > MAX_OPAQUE_BYTES {
                    return Err(CborError::LimitExceeded);
                }
                map.put("before", |writer| {
                    writer.bytes(before);
                    Ok(())
                })?;
            }
            if let Some(after) = after {
                if after.len() > MAX_OPAQUE_BYTES {
                    return Err(CborError::LimitExceeded);
                }
                map.put("after", |writer| {
                    writer.bytes(after);
                    Ok(())
                })?;
            }
        }
    }
    map.finish(writer)
}

/// Writes a field patch.
fn write_patch(writer: &mut Writer, patch: &Patch) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    for field in &patch.fields {
        match field {
            crate::patch::FieldPatch::Transform(transform) => {
                map.put("transform", |writer| write_transform(writer, *transform))?;
            }
            crate::patch::FieldPatch::Bounds(bounds) => {
                map.put("bounds", |writer| write_bounds(writer, *bounds))?;
            }
            crate::patch::FieldPatch::Pos(pos) => {
                map.put("pos", |writer| {
                    writer.text(order_key_str(pos)?);
                    Ok(())
                })?;
            }
            crate::patch::FieldPatch::StrokeStyle(style) => {
                map.put("stroke_style", |writer| write_style(writer, style))?;
            }
            crate::patch::FieldPatch::Payload(payload) => {
                map.put("payload", |writer| write_payload_patch(writer, payload))?;
            }
        }
    }
    map.finish(writer)
}

/// Writes a payload patch.
fn write_payload_patch(writer: &mut Writer, patch: &PayloadPatch) -> Result<(), CborError> {
    let mut map = MapBuilder::new();
    match patch {
        PayloadPatch::StrokeSamples { samples, mode } => {
            map.put("k", |writer| {
                writer.text("stroke-samples");
                Ok(())
            })?;
            map.put("mode", |writer| {
                writer.text(match mode {
                    SampleMode::Append => "append",
                    SampleMode::Replace => "replace",
                });
                Ok(())
            })?;
            map.put("samples", |writer| write_samples(writer, samples))?;
        }
        PayloadPatch::ImageSampling(sampling) => {
            map.put("k", |writer| {
                writer.text("image-sampling");
                Ok(())
            })?;
            map.put("sampling", |writer| {
                writer.text(sampling_str(*sampling));
                Ok(())
            })?;
        }
        PayloadPatch::EmbeddedSettings(settings) => {
            if settings.len() > MAX_OPAQUE_BYTES {
                return Err(CborError::LimitExceeded);
            }
            map.put("k", |writer| {
                writer.text("embedded-settings");
                Ok(())
            })?;
            map.put("settings", |writer| {
                writer.bytes(settings);
                Ok(())
            })?;
        }
    }
    map.finish(writer)
}

/// Returns the text form of a sampling mode.
fn sampling_str(sampling: Sampling) -> &'static str {
    match sampling {
        Sampling::Nearest => "nearest",
        Sampling::Linear => "linear",
        Sampling::Mipmap => "mipmap",
    }
}

/// Returns the text form of an unavailable reason.
fn unavailable_reason_str(reason: UnavailableReason) -> &'static str {
    match reason {
        UnavailableReason::UnknownType => "unknown-type",
        UnavailableReason::ProviderMissing => "provider-missing",
        UnavailableReason::SchemaMismatch => "schema-mismatch",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_OBJECTS, MapBuilder, Writer, f16_exact, write_bounds, write_embedded, write_op,
        write_payload, write_payload_patch, write_plugin, write_samples, write_style,
        write_unavailable,
    };
    use crate::changeset::Op;
    use crate::document::{
        EmbeddedPayload, GroupPayload, ObjStamp, ObjectRecord, Payload, PluginPayload,
        PluginTypeId, UnavailablePayload, UnavailableReason,
    };
    use crate::geometry::{Color, Sample, StrokeStyle};
    use crate::id::{ActorId, ObjId};
    use crate::patch::PayloadPatch;
    use crate::version::PluginId;
    use crate::{
        CborError, DecodedDocument, DocumentHeader, DocumentId, MAX_OPAQUE_BYTES,
        MAX_PAYLOAD_BYTES, MAX_RESOURCE_BYTES, MediaType, ResourceId, ResourceMeta,
        encode_document,
    };
    use fastform_math::Rect;

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write as _;
        let mut out = alloc::string::String::new();
        for byte in bytes {
            write!(out, "{byte:02x}").expect("writing to a String cannot fail");
        }
        out
    }

    fn uint(value: u64) -> alloc::string::String {
        let mut writer = Writer::new();
        writer.uint(value);
        hex(&writer.into_bytes())
    }

    #[test]
    fn integers_use_the_shortest_form() {
        assert_eq!(uint(0), "00");
        assert_eq!(uint(1), "01");
        assert_eq!(uint(23), "17");
        assert_eq!(uint(24), "1818");
        assert_eq!(uint(255), "18ff");
        assert_eq!(uint(256), "190100");
        assert_eq!(uint(65_535), "19ffff");
        assert_eq!(uint(65_536), "1a00010000");
        assert_eq!(uint(4_294_967_295), "1affffffff");
        assert_eq!(uint(4_294_967_296), "1b0000000100000000");
        assert_eq!(uint(u64::MAX), "1bffffffffffffffff");
    }

    #[test]
    fn text_and_bytes_use_major_types_three_and_two() {
        let mut writer = Writer::new();
        writer.text("IETF");
        assert_eq!(hex(&writer.into_bytes()), "6449455446");
        let mut writer = Writer::new();
        writer.bytes(&[1, 2, 3, 4]);
        assert_eq!(hex(&writer.into_bytes()), "4401020304");
    }

    #[test]
    fn map_keys_sort_by_encoded_bytes_not_by_text() {
        let mut map = MapBuilder::new();
        map.put("b", |writer| {
            writer.uint(1);
            Ok(())
        })
        .expect("encode");
        map.put("aa", |writer| {
            writer.uint(2);
            Ok(())
        })
        .expect("encode");
        let bytes = map.into_bytes().expect("encode");
        // `b` has a one-byte head (0x61) and sorts before `aa` (0x62 61 61).
        assert_eq!(hex(&bytes), "a261620162616102");
    }

    #[test]
    fn duplicate_map_keys_are_rejected() {
        let mut map = MapBuilder::new();
        map.put("x", |writer| {
            writer.uint(1);
            Ok(())
        })
        .expect("encode");
        map.put("x", |writer| {
            writer.uint(2);
            Ok(())
        })
        .expect("encode");
        assert!(map.into_bytes().is_err());
    }

    #[test]
    fn floats_use_the_shortest_exact_form() {
        let cases: [(f32, &str); 6] = [
            (0.0, "f90000"),
            (-0.0, "f90000"),
            (0.5, "f93800"),
            (1.5, "f93e00"),
            (65_504.0, "f97bff"),
            (100_000.0, "fa47c35000"),
        ];
        for (value, expected) in cases {
            let mut writer = Writer::new();
            writer.float32(value).expect("finite");
            assert_eq!(hex(&writer.into_bytes()), expected, "{value}");
        }
    }

    #[test]
    fn f16_exact_handles_subnormals() {
        // 2^-24 is the smallest positive `f16` subnormal.
        assert_eq!(f16_exact(5.960_464_5e-8), Some(0x0001));
        // 2^-14 is the smallest normal.
        assert_eq!(f16_exact(6.103_515_6e-5), Some(0x0400));
        // 2^-25 is not representable.
        assert_eq!(f16_exact(2.980_232_2e-8), None);
    }

    #[test]
    fn non_finite_floats_are_rejected() {
        let mut writer = Writer::new();
        assert!(writer.float32(f32::NAN).is_err());
        assert!(writer.float32(f32::INFINITY).is_err());
    }
    fn resource_id(seed: u32) -> ResourceId {
        let mut bytes = [0_u8; 32];
        bytes[..4].copy_from_slice(&seed.to_le_bytes());
        ResourceId::new(bytes)
    }

    fn resource_meta(seed: u32, size: u64) -> ResourceMeta {
        ResourceMeta {
            id: resource_id(seed),
            media_type: MediaType::new("application/octet-stream").expect("valid media type"),
            size,
            unknown: alloc::vec::Vec::new(),
        }
    }

    fn document_with_resources(resources: alloc::vec::Vec<ResourceMeta>) -> DecodedDocument {
        DecodedDocument {
            header: DocumentHeader {
                format_version: 1,
                data_schema: 1,
                document_id: DocumentId::new([3; 16]),
                generation: 0,
                lamport: 0,
                frontier: alloc::vec::Vec::new(),
                actors: alloc::vec::Vec::new(),
                produced_by: alloc::vec::Vec::new(),
                requires: alloc::vec::Vec::new(),
                unknown: alloc::vec::Vec::new(),
            },
            objects: alloc::vec::Vec::new(),
            tombstones: alloc::vec::Vec::new(),
            resources,
            unknown: alloc::vec::Vec::new(),
        }
    }

    #[test]
    fn resource_format_limits_enforced_in_codec() {
        // A single resource above 2 GiB is rejected from metadata alone, with
        // no allocation of the declared size.
        let oversized =
            document_with_resources(alloc::vec![resource_meta(1, MAX_RESOURCE_BYTES + 1)]);
        assert_eq!(encode_document(&oversized), Err(CborError::LimitExceeded));

        // Exactly 2 GiB is allowed; zero is malformed.
        let at_limit = document_with_resources(alloc::vec![resource_meta(1, MAX_RESOURCE_BYTES)]);
        assert!(encode_document(&at_limit).is_ok());
        let empty = document_with_resources(alloc::vec![resource_meta(1, 0)]);
        assert_eq!(encode_document(&empty), Err(CborError::Malformed));

        // Five 2 GiB resources total 10 GiB, above the 8 GiB document cap.
        let too_large = document_with_resources(
            (1..=5)
                .map(|seed| resource_meta(seed, MAX_RESOURCE_BYTES))
                .collect(),
        );
        assert_eq!(encode_document(&too_large), Err(CborError::LimitExceeded));
        // Four 2 GiB resources are exactly the 8 GiB cap and still encode.
        let exact_total = document_with_resources(
            (1..=4)
                .map(|seed| resource_meta(seed, MAX_RESOURCE_BYTES))
                .collect(),
        );
        assert!(encode_document(&exact_total).is_ok());

        // More than 4096 resource records is rejected.
        let too_many =
            document_with_resources((0..4097_u32).map(|seed| resource_meta(seed, 1)).collect());
        assert_eq!(encode_document(&too_many), Err(CborError::LimitExceeded));

        // Duplicate resource ids are malformed in the document metadata.
        let duplicate =
            document_with_resources(alloc::vec![resource_meta(1, 1), resource_meta(1, 1),]);
        assert_eq!(encode_document(&duplicate), Err(CborError::Malformed));
    }

    fn obj_id(actor: u64, counter: u64) -> ObjId {
        ObjId::new(ActorId::new(actor).expect("valid actor"), counter).expect("valid object id")
    }

    fn plugin_payload(data_len: usize) -> PluginPayload {
        PluginPayload {
            type_id: PluginTypeId::new(
                PluginId::new("com.example.widgets").expect("valid plugin id"),
                "chart.bar",
            )
            .expect("valid plugin type"),
            schema: 1,
            provider: None,
            data: alloc::vec![0_u8; data_len],
            unknown: alloc::vec::Vec::new(),
        }
    }

    #[test]
    fn f16_exact_covers_signs_and_boundary_mantissas() {
        assert_eq!(f16_exact(1.5), Some(0x3e00));
        assert_eq!(f16_exact(-1.5), Some(0xbe00));
        // Smallest positive subnormal (2^-24) and the largest subnormal (0x03ff).
        assert_eq!(f16_exact(f32::from_bits(0x3380_0000)), Some(0x0001));
        assert_eq!(f16_exact(f32::from_bits(0x387f_c000)), Some(0x03ff));
        // Negative largest subnormal exercises the sign-stamped path.
        assert_eq!(f16_exact(f32::from_bits(0xb87f_c000)), Some(0x83ff));
        // 3 * 2^-24 has a non-zero mantissa in the subnormal significand.
        assert_eq!(f16_exact(f32::from_bits(0x3440_0000)), Some(0x0003));
        assert_eq!(f16_exact(f32::from_bits(0xb440_0000)), Some(0x8003));
        // 2^-15 is the largest unbiased exponent in the subnormal range.
        assert_eq!(f16_exact(f32::from_bits(0x3800_0000)), Some(0x0200));
    }

    #[test]
    fn f16_exact_rejects_indivisible_subnormals() {
        // Exponent -16 needs a shift of 15. A mantissa with 14 trailing zeros
        // is not divisible by 2^15; one with 15 trailing zeros is.
        assert_eq!(f16_exact(f32::from_bits(0x3780_4000)), None);
        assert_eq!(f16_exact(f32::from_bits(0x3780_8000)), Some(0x0101));
    }

    #[test]
    fn head_encodes_every_major_type_and_width() {
        let cases: [(u64, u8, &str); 9] = [
            (0, 0, ""),
            (23, 23, ""),
            (24, 0x18, "18"),
            (255, 0x18, "ff"),
            (256, 0x19, "0100"),
            (65_535, 0x19, "ffff"),
            (65_536, 0x1a, "00010000"),
            (4_294_967_295, 0x1a, "ffffffff"),
            (4_294_967_296, 0x1b, "0000000100000000"),
        ];
        for major in [0_u8, 1, 2, 3, 4, 5, 6, 7] {
            let prefix = major << 5;
            for (arg, marker, rest) in cases {
                let mut writer = Writer::new();
                writer.head(major, arg);
                let expected = alloc::format!("{:02x}{rest}", prefix + marker);
                assert_eq!(
                    hex(&writer.into_bytes()),
                    expected,
                    "major {major}, arg {arg}"
                );
            }
        }
    }

    #[test]
    fn encode_document_enforces_the_object_count_limit() {
        use alloc::collections::BTreeMap;

        use crate::OrderKey;

        let object = ObjectRecord {
            id: obj_id(1, 2),
            parent: ObjId::ROOT,
            pos: OrderKey::parse(b"V").expect("valid order key"),
            at: ObjStamp {
                lamport: 1,
                actor: ActorId::new(1).expect("valid actor"),
            },
            transform: fastform_math::Mat2x3::IDENTITY,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                w: -1.0,
                h: 1.0,
            },
            payload: Payload::Group(GroupPayload {
                unknown: alloc::vec::Vec::new(),
            }),
            ext: BTreeMap::new(),
            unknown: alloc::vec::Vec::new(),
        };
        let mut document = document_with_resources(alloc::vec::Vec::new());
        document.objects = alloc::vec![object.clone(); MAX_OBJECTS];
        // At the limit the count check passes and encoding reaches the invalid
        // bounds; one more object is rejected before encoding.
        assert_eq!(encode_document(&document), Err(CborError::Malformed));
        document.objects.push(object);
        assert_eq!(encode_document(&document), Err(CborError::LimitExceeded));
    }

    #[test]
    fn write_samples_accepts_exactly_one_megabyte_of_samples() {
        // 32768 samples * 32 bytes = 1 MiB exactly.
        let samples = alloc::vec![Sample::new(0.0, 0.0, 0.0, 0.0, 0.0, 0); 32_768];
        let mut writer = Writer::new();
        assert_eq!(write_samples(&mut writer, &samples), Ok(()));
        // 5-byte byte-string head for a 1 MiB payload, then 1 MiB of records.
        assert_eq!(writer.into_bytes().len(), 5 + MAX_PAYLOAD_BYTES);
    }

    #[test]
    fn write_payload_accepts_exactly_one_megabyte() {
        let probe = Payload::Plugin(plugin_payload(70_000));
        let mut probe_writer = Writer::new();
        write_payload(&mut probe_writer, &probe).expect("probe fits");
        let overhead = probe_writer.into_bytes().len() - 70_000;
        let data_len = MAX_PAYLOAD_BYTES - overhead;
        assert!(data_len > 65_535, "same bstr width as the probe");

        let payload = Payload::Plugin(plugin_payload(data_len));
        let mut writer = Writer::new();
        write_payload(&mut writer, &payload).expect("exact limit fits");
        assert_eq!(writer.into_bytes().len(), MAX_PAYLOAD_BYTES);
    }

    #[test]
    fn write_style_accepts_exactly_four_kib_of_extra() {
        let style = StrokeStyle {
            size: 1.0,
            color: Color(0),
            opacity: 1.0,
            extra: alloc::vec![0_u8; MAX_OPAQUE_BYTES],
        };
        let mut writer = Writer::new();
        assert_eq!(write_style(&mut writer, &style), Ok(()));
    }

    #[test]
    fn write_embedded_accepts_exactly_four_kib_of_settings() {
        let embedded = EmbeddedPayload {
            media_type: MediaType::new("application/pdf").expect("valid media type"),
            provider: None,
            resource: resource_id(1),
            natural: [1, 1],
            poster: None,
            settings: alloc::vec![0_u8; MAX_OPAQUE_BYTES],
            unknown: alloc::vec::Vec::new(),
        };
        let mut map = MapBuilder::new();
        assert_eq!(write_embedded(&mut map, &embedded), Ok(()));
    }

    #[test]
    fn write_plugin_accepts_exactly_one_megabyte_of_data() {
        let plugin = plugin_payload(MAX_PAYLOAD_BYTES);
        let mut map = MapBuilder::new();
        assert_eq!(write_plugin(&mut map, &plugin), Ok(()));
    }

    #[test]
    fn write_unavailable_accepts_exactly_one_megabyte_of_original_bytes() {
        let unavailable = UnavailablePayload {
            original_type: alloc::string::String::from("future.type"),
            original_bytes: alloc::vec![0_u8; MAX_PAYLOAD_BYTES],
            reason: UnavailableReason::UnknownType,
            unknown: alloc::vec::Vec::new(),
        };
        let mut map = MapBuilder::new();
        assert_eq!(write_unavailable(&mut map, &unavailable), Ok(()));
    }

    #[test]
    fn write_bounds_rejects_either_negative_dimension() {
        let mut writer = Writer::new();
        let negative_width = Rect {
            x: 0.0,
            y: 0.0,
            w: -1.0,
            h: 1.0,
        };
        assert_eq!(
            write_bounds(&mut writer, negative_width),
            Err(CborError::Malformed)
        );
        let negative_height = Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: -1.0,
        };
        assert_eq!(
            write_bounds(&mut writer, negative_height),
            Err(CborError::Malformed)
        );
    }

    #[test]
    fn write_op_accepts_ext_bytes_at_the_opaque_limit_on_either_side() {
        let id = obj_id(1, 2);
        let ns = PluginId::new("com.example.plugin").expect("valid plugin id");
        let before = Op::Ext {
            id,
            ns: ns.clone(),
            before: Some(alloc::vec![0_u8; MAX_OPAQUE_BYTES]),
            after: None,
        };
        let mut writer = Writer::new();
        assert_eq!(write_op(&mut writer, &before), Ok(()));
        let after = Op::Ext {
            id,
            ns,
            before: None,
            after: Some(alloc::vec![0_u8; MAX_OPAQUE_BYTES]),
        };
        let mut writer = Writer::new();
        assert_eq!(write_op(&mut writer, &after), Ok(()));
    }

    #[test]
    fn write_payload_patch_accepts_exactly_four_kib_of_settings() {
        let patch = PayloadPatch::EmbeddedSettings(alloc::vec![0_u8; MAX_OPAQUE_BYTES]);
        let mut writer = Writer::new();
        assert_eq!(write_payload_patch(&mut writer, &patch), Ok(()));
    }
}
