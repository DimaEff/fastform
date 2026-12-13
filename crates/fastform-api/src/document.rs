//! The logical document: header, objects, payloads and tombstones.
//!
//! Shapes follow `design/45 §4` and the wire layout of `design/45 §8.1`.
//! Everything common to all objects — id, parent, sibling position, stamp,
//! transform, bounds — lives on [`ObjectRecord`], so hit-test, z-order and
//! undo never need to know the payload variant.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use fastform_math::{Mat2x3, Rect};

use crate::Unknown;
use crate::changeset::ChangeRef;
use crate::geometry::{Color, Sample, Sampling, StrokeStyle};
use crate::id::{ActorId, DocumentId, ObjId};
use crate::order::OrderKey;
use crate::resource::ResourceId;
use crate::version::{InterfaceRef, MediaType, PluginId, PluginRef};

/// The document header: versions, identity and persistent causal clocks.
///
/// `generation` is the local revision, `lamport` and `frontier` are the
/// persistent causal state that survives a save/load cycle. Without them the
/// next local set would restart at `lamport = 1` and could not order itself
/// against history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentHeader {
    /// The logical format version; `1` in `M1`.
    pub format_version: u16,
    /// The plugin data schema; independent of `format_version`.
    pub data_schema: u16,
    /// The document identity, a `UUIDv7`-compatible 16-byte value.
    pub document_id: DocumentId,
    /// The local revision, incremented by every applied change set.
    pub generation: u64,
    /// The maximum lamport value of every applied change set.
    pub lamport: u64,
    /// The leaves of the causal history; one in linear mode.
    pub frontier: Vec<ChangeRef>,
    /// Exactly one record per known actor.
    pub actors: Vec<ActorRecord>,
    /// The plugins that produced the document, for diagnostics.
    pub produced_by: Vec<PluginRef>,
    /// The minimum interfaces needed to read the document fully.
    pub requires: Vec<InterfaceRef>,
    /// Unknown header fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// A replica's identity and its next free object counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorRecord {
    /// The actor id.
    pub id: ActorId,
    /// Optional display name for future collaboration UI.
    pub name: Option<String>,
    /// Optional display color for future collaboration UI.
    pub color: Option<Color>,
    /// The next free counter; starts at `2` because `0` and `1` are sentinels.
    pub next_counter: u64,
}

/// One live document object.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectRecord {
    /// The object identity.
    pub id: ObjId,
    /// The parent; [`ObjId::ROOT`] for a top-level object.
    pub parent: ObjId,
    /// The sibling order key.
    pub pos: OrderKey,
    /// The time and actor of the last change to this record.
    pub at: ObjStamp,
    /// The transform from object space to parent space.
    pub transform: Mat2x3,
    /// The bounds in parent coordinates.
    pub bounds: Rect,
    /// The typed payload.
    pub payload: Payload,
    /// Plugin data keyed by the plugin namespace.
    pub ext: BTreeMap<PluginId, Vec<u8>>,
    /// Unknown object-level fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// The last-write stamp of a record.
///
/// `at` changes on every `Modify`, `Move` and `Ext` and is set on `Add`, so a
/// precondition can tell whether a record changed after a known point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjStamp {
    /// The lamport time of the change.
    pub lamport: u64,
    /// The actor that made the change.
    pub actor: ActorId,
}

/// A removed object identity that must survive merges.
///
/// Undo restores the same id with the **original** record stamp; the tombstone
/// and its deletion stamp are then dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tombstone {
    /// The removed object id.
    pub id: ObjId,
    /// The stamp of the removal.
    pub at: ObjStamp,
}

/// The typed content of an object.
///
/// The wire discriminator is the string `"kind"`; there is no numeric tag, so
/// a future payload type does not renumber existing ones.
#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    /// A brush stroke stored as raw samples, not as derived geometry.
    Stroke(StrokePayload),
    /// A raster image backed by an immutable resource.
    Image(ImagePayload),
    /// A grouping marker; children come from `parent` and `pos`.
    Group(GroupPayload),
    /// Embedded bytes such as a PDF or a 3D model.
    Embedded(EmbeddedPayload),
    /// A plugin-defined object whose data the core does not interpret.
    Plugin(PluginPayload),
    /// An object whose type or provider is unavailable.
    Unavailable(UnavailablePayload),
}

/// The longest plugin type name, in bytes.
pub const MAX_PLUGIN_TYPE_NAME_LEN: usize = 64;

/// A type defined by one plugin.
///
/// The core treats the pair as opaque identity: it never interprets the type,
/// it only stores it and hands it back to a provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginTypeId {
    /// The plugin that owns the type.
    pub plugin: PluginId,
    /// The type name inside the plugin; `[a-z0-9._-]`, 1..=64 bytes.
    pub name: String,
}

impl PluginTypeId {
    /// Parses a plugin type id, rejecting a name outside the grammar.
    #[must_use]
    pub fn new(plugin: PluginId, name: &str) -> Option<Self> {
        if !is_valid_plugin_type_name(name) {
            return None;
        }
        Some(Self {
            plugin,
            name: String::from(name),
        })
    }

    /// Returns true when the stored name obeys the grammar.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        is_valid_plugin_type_name(&self.name)
    }
}

/// True for the `[a-z0-9._-]` bytes allowed in a plugin type name.
fn is_plugin_type_name_byte(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
}

/// Returns true when `name` is 1..=64 bytes over `[a-z0-9._-]`.
pub(crate) fn is_valid_plugin_type_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_PLUGIN_TYPE_NAME_LEN
        && bytes.iter().all(|&byte| is_plugin_type_name_byte(byte))
}

/// A plugin-defined object.
///
/// The core knows only the type, the provider and the opaque `data`; it never
/// interprets the bytes. `provider = None`, or a provider that is not
/// installed, leaves the object a [`Payload::Plugin`] with a placeholder
/// state rather than losing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginPayload {
    /// The plugin-defined type.
    pub type_id: PluginTypeId,
    /// The plugin's data schema; at least `1`.
    pub schema: u16,
    /// Who renders and edits the object; `None` when unknown.
    pub provider: Option<PluginRef>,
    /// Opaque canonical `CBOR`; at most 1 MiB. The core never reads it.
    pub data: Vec<u8>,
    /// Unknown payload fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// A grouping marker: children come from `parent` and `pos`, not from here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupPayload {
    /// Unknown payload fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// A brush stroke: the user's input, not the rendered geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokePayload {
    /// The brush identity, id and exact version.
    pub brush: PluginRef,
    /// The deterministic random seed handed to the brush.
    pub seed: u64,
    /// The raw pen samples.
    pub samples: Vec<Sample>,
    /// The brush appearance.
    pub style: StrokeStyle,
    /// Unknown payload fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// A raster image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePayload {
    /// The immutable content address.
    pub resource: ResourceId,
    /// The width and height in pixels.
    pub natural: [u32; 2],
    /// The texture filtering mode.
    pub sampling: Sampling,
    /// Unknown payload fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// Embedded bytes such as a PDF or a 3D model.
///
/// View state — page, scroll, zoom, camera — is deliberately absent: it is
/// local to a user and a device and lives in a sidecar, not in the document.
/// `settings` is synced viewing policy, not the current scroll position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedPayload {
    /// The media type, for example `application/pdf`.
    pub media_type: MediaType,
    /// The plugin that can display the bytes; `None` when none is installed.
    pub provider: Option<PluginRef>,
    /// The immutable content address.
    pub resource: ResourceId,
    /// The logical width and height for the initial placement.
    pub natural: [u32; 2],
    /// A persisted preview used when no provider is available.
    pub poster: Option<ResourceId>,
    /// Synced, opaque viewing settings; at most 4 KiB.
    pub settings: Vec<u8>,
    /// Unknown payload fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// A payload this build cannot interpret.
///
/// The original bytes are kept verbatim so a save does not lose data. At most
/// 1 MiB per object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnavailablePayload {
    /// The type id that this build does not know.
    pub original_type: String,
    /// The canonical `CBOR` payload, kept byte for byte.
    pub original_bytes: Vec<u8>,
    /// Why the payload is unavailable.
    pub reason: UnavailableReason,
    /// Unknown payload fields preserved across a read/write cycle.
    pub unknown: Unknown,
}

/// Why a payload was kept as [`Payload::Unavailable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    /// The type id is unknown to this build.
    UnknownType,
    /// No installed plugin can display the media type.
    ProviderMissing,
    /// The plugin data schema does not match.
    SchemaMismatch,
}
