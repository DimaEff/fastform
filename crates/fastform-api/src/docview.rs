//! The read-only document view handed to the renderer and to plugins.
//!
//! `DocView` lives in `api` so that `render` does not depend on `core`. It is
//! the only path through which a plugin reads the document, and therefore the
//! only place where `document.read` is enforced. The trait has shared
//! receivers only: there is no mutation surface to forget to guard.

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
