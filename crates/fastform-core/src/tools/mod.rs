//! Tool session logic (`design/48 §1.5`, `design/41 §6.2–6.3`).
//!
//! The tool session owns the gesture state the FFI borrow guard protects: the
//! eraser accumulates pure hits and turns them into one `ChangeSet`, and the
//! selection tool snapshots the document at begin so previews never mutate it.

pub mod eraser;
pub mod selection;
