#![no_std]
#![forbid(unsafe_code)]

//! The document core of `FastForm`.
//!
//! `fastform-core` owns the live document state, applies [`ChangeSet`]s
//! atomically, derives their inverse and keeps the local undo/redo history.
//! It knows nothing about the GPU, the platform or plugin loading: the only
//! inputs are the shapes from [`fastform_api`] and the deterministic math from
//! [`fastform_math`]. The authoritative description is
//! `design/45-api-v0-shapes.md` §4–§5 and `design/46-m2-core-render-brush.md`
//! §1.1–1.6.
//!
//! [`ChangeSet`]: fastform_api::ChangeSet

extern crate alloc;

mod apply;
mod document;
mod edit;
mod error;
mod history;
mod index;
mod replica;
pub mod tools;

pub use document::{
    DirtyReport, Document, ObjectInfo, ObjectKind, StrokeCommit, object_flags, unavailable_reason,
};
pub use edit::{Arrange, StrokeExtra, StrokeStyleUpdate, Transform, TransformKind};
pub use error::{ApplyError, InvariantError};
pub use history::HistoryState;
pub use replica::Replica;
