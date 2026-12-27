//! Canonical CBOR decoder for documents, change sets and their nested shapes.
//!
//! The decoder rejects non-shortest integer arguments, indefinite lengths,
//! `NaN`/infinite floats, invalid UTF-8, duplicate unknown keys and trailing
//! bytes. Unknown fields on open levels are captured byte for byte into an
//! [`Unknown`] list; closed enums (`op`, `origin`, `precondition`, `patch`,
//! payload patch) reject unknown variants as [`CborError::Malformed`].

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use fastform_math::{Mat2x3, Rect};

use crate::Unknown;
use crate::changeset::{
    Base, CHANGESET_SCHEMA_V1, ChangeRef, ChangeSet, MAX_CHANGESET_BYTES, MAX_OPS, Op, Origin,
    Precondition,
};
use crate::document::{
    ActorRecord, DocumentHeader, EmbeddedPayload, GroupPayload, ImagePayload, ObjStamp,
    ObjectRecord, Payload, PluginPayload, PluginTypeId, StrokePayload, Tombstone,
    UnavailablePayload, UnavailableReason, is_valid_plugin_type_name,
};
use crate::error::ErrorCode;
use crate::geometry::{Color, Sample, Sampling, StrokeStyle};
use crate::id::{ActorId, DocumentId, ObjId, TxId};
use crate::order::OrderKey;
use crate::patch::{FieldPatch, Patch, PayloadPatch, SampleMode};
use crate::resource::{MAX_RESOURCES, ResourceId, ResourceMeta};
use crate::version::{InterfaceName, InterfaceRef, MediaType, PluginId, PluginRef, PrefixVersion};
use crate::{MAX_OPAQUE_BYTES, MAX_PAYLOAD_BYTES};

use super::encode::f16_exact;
use super::{CborError, DecodedDocument, validate_resource_metas};

/// The maximum number of live objects in one document.
const MAX_OBJECTS: usize = 1_000_000;

/// The maximum nesting depth accepted while skipping an unknown value.
const MAX_DEPTH: usize = 64;

/// Canonicalises a decoded float: rejects non-finite values and normalises
/// `-0.0` to `+0.0`.
fn canonical_float(value: f32) -> Result<f32, CborError> {
    if !value.is_finite() {
        return Err(CborError::NonFiniteFloat);
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}

/// Converts `f16` bits to `f32` without any architecture-specific helper.
fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from((bits >> 10) & 0x1f);
    let mantissa = u32::from(bits & 0x03ff);
    match (exponent, mantissa) {
        (0, 0) => f32::from_bits(sign),
        (0, _) => {
            let magnitude = f32::from(u16::try_from(mantissa).unwrap_or(0)) / 16_777_216.0;
            if sign == 0 { magnitude } else { -magnitude }
        }
        (0x1f, _) => f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13)),
        (_, _) => f32::from_bits(sign | ((exponent + 127 - 15) << 23) | (mantissa << 13)),
    }
}

/// A canonical CBOR reader over a byte slice.
#[derive(Debug)]
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// Creates a reader positioned at the start of `bytes`.
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    /// Returns true when every byte has been consumed.
    pub(crate) fn done(&self) -> bool {
        self.pos == self.bytes.len()
    }

    /// Returns the number of bytes left.
    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    /// Takes exactly `len` bytes.
    fn take(&mut self, len: usize) -> Result<&'a [u8], CborError> {
        let end = self.pos.checked_add(len).ok_or(CborError::Malformed)?;
        if end > self.bytes.len() {
            return Err(CborError::Malformed);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// Reads a major-type head as `(major, info, argument)`.
    ///
    /// Integer arguments must use the shortest form. For major type 7 with an
    /// `f16`/`f32`/`f64` info byte the payload is left for [`Self::float32`]
    /// or [`Self::skip_value`], because those bytes are not an integer.
    fn head(&mut self) -> Result<(u8, u8, u64), CborError> {
        let first = self.take(1)?[0];
        let major = first >> 5;
        let info = first & 0x1f;
        match info {
            0..=23 => Ok((major, info, u64::from(info))),
            24 => {
                let value = u64::from(self.take(1)?[0]);
                if major != 7 && value < 24 {
                    return Err(CborError::Malformed);
                }
                Ok((major, info, value))
            }
            25..=27 if major == 7 => Ok((major, info, 0)),
            25 => {
                let value = u64::from(u16::from_be_bytes(
                    self.take(2)?.try_into().map_err(|_| CborError::Malformed)?,
                ));
                if u8::try_from(value).is_ok() {
                    return Err(CborError::Malformed);
                }
                Ok((major, info, value))
            }
            26 => {
                let value = u64::from(u32::from_be_bytes(
                    self.take(4)?.try_into().map_err(|_| CborError::Malformed)?,
                ));
                if u16::try_from(value).is_ok() {
                    return Err(CborError::Malformed);
                }
                Ok((major, info, value))
            }
            27 => {
                let value =
                    u64::from_be_bytes(self.take(8)?.try_into().map_err(|_| CborError::Malformed)?);
                if u32::try_from(value).is_ok() {
                    return Err(CborError::Malformed);
                }
                Ok((major, info, value))
            }
            _ => Err(CborError::Malformed),
        }
    }

    /// Reads a byte string.
    fn bytes(&mut self) -> Result<&'a [u8], CborError> {
        self.major_bytes(2)
    }

    /// Reads a text string.
    fn text(&mut self) -> Result<&'a str, CborError> {
        let bytes = self.major_bytes(3)?;
        core::str::from_utf8(bytes).map_err(|_| CborError::Malformed)
    }

    /// Reads a string of the expected major type.
    fn major_bytes(&mut self, expected: u8) -> Result<&'a [u8], CborError> {
        let (major, _info, arg) = self.head()?;
        if major != expected {
            return Err(CborError::Malformed);
        }
        let len = usize::try_from(arg).map_err(|_| CborError::LimitExceeded)?;
        self.take(len)
    }

    /// Reads a text map key and enforces strictly increasing encoded key bytes.
    ///
    /// RFC 8949 §4.2.1 sorts map entries by the bytewise lexicographic order of
    /// their encoded keys, so a repeated or descending key is not canonical.
    /// Last-value-wins is forbidden: a duplicate key is an error.
    fn key(&mut self, previous: &mut Option<Vec<u8>>) -> Result<&'a str, CborError> {
        let start = self.pos;
        let key = self.text()?;
        let encoded = &self.bytes[start..self.pos];
        if previous
            .as_deref()
            .is_some_and(|previous| encoded <= previous)
        {
            return Err(CborError::NonCanonical);
        }
        *previous = Some(encoded.to_vec());
        Ok(key)
    }

    /// Reads an unsigned integer.
    fn uint(&mut self) -> Result<u64, CborError> {
        let (major, _info, arg) = self.head()?;
        if major != 0 {
            return Err(CborError::Malformed);
        }
        Ok(arg)
    }

    /// Reads an array length, bounded by the remaining byte count.
    fn array_len(&mut self) -> Result<usize, CborError> {
        let (major, _info, arg) = self.head()?;
        if major != 4 {
            return Err(CborError::Malformed);
        }
        let len = usize::try_from(arg).map_err(|_| CborError::LimitExceeded)?;
        if len > self.remaining() {
            return Err(CborError::Malformed);
        }
        Ok(len)
    }

    /// Reads a map length, bounded by the remaining byte count.
    fn map_len(&mut self) -> Result<usize, CborError> {
        let (major, _info, arg) = self.head()?;
        if major != 5 {
            return Err(CborError::Malformed);
        }
        let len = usize::try_from(arg).map_err(|_| CborError::LimitExceeded)?;
        if len > self.remaining() {
            return Err(CborError::Malformed);
        }
        Ok(len)
    }

    /// Reads a canonical float and narrows it to `f32`.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "the narrow cast is followed by an exact-bits round-trip check"
    )]
    fn float32(&mut self) -> Result<f32, CborError> {
        let (major, info, _arg) = self.head()?;
        if major != 7 {
            return Err(CborError::Malformed);
        }
        let value = match info {
            25 => f16_to_f32(u16::from_be_bytes(
                self.take(2)?.try_into().map_err(|_| CborError::Malformed)?,
            )),
            26 => {
                let value = f32::from_bits(u32::from_be_bytes(
                    self.take(4)?.try_into().map_err(|_| CborError::Malformed)?,
                ));
                if f16_exact(value).is_some() {
                    return Err(CborError::NonCanonical);
                }
                value
            }
            27 => {
                let wide = f64::from_bits(u64::from_be_bytes(
                    self.take(8)?.try_into().map_err(|_| CborError::Malformed)?,
                ));
                let narrow = wide as f32;
                if f64::from(narrow).to_bits() != wide.to_bits() {
                    return Err(CborError::Malformed);
                }
                if f16_exact(narrow).is_some() {
                    return Err(CborError::NonCanonical);
                }
                narrow
            }
            _ => return Err(CborError::Malformed),
        };
        canonical_float(value)
    }

    /// Captures the raw bytes of one value without interpreting it.
    fn raw_value(&mut self) -> Result<&'a [u8], CborError> {
        let start = self.pos;
        self.skip_value(0)?;
        Ok(&self.bytes[start..self.pos])
    }

    /// Skips one value, rejecting indefinite lengths and excessive nesting.
    fn skip_value(&mut self, depth: usize) -> Result<(), CborError> {
        if depth > MAX_DEPTH {
            return Err(CborError::LimitExceeded);
        }
        let (major, info, arg) = self.head()?;
        match major {
            0 | 1 => Ok(()),
            2 | 3 => {
                let len = usize::try_from(arg).map_err(|_| CborError::LimitExceeded)?;
                self.take(len).map(|_| ())
            }
            4 => {
                let len = usize::try_from(arg).map_err(|_| CborError::LimitExceeded)?;
                if len > self.remaining() {
                    return Err(CborError::Malformed);
                }
                for _ in 0..len {
                    self.skip_value(depth + 1)?;
                }
                Ok(())
            }
            5 => {
                let len = usize::try_from(arg).map_err(|_| CborError::LimitExceeded)?;
                let values = len.checked_mul(2).ok_or(CborError::LimitExceeded)?;
                if values > self.remaining() {
                    return Err(CborError::Malformed);
                }
                for _ in 0..values {
                    self.skip_value(depth + 1)?;
                }
                Ok(())
            }
            6 => self.skip_value(depth + 1),
            7 => match info {
                25 => self.take(2).map(|_| ()),
                26 => self.take(4).map(|_| ()),
                27 => self.take(8).map(|_| ()),
                _ => Ok(()),
            },
            _ => Err(CborError::Malformed),
        }
    }
}

/// Decodes exactly one value with `f`, rejecting trailing bytes.
fn with_value<'a, T>(
    raw: &'a [u8],
    f: impl FnOnce(&mut Reader<'a>) -> Result<T, CborError>,
) -> Result<T, CborError> {
    let mut reader = Reader::new(raw);
    let value = f(&mut reader)?;
    if !reader.done() {
        return Err(CborError::TrailingBytes);
    }
    Ok(value)
}

/// Adds an unknown field, validating its value and rejecting duplicates.
fn push_unknown(unknown: &mut Unknown, key: &str, raw: &[u8]) -> Result<(), CborError> {
    if cbor2::validate_slice(raw).is_err() {
        return Err(CborError::Malformed);
    }
    if unknown.iter().any(|(existing, _)| existing == key) {
        return Err(CborError::Malformed);
    }
    unknown.push((String::from(key), raw.to_vec()));
    Ok(())
}

/// Reads a nested `"unknown"` map into `unknown`.
fn read_unknown_map(reader: &mut Reader<'_>, unknown: &mut Unknown) -> Result<(), CborError> {
    let len = reader.map_len()?;
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        let raw = reader.raw_value()?;
        push_unknown(unknown, key, raw)?;
    }
    Ok(())
}

/// Collects unrecognised fields and the nested `"unknown"` map of a payload.
fn unknown_from_entries(entries: &[(&str, &[u8])], known: &[&str]) -> Result<Unknown, CborError> {
    let mut unknown = Unknown::new();
    for (key, raw) in entries {
        if known.contains(key) {
            continue;
        }
        if *key == "unknown" {
            with_value(raw, |reader| read_unknown_map(reader, &mut unknown))?;
        } else {
            push_unknown(&mut unknown, key, raw)?;
        }
    }
    Ok(unknown)
}

/// Returns the raw value of a required key.
fn entry<'a>(entries: &[(&'a str, &'a [u8])], key: &str) -> Result<&'a [u8], CborError> {
    entries
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| *value)
        .ok_or(CborError::Malformed)
}

/// Reads all key/value pairs of a map, keeping raw value bytes.
fn entries<'a>(reader: &mut Reader<'a>) -> Result<Vec<(&'a str, &'a [u8])>, CborError> {
    let len = reader.map_len()?;
    let mut entries = Vec::with_capacity(len);
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        let value = reader.raw_value()?;
        entries.push((key, value));
    }
    Ok(entries)
}

/// Reads a 16-byte object id, allowing the `ROOT`/`NONE` sentinels.
fn read_obj_id(reader: &mut Reader<'_>) -> Result<ObjId, CborError> {
    let bytes = reader.bytes()?;
    if bytes.len() != 16 {
        return Err(CborError::Malformed);
    }
    let actor = u64::from_be_bytes(bytes[..8].try_into().map_err(|_| CborError::Malformed)?);
    let counter = u64::from_be_bytes(bytes[8..].try_into().map_err(|_| CborError::Malformed)?);
    match (actor, counter) {
        (0, 0) => Ok(ObjId::ROOT),
        (0, 1) => Ok(ObjId::NONE),
        (0, _) | (_, 0..=1) => Err(CborError::Malformed),
        (actor, counter) => {
            let actor = ActorId::new(actor).ok_or(CborError::Malformed)?;
            ObjId::new(actor, counter).ok_or(CborError::Malformed)
        }
    }
}

/// Reads a 16-byte object id, rejecting the sentinels.
fn read_object_id(reader: &mut Reader<'_>) -> Result<ObjId, CborError> {
    match read_obj_id(reader)? {
        ObjId::ROOT | ObjId::NONE => Err(CborError::Malformed),
        id => Ok(id),
    }
}

/// Reads a 16-byte document id.
fn read_document_id(reader: &mut Reader<'_>) -> Result<DocumentId, CborError> {
    let bytes = reader.bytes()?;
    let bytes: [u8; 16] = bytes.try_into().map_err(|_| CborError::Malformed)?;
    Ok(DocumentId::new(bytes))
}

/// Reads a 32-byte resource id.
fn read_resource_id(reader: &mut Reader<'_>) -> Result<ResourceId, CborError> {
    let bytes = reader.bytes()?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| CborError::Malformed)?;
    Ok(ResourceId::new(bytes))
}

/// Reads a 16-byte transaction id.
fn read_tx_id(reader: &mut Reader<'_>) -> Result<TxId, CborError> {
    let bytes = reader.bytes()?;
    tx_from_bytes(bytes)
}

/// Parses a 16-byte transaction id.
fn tx_from_bytes(bytes: &[u8]) -> Result<TxId, CborError> {
    if bytes.len() != 16 {
        return Err(CborError::Malformed);
    }
    let actor = u64::from_be_bytes(bytes[..8].try_into().map_err(|_| CborError::Malformed)?);
    let seq = u64::from_be_bytes(bytes[8..].try_into().map_err(|_| CborError::Malformed)?);
    let actor = ActorId::new(actor).ok_or(CborError::Malformed)?;
    Ok(TxId { actor, seq })
}

/// Reads an order key.
fn read_order_key(reader: &mut Reader<'_>) -> Result<OrderKey, CborError> {
    let text = reader.text()?;
    OrderKey::parse(text.as_bytes()).ok_or(CborError::Malformed)
}

/// Parses a `"id@major.minor.patch"` plugin reference.
fn parse_plugin_ref(text: &str) -> Result<PluginRef, CborError> {
    let (id, version) = text.rsplit_once('@').ok_or(CborError::Malformed)?;
    let id = PluginId::new(id).ok_or(CborError::Malformed)?;
    Ok(PluginRef {
        id,
        version: parse_version(version)?,
    })
}

/// Parses a `major.minor.patch` version.
fn parse_version(text: &str) -> Result<PrefixVersion, CborError> {
    let mut parts = text.split('.');
    let major = parts.next().ok_or(CborError::Malformed)?;
    let minor = parts.next().ok_or(CborError::Malformed)?;
    let patch = parts.next().ok_or(CborError::Malformed)?;
    if parts.next().is_some() {
        return Err(CborError::Malformed);
    }
    Ok(PrefixVersion::new(
        major.parse().map_err(|_| CborError::Malformed)?,
        minor.parse().map_err(|_| CborError::Malformed)?,
        patch.parse().map_err(|_| CborError::Malformed)?,
    ))
}

/// Parses a `"namespace:name@version"` interface reference.
fn parse_interface_ref(text: &str) -> Result<InterfaceRef, CborError> {
    let (name, version) = text.rsplit_once('@').ok_or(CborError::Malformed)?;
    let name = InterfaceName::new(name).ok_or(CborError::Malformed)?;
    Ok(InterfaceRef {
        name,
        version: version.parse().map_err(|_| CborError::Malformed)?,
    })
}

/// Decodes a logical document.
///
/// # Errors
///
/// Returns [`CborError::Malformed`] for a shape or length violation,
/// [`CborError::FormatTooNew`] for a newer `format_version`,
/// [`CborError::LimitExceeded`] for a count or size above the `M1` limits,
/// and [`CborError::NonFiniteFloat`] for a `NaN`/infinite float.
pub fn decode_document(bytes: &[u8]) -> Result<DecodedDocument, CborError> {
    cbor2::validate_slice(bytes).map_err(|_| CborError::Malformed)?;
    let mut reader = Reader::new(bytes);
    let len = reader.map_len()?;
    let mut header = None;
    let mut objects = None;
    let mut tombstones = None;
    let mut resources = None;
    let mut unknown = Unknown::new();
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        match key {
            "header" => header = Some(decode_header(&mut reader)?),
            "objects" => objects = Some(decode_objects(&mut reader)?),
            "tombstones" => tombstones = Some(decode_tombstones(&mut reader)?),
            "resources" => resources = Some(decode_resources(&mut reader)?),
            "unknown" => read_unknown_map(&mut reader, &mut unknown)?,
            _ => {
                let raw = reader.raw_value()?;
                push_unknown(&mut unknown, key, raw)?;
            }
        }
    }
    if !reader.done() {
        return Err(CborError::TrailingBytes);
    }
    Ok(DecodedDocument {
        header: header.ok_or(CborError::Malformed)?,
        objects: objects.ok_or(CborError::Malformed)?,
        tombstones: tombstones.ok_or(CborError::Malformed)?,
        resources: resources.ok_or(CborError::Malformed)?,
        unknown,
    })
}

/// Decodes the document header.
fn decode_header(reader: &mut Reader<'_>) -> Result<DocumentHeader, CborError> {
    let len = reader.map_len()?;
    let mut format_version = None;
    let mut data_schema = None;
    let mut document_id = None;
    let mut generation = None;
    let mut lamport = None;
    let mut frontier = None;
    let mut actors = None;
    let mut produced_by = None;
    let mut requires = None;
    let mut unknown = Unknown::new();
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        match key {
            "format_version" => format_version = Some(read_u16(reader)?),
            "data_schema" => data_schema = Some(read_u16(reader)?),
            "document_id" => document_id = Some(read_document_id(reader)?),
            "generation" => generation = Some(reader.uint()?),
            "lamport" => lamport = Some(reader.uint()?),
            "frontier" => {
                let count = reader.array_len()?;
                let mut changes = Vec::with_capacity(count);
                for _ in 0..count {
                    changes.push(decode_change_ref(reader)?);
                }
                frontier = Some(changes);
            }
            "actors" => {
                let count = reader.array_len()?;
                let mut records = Vec::with_capacity(count);
                for _ in 0..count {
                    records.push(decode_actor(reader)?);
                }
                actors = Some(records);
            }
            "produced_by" => {
                let count = reader.array_len()?;
                let mut plugins = Vec::with_capacity(count);
                let mut previous: Option<&str> = None;
                for _ in 0..count {
                    let text = reader.text()?;
                    if previous.is_some_and(|previous| text.as_bytes() <= previous.as_bytes()) {
                        return Err(CborError::Malformed);
                    }
                    previous = Some(text);
                    plugins.push(parse_plugin_ref(text)?);
                }
                produced_by = Some(plugins);
            }
            "requires" => {
                let count = reader.array_len()?;
                let mut interfaces = Vec::with_capacity(count);
                let mut previous: Option<&str> = None;
                for _ in 0..count {
                    let text = reader.text()?;
                    if previous.is_some_and(|previous| text.as_bytes() <= previous.as_bytes()) {
                        return Err(CborError::Malformed);
                    }
                    previous = Some(text);
                    interfaces.push(parse_interface_ref(text)?);
                }
                requires = Some(interfaces);
            }
            "unknown" => read_unknown_map(reader, &mut unknown)?,
            _ => {
                let raw = reader.raw_value()?;
                push_unknown(&mut unknown, key, raw)?;
            }
        }
    }
    let format_version = format_version.ok_or(CborError::Malformed)?;
    if format_version > 1 {
        return Err(CborError::FormatTooNew);
    }
    if format_version != 1 {
        return Err(CborError::Unsupported);
    }
    Ok(DocumentHeader {
        format_version,
        data_schema: data_schema.ok_or(CborError::Malformed)?,
        document_id: document_id.ok_or(CborError::Malformed)?,
        generation: generation.ok_or(CborError::Malformed)?,
        lamport: lamport.ok_or(CborError::Malformed)?,
        frontier: frontier.ok_or(CborError::Malformed)?,
        actors: actors.ok_or(CborError::Malformed)?,
        produced_by: produced_by.ok_or(CborError::Malformed)?,
        requires: requires.ok_or(CborError::Malformed)?,
        unknown,
    })
}

/// Reads a `u16` field.
fn read_u16(reader: &mut Reader<'_>) -> Result<u16, CborError> {
    u16::try_from(reader.uint()?).map_err(|_| CborError::LimitExceeded)
}

/// Reads a `u32` field.
fn read_u32(reader: &mut Reader<'_>) -> Result<u32, CborError> {
    u32::try_from(reader.uint()?).map_err(|_| CborError::LimitExceeded)
}

/// Decodes one actor record.
fn decode_actor(reader: &mut Reader<'_>) -> Result<ActorRecord, CborError> {
    let len = reader.map_len()?;
    let mut id = None;
    let mut name = None;
    let mut color = None;
    let mut next_counter = None;
    let mut previous = None;
    for _ in 0..len {
        match reader.key(&mut previous)? {
            "id" => {
                let raw = reader.uint()?;
                id = Some(ActorId::new(raw).ok_or(CborError::Malformed)?);
            }
            "name" => name = Some(String::from(reader.text()?)),
            "color" => color = Some(Color(read_u32(reader)?)),
            "next_counter" => next_counter = Some(reader.uint()?),
            _ => return Err(CborError::Malformed),
        }
    }
    Ok(ActorRecord {
        id: id.ok_or(CborError::Malformed)?,
        name,
        color,
        next_counter: next_counter.ok_or(CborError::Malformed)?,
    })
}

/// Decodes a lamport/actor stamp.
fn decode_stamp(reader: &mut Reader<'_>) -> Result<ObjStamp, CborError> {
    let len = reader.map_len()?;
    let mut lamport = None;
    let mut actor = None;
    let mut previous = None;
    for _ in 0..len {
        match reader.key(&mut previous)? {
            "lamport" => lamport = Some(reader.uint()?),
            "actor" => {
                let raw = reader.uint()?;
                actor = Some(ActorId::new(raw).ok_or(CborError::Malformed)?);
            }
            _ => return Err(CborError::Malformed),
        }
    }
    Ok(ObjStamp {
        lamport: lamport.ok_or(CborError::Malformed)?,
        actor: actor.ok_or(CborError::Malformed)?,
    })
}

/// Decodes one `[tx, lamport]` change reference.
fn decode_change_ref(reader: &mut Reader<'_>) -> Result<ChangeRef, CborError> {
    if reader.array_len()? != 2 {
        return Err(CborError::Malformed);
    }
    Ok(ChangeRef {
        tx: read_tx_id(reader)?,
        lamport: reader.uint()?,
    })
}

/// Decodes the object array.
fn decode_objects(reader: &mut Reader<'_>) -> Result<Vec<ObjectRecord>, CborError> {
    let len = reader.array_len()?;
    if len > MAX_OBJECTS {
        return Err(CborError::LimitExceeded);
    }
    let mut objects = Vec::with_capacity(len);
    for _ in 0..len {
        objects.push(decode_object(reader)?);
    }
    Ok(objects)
}

/// Decodes one object record.
fn decode_object(reader: &mut Reader<'_>) -> Result<ObjectRecord, CborError> {
    let len = reader.map_len()?;
    let mut id = None;
    let mut parent = None;
    let mut pos = None;
    let mut at = None;
    let mut transform = None;
    let mut bounds = None;
    let mut payload = None;
    let mut ext = BTreeMap::new();
    let mut unknown = Unknown::new();
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        match key {
            "id" => id = Some(read_object_id(reader)?),
            "parent" => parent = Some(read_obj_id(reader)?),
            "pos" => pos = Some(read_order_key(reader)?),
            "at" => at = Some(decode_stamp(reader)?),
            "transform" => transform = Some(decode_transform(reader)?),
            "bounds" => bounds = Some(decode_bounds(reader)?),
            "payload" => {
                let raw = reader.raw_value()?;
                payload = Some(decode_payload(raw)?);
            }
            "ext" => ext = decode_ext(reader)?,
            "unknown" => read_unknown_map(reader, &mut unknown)?,
            _ => {
                let raw = reader.raw_value()?;
                push_unknown(&mut unknown, key, raw)?;
            }
        }
    }
    Ok(ObjectRecord {
        id: id.ok_or(CborError::Malformed)?,
        parent: parent.ok_or(CborError::Malformed)?,
        pos: pos.ok_or(CborError::Malformed)?,
        at: at.ok_or(CborError::Malformed)?,
        transform: transform.ok_or(CborError::Malformed)?,
        bounds: bounds.ok_or(CborError::Malformed)?,
        payload: payload.ok_or(CborError::Malformed)?,
        ext,
        unknown,
    })
}

/// Decodes the plugin extension map.
fn decode_ext(reader: &mut Reader<'_>) -> Result<BTreeMap<PluginId, Vec<u8>>, CborError> {
    let len = reader.map_len()?;
    let mut ext = BTreeMap::new();
    let mut previous = None;
    for _ in 0..len {
        let namespace = PluginId::new(reader.key(&mut previous)?).ok_or(CborError::Malformed)?;
        let bytes = reader.bytes()?;
        if bytes.len() > MAX_OPAQUE_BYTES {
            return Err(CborError::LimitExceeded);
        }
        if ext.insert(namespace, bytes.to_vec()).is_some() {
            return Err(CborError::Malformed);
        }
    }
    Ok(ext)
}

/// Decodes the 24-byte transform.
fn decode_transform(reader: &mut Reader<'_>) -> Result<Mat2x3, CborError> {
    let bytes = reader.bytes()?;
    if bytes.len() != 24 {
        return Err(CborError::Malformed);
    }
    let mut coefficients = [0.0_f32; 6];
    for (index, coefficient) in coefficients.iter_mut().enumerate() {
        *coefficient = read_f32_le(&bytes[index * 4..index * 4 + 4])?;
    }
    Ok(Mat2x3::new(coefficients))
}

/// Decodes the 16-byte bounds.
fn decode_bounds(reader: &mut Reader<'_>) -> Result<Rect, CborError> {
    let bytes = reader.bytes()?;
    if bytes.len() != 16 {
        return Err(CborError::Malformed);
    }
    let mut values = [0.0_f32; 4];
    for (index, value) in values.iter_mut().enumerate() {
        *value = read_f32_le(&bytes[index * 4..index * 4 + 4])?;
    }
    if values[2] < 0.0 || values[3] < 0.0 {
        return Err(CborError::Malformed);
    }
    Ok(Rect {
        x: values[0],
        y: values[1],
        w: values[2],
        h: values[3],
    })
}

/// Reads one little-endian `f32` and canonicalises it.
fn read_f32_le(bytes: &[u8]) -> Result<f32, CborError> {
    let bytes: [u8; 4] = bytes.try_into().map_err(|_| CborError::Malformed)?;
    canonical_float(f32::from_le_bytes(bytes))
}

/// Decodes the 32-byte sample records.
fn decode_samples(reader: &mut Reader<'_>) -> Result<Vec<Sample>, CborError> {
    let bytes = reader.bytes()?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(CborError::LimitExceeded);
    }
    if bytes.len() % 32 != 0 {
        return Err(CborError::Malformed);
    }
    let mut samples = Vec::with_capacity(bytes.len() / 32);
    for chunk in bytes.as_chunks::<32>().0 {
        let reserved = read_f32_le(&chunk[20..24])?;
        if reserved != 0.0 {
            return Err(CborError::Malformed);
        }
        let t_micros =
            u64::from_le_bytes(chunk[24..32].try_into().map_err(|_| CborError::Malformed)?);
        samples.push(Sample::new(
            read_f32_le(&chunk[0..4])?,
            read_f32_le(&chunk[4..8])?,
            read_f32_le(&chunk[8..12])?,
            read_f32_le(&chunk[12..16])?,
            read_f32_le(&chunk[16..20])?,
            t_micros,
        ));
    }
    Ok(samples)
}

/// Decodes a payload, keeping an unknown variant whole.
fn decode_payload(raw: &[u8]) -> Result<Payload, CborError> {
    let entries = with_value(raw, entries)?;
    let kind = with_value(entry(&entries, "kind")?, Reader::text)?;
    match kind {
        "stroke" => {
            if raw.len() > MAX_PAYLOAD_BYTES {
                return Err(CborError::LimitExceeded);
            }
            decode_stroke(&entries)
        }
        "image" => {
            if raw.len() > MAX_PAYLOAD_BYTES {
                return Err(CborError::LimitExceeded);
            }
            decode_image(&entries)
        }
        "group" => {
            if raw.len() > MAX_PAYLOAD_BYTES {
                return Err(CborError::LimitExceeded);
            }
            decode_group(&entries)
        }
        "embedded" => {
            if raw.len() > MAX_PAYLOAD_BYTES {
                return Err(CborError::LimitExceeded);
            }
            decode_embedded(&entries)
        }
        "plugin" => {
            if raw.len() > MAX_PAYLOAD_BYTES {
                return Err(CborError::LimitExceeded);
            }
            decode_plugin(&entries)
        }
        "unavailable" => decode_unavailable(&entries),
        _ => Ok(Payload::Unavailable(UnavailablePayload {
            original_type: String::from(kind),
            original_bytes: raw.to_vec(),
            reason: UnavailableReason::UnknownType,
            unknown: Unknown::new(),
        })),
    }
}

/// Decodes a stroke payload.
fn decode_stroke(entries: &[(&str, &[u8])]) -> Result<Payload, CborError> {
    let brush = with_value(entry(entries, "brush")?, Reader::text)?;
    let seed = with_value(entry(entries, "seed")?, Reader::uint)?;
    let samples = with_value(entry(entries, "samples")?, decode_samples)?;
    let style = with_value(entry(entries, "style")?, decode_style)?;
    let unknown = unknown_from_entries(entries, &["kind", "brush", "seed", "samples", "style"])?;
    Ok(Payload::Stroke(StrokePayload {
        brush: parse_plugin_ref(brush)?,
        seed,
        samples,
        style,
        unknown,
    }))
}

/// Decodes a stroke style.
fn decode_style(reader: &mut Reader<'_>) -> Result<StrokeStyle, CborError> {
    let len = reader.map_len()?;
    let mut size = None;
    let mut color = None;
    let mut opacity = None;
    let mut extra = None;
    let mut previous = None;
    for _ in 0..len {
        match reader.key(&mut previous)? {
            "size" => size = Some(reader.float32()?),
            "color" => color = Some(Color(read_u32(reader)?)),
            "opacity" => opacity = Some(reader.float32()?),
            "extra" => {
                let bytes = reader.bytes()?;
                if bytes.len() > MAX_OPAQUE_BYTES {
                    return Err(CborError::LimitExceeded);
                }
                extra = Some(bytes.to_vec());
            }
            _ => return Err(CborError::Malformed),
        }
    }
    Ok(StrokeStyle {
        size: size.ok_or(CborError::Malformed)?,
        color: color.ok_or(CborError::Malformed)?,
        opacity: opacity.ok_or(CborError::Malformed)?,
        extra: extra.ok_or(CborError::Malformed)?,
    })
}

/// Decodes an image payload.
fn decode_image(entries: &[(&str, &[u8])]) -> Result<Payload, CborError> {
    let resource = read_resource_id_value(entry(entries, "resource")?)?;
    let natural = with_value(entry(entries, "natural")?, decode_natural)?;
    let sampling = decode_sampling_value(entry(entries, "sampling")?)?;
    let unknown = unknown_from_entries(entries, &["kind", "resource", "natural", "sampling"])?;
    Ok(Payload::Image(ImagePayload {
        resource,
        natural,
        sampling,
        unknown,
    }))
}

/// Decodes a group payload.
fn decode_group(entries: &[(&str, &[u8])]) -> Result<Payload, CborError> {
    Ok(Payload::Group(GroupPayload {
        unknown: unknown_from_entries(entries, &["kind"])?,
    }))
}

/// Decodes an embedded payload.
fn decode_embedded(entries: &[(&str, &[u8])]) -> Result<Payload, CborError> {
    let media_type = with_value(entry(entries, "media_type")?, Reader::text)?;
    let provider = entries
        .iter()
        .find(|(key, _)| *key == "provider")
        .map(|(_, raw)| with_value(raw, Reader::text))
        .transpose()?
        .map(parse_plugin_ref)
        .transpose()?;
    let resource = read_resource_id_value(entry(entries, "resource")?)?;
    let natural = with_value(entry(entries, "natural")?, decode_natural)?;
    let poster = entries
        .iter()
        .find(|(key, _)| *key == "poster")
        .map(|(_, raw)| read_resource_id_value(raw))
        .transpose()?;
    let settings = with_value(entry(entries, "settings")?, Reader::bytes)?;
    if settings.len() > MAX_OPAQUE_BYTES {
        return Err(CborError::LimitExceeded);
    }
    let unknown = unknown_from_entries(
        entries,
        &[
            "kind",
            "media_type",
            "provider",
            "resource",
            "natural",
            "poster",
            "settings",
        ],
    )?;
    Ok(Payload::Embedded(EmbeddedPayload {
        media_type: MediaType::new(media_type).ok_or(CborError::Malformed)?,
        provider,
        resource,
        natural,
        poster,
        settings: settings.to_vec(),
        unknown,
    }))
}

/// Decodes a plugin payload.
///
/// The `type_id` map is closed: an unknown key there is malformed rather than
/// silently dropped. A missing `provider` decodes to `None`.
fn decode_plugin(fields: &[(&str, &[u8])]) -> Result<Payload, CborError> {
    let type_id_entries = with_value(entry(fields, "type_id")?, entries)?;
    for (key, _) in &type_id_entries {
        if *key != "plugin" && *key != "name" {
            return Err(CborError::Malformed);
        }
    }
    let plugin = with_value(entry(&type_id_entries, "plugin")?, Reader::text)?;
    let name = with_value(entry(&type_id_entries, "name")?, Reader::text)?;
    if !is_valid_plugin_type_name(name) {
        return Err(CborError::Malformed);
    }
    let schema = with_value(entry(fields, "schema")?, read_u16)?;
    if schema == 0 {
        return Err(CborError::Malformed);
    }
    let provider = fields
        .iter()
        .find(|(key, _)| *key == "provider")
        .map(|(_, raw)| with_value(raw, Reader::text))
        .transpose()?
        .map(parse_plugin_ref)
        .transpose()?;
    let data = with_value(entry(fields, "data")?, Reader::bytes)?;
    if data.len() > MAX_PAYLOAD_BYTES {
        return Err(CborError::LimitExceeded);
    }
    let unknown = unknown_from_entries(fields, &["kind", "type_id", "schema", "provider", "data"])?;
    Ok(Payload::Plugin(PluginPayload {
        type_id: PluginTypeId {
            plugin: PluginId::new(plugin).ok_or(CborError::Malformed)?,
            name: String::from(name),
        },
        schema,
        provider,
        data: data.to_vec(),
        unknown,
    }))
}

/// Decodes an unavailable payload.
fn decode_unavailable(entries: &[(&str, &[u8])]) -> Result<Payload, CborError> {
    let original_type = String::from(with_value(entry(entries, "original_type")?, Reader::text)?);
    let original_bytes = with_value(entry(entries, "original_bytes")?, Reader::bytes)?.to_vec();
    let reason = decode_reason_value(entry(entries, "reason")?)?;
    let unknown = unknown_from_entries(
        entries,
        &["kind", "original_type", "original_bytes", "reason"],
    )?;
    Ok(Payload::Unavailable(UnavailablePayload {
        original_type,
        original_bytes,
        reason,
        unknown,
    }))
}

/// Reads a resource id from a raw value.
fn read_resource_id_value(raw: &[u8]) -> Result<ResourceId, CborError> {
    with_value(raw, read_resource_id)
}

/// Reads a natural size from a raw value.
fn decode_natural(reader: &mut Reader<'_>) -> Result<[u32; 2], CborError> {
    if reader.array_len()? != 2 {
        return Err(CborError::Malformed);
    }
    Ok([read_u32(reader)?, read_u32(reader)?])
}

/// Reads a sampling mode from a raw value.
fn decode_sampling_value(raw: &[u8]) -> Result<Sampling, CborError> {
    match with_value(raw, Reader::text)? {
        "nearest" => Ok(Sampling::Nearest),
        "linear" => Ok(Sampling::Linear),
        "mipmap" => Ok(Sampling::Mipmap),
        _ => Err(CborError::Malformed),
    }
}

/// Reads an unavailable reason from a raw value.
fn decode_reason_value(raw: &[u8]) -> Result<UnavailableReason, CborError> {
    match with_value(raw, Reader::text)? {
        "unknown-type" => Ok(UnavailableReason::UnknownType),
        "provider-missing" => Ok(UnavailableReason::ProviderMissing),
        "schema-mismatch" => Ok(UnavailableReason::SchemaMismatch),
        _ => Err(CborError::Malformed),
    }
}

/// Decodes the resource metadata array.
fn decode_resources(reader: &mut Reader<'_>) -> Result<Vec<ResourceMeta>, CborError> {
    let len = reader.array_len()?;
    if len > MAX_RESOURCES {
        return Err(CborError::LimitExceeded);
    }
    let mut resources = Vec::with_capacity(len);
    for _ in 0..len {
        resources.push(decode_resource(reader)?);
    }
    validate_resource_metas(&resources)?;
    Ok(resources)
}

/// Decodes one resource metadata record.
fn decode_resource(reader: &mut Reader<'_>) -> Result<ResourceMeta, CborError> {
    let len = reader.map_len()?;
    let mut id = None;
    let mut media_type = None;
    let mut size = None;
    let mut unknown = Unknown::new();
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        match key {
            "id" => id = Some(read_resource_id(reader)?),
            "media_type" => {
                media_type = Some(MediaType::new(reader.text()?).ok_or(CborError::Malformed)?);
            }
            "size" => size = Some(reader.uint()?),
            "unknown" => read_unknown_map(reader, &mut unknown)?,
            _ => {
                let raw = reader.raw_value()?;
                push_unknown(&mut unknown, key, raw)?;
            }
        }
    }
    Ok(ResourceMeta {
        id: id.ok_or(CborError::Malformed)?,
        media_type: media_type.ok_or(CborError::Malformed)?,
        size: size.ok_or(CborError::Malformed)?,
        unknown,
    })
}

/// Decodes the tombstone array.
fn decode_tombstones(reader: &mut Reader<'_>) -> Result<Vec<Tombstone>, CborError> {
    let len = reader.array_len()?;
    if len > MAX_OBJECTS {
        return Err(CborError::LimitExceeded);
    }
    let mut tombstones = Vec::with_capacity(len);
    for _ in 0..len {
        tombstones.push(decode_tombstone(reader)?);
    }
    Ok(tombstones)
}

/// Decodes one tombstone.
fn decode_tombstone(reader: &mut Reader<'_>) -> Result<Tombstone, CborError> {
    let len = reader.map_len()?;
    let mut id = None;
    let mut at = None;
    let mut previous = None;
    for _ in 0..len {
        match reader.key(&mut previous)? {
            "id" => id = Some(read_object_id(reader)?),
            "at" => at = Some(decode_stamp(reader)?),
            _ => return Err(CborError::Malformed),
        }
    }
    Ok(Tombstone {
        id: id.ok_or(CborError::Malformed)?,
        at: at.ok_or(CborError::Malformed)?,
    })
}

/// Decodes one change set.
///
/// # Errors
///
/// Returns [`CborError::LimitExceeded`] for input above
/// [`MAX_CHANGESET_BYTES`], [`CborError::Unsupported`] for a schema other than
/// [`CHANGESET_SCHEMA_V1`], and the same errors as [`decode_document`].
pub fn decode_change_set(bytes: &[u8]) -> Result<ChangeSet, CborError> {
    // `design/45 §5`: reject an oversized set before parsing anything.
    if bytes.len() > MAX_CHANGESET_BYTES {
        return Err(CborError::LimitExceeded);
    }
    cbor2::validate_slice(bytes).map_err(|_| CborError::Malformed)?;
    let mut reader = Reader::new(bytes);
    let len = reader.map_len()?;
    let mut schema = None;
    let mut doc = None;
    let mut tx = None;
    let mut lamport = None;
    let mut base = None;
    let mut start_op = None;
    let mut origin = None;
    let mut gesture = None;
    let mut pre = None;
    let mut ops = None;
    let mut unknown = Unknown::new();
    let mut previous = None;
    for _ in 0..len {
        let key = reader.key(&mut previous)?;
        match key {
            "schema" => schema = Some(read_u16(&mut reader)?),
            "doc" => doc = Some(read_document_id(&mut reader)?),
            "tx" => tx = Some(read_tx_id(&mut reader)?),
            "lamport" => lamport = Some(reader.uint()?),
            "base" => base = Some(decode_base(&mut reader)?),
            "start_op" => start_op = Some(reader.uint()?),
            "origin" => origin = Some(decode_origin(&mut reader)?),
            "gesture" => gesture = Some(read_tx_id(&mut reader)?),
            "pre" => pre = Some(decode_preconditions(&mut reader)?),
            "ops" => ops = Some(decode_ops(&mut reader)?),
            "unknown" => read_unknown_map(&mut reader, &mut unknown)?,
            _ => {
                let raw = reader.raw_value()?;
                push_unknown(&mut unknown, key, raw)?;
            }
        }
    }
    if !reader.done() {
        return Err(CborError::TrailingBytes);
    }
    let schema = schema.ok_or(CborError::Malformed)?;
    if schema != CHANGESET_SCHEMA_V1 {
        return Err(CborError::Unsupported);
    }
    Ok(ChangeSet {
        schema,
        doc: doc.ok_or(CborError::Malformed)?,
        tx: tx.ok_or(CborError::Malformed)?,
        lamport: lamport.ok_or(CborError::Malformed)?,
        base: base.ok_or(CborError::Malformed)?,
        start_op: start_op.ok_or(CborError::Malformed)?,
        origin: origin.ok_or(CborError::Malformed)?,
        gesture,
        pre: pre.ok_or(CborError::Malformed)?,
        ops: ops.ok_or(CborError::Malformed)?,
        unknown,
    })
}

/// Decodes the change-set base.
fn decode_base(reader: &mut Reader<'_>) -> Result<Base, CborError> {
    let len = reader.map_len()?;
    let mut rev = None;
    let mut deps = None;
    let mut previous = None;
    for _ in 0..len {
        match reader.key(&mut previous)? {
            "rev" => rev = Some(reader.uint()?),
            "deps" => {
                let count = reader.array_len()?;
                let mut changes = Vec::with_capacity(count);
                for _ in 0..count {
                    changes.push(decode_change_ref(reader)?);
                }
                deps = Some(changes);
            }
            _ => return Err(CborError::Malformed),
        }
    }
    Ok(Base {
        rev: rev.ok_or(CborError::Malformed)?,
        deps: deps.ok_or(CborError::Malformed)?,
    })
}

/// Decodes the change-set origin.
fn decode_origin(reader: &mut Reader<'_>) -> Result<Origin, CborError> {
    let entries = entries(reader)?;
    let kind = with_value(entry(&entries, "k")?, Reader::text)?;
    let origin = match kind {
        "user" => Origin::User,
        "plugin" => Origin::Plugin(
            PluginId::new(with_value(entry(&entries, "id")?, Reader::text)?)
                .ok_or(CborError::Malformed)?,
        ),
        "remote" => {
            let actor = with_value(entry(&entries, "actor")?, Reader::uint)?;
            Origin::Remote(ActorId::new(actor).ok_or(CborError::Malformed)?)
        }
        "replay" => Origin::Replay,
        "derived" => Origin::Derived,
        "undo" => Origin::Undo {
            of: with_value(entry(&entries, "of")?, tx_value)?,
        },
        "redo" => Origin::Redo {
            of: with_value(entry(&entries, "of")?, tx_value)?,
        },
        _ => return Err(CborError::Malformed),
    };
    Ok(origin)
}

/// Reads a transaction id from a reader.
fn tx_value(reader: &mut Reader<'_>) -> Result<TxId, CborError> {
    let bytes = reader.bytes()?;
    tx_from_bytes(bytes)
}

/// Decodes the precondition array.
fn decode_preconditions(reader: &mut Reader<'_>) -> Result<Vec<Precondition>, CborError> {
    let len = reader.array_len()?;
    if len > MAX_OPS {
        return Err(CborError::LimitExceeded);
    }
    let mut preconditions = Vec::with_capacity(len);
    for _ in 0..len {
        preconditions.push(decode_precondition(reader)?);
    }
    Ok(preconditions)
}

/// Decodes one precondition.
fn decode_precondition(reader: &mut Reader<'_>) -> Result<Precondition, CborError> {
    let entries = entries(reader)?;
    let kind = with_value(entry(&entries, "k")?, Reader::text)?;
    let precondition = match kind {
        "doc_rev" => Precondition::DocRev {
            rev: with_value(entry(&entries, "rev")?, Reader::uint)?,
        },
        "exists" => Precondition::Exists {
            id: with_value(entry(&entries, "id")?, read_object_id)?,
        },
        "absent" => Precondition::Absent {
            id: with_value(entry(&entries, "id")?, read_object_id)?,
        },
        "record_at" => {
            let actor = with_value(entry(&entries, "actor")?, Reader::uint)?;
            Precondition::RecordAt {
                id: with_value(entry(&entries, "id")?, read_object_id)?,
                lamport: with_value(entry(&entries, "lamport")?, Reader::uint)?,
                actor: ActorId::new(actor).ok_or(CborError::Malformed)?,
            }
        }
        "parent" => Precondition::Parent {
            id: with_value(entry(&entries, "id")?, read_object_id)?,
            parent: with_value(entry(&entries, "parent")?, read_obj_id)?,
        },
        _ => return Err(CborError::Malformed),
    };
    Ok(precondition)
}

/// Decodes the operation array.
fn decode_ops(reader: &mut Reader<'_>) -> Result<Vec<Op>, CborError> {
    let len = reader.array_len()?;
    if len > MAX_OPS {
        return Err(CborError::LimitExceeded);
    }
    let mut ops = Vec::with_capacity(len);
    for _ in 0..len {
        ops.push(decode_op(reader)?);
    }
    Ok(ops)
}

/// Decodes one operation.
fn decode_op(reader: &mut Reader<'_>) -> Result<Op, CborError> {
    let entries = entries(reader)?;
    let kind = with_value(entry(&entries, "k")?, Reader::text)?;
    let op = match kind {
        "add" => Op::Add {
            object: with_value(entry(&entries, "object")?, decode_object)?,
        },
        "remove" => Op::Remove {
            id: with_value(entry(&entries, "id")?, read_object_id)?,
        },
        "modify" => Op::Modify {
            id: with_value(entry(&entries, "id")?, read_object_id)?,
            patch: with_value(entry(&entries, "patch")?, decode_patch)?,
        },
        "move" => Op::Move {
            id: with_value(entry(&entries, "id")?, read_object_id)?,
            parent: with_value(entry(&entries, "parent")?, read_obj_id)?,
            pos: with_value(entry(&entries, "pos")?, read_order_key)?,
        },
        "ext" => {
            let id = with_value(entry(&entries, "id")?, read_object_id)?;
            let ns = PluginId::new(with_value(entry(&entries, "ns")?, Reader::text)?)
                .ok_or(CborError::Malformed)?;
            let before = optional_bytes(&entries, "before")?;
            let after = optional_bytes(&entries, "after")?;
            Op::Ext {
                id,
                ns,
                before,
                after,
            }
        }
        _ => return Err(CborError::Malformed),
    };
    Ok(op)
}

/// Reads an optional byte-string field with its size limit.
fn optional_bytes(entries: &[(&str, &[u8])], key: &str) -> Result<Option<Vec<u8>>, CborError> {
    entries
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, raw)| {
            let bytes = with_value(raw, Reader::bytes)?;
            if bytes.len() > MAX_OPAQUE_BYTES {
                return Err(CborError::LimitExceeded);
            }
            Ok(bytes.to_vec())
        })
        .transpose()
}

/// Decodes a field patch.
fn decode_patch(reader: &mut Reader<'_>) -> Result<Patch, CborError> {
    let entries = entries(reader)?;
    let mut fields = Vec::with_capacity(entries.len());
    for (key, raw) in &entries {
        let field = match *key {
            "transform" => FieldPatch::Transform(with_value(raw, decode_transform)?),
            "bounds" => FieldPatch::Bounds(with_value(raw, decode_bounds)?),
            "pos" => FieldPatch::Pos(with_value(raw, read_order_key)?),
            "stroke_style" => FieldPatch::StrokeStyle(with_value(raw, decode_style)?),
            "payload" => FieldPatch::Payload(with_value(raw, decode_payload_patch)?),
            _ => return Err(CborError::Malformed),
        };
        fields.push(field);
    }
    let patch = Patch { fields };
    patch.validate().map_err(|error| match error {
        ErrorCode::LimitExceeded => CborError::LimitExceeded,
        _ => CborError::Malformed,
    })?;
    Ok(patch)
}

/// Decodes a payload patch.
fn decode_payload_patch(reader: &mut Reader<'_>) -> Result<PayloadPatch, CborError> {
    let entries = entries(reader)?;
    let kind = with_value(entry(&entries, "k")?, Reader::text)?;
    let patch = match kind {
        "stroke-samples" => {
            let mode = match with_value(entry(&entries, "mode")?, Reader::text)? {
                "append" => SampleMode::Append,
                "replace" => SampleMode::Replace,
                _ => return Err(CborError::Malformed),
            };
            PayloadPatch::StrokeSamples {
                samples: with_value(entry(&entries, "samples")?, decode_samples)?,
                mode,
            }
        }
        "image-sampling" => {
            PayloadPatch::ImageSampling(decode_sampling_value(entry(&entries, "sampling")?)?)
        }
        "embedded-settings" => {
            let settings = with_value(entry(&entries, "settings")?, Reader::bytes)?;
            if settings.len() > MAX_OPAQUE_BYTES {
                return Err(CborError::LimitExceeded);
            }
            PayloadPatch::EmbeddedSettings(settings.to_vec())
        }
        _ => return Err(CborError::Malformed),
    };
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use super::{
        CborError, MAX_DEPTH, MAX_OBJECTS, Reader, decode_bounds, decode_embedded, decode_ext,
        decode_objects, decode_ops, decode_patch, decode_payload, decode_payload_patch,
        decode_plugin, decode_preconditions, decode_reason_value, decode_resources, decode_samples,
        decode_sampling_value, decode_style, decode_tombstones, entries, f16_to_f32,
        optional_bytes, push_unknown, read_unknown_map,
    };
    use crate::Unknown;
    use crate::changeset::{MAX_OPS, Op};
    use crate::document::{Payload, UnavailableReason};
    use crate::geometry::Sampling;
    use crate::id::{ActorId, ObjId};
    use crate::patch::{FieldPatch, PayloadPatch, SampleMode};
    use crate::{
        DecodedDocument, DocumentHeader, DocumentId, MAX_OPAQUE_BYTES, MAX_PAYLOAD_BYTES,
        MAX_RESOURCE_BYTES, MediaType, ResourceId, decode_document, encode_document,
    };

    #[test]
    fn shortest_integer_forms_decode() {
        let mut reader = Reader::new(&[0x18, 0x18]);
        assert_eq!(reader.uint().expect("24"), 24);
        assert!(reader.done());
    }

    #[test]
    fn non_shortest_integers_are_rejected() {
        let mut reader = Reader::new(&[0x18, 0x17]);
        assert_eq!(reader.uint(), Err(CborError::Malformed));
        let mut reader = Reader::new(&[0x19, 0x00, 0xff]);
        assert_eq!(reader.uint(), Err(CborError::Malformed));
    }

    #[test]
    fn indefinite_lengths_are_rejected() {
        let mut reader = Reader::new(&[0x9f, 0xff]);
        assert_eq!(reader.array_len(), Err(CborError::Malformed));
        let mut reader = Reader::new(&[0x5f, 0xff]);
        assert!(reader.bytes().is_err());
    }

    #[test]
    fn canonical_floats_decode_from_f16_and_f32() {
        let mut reader = Reader::new(&[0xf9, 0x3e, 0x00]);
        assert_eq!(reader.float32().expect("1.5"), 1.5);
        let mut reader = Reader::new(&[0xfa, 0x47, 0xc3, 0x50, 0x00]);
        assert_eq!(reader.float32().expect("100000"), 100_000.0);
    }

    #[test]
    fn f32_that_fits_f16_is_non_canonical() {
        // 1.5 as an `f32` (0xfa 0x3fc00000); the canonical form is `f16`.
        let mut reader = Reader::new(&[0xfa, 0x3f, 0xc0, 0x00, 0x00]);
        assert_eq!(reader.float32(), Err(CborError::NonCanonical));
    }

    #[test]
    fn f64_that_fits_f32_is_non_canonical() {
        // 1.5 as an `f64` (0xfb 0x3ff8000000000000); the canonical form is `f16`.
        let mut reader = Reader::new(&[0xfb, 0x3f, 0xf8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(reader.float32(), Err(CborError::NonCanonical));
    }

    #[test]
    fn f64_outside_the_f32_range_is_malformed() {
        // `1.0 + 2^-52` is not representable as `f32`.
        let mut reader = Reader::new(&[0xfb, 0x3f, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01]);
        assert_eq!(reader.float32(), Err(CborError::Malformed));
    }

    #[test]
    fn unsorted_map_keys_are_rejected() {
        // {"b": 1, "a": 2}
        let mut reader = Reader::new(&[0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02]);
        assert_eq!(entries(&mut reader), Err(CborError::NonCanonical));
    }

    #[test]
    fn duplicate_map_keys_are_rejected() {
        // {"a": 1, "a": 2}
        let mut reader = Reader::new(&[0xa2, 0x61, b'a', 0x01, 0x61, b'a', 0x02]);
        assert_eq!(entries(&mut reader), Err(CborError::NonCanonical));
    }

    #[test]
    fn unsorted_unknown_map_keys_are_rejected() {
        // {"unknown": {"b": 1, "a": 2}}
        let raw = [0xa2, 0x61, b'b', 0x01, 0x61, b'a', 0x02];
        let mut unknown = alloc::vec::Vec::new();
        let mut reader = Reader::new(&raw);
        assert_eq!(
            read_unknown_map(&mut reader, &mut unknown),
            Err(CborError::NonCanonical)
        );
    }

    #[test]
    fn nan_and_infinity_are_rejected() {
        let mut reader = Reader::new(&[0xf9, 0x7e, 0x00]);
        assert_eq!(reader.float32(), Err(CborError::NonFiniteFloat));
        let mut reader = Reader::new(&[0xf9, 0x7c, 0x00]);
        assert_eq!(reader.float32(), Err(CborError::NonFiniteFloat));
    }

    #[test]
    fn negative_zero_is_normalised() {
        let mut reader = Reader::new(&[0xf9, 0x80, 0x00]);
        assert_eq!(reader.float32().expect("zero").to_bits(), 0.0_f32.to_bits());
    }

    #[test]
    fn f16_subnormals_convert() {
        assert_eq!(f16_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(f16_to_f32(0x0400), 6.103_515_6e-5);
    }

    #[test]
    fn trailing_bytes_are_reported() {
        let mut reader = Reader::new(&[0x01, 0x02]);
        assert_eq!(reader.uint().expect("1"), 1);
        assert!(!reader.done());
    }
    fn cbor_head(major: u8, value: u64) -> alloc::vec::Vec<u8> {
        let prefix = major << 5;
        let mut out = alloc::vec::Vec::new();
        if value < 24 {
            out.push(prefix | u8::try_from(value).expect("small value"));
        } else if value <= 0xff {
            out.push(prefix | 0x18);
            out.push(u8::try_from(value).expect("u8"));
        } else if value <= 0xffff {
            out.push(prefix | 0x19);
            out.extend_from_slice(&u16::try_from(value).expect("u16").to_be_bytes());
        } else {
            out.push(prefix | 0x1a);
            out.extend_from_slice(&u32::try_from(value).expect("u32").to_be_bytes());
        }
        out
    }

    fn cbor_text(text: &str) -> alloc::vec::Vec<u8> {
        let mut out = cbor_head(3, text.len() as u64);
        out.extend_from_slice(text.as_bytes());
        out
    }

    fn cbor_bytes32(bytes: &[u8; 32]) -> alloc::vec::Vec<u8> {
        let mut out = cbor_head(2, 32);
        out.extend_from_slice(bytes);
        out
    }

    fn resource_entry(id: &[u8; 32], media: &str, size: u64) -> alloc::vec::Vec<u8> {
        // Canonical key order by encoded key bytes: id, size, media_type.
        let mut out = cbor_head(5, 3);
        out.extend_from_slice(&cbor_text("id"));
        out.extend_from_slice(&cbor_bytes32(id));
        out.extend_from_slice(&cbor_text("size"));
        out.extend_from_slice(&cbor_head(0, size));
        out.extend_from_slice(&cbor_text("media_type"));
        out.extend_from_slice(&cbor_text(media));
        out
    }

    fn resource_array(entries: &[alloc::vec::Vec<u8>]) -> alloc::vec::Vec<u8> {
        let mut out = cbor_head(4, entries.len() as u64);
        for entry in entries {
            out.extend_from_slice(entry);
        }
        out
    }

    fn baseline_document() -> alloc::vec::Vec<u8> {
        let document = DecodedDocument {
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
            resources: alloc::vec::Vec::new(),
            unknown: alloc::vec::Vec::new(),
        };
        encode_document(&document).expect("empty document encodes")
    }

    fn with_resources(array: &[u8]) -> alloc::vec::Vec<u8> {
        let baseline = baseline_document();
        let key = [0x69, b'r', b'e', b's', b'o', b'u', b'r', b'c', b'e', b's'];
        let index = baseline
            .windows(key.len())
            .position(|window| window == key)
            .expect("resources key");
        let value = index + key.len();
        assert_eq!(baseline[value], 0x80, "empty resources array");
        let mut out = baseline[..value].to_vec();
        out.extend_from_slice(array);
        out.extend_from_slice(&baseline[value + 1..]);
        out
    }

    fn id(seed: u32) -> [u8; 32] {
        let mut bytes = [0_u8; 32];
        bytes[..4].copy_from_slice(&seed.to_le_bytes());
        bytes
    }

    fn cbor_bytes(len: usize, fill: u8) -> alloc::vec::Vec<u8> {
        let mut out = cbor_head(2, u64::try_from(len).expect("len fits"));
        out.resize(out.len() + len, fill);
        out
    }

    fn map_bytes(entries: &[(&str, alloc::vec::Vec<u8>)]) -> alloc::vec::Vec<u8> {
        let mut encoded: alloc::vec::Vec<(alloc::vec::Vec<u8>, alloc::vec::Vec<u8>)> = entries
            .iter()
            .map(|(key, value)| (cbor_text(key), value.clone()))
            .collect();
        encoded.sort_by(|left, right| left.0.cmp(&right.0));
        let mut out = cbor_head(5, u64::try_from(encoded.len()).expect("len fits"));
        for (key, value) in encoded {
            out.extend_from_slice(&key);
            out.extend_from_slice(&value);
        }
        out
    }

    fn exact_payload(
        kind: &'static str,
        fields: &[(&'static str, alloc::vec::Vec<u8>)],
    ) -> alloc::vec::Vec<u8> {
        let mut entries: alloc::vec::Vec<(&'static str, alloc::vec::Vec<u8>)> =
            alloc::vec![("kind", cbor_text(kind))];
        for (key, value) in fields {
            entries.push((*key, value.clone()));
        }
        entries.push(("padding", cbor_bytes(70_000, 0)));
        let probe = map_bytes(&entries);
        let overhead = probe.len() - 70_000;
        let _ = entries.pop();
        let pad_len = MAX_PAYLOAD_BYTES - overhead;
        assert!(pad_len > 65_535, "same bstr width as the probe");
        entries.push(("padding", cbor_bytes(pad_len, 0)));
        let out = map_bytes(&entries);
        assert_eq!(out.len(), MAX_PAYLOAD_BYTES);
        out
    }

    fn style_bytes() -> alloc::vec::Vec<u8> {
        map_bytes(&[
            ("size", alloc::vec![0xf9, 0x3c, 0x00]),
            ("color", alloc::vec![0x00]),
            ("opacity", alloc::vec![0xf9, 0x3c, 0x00]),
            ("extra", alloc::vec![0x40]),
        ])
    }

    fn natural_bytes() -> alloc::vec::Vec<u8> {
        let mut out = cbor_head(4, 2);
        out.extend_from_slice(&cbor_head(0, 1));
        out.extend_from_slice(&cbor_head(0, 1));
        out
    }

    fn plugin_type_bytes() -> alloc::vec::Vec<u8> {
        map_bytes(&[
            ("plugin", cbor_text("com.example.widgets")),
            ("name", cbor_text("chart.bar")),
        ])
    }

    fn bounds_value(width: f32, height: f32) -> alloc::vec::Vec<u8> {
        let mut payload = alloc::vec::Vec::new();
        for value in [0.0_f32, 0.0, width, height] {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        let mut out = cbor_head(2, 16);
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn resource_format_limits_enforced_in_codec() {
        let baseline = baseline_document();
        decode_document(&baseline).expect("baseline decodes");

        let oversized = with_resources(&resource_array(&[resource_entry(
            &id(1),
            "image/png",
            MAX_RESOURCE_BYTES + 1,
        )]));
        assert_eq!(decode_document(&oversized), Err(CborError::LimitExceeded));

        let zero = with_resources(&resource_array(&[resource_entry(&id(1), "image/png", 0)]));
        assert_eq!(decode_document(&zero), Err(CborError::Malformed));

        let huge_entries: alloc::vec::Vec<alloc::vec::Vec<u8>> = (1..=5)
            .map(|seed| resource_entry(&id(seed), "image/png", MAX_RESOURCE_BYTES))
            .collect();
        assert_eq!(
            decode_document(&with_resources(&resource_array(&huge_entries))),
            Err(CborError::LimitExceeded)
        );

        // 4097 declared entries are rejected before reading an element.
        let mut many_entries = cbor_head(4, 4097);
        many_entries.extend(core::iter::repeat_n(0xf6, 4097));
        let many = with_resources(&many_entries);
        assert_eq!(decode_document(&many), Err(CborError::LimitExceeded));

        // Duplicate metadata ids are malformed.
        let duplicate = with_resources(&resource_array(&[
            resource_entry(&id(1), "image/png", 4),
            resource_entry(&id(1), "image/png", 4),
        ]));
        assert_eq!(decode_document(&duplicate), Err(CborError::Malformed));

        // An invalid media type is malformed.
        let bad_media = with_resources(&resource_array(&[resource_entry(&id(1), "Bad/Type", 4)]));
        assert_eq!(decode_document(&bad_media), Err(CborError::Malformed));

        // Exactly 8 GiB across four resources is inside the cap.
        let exact_entries: alloc::vec::Vec<alloc::vec::Vec<u8>> = (1..=4)
            .map(|seed| resource_entry(&id(seed), "image/png", MAX_RESOURCE_BYTES))
            .collect();
        assert!(decode_document(&with_resources(&resource_array(&exact_entries))).is_ok());
    }

    #[test]
    fn resource_codec_validates_id_and_size() {
        let valid = with_resources(&resource_array(&[resource_entry(&id(1), "image/png", 7)]));
        let decoded = decode_document(&valid).expect("valid metadata decodes");
        assert_eq!(decoded.resources.len(), 1);
        assert_eq!(decoded.resources[0].id, ResourceId::new(id(1)));
        assert_eq!(
            decoded.resources[0].media_type,
            MediaType::new("image/png").expect("valid")
        );
        assert_eq!(decoded.resources[0].size, 7);

        let duplicate = with_resources(&resource_array(&[
            resource_entry(&id(2), "image/png", 4),
            resource_entry(&id(2), "image/png", 4),
        ]));
        assert_eq!(decode_document(&duplicate), Err(CborError::Malformed));

        let zero = with_resources(&resource_array(&[resource_entry(&id(3), "image/png", 0)]));
        assert_eq!(decode_document(&zero), Err(CborError::Malformed));

        let oversized = with_resources(&resource_array(&[resource_entry(
            &id(4),
            "image/png",
            MAX_RESOURCE_BYTES + 1,
        )]));
        assert_eq!(decode_document(&oversized), Err(CborError::LimitExceeded));
    }

    #[test]
    fn f16_to_f32_covers_signs_subnormals_and_specials() {
        assert_eq!(f16_to_f32(0x3e00).to_bits(), 0x3fc0_0000);
        assert_eq!(f16_to_f32(0xbe00).to_bits(), 0xbfc0_0000);
        assert_eq!(f16_to_f32(0x0001).to_bits(), 0x3380_0000);
        assert_eq!(f16_to_f32(0x8001).to_bits(), 0xb380_0000);
        assert_eq!(f16_to_f32(0x7e00).to_bits(), 0x7fc0_0000);
        assert_eq!(f16_to_f32(0xfe00).to_bits(), 0xffc0_0000);
        assert_eq!(f16_to_f32(0x7bff).to_bits(), 0x477f_e000);
    }

    #[test]
    fn reader_remaining_tracks_position_and_bounds_map_len() {
        let mut reader = Reader::new(&[0x00, 0x01, 0x02]);
        assert_eq!(reader.remaining(), 3);
        let _ = reader.take(1).expect("take one");
        assert_eq!(reader.remaining(), 2);

        let mut exact = Reader::new(&[0xa1, 0x01]);
        assert_eq!(exact.map_len(), Ok(1));
        let mut too_many = Reader::new(&[0xa2, 0x01]);
        assert_eq!(too_many.map_len(), Err(CborError::Malformed));
    }

    #[test]
    fn skip_value_enforces_the_depth_limit_exactly() {
        let mut allowed = Reader::new(&[0x00]);
        assert_eq!(allowed.skip_value(MAX_DEPTH), Ok(()));
        let mut rejected = Reader::new(&[0x00]);
        assert_eq!(
            rejected.skip_value(MAX_DEPTH + 1),
            Err(CborError::LimitExceeded)
        );

        let mut arrays = alloc::vec![0x81_u8; 65];
        arrays.push(0x00);
        assert_eq!(
            Reader::new(&arrays).skip_value(0),
            Err(CborError::LimitExceeded)
        );
        let mut arrays_ok = alloc::vec![0x81_u8; 64];
        arrays_ok.push(0x00);
        assert_eq!(Reader::new(&arrays_ok).skip_value(0), Ok(()));

        let mut maps = alloc::vec::Vec::new();
        for _ in 0..65 {
            maps.extend_from_slice(&[0xa1, 0x01]);
        }
        maps.push(0x00);
        assert_eq!(
            Reader::new(&maps).skip_value(0),
            Err(CborError::LimitExceeded)
        );

        let mut tags = alloc::vec![0xc0_u8; 65];
        tags.push(0x00);
        assert_eq!(
            Reader::new(&tags).skip_value(0),
            Err(CborError::LimitExceeded)
        );
        let mut tags_ok = alloc::vec![0xc0_u8; 64];
        tags_ok.push(0x00);
        assert_eq!(Reader::new(&tags_ok).skip_value(0), Ok(()));
    }

    #[test]
    fn skip_value_accepts_exact_map_remaining_and_skips_tags_and_f64() {
        let mut map = Reader::new(&[0xa1, 0x01, 0x02]);
        assert_eq!(map.skip_value(0), Ok(()));
        assert!(map.done());

        let mut tag = Reader::new(&[0xc0, 0x00]);
        assert_eq!(tag.skip_value(0), Ok(()));
        assert!(tag.done());

        let mut f64 = Reader::new(&[0xfb, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(f64.skip_value(0), Ok(()));
        assert!(f64.done());
    }

    #[test]
    fn push_unknown_accepts_distinct_keys_and_rejects_duplicates() {
        let mut unknown = Unknown::new();
        assert_eq!(push_unknown(&mut unknown, "b", &[0x01]), Ok(()));
        assert_eq!(push_unknown(&mut unknown, "a", &[0x02]), Ok(()));
        assert_eq!(unknown.len(), 2);
        assert_eq!(
            push_unknown(&mut unknown, "a", &[0x03]),
            Err(CborError::Malformed)
        );
    }

    #[test]
    fn decode_objects_and_tombstones_enforce_the_object_count_limit() {
        let mut array = cbor_head(4, u64::try_from(MAX_OBJECTS).expect("limit fits"));
        array.resize(array.len() + MAX_OBJECTS, 0);
        // At the limit the count check passes and the first item fails to
        // parse; one more would be rejected before parsing.
        assert_eq!(
            decode_objects(&mut Reader::new(&array)),
            Err(CborError::Malformed)
        );
        assert_eq!(
            decode_tombstones(&mut Reader::new(&array)),
            Err(CborError::Malformed)
        );

        let mut over = cbor_head(4, u64::try_from(MAX_OBJECTS + 1).expect("limit fits"));
        over.resize(over.len() + MAX_OBJECTS + 1, 0);
        assert_eq!(
            decode_objects(&mut Reader::new(&over)),
            Err(CborError::LimitExceeded)
        );
        assert_eq!(
            decode_tombstones(&mut Reader::new(&over)),
            Err(CborError::LimitExceeded)
        );
    }

    #[test]
    fn decode_ext_accepts_exactly_four_kib_per_namespace() {
        let value = cbor_bytes(MAX_OPAQUE_BYTES, 0);
        let mut map = cbor_head(5, 1);
        map.extend_from_slice(&cbor_text("com.example.plugin"));
        map.extend_from_slice(&value);
        let ext = decode_ext(&mut Reader::new(&map)).expect("exact limit decodes");
        assert_eq!(ext.len(), 1);
        assert_eq!(
            ext.values().next().map(alloc::vec::Vec::len),
            Some(MAX_OPAQUE_BYTES)
        );
    }

    #[test]
    fn decode_bounds_rejects_either_negative_dimension() {
        let negative_width = bounds_value(-1.0, 1.0);
        assert_eq!(
            decode_bounds(&mut Reader::new(&negative_width)),
            Err(CborError::Malformed)
        );
        let negative_height = bounds_value(1.0, -1.0);
        assert_eq!(
            decode_bounds(&mut Reader::new(&negative_height)),
            Err(CborError::Malformed)
        );
    }

    #[test]
    fn decode_samples_accepts_exactly_one_megabyte() {
        let bytes = cbor_bytes(MAX_PAYLOAD_BYTES, 0);
        let mut reader = Reader::new(&bytes);
        let samples = decode_samples(&mut reader).expect("exact limit decodes");
        assert_eq!(samples.len(), 32_768);
        assert!(reader.done());
    }

    #[test]
    fn decode_payload_enforces_the_limit_for_each_known_kind() {
        let stroke = exact_payload(
            "stroke",
            &[
                ("brush", cbor_text("com.example.brush@1.0.0")),
                ("seed", alloc::vec![0x00]),
                ("samples", cbor_bytes(0, 0)),
                ("style", style_bytes()),
            ],
        );
        match decode_payload(&stroke) {
            Ok(Payload::Stroke(_)) => {}
            other => panic!("unexpected stroke decode: {other:?}"),
        }

        let image = exact_payload(
            "image",
            &[
                ("resource", cbor_bytes32(&[1; 32])),
                ("natural", natural_bytes()),
                ("sampling", cbor_text("linear")),
            ],
        );
        match decode_payload(&image) {
            Ok(Payload::Image(_)) => {}
            other => panic!("unexpected image decode: {other:?}"),
        }

        let group = exact_payload("group", &[]);
        match decode_payload(&group) {
            Ok(Payload::Group(_)) => {}
            other => panic!("unexpected group decode: {other:?}"),
        }

        let embedded = exact_payload(
            "embedded",
            &[
                ("media_type", cbor_text("application/pdf")),
                ("resource", cbor_bytes32(&[1; 32])),
                ("natural", natural_bytes()),
                ("settings", cbor_bytes(0, 0)),
            ],
        );
        match decode_payload(&embedded) {
            Ok(Payload::Embedded(_)) => {}
            other => panic!("unexpected embedded decode: {other:?}"),
        }

        let plugin = exact_payload(
            "plugin",
            &[
                ("type_id", plugin_type_bytes()),
                ("schema", alloc::vec![0x01]),
                ("data", cbor_bytes(0, 0)),
            ],
        );
        match decode_payload(&plugin) {
            Ok(Payload::Plugin(_)) => {}
            other => panic!("unexpected plugin decode: {other:?}"),
        }
    }

    #[test]
    fn decode_style_accepts_exactly_four_kib_of_extra() {
        let style_map = map_bytes(&[
            ("size", alloc::vec![0xf9, 0x3c, 0x00]),
            ("color", alloc::vec![0x00]),
            ("opacity", alloc::vec![0xf9, 0x3c, 0x00]),
            ("extra", cbor_bytes(MAX_OPAQUE_BYTES, 0)),
        ]);
        let style = decode_style(&mut Reader::new(&style_map)).expect("exact limit decodes");
        assert_eq!(style.extra.len(), MAX_OPAQUE_BYTES);
    }

    #[test]
    fn decode_embedded_accepts_exactly_four_kib_of_settings() {
        let media_type = cbor_text("application/pdf");
        let resource = cbor_bytes32(&[1; 32]);
        let natural = natural_bytes();
        let settings = cbor_bytes(MAX_OPAQUE_BYTES, 0);
        let fields = [
            ("media_type", media_type.as_slice()),
            ("resource", resource.as_slice()),
            ("natural", natural.as_slice()),
            ("settings", settings.as_slice()),
        ];
        match decode_embedded(&fields) {
            Ok(Payload::Embedded(embedded)) => {
                assert_eq!(embedded.settings.len(), MAX_OPAQUE_BYTES);
            }
            other => panic!("unexpected embedded decode: {other:?}"),
        }
    }

    #[test]
    fn decode_plugin_accepts_exactly_one_megabyte_of_data() {
        let type_id = plugin_type_bytes();
        let schema = alloc::vec![0x01];
        let data = cbor_bytes(MAX_PAYLOAD_BYTES, 0);
        let fields = [
            ("type_id", type_id.as_slice()),
            ("schema", schema.as_slice()),
            ("data", data.as_slice()),
        ];
        match decode_plugin(&fields) {
            Ok(Payload::Plugin(plugin)) => {
                assert_eq!(plugin.data.len(), MAX_PAYLOAD_BYTES);
            }
            other => panic!("unexpected plugin decode: {other:?}"),
        }
    }

    #[test]
    fn sampling_and_reason_values_decode_every_variant() {
        for (text, expected) in [
            ("nearest", Sampling::Nearest),
            ("linear", Sampling::Linear),
            ("mipmap", Sampling::Mipmap),
        ] {
            let raw = cbor_text(text);
            assert_eq!(decode_sampling_value(&raw), Ok(expected), "{text}");
        }
        let invalid = cbor_text("bilinear");
        assert_eq!(decode_sampling_value(&invalid), Err(CborError::Malformed));

        for (text, expected) in [
            ("unknown-type", UnavailableReason::UnknownType),
            ("provider-missing", UnavailableReason::ProviderMissing),
            ("schema-mismatch", UnavailableReason::SchemaMismatch),
        ] {
            let raw = cbor_text(text);
            assert_eq!(decode_reason_value(&raw), Ok(expected), "{text}");
        }
        let invalid = cbor_text("other");
        assert_eq!(decode_reason_value(&invalid), Err(CborError::Malformed));
    }

    #[test]
    fn decode_resources_accepts_exactly_the_resource_limit() {
        let entries: alloc::vec::Vec<alloc::vec::Vec<u8>> = (0..4096_u32)
            .map(|seed| resource_entry(&id(seed), "image/png", 1))
            .collect();
        let bytes = resource_array(&entries);
        let resources = decode_resources(&mut Reader::new(&bytes)).expect("4096 decode");
        assert_eq!(resources.len(), 4096);
        assert_eq!(resources[4095].id, ResourceId::new(id(4095)));
    }

    #[test]
    fn decode_preconditions_accepts_exactly_max_ops() {
        let mut precondition = cbor_head(5, 2);
        precondition.extend_from_slice(&cbor_text("k"));
        precondition.extend_from_slice(&cbor_text("doc_rev"));
        precondition.extend_from_slice(&cbor_text("rev"));
        precondition.push(0x00);
        let mut bytes = cbor_head(4, u64::try_from(MAX_OPS).expect("ops fit"));
        for _ in 0..MAX_OPS {
            bytes.extend_from_slice(&precondition);
        }
        let pre = decode_preconditions(&mut Reader::new(&bytes)).expect("4096 decode");
        assert_eq!(pre.len(), MAX_OPS);
        assert_eq!(pre[0], crate::changeset::Precondition::DocRev { rev: 0 });
    }

    #[test]
    fn decode_ops_accepts_exactly_max_ops() {
        let mut id_bytes = [0_u8; 16];
        id_bytes[..8].copy_from_slice(&1_u64.to_be_bytes());
        id_bytes[8..].copy_from_slice(&2_u64.to_be_bytes());
        let mut op = cbor_head(5, 2);
        op.extend_from_slice(&cbor_text("k"));
        op.extend_from_slice(&cbor_text("remove"));
        op.extend_from_slice(&cbor_text("id"));
        op.extend_from_slice(&cbor_head(2, 16));
        op.extend_from_slice(&id_bytes);
        let mut bytes = cbor_head(4, u64::try_from(MAX_OPS).expect("ops fit"));
        for _ in 0..MAX_OPS {
            bytes.extend_from_slice(&op);
        }
        let ops = decode_ops(&mut Reader::new(&bytes)).expect("4096 decode");
        assert_eq!(ops.len(), MAX_OPS);
        assert_eq!(
            ops[0],
            Op::Remove {
                id: ObjId::new(ActorId::new(1).expect("valid actor"), 2).expect("valid object id"),
            }
        );
    }

    #[test]
    fn optional_bytes_accepts_exactly_four_kib() {
        let value = cbor_bytes(MAX_OPAQUE_BYTES, 0);
        let entries = [("before", value.as_slice())];
        let decoded = optional_bytes(&entries, "before").expect("exact limit decodes");
        assert_eq!(decoded.map(|bytes| bytes.len()), Some(MAX_OPAQUE_BYTES));
        assert_eq!(optional_bytes(&entries, "after"), Ok(None));
    }

    #[test]
    fn decode_patch_reads_all_field_variants() {
        let payload = map_bytes(&[
            ("k", cbor_text("image-sampling")),
            ("sampling", cbor_text("nearest")),
        ]);
        let mut transform = cbor_head(2, 24);
        for value in [1.0_f32, 0.0, 0.0, 0.0, 1.0, 0.0] {
            transform.extend_from_slice(&value.to_le_bytes());
        }
        let patch_map = map_bytes(&[
            ("pos", cbor_text("V")),
            ("bounds", bounds_value(2.0, 3.0)),
            ("payload", payload),
            ("transform", transform),
            ("stroke_style", style_bytes()),
        ]);
        let patch = decode_patch(&mut Reader::new(&patch_map)).expect("all fields decode");
        assert_eq!(patch.fields.len(), 5);
        assert!(matches!(&patch.fields[0], FieldPatch::Pos(_)));
        assert!(matches!(&patch.fields[1], FieldPatch::Bounds(_)));
        assert!(matches!(
            &patch.fields[2],
            FieldPatch::Payload(PayloadPatch::ImageSampling(Sampling::Nearest))
        ));
        assert!(matches!(&patch.fields[3], FieldPatch::Transform(_)));
        assert!(matches!(&patch.fields[4], FieldPatch::StrokeStyle(_)));
    }

    #[test]
    fn decode_patch_maps_validation_limit_to_limit_exceeded() {
        let mut payload_patch = cbor_head(5, 3);
        payload_patch.extend_from_slice(&cbor_text("k"));
        payload_patch.extend_from_slice(&cbor_text("stroke-samples"));
        payload_patch.extend_from_slice(&cbor_text("mode"));
        payload_patch.extend_from_slice(&cbor_text("append"));
        payload_patch.extend_from_slice(&cbor_text("samples"));
        payload_patch.extend_from_slice(&cbor_bytes(MAX_PAYLOAD_BYTES, 0));
        let mut patch_map = cbor_head(5, 1);
        patch_map.extend_from_slice(&cbor_text("payload"));
        patch_map.extend_from_slice(&payload_patch);
        assert_eq!(
            decode_patch(&mut Reader::new(&patch_map)),
            Err(CborError::LimitExceeded)
        );
    }

    #[test]
    fn decode_payload_patch_reads_replace_and_accepts_exact_settings_limit() {
        let mut replace_map = cbor_head(5, 3);
        replace_map.extend_from_slice(&cbor_text("k"));
        replace_map.extend_from_slice(&cbor_text("stroke-samples"));
        replace_map.extend_from_slice(&cbor_text("mode"));
        replace_map.extend_from_slice(&cbor_text("replace"));
        replace_map.extend_from_slice(&cbor_text("samples"));
        replace_map.extend_from_slice(&cbor_bytes(0, 0));
        let decoded =
            decode_payload_patch(&mut Reader::new(&replace_map)).expect("replace decodes");
        match decoded {
            PayloadPatch::StrokeSamples { samples, mode } => {
                assert_eq!(samples.len(), 0);
                assert_eq!(mode, SampleMode::Replace);
            }
            other => panic!("unexpected payload patch: {other:?}"),
        }

        let mut settings_map = cbor_head(5, 2);
        settings_map.extend_from_slice(&cbor_text("k"));
        settings_map.extend_from_slice(&cbor_text("embedded-settings"));
        settings_map.extend_from_slice(&cbor_text("settings"));
        settings_map.extend_from_slice(&cbor_bytes(MAX_OPAQUE_BYTES, 0));
        let decoded = decode_payload_patch(&mut Reader::new(&settings_map))
            .expect("exact settings limit decodes");
        match decoded {
            PayloadPatch::EmbeddedSettings(settings) => {
                assert_eq!(settings.len(), MAX_OPAQUE_BYTES);
            }
            other => panic!("unexpected payload patch: {other:?}"),
        }
    }
}
