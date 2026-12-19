//! T0 selection tool (`design/41 §6.3`, `design/48 §4.4`).
//!
//! The tool snapshots live objects at `begin` so a gesture never mutates the
//! document: `update` only refines a preview from the immutable snapshot and
//! `commit` computes the selected ids, their world AABB, handles and (for a
//! single object) the OBB transform.
//!
//! Modes are `Tap` (topmost hit within tolerance), `Marquee` (rectangular
//! intersection) and `Lasso` (object centre inside the path polygon).

use alloc::boxed::Box;
use alloc::vec::Vec;

use fastform_api::{
    DocView, Handle, HandleKind, Mat2x3, ObjId, Rect, Sample, SelectMode, Selection,
    SelectionPreview, SelectionSession, SelectionTool, ToolCtx, ToolError, ToolId, Vec2,
};

/// The tool id registered in the host.
pub const T0_SELECTION_ID: ToolId = ToolId("com.fastform.selection");

/// The largest preview path (`design/49 §9`).
pub const MAX_PATH_SAMPLES: usize = 512;

/// The largest selection returned through the ABI (`design/49 §9`).
pub const MAX_SELECTION_IDS: usize = 256;

/// The built-in host T0 selection tool.
#[derive(Clone, Copy, Debug, Default)]
pub struct T0SelectionTool;

/// The single static T0 selection tool instance.
pub const T0_SELECTION: T0SelectionTool = T0SelectionTool;

impl T0SelectionTool {
    /// Starts a selection session directly against `doc`.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::InvalidArgument`] for a non-finite sample or
    /// tolerance.
    pub fn begin_session(
        doc: &dyn DocView,
        mode: SelectMode,
        tolerance: f32,
        at: Sample,
    ) -> Result<T0SelectionSession, ToolError> {
        T0SelectionSession::begin(doc, mode, tolerance, at)
    }
}

impl SelectionTool for T0SelectionTool {
    fn id(&self) -> ToolId {
        T0_SELECTION_ID
    }

    fn begin(&self, ctx: &ToolCtx<'_>, at: Sample) -> Result<Box<dyn SelectionSession>, ToolError> {
        Ok(Box::new(T0SelectionSession::begin(
            ctx.doc,
            ctx.mode,
            ctx.tolerance,
            at,
        )?))
    }
}

/// One snapshot object: its id and its world placement.
#[derive(Clone, Copy, Debug)]
struct SnapshotObject {
    /// The live object id.
    id: ObjId,
    /// The matrix mapping parent-space bounds to world coordinates.
    world_matrix: Mat2x3,
    /// The object bounds in parent coordinates.
    bounds_parent: Rect,
    /// The object's world-space AABB.
    aabb: Rect,
}

/// One live selection gesture over an immutable snapshot.
#[derive(Clone, Debug)]
pub struct T0SelectionSession {
    /// The gesture mode.
    mode: SelectMode,
    /// The marquee/lasso path, capped at [`MAX_PATH_SAMPLES`].
    path: Vec<Sample>,
    /// The document snapshot taken at begin.
    snapshot: Vec<SnapshotObject>,
    /// The tapped object, `Some` only for [`SelectMode::Tap`].
    tap: Option<SnapshotObject>,
    /// The objects the preview currently selects.
    preview_ids: Vec<ObjId>,
    /// Set by `cancel`.
    cancelled: bool,
}

impl T0SelectionSession {
    /// Starts a session and snapshots what the gesture will need.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::InvalidArgument`] for a non-finite sample or
    /// tolerance.
    pub fn begin(
        doc: &dyn DocView,
        mode: SelectMode,
        tolerance: f32,
        at: Sample,
    ) -> Result<Self, ToolError> {
        if !tolerance.is_finite() || tolerance < 0.0 || !at.x.is_finite() || !at.y.is_finite() {
            return Err(ToolError::InvalidArgument);
        }
        let mut session = Self {
            mode,
            path: Vec::new(),
            snapshot: Vec::new(),
            tap: None,
            preview_ids: Vec::new(),
            cancelled: false,
        };
        match mode {
            SelectMode::Tap => {
                let point = Vec2::new(at.x, at.y);
                session.tap = topmost_hit(doc, point, tolerance);
                if let Some(object) = &session.tap {
                    session.preview_ids.push(object.id);
                }
            }
            SelectMode::Marquee | SelectMode::Lasso => {
                session.snapshot = snapshot(doc);
                session.path.push(at);
                session.preview_ids = select_region(mode, &session.path, &session.snapshot);
            }
        }
        Ok(session)
    }

    /// Appends samples and returns the per-frame preview.
    pub fn update_samples(&mut self, samples: &[Sample]) -> SelectionPreview {
        if self.cancelled {
            return SelectionPreview {
                path: None,
                count: 0,
                valid: false,
            };
        }
        match self.mode {
            SelectMode::Tap => SelectionPreview {
                path: None,
                count: u32::try_from(self.preview_ids.len()).unwrap_or(u32::MAX),
                valid: true,
            },
            SelectMode::Marquee | SelectMode::Lasso => {
                for sample in samples {
                    if self.path.len() < MAX_PATH_SAMPLES {
                        self.path.push(*sample);
                    }
                }
                self.preview_ids = select_region(self.mode, &self.path, &self.snapshot);
                SelectionPreview {
                    path: Some(self.path.clone()),
                    count: u32::try_from(self.preview_ids.len()).unwrap_or(u32::MAX),
                    valid: true,
                }
            }
        }
    }

    /// Returns the object ids the preview currently selects.
    #[must_use]
    pub fn preview_ids(&self) -> &[ObjId] {
        &self.preview_ids
    }

    /// Finishes the gesture and computes the selection result.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::LimitExceeded`] when more than
    /// [`MAX_SELECTION_IDS`] objects are selected, and
    /// [`ToolError::InvalidArgument`] when the session was cancelled.
    pub fn finish(self) -> Result<Selection, ToolError> {
        self.selection_result()
    }

    /// Computes the selection result without consuming the session.
    ///
    /// # Errors
    ///
    /// Returns [`ToolError::LimitExceeded`] when more than
    /// [`MAX_SELECTION_IDS`] objects are selected, and
    /// [`ToolError::InvalidArgument`] when the session was cancelled.
    pub fn selection_result(&self) -> Result<Selection, ToolError> {
        if self.cancelled {
            return Err(ToolError::InvalidArgument);
        }
        let mut ids = match self.mode {
            SelectMode::Tap => self.tap.iter().map(|object| object.id).collect::<Vec<_>>(),
            SelectMode::Marquee | SelectMode::Lasso => {
                select_region(self.mode, &self.path, &self.snapshot)
            }
        };
        ids.sort_unstable();
        ids.dedup();
        if ids.len() > MAX_SELECTION_IDS {
            return Err(ToolError::LimitExceeded);
        }
        if ids.is_empty() {
            return Ok(empty_selection());
        }

        let mut union = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let mut single: Option<SnapshotObject> = None;
        for id in &ids {
            let Some(object) = self.find(*id) else {
                continue;
            };
            let Rect { x, y, w, h } = object.aabb;
            union[0] = union[0].min(x);
            union[1] = union[1].min(y);
            union[2] = union[2].max(x + w);
            union[3] = union[3].max(y + h);
            if ids.len() == 1 {
                single = Some(*object);
            }
        }
        let bounds = Rect::new(union[0], union[1], union[2] - union[0], union[3] - union[1]);
        if let Some(object) = single {
            let handles = obb_handles(&object);
            return Ok(Selection {
                objects: ids,
                bounds: object.aabb,
                handles,
                transform: object.world_matrix,
            });
        }
        Ok(Selection {
            objects: ids,
            bounds,
            handles: aabb_handles(bounds),
            transform: Mat2x3::IDENTITY,
        })
    }

    /// Discards the gesture; subsequent updates report an invalid preview.
    pub fn abort(&mut self) {
        self.cancelled = true;
        self.path.clear();
        self.preview_ids.clear();
    }

    /// Returns the snapshot entry of `id`, including the tapped object.
    fn find(&self, id: ObjId) -> Option<&SnapshotObject> {
        if let Some(tap) = &self.tap
            && tap.id == id
        {
            return Some(tap);
        }
        self.snapshot.iter().find(|object| object.id == id)
    }
}

impl SelectionSession for T0SelectionSession {
    fn update(&mut self, samples: &[Sample]) -> SelectionPreview {
        self.update_samples(samples)
    }

    fn commit(self: Box<Self>) -> Result<Selection, ToolError> {
        Self::finish(*self)
    }

    fn cancel(&mut self) {
        self.abort();
    }
}

/// The empty result of a selection that hit nothing.
fn empty_selection() -> Selection {
    Selection {
        objects: Vec::new(),
        bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
        handles: Vec::new(),
        transform: Mat2x3::IDENTITY,
    }
}

/// Collects every live object's world placement in draw order.
fn snapshot(doc: &dyn DocView) -> Vec<SnapshotObject> {
    let mut out = Vec::new();
    collect(doc, ObjId::ROOT, Mat2x3::IDENTITY, &mut out);
    out
}

/// Depth-first traversal in draw order.
fn collect(doc: &dyn DocView, parent: ObjId, parent_world: Mat2x3, out: &mut Vec<SnapshotObject>) {
    for &child in doc.children(parent) {
        let Some(record) = doc.object(child) else {
            continue;
        };
        out.push(SnapshotObject {
            id: record.id,
            world_matrix: parent_world,
            bounds_parent: record.bounds,
            aabb: rect_under(parent_world, record.bounds),
        });
        collect(doc, child, parent_world.compose(record.transform), out);
    }
}

/// Finds the topmost object containing `point` within `tolerance`.
fn topmost_hit(doc: &dyn DocView, point: Vec2, tolerance: f32) -> Option<SnapshotObject> {
    let mut best = None;
    topmost_visit(
        doc,
        ObjId::ROOT,
        Mat2x3::IDENTITY,
        point,
        tolerance,
        &mut best,
    );
    best
}

/// Recursive helper for [`topmost_hit`]; later draw order wins.
fn topmost_visit(
    doc: &dyn DocView,
    parent: ObjId,
    parent_world: Mat2x3,
    point: Vec2,
    tolerance: f32,
    best: &mut Option<SnapshotObject>,
) {
    for &child in doc.children(parent) {
        let Some(record) = doc.object(child) else {
            continue;
        };
        let aabb = rect_under(parent_world, record.bounds);
        if aabb_within_tolerance(aabb, point, tolerance) {
            *best = Some(SnapshotObject {
                id: record.id,
                world_matrix: parent_world,
                bounds_parent: record.bounds,
                aabb,
            });
        }
        topmost_visit(
            doc,
            child,
            parent_world.compose(record.transform),
            point,
            tolerance,
            best,
        );
    }
}

/// Selects snapshot objects for a region gesture, sorted by id.
fn select_region(mode: SelectMode, path: &[Sample], snapshot: &[SnapshotObject]) -> Vec<ObjId> {
    let mut ids = Vec::new();
    match mode {
        SelectMode::Tap => {}
        SelectMode::Marquee => {
            if let Some(rect) = marquee_rect(path) {
                for object in snapshot {
                    if aabb_intersects_rect(object.aabb, rect) {
                        ids.push(object.id);
                    }
                }
            }
        }
        SelectMode::Lasso => {
            if path.len() >= 3 {
                for object in snapshot {
                    let center = Vec2::new(
                        object.aabb.x + object.aabb.w * 0.5,
                        object.aabb.y + object.aabb.h * 0.5,
                    );
                    if point_in_polygon(center, path) {
                        ids.push(object.id);
                    }
                }
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The marquee rectangle spanned by the path, or `None` when it has no area.
fn marquee_rect(path: &[Sample]) -> Option<Rect> {
    let first = path.first()?;
    let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
    for sample in &path[1..] {
        left = left.min(sample.x);
        top = top.min(sample.y);
        right = right.max(sample.x);
        bottom = bottom.max(sample.y);
    }
    let width = right - left;
    let height = bottom - top;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(Rect::new(left, top, width, height))
}

/// Standard ray-casting point-in-polygon test.
fn point_in_polygon(point: Vec2, path: &[Sample]) -> bool {
    if path.is_empty() {
        return false;
    }
    let mut inside = false;
    let count = path.len();
    let mut previous = count - 1;
    for index in 0..count {
        let a = &path[index];
        let b = &path[previous];
        let crosses = (a.y > point.y) != (b.y > point.y)
            && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x;
        if crosses {
            inside = !inside;
        }
        previous = index;
    }
    inside
}

/// True when `aabb` intersects `rect` inclusively.
fn aabb_intersects_rect(aabb: Rect, rect: Rect) -> bool {
    aabb.x <= rect.x + rect.w
        && aabb.x + aabb.w >= rect.x
        && aabb.y <= rect.y + rect.h
        && aabb.y + aabb.h >= rect.y
}

/// True when `point` lies inside `aabb` expanded by `tolerance`.
fn aabb_within_tolerance(aabb: Rect, point: Vec2, tolerance: f32) -> bool {
    point.x >= aabb.x - tolerance
        && point.x <= aabb.x + aabb.w + tolerance
        && point.y >= aabb.y - tolerance
        && point.y <= aabb.y + aabb.h + tolerance
}

/// Maps a parent-space rectangle through `matrix` into its world AABB.
fn rect_under(matrix: Mat2x3, rect: Rect) -> Rect {
    let corners = [
        Vec2::new(rect.x, rect.y),
        Vec2::new(rect.x + rect.w, rect.y),
        Vec2::new(rect.x, rect.y + rect.h),
        Vec2::new(rect.x + rect.w, rect.y + rect.h),
    ];
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for corner in corners {
        let point = matrix.transform_point(corner);
        left = left.min(point.x);
        top = top.min(point.y);
        right = right.max(point.x);
        bottom = bottom.max(point.y);
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// Eight OBB handles around one object's parent-space bounds.
fn obb_handles(object: &SnapshotObject) -> Vec<Handle> {
    let Rect { x, y, w, h } = object.bounds_parent;
    let matrix = object.world_matrix;
    let nw = matrix.transform_point(Vec2::new(x, y));
    let ne = matrix.transform_point(Vec2::new(x + w, y));
    let se = matrix.transform_point(Vec2::new(x + w, y + h));
    let sw = matrix.transform_point(Vec2::new(x, y + h));
    let midpoint = |a: Vec2, b: Vec2| Vec2::new(a.x.midpoint(b.x), a.y.midpoint(b.y));
    alloc::vec![
        Handle {
            kind: HandleKind::N,
            position: midpoint(nw, ne),
        },
        Handle {
            kind: HandleKind::NE,
            position: ne,
        },
        Handle {
            kind: HandleKind::E,
            position: midpoint(ne, se),
        },
        Handle {
            kind: HandleKind::SE,
            position: se,
        },
        Handle {
            kind: HandleKind::S,
            position: midpoint(se, sw),
        },
        Handle {
            kind: HandleKind::SW,
            position: sw,
        },
        Handle {
            kind: HandleKind::W,
            position: midpoint(sw, nw),
        },
        Handle {
            kind: HandleKind::NW,
            position: nw,
        },
    ]
}

/// Four corner handles of a multi-selection world AABB.
fn aabb_handles(bounds: Rect) -> Vec<Handle> {
    let Rect { x, y, w, h } = bounds;
    alloc::vec![
        Handle {
            kind: HandleKind::NE,
            position: Vec2::new(x + w, y),
        },
        Handle {
            kind: HandleKind::SE,
            position: Vec2::new(x + w, y + h),
        },
        Handle {
            kind: HandleKind::SW,
            position: Vec2::new(x, y + h),
        },
        Handle {
            kind: HandleKind::NW,
            position: Vec2::new(x, y),
        },
    ]
}
