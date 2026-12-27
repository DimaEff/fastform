#![no_std]
#![forbid(unsafe_code)]

//! Public API contract of `FastForm`.
//!
//! M1 fixes the data shapes before any document, renderer or plugin exists:
//! identifiers, ordering keys, versioned references and the scalar geometry
//! that crosses the C ABI. Everything here is `no_std`; containers use
//! `alloc`. The authoritative description is `design/45-api-v0-shapes.md`.

extern crate alloc;

// `serde` and `serde_bytes` are part of the declared M1 wire stack and are
// pulled in directly so the codec's dependency set is explicit; the encoder
// itself builds canonical CBOR by hand to preserve unknown value bytes.
#[allow(unused_imports, reason = "declared wire-format dependencies")]
use serde as _;
#[allow(unused_imports, reason = "declared wire-format dependencies")]
use serde_bytes as _;

#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Brush*` traits; the prefix is the contract name"
)]
mod brush;
mod capability;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Cbor*`/`Container*` wire errors; the prefix is the contract name"
)]
mod cbor;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `ChangeSet`; the type name is the contract name"
)]
mod changeset;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `DocumentHeader`/`DocumentId`-level shapes"
)]
mod document;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `DocView` trait; the prefix is the contract name"
)]
mod docview;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `ErrorCode` enum; the prefix is the contract name"
)]
mod error;
mod geometry;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module groups the `*Id` contract types; the shared suffix is the type name"
)]
mod id;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `OrderKey`/`OrderKeyError`; the prefix is the contract name"
)]
mod order;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `Patch`/`PayloadPatch`; the prefix is the contract name"
)]
mod patch;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Resource*` view types; the prefix is the contract name"
)]
mod resource;
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Eraser`/`SelectionTool` contracts; the names are the contract names"
)]
mod tools;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns versioned references; `PrefixVersion` names the version axis"
)]
mod version;

pub use fastform_math::{Mat2x3, Rect, Vec2, rect_under};

pub use brush::{
    BrushEngine, BrushError, BrushInfo, BrushParams, BrushResolver, BrushResult, BrushStroke,
    BufferFull, CommonBrushParams, CostHint, FrameStats, GeometryBuf, replay_chunk_size,
    replay_stroke,
};
pub use capability::{Cap, CapToken, Denied, GrantTable, check_cap};
pub use cbor::{
    CborError, ContainerError, DOCUMENT_DIGEST_DOMAIN, DecodedContainer, DecodedDocument,
    ResourceBytes, decode_change_set, decode_container, decode_document, document_digest,
    encode_change_set, encode_container, encode_document,
};
pub use changeset::{
    Base, CHANGESET_SCHEMA_V1, ChangeRef, ChangeSet, MAX_CHANGESET_BYTES, MAX_OPS, Op, Origin,
    Precondition,
};
pub use document::{
    ActorRecord, DocumentHeader, EmbeddedPayload, GroupPayload, ImagePayload,
    MAX_PLUGIN_TYPE_NAME_LEN, ObjStamp, ObjectRecord, Payload, PluginPayload, PluginTypeId,
    StrokePayload, Tombstone, UnavailablePayload, UnavailableReason,
};
pub use docview::{DocView, parent_world_for, world_transform_for};
pub use error::ErrorCode;
pub use geometry::{Color, MAX_STYLE_SIZE, Sample, Sampling, StrokeStyle, Vertex};
pub use id::{ActorId, DocumentId, ObjId, TxId};
pub use order::{OrderKey, OrderKeyError};
pub use patch::{
    FieldPatch, MAX_OPAQUE_BYTES, MAX_PATCH_FIELDS, MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, Patch,
    PayloadPatch, SampleMode, is_canonical_cbor, unknown_encoded_cost,
};
pub use resource::{
    MAX_DOCUMENT_BYTES, MAX_RESOURCE_ADD_BYTES, MAX_RESOURCE_BYTES, ResourceError, ResourceId,
    ResourceMeta, ResourceView,
};
pub use tools::{
    Cut, EditPlan, EraseMode, EraseOp, Eraser, EraserId, Handle, HandleKind, Hit, Probe, Range,
    SelectMode, Selection, SelectionPreview, SelectionSession, SelectionTool, ToolCtx, ToolError,
    ToolId,
};
pub use version::{
    InterfaceName, InterfaceRef, MediaType, PluginId, PluginIdRef, PluginRef, PrefixVersion,
};

use alloc::string::String;
use alloc::vec::Vec;

/// Pairs of "key → encoded `CBOR` value" preserved across a read/write cycle.
///
/// A writer re-emits the value bytes as they are, so a reader that does not
/// know a field never drops it.
pub type Unknown = Vec<(String, Vec<u8>)>;
