//! The read-only document view handed to the renderer and to plugins.
//!
//! `DocView` lives in `api` so that `render` does not depend on `core`. It is
//! the only path through which a plugin reads the document, and therefore the
//! only place where `document.read` is enforced. The trait has shared
//! receivers only: there is no mutation surface to forget to guard.

use fastform_math::Mat2x3;

use crate::document::{DocumentHeader, ObjectRecord};
use crate::id::ObjId;
use crate::resource::ResourceView;

/// Read-only access to a document.
pub trait DocView {
    /// Returns the document header.
    fn header(&self) -> &DocumentHeader;

    /// Returns the tree root.
    fn root(&self) -> ObjId;

    /// Returns the live object, or `None` when it is absent or a tombstone.
    fn object(&self, id: ObjId) -> Option<&ObjectRecord>;

    /// Returns the live children sorted by `(pos, actor, counter)`.
    fn children(&self, parent: ObjId) -> &[ObjId];

    /// Returns the parent of a live object.
    fn parent(&self, id: ObjId) -> Option<ObjId>;

    /// Returns the local document revision.
    fn generation(&self) -> u64;

    /// Returns the read-only resource view.
    fn resources(&self) -> &dyn ResourceView;
}

/// The maximum ancestor depth composed by [`parent_world_for`].
const MAX_VIEW_DEPTH: usize = 64;

/// The matrix mapping the parent space of `id` to document space.
///
/// Only the ancestor chain contributes: `ROOT` is identity and `id`'s own
/// `record.transform` is excluded, because `record.bounds` is parent-space.
#[must_use]
pub fn parent_world_for(doc: &dyn DocView, id: ObjId) -> Mat2x3 {
    let Some(record) = doc.object(id) else {
        return Mat2x3::IDENTITY;
    };
    let mut chain = [Mat2x3::IDENTITY; MAX_VIEW_DEPTH];
    let mut count = 0_usize;
    let mut current = record.parent;
    let root = doc.root();
    while current != root && count < MAX_VIEW_DEPTH {
        let Some(ancestor) = doc.object(current) else {
            break;
        };
        chain[count] = ancestor.transform;
        count += 1;
        match doc.parent(current) {
            Some(parent) => current = parent,
            None => break,
        }
    }
    let mut world = Mat2x3::IDENTITY;
    for index in (0..count).rev() {
        world = world.compose(chain[index]);
    }
    world
}

/// The matrix mapping `id`'s object space to document space.
///
/// Equals `parent_world_for(doc, id).compose(record.transform)`; used for
/// local geometry such as stroke meshes, never for parent-space bounds.
#[must_use]
pub fn world_transform_for(doc: &dyn DocView, id: ObjId) -> Mat2x3 {
    let Some(record) = doc.object(id) else {
        return Mat2x3::IDENTITY;
    };
    parent_world_for(doc, id).compose(record.transform)
}
