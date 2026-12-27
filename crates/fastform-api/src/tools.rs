//! Tool contracts: eraser proposals and selection sessions (`design/41 §6.2–6.3`).
//!
//! An eraser never deletes and an editor never mutates: the eraser receives a
//! read-only [`DocView`], returns pure hits and proposes an [`EditPlan`] the
//! host turns into a [`ChangeSet`](crate::ChangeSet). A selection tool is a
//! host T0 session that snapshots the document through [`ToolCtx`] and reports
//! the selected ids, bounds, handles and transform on commit.
//!
//! The shapes mirror `design/41 §6.2–6.3` with `Vec` in place of `SmallVec`
//! (the workspace has no `smallvec` dependency) and a `&dyn DocView` borrow.

use alloc::boxed::Box;
use alloc::vec::Vec;

use fastform_math::{Mat2x3, Rect, Vec2};

use crate::docview::DocView;
use crate::geometry::Sample;
use crate::id::ObjId;

/// The reverse-DNS id of an eraser implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EraserId(pub &'static str);

impl EraserId {
    /// Returns the id as a string slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// The id of a selection tool or tool role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ToolId(pub &'static str);

impl ToolId {
    /// Returns the id as a string slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// A batch of up to eight pen samples probed by an eraser.
///
/// `radius` is the tolerance around each point in document units; `_pad`
/// keeps the layout explicit.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probe {
    /// The probed samples; only the first `count` entries are meaningful.
    pub points: [Sample; 8],
    /// Number of valid entries in `points`, at most `8`.
    pub count: u32,
    /// The hit tolerance in document units.
    pub radius: f32,
    /// Reserved; must be zero.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "`design/41 §6.2` names the field `_pad`"
    )]
    pub _pad: u32,
}

impl Probe {
    /// Builds a probe from a slice of samples, capping at eight points.
    #[must_use]
    pub fn new(points: &[Sample], radius: f32) -> Self {
        let zero = Sample::new(0.0, 0.0, 0.0, 0.0, 0.0, 0);
        let mut slots = [zero; 8];
        let count = points.len().min(slots.len());
        slots[..count].copy_from_slice(&points[..count]);
        Self {
            points: slots,
            count: u32::try_from(count).unwrap_or(8),
            radius,
            _pad: 0,
        }
    }
}

/// One object touched by an eraser probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The existing document object id; an eraser never mints ids.
    pub id: ObjId,
}

/// Why an eraser is invoked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EraseMode {
    /// Delete the touched objects.
    Delete,
    /// Split strokes at the touched cuts (M5).
    Split,
    /// Raster-mask the touched objects (M5).
    Mask {
        /// Mask strength in `0.0..=1.0`.
        strength: f32,
    },
    /// Object-level erase (`design/48 §4.3`, M4).
    Object,
}

/// One cut along a stroke at a normalized position `t`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    /// Position along the stroke, in `0.0..=1.0`.
    pub t: f32,
}

/// One raster range of a mask operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    /// First sample index, inclusive.
    pub start: u32,
    /// Last sample index, exclusive.
    pub end: u32,
}

/// One eraser proposal, applied by the host, never by the eraser.
#[derive(Clone, Debug, PartialEq)]
pub enum EraseOp {
    /// Delete the listed objects.
    Delete {
        /// The objects to remove, in hit order.
        ids: Vec<ObjId>,
    },
    /// Split the stroke `id` at `cuts` (M5).
    Split {
        /// The stroke to split.
        id: ObjId,
        /// The cut positions.
        cuts: Vec<Cut>,
    },
    /// Mask ranges of the object `id` (M5).
    Mask {
        /// The object to mask.
        id: ObjId,
        /// The sample ranges to mask.
        ranges: Vec<Range>,
    },
}

/// The plan an eraser proposes; the host decides whether to apply it.
#[derive(Clone, Debug, PartialEq)]
pub struct EditPlan {
    /// The proposed operations.
    pub ops: Vec<EraseOp>,
    /// Confidence in `0.0..=1.0`; below `0.5` the host may ask to confirm.
    pub confidence: f32,
}

/// An eraser implementation as the host sees it (`design/41 §6.2`).
pub trait Eraser: Send + Sync + 'static {
    /// Returns the plugin id.
    fn id(&self) -> EraserId;

    /// Returns the live objects touched by `probe`, pure.
    ///
    /// The implementation reads the document view only; it never mutates the
    /// document and never mints an [`ObjId`]. Legal calls on separate frames
    /// may be cached or repeated freely.
    fn hit_test(&self, doc: &dyn DocView, probe: Probe) -> Vec<Hit>;

    /// Proposes an edit plan for `hits` without `&mut` document access.
    fn plan(&self, hits: &[Hit], mode: EraseMode) -> EditPlan;

    /// Whether this eraser supports the pixel modes (`M5`, additive default).
    ///
    /// The default is `false`: an eraser that was written before pixel erase
    /// must not silently accept a `Split`/`Mask` session. [`Self::plan_pixel`]
    /// returns [`ToolError::Unsupported`] by default; an empty valid plan is
    /// `Ok(EditPlan { ops: [], confidence: 1.0 })`, never the failure signal.
    fn supports_pixel(&self, mode: EraseMode) -> bool {
        let _ = mode;
        false
    }

    /// Proposes a pixel-level plan over the full eraser `path` (`M5`).
    ///
    /// `hits` are the objects the core's swept hit-test selected; `radius` is
    /// the eraser radius in document points (the stroke half-width is added
    /// per target in world space). The implementation reads `doc` only and
    /// never mints ids or mutates the document.
    ///
    /// # Errors
    ///
    /// The default implementation returns [`ToolError::Unsupported`]; a
    /// plugin reports invalid input or limits with the matching [`ToolError`].
    fn plan_pixel(
        &self,
        doc: &dyn DocView,
        hits: &[Hit],
        path: &[Sample],
        mode: EraseMode,
        radius: f32,
    ) -> Result<EditPlan, ToolError> {
        let _ = (doc, hits, path, mode, radius);
        Err(ToolError::Unsupported)
    }
}

/// Selection gesture modes (`design/48 §4.4`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    /// Tap: hit-test the topmost object with the tolerance.
    Tap = 0,
    /// Rectangular marquee between the start and the last point.
    Marquee = 1,
    /// Free-form lasso polygon along the path.
    Lasso = 2,
}

/// The eight directional handles of a single-selection OBB.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleKind {
    /// North midpoint.
    N = 0,
    /// North-east corner.
    NE = 1,
    /// East midpoint.
    E = 2,
    /// South-east corner.
    SE = 3,
    /// South midpoint.
    S = 4,
    /// South-west corner.
    SW = 5,
    /// West midpoint.
    W = 6,
    /// North-west corner.
    NW = 7,
}

/// One selection handle in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handle {
    /// Which edge/corner of the selection box.
    pub kind: HandleKind,
    /// The world-space handle position.
    pub position: Vec2,
}

/// The result of one selection gesture (`design/41 §6.3`).
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    /// The selected live object ids.
    pub objects: Vec<ObjId>,
    /// The world-space union AABB.
    pub bounds: Rect,
    /// The OBB handles (single) or AABB handles (multi).
    pub handles: Vec<Handle>,
    /// The single-selection OBB transform, or the identity for multi/empty.
    pub transform: Mat2x3,
}

/// The per-frame preview of a selection gesture.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionPreview {
    /// The gesture path (marquee/lasso), capped at 512 samples.
    pub path: Option<Vec<Sample>>,
    /// How many objects the gesture currently selects.
    pub count: u32,
    /// True while the preview is current.
    pub valid: bool,
}

/// Why a selection session could not start or commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolError {
    /// An argument was outside its documented range.
    InvalidArgument,
    /// A documented limit was exceeded.
    LimitExceeded,
    /// The tool does not support the request.
    Unsupported,
    /// An internal invariant failed.
    Internal,
}

/// The read-only context handed to [`SelectionTool::begin`].
pub struct ToolCtx<'a> {
    /// The live document view; the session snapshots what it needs at begin.
    pub doc: &'a dyn DocView,
    /// The gesture mode chosen in the tool options.
    pub mode: SelectMode,
    /// The hit tolerance in document units (default `8.0`).
    pub tolerance: f32,
}

impl core::fmt::Debug for ToolCtx<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("ToolCtx")
            .field("mode", &self.mode)
            .field("tolerance", &self.tolerance)
            .finish_non_exhaustive()
    }
}

/// A selection tool implementation (`design/41 §6.3`).
pub trait SelectionTool: Send + Sync + 'static {
    /// Returns the tool id.
    fn id(&self) -> ToolId;

    /// Starts one selection session at the initial sample.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError`] when the context or the initial sample is invalid.
    fn begin(&self, ctx: &ToolCtx<'_>, at: Sample) -> Result<Box<dyn SelectionSession>, ToolError>;
}

/// One live selection gesture (`design/41 §6.3`).
pub trait SelectionSession: Send {
    /// Appends a sample batch and returns the current preview.
    fn update(&mut self, samples: &[Sample]) -> SelectionPreview;

    /// Finishes the gesture and returns the selected objects.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::LimitExceeded`] when the selection cannot fit the
    /// ABI result, or another [`ToolError`] for an invalid session state.
    fn commit(self: Box<Self>) -> Result<Selection, ToolError>;

    /// Discards the gesture without a result.
    fn cancel(&mut self);
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{
        EditPlan, EraseMode, Eraser, EraserId, Hit, Probe, SelectMode, ToolCtx, ToolError, ToolId,
    };
    use crate::document::{ActorRecord, DocumentHeader};
    use crate::docview::DocView;
    use crate::geometry::Sample;
    use crate::id::{ActorId, DocumentId, ObjId};
    use crate::resource::{ResourceError, ResourceId, ResourceView};

    /// A document view with no objects or resources.
    struct EmptyDoc {
        /// The fixed document header.
        header: DocumentHeader,
    }

    impl EmptyDoc {
        fn new() -> Self {
            Self {
                header: DocumentHeader {
                    format_version: 1,
                    data_schema: 1,
                    document_id: DocumentId::new([1; 16]),
                    generation: 0,
                    lamport: 0,
                    frontier: Vec::new(),
                    actors: alloc::vec![ActorRecord {
                        id: ActorId::new(1).expect("valid actor"),
                        name: None,
                        color: None,
                        next_counter: 2,
                    }],
                    produced_by: Vec::new(),
                    requires: Vec::new(),
                    unknown: Vec::new(),
                },
            }
        }
    }

    /// No resources.
    struct EmptyResources;

    impl ResourceView for EmptyResources {
        fn len(&self, _id: ResourceId) -> Option<u64> {
            None
        }

        fn read(
            &self,
            _id: ResourceId,
            _offset: u64,
            _dst: &mut [u8],
        ) -> Result<usize, ResourceError> {
            Err(ResourceError::Missing)
        }
    }

    impl DocView for EmptyDoc {
        fn header(&self) -> &DocumentHeader {
            &self.header
        }

        fn root(&self) -> ObjId {
            ObjId::ROOT
        }

        fn object(&self, _id: ObjId) -> Option<&crate::document::ObjectRecord> {
            None
        }

        fn children(&self, _parent: ObjId) -> &[ObjId] {
            &[]
        }

        fn parent(&self, _id: ObjId) -> Option<ObjId> {
            None
        }

        fn generation(&self) -> u64 {
            self.header.generation
        }

        fn resources(&self) -> &dyn ResourceView {
            &EmptyResources
        }
    }

    /// An eraser that implements only the M4 methods.
    struct LegacyEraser;

    impl Eraser for LegacyEraser {
        fn id(&self) -> EraserId {
            EraserId("com.example.legacy")
        }

        fn hit_test(&self, _doc: &dyn DocView, _probe: Probe) -> Vec<Hit> {
            Vec::new()
        }

        fn plan(&self, _hits: &[Hit], _mode: EraseMode) -> EditPlan {
            EditPlan {
                ops: Vec::new(),
                confidence: 0.0,
            }
        }
    }

    #[test]
    fn eraser_plan_pixel_default_returns_unsupported() {
        let eraser = LegacyEraser;
        for mode in [
            EraseMode::Object,
            EraseMode::Delete,
            EraseMode::Split,
            EraseMode::Mask { strength: 1.0 },
        ] {
            assert!(
                !eraser.supports_pixel(mode),
                "the additive default must not claim pixel support"
            );
        }
        let doc = EmptyDoc::new();
        let path = [Sample::new(1.0, 2.0, 0.5, 0.0, 0.0, 7)];
        let result = eraser.plan_pixel(&doc, &[], &path, EraseMode::Split, 8.0);
        assert_eq!(result, Err(ToolError::Unsupported));
        let result = eraser.plan_pixel(&doc, &[], &path, EraseMode::Mask { strength: 1.0 }, 8.0);
        assert_eq!(result, Err(ToolError::Unsupported));
    }

    #[test]
    fn tool_and_eraser_ids_expose_their_component_strings() {
        assert_eq!(
            EraserId("com.example.legacy").as_str(),
            "com.example.legacy"
        );
        assert_eq!(LegacyEraser.id().as_str(), "com.example.legacy");
        assert_eq!(ToolId("selection.lasso").as_str(), "selection.lasso");
    }

    #[test]
    fn tool_context_debug_names_mode_and_tolerance() {
        let doc = EmptyDoc::new();
        let ctx = ToolCtx {
            doc: &doc,
            mode: SelectMode::Marquee,
            tolerance: 8.0,
        };
        assert_eq!(
            alloc::format!("{ctx:?}"),
            "ToolCtx { mode: Marquee, tolerance: 8.0, .. }"
        );
    }
}
