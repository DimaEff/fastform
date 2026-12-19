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
