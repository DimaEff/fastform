#![forbid(unsafe_code)]

//! Frame preparation for `FastForm`.
//!
//! `fastform-render` turns document objects into meshes and meshes into one
//! frame of draw batches. It depends only on the frozen shapes in
//! [`fastform_api`] and the deterministic math in [`fastform_math`]: there are
//! no GPU types, no `core` and no hash containers. The authoritative
//! description is `design/46-m2-core-render-brush.md` §2.

#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `CacheEntry`/`MeshCache`; `CacheEntry` is the contract name"
)]
mod cache;
#[allow(
    clippy::module_name_repetitions,
    reason = "the module owns `Mesh`/`MeshBuilder`; `Mesh` is the contract name"
)]
mod mesh;
mod scene;

pub use cache::{CacheEntry, MeshCache, MeshKey, StyleKey};
pub use mesh::{Mesh, MeshBuilder, MeshFull};
pub use scene::{
    DrawBatch, FRAME_BATCHES, FRAME_INDICES, FRAME_ITEMS, FRAME_VERTICES, Frame, FrameFull,
    ItemInfo, ItemKind, ItemSource, MeshSource, PipelineKind, SceneFrame, SceneItem, build,
    build_scene,
};
