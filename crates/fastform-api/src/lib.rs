#![no_std]
#![forbid(unsafe_code)]

//! Public API contract of `FastForm`.
//!
//! M1 fixes the data shapes before any document, renderer or plugin exists:
//! identifiers, ordering keys, versioned references and the scalar geometry
//! that crosses the C ABI. Everything here is `no_std`; containers use
//! `alloc`. The authoritative description is `design/45-api-v0-shapes.md`.

extern crate alloc;

#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns the `Brush*` traits; the prefix is the contract name"
)]
mod brush;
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
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns versioned references; `PrefixVersion` names the version axis"
)]
mod version;

pub use fastform_math::{Mat2x3, Rect, Vec2};

pub use brush::{
    BrushEngine, BrushError, BrushInfo, BrushParams, BrushResult, BrushStroke, BufferFull,
    CommonBrushParams, CostHint, FrameStats, GeometryBuf,
};
pub use changeset::{
    Base, CHANGESET_SCHEMA_V1, ChangeRef, ChangeSet, MAX_OPS, Op, Origin, Precondition,
};
pub use document::{
    ActorRecord, DocumentHeader, EmbeddedPayload, GroupPayload, ImagePayload, ObjStamp,
    ObjectRecord, Payload, StrokePayload, Tombstone, UnavailablePayload, UnavailableReason,
};
pub use docview::DocView;
pub use error::ErrorCode;
pub use geometry::{Color, Sample, Sampling, StrokeStyle, Vertex};
pub use id::{ActorId, DocumentId, ObjId, TxId};
pub use order::{OrderKey, OrderKeyError};
pub use patch::{
    FieldPatch, MAX_OPAQUE_BYTES, MAX_PATCH_FIELDS, MAX_PAYLOAD_BYTES, Patch, PayloadPatch,
    SampleMode,
};
pub use resource::{ResourceError, ResourceId, ResourceMeta, ResourceView};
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
