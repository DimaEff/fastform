//! The derived bounds index: a deterministic STR R-tree over world-space
//! AABBs (`design/46 §1.4`).
//!
//! The index is never serialized and never enters undo. Every mutation only
//! calls [`BoundsIndex::mark_dirty`]; the first query after a change rebuilds
//! the whole tree. The deliberately narrow contract has four methods —
//! `mark_dirty`, `rebuild`, `query_into`, `len` — because M2 changes the
//! document on a gesture, not on a frame, and has no measured need for
//! incremental insertion.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Range;

use fastform_api::{Mat2x3, ObjId, ObjectRecord, Rect, Vec2};

/// The number of entries in a leaf and of children in an internal node.
const NODE_CAPACITY: usize = 16;

/// The revision value of a tree that must be rebuilt.
pub(crate) const UNBUILT: u64 = u64::MAX;

/// The maps the index derives its entries from.
pub(crate) struct DocumentState<'a> {
    pub(crate) objects: &'a BTreeMap<ObjId, ObjectRecord>,
    pub(crate) children: &'a BTreeMap<ObjId, Vec<ObjId>>,
    pub(crate) generation: u64,
}

/// One leaf entry: a live object, its world-space AABB and its draw order.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) id: ObjId,
    aabb: [f32; 4],
    /// The depth-first preorder rank from `ROOT`: parents before children,
    /// children in `(pos, actor, counter)` order. Larger values are on top.
    z: u32,
}

/// One tree node: a leaf over `entries` or an internal node over `nodes`.
#[derive(Debug)]
struct Node {
    aabb: [f32; 4],
    range: Range<u32>,
    leaf: bool,
}

/// The lazily rebuilt bounds index.
#[derive(Debug)]
pub(crate) struct BoundsIndex {
    /// The generation the tree was built for, or [`UNBUILT`].
    pub(crate) revision: u64,
    nodes: Vec<Node>,
    pub(crate) entries: Vec<Entry>,
    root: Option<usize>,
}

impl BoundsIndex {
    /// Creates an empty, dirty index.
    pub(crate) fn new() -> Self {
        Self {
            revision: UNBUILT,
            nodes: Vec::new(),
            entries: Vec::new(),
            root: None,
        }
    }

    /// Marks the tree stale after a committed change.
    pub(crate) fn mark_dirty(&mut self) {
        self.revision = UNBUILT;
    }

    /// Rebuilds the whole tree from `state`.
    ///
    /// Entries are sorted by `(center_x, center_y, id)` with the bitwise
    /// `f32` total order, sliced into vertical strips and then into horizontal
    /// leaves: classic STR, fully deterministic.
    pub(crate) fn rebuild(&mut self, state: &DocumentState<'_>) {
        self.entries.clear();
        self.nodes.clear();
        self.root = None;

        let mut stack: Vec<(ObjId, Mat2x3)> = alloc::vec![(ObjId::ROOT, Mat2x3::IDENTITY)];
        let mut next_z = 0_u32;
        while let Some((id, world_bounds)) = stack.pop() {
            let world_object = if id == ObjId::ROOT {
                Mat2x3::IDENTITY
            } else {
                let Some(record) = state.objects.get(&id) else {
                    continue;
                };
                self.entries.push(Entry {
                    id,
                    aabb: rect_aabb(world_bounds, record.bounds),
                    z: next_z,
                });
                next_z = next_z.saturating_add(1);
                world_bounds.compose(record.transform)
            };
            let Some(children) = state.children.get(&id) else {
                continue;
            };
            // Push in reverse so the stack pops the first child first: the
            // resulting order is the renderer's depth-first preorder.
            for child in children.iter().rev() {
                if state.objects.contains_key(child) {
                    stack.push((*child, world_object));
                }
            }
        }

        self.entries.sort_by(|left, right| {
            (center_x(left.aabb), center_y(left.aabb), left.id).cmp(&(
                center_x(right.aabb),
                center_y(right.aabb),
                right.id,
            ))
        });

        let count = self.entries.len();
        if count == 0 {
            self.revision = state.generation;
            return;
        }

        let leaf_count = count.div_ceil(NODE_CAPACITY);
        let strips = integer_sqrt_ceil(leaf_count).max(1);
        let leaves_per_strip = leaf_count.div_ceil(strips);
        let entries_per_strip = leaves_per_strip.saturating_mul(NODE_CAPACITY);

        let mut leaves: Vec<Range<usize>> = Vec::new();
        let mut strip_start = 0;
        while strip_start < count {
            let strip_end = (strip_start + entries_per_strip).min(count);
            self.entries[strip_start..strip_end]
                .sort_by_key(|entry| (center_y(entry.aabb), entry.id));
            let mut leaf_start = strip_start;
            while leaf_start < strip_end {
                let leaf_end = (leaf_start + NODE_CAPACITY).min(strip_end);
                leaves.push(leaf_start..leaf_end);
                leaf_start = leaf_end;
            }
            strip_start = strip_end;
        }

        for range in &leaves {
            let aabb = entries_aabb(&self.entries[range.clone()]);
            let start = u32_from_usize(range.start);
            let end = u32_from_usize(range.end);
            self.nodes.push(Node {
                aabb,
                range: start..end,
                leaf: true,
            });
        }

        let mut level_start = 0;
        let mut level_end = self.nodes.len();
        while level_end - level_start > 1 {
            let mut child = level_start;
            while child < level_end {
                let child_end = (child + NODE_CAPACITY).min(level_end);
                let aabb = nodes_aabb(&self.nodes[child..child_end]);
                let start = u32_from_usize(child);
                let end = u32_from_usize(child_end);
                self.nodes.push(Node {
                    aabb,
                    range: start..end,
                    leaf: false,
                });
                child = child_end;
            }
            level_start = level_end;
            level_end = self.nodes.len();
        }

        self.root = Some(self.nodes.len().saturating_sub(1));
        self.revision = state.generation;
    }

    /// Appends the ids whose world AABB intersects `rect`, sorted by id.
    pub(crate) fn query_into(&self, rect: Rect, out: &mut Vec<ObjId>) {
        let Some(root) = self.root else {
            return;
        };
        let first = out.len();
        let mut stack = alloc::vec![root];
        while let Some(index) = stack.pop() {
            let Some(node) = self.nodes.get(index) else {
                continue;
            };
            if !aabb_intersects(node.aabb, rect) {
                continue;
            }
            let start = usize_from_u32(node.range.start);
            let end = usize_from_u32(node.range.end);
            if node.leaf {
                for entry in &self.entries[start..end] {
                    if aabb_intersects(entry.aabb, rect) {
                        out.push(entry.id);
                    }
                }
            } else {
                for child in start..end {
                    stack.push(child);
                }
            }
        }
        out[first..].sort_unstable();
    }

    /// Appends the ids within `tolerance` of `point`, topmost first.
    ///
    /// The traversal mirrors [`Self::query_into`] over the tree, then orders
    /// candidates by descending draw rank (`z`), so the last object the
    /// renderer would draw comes first. Equal tolerance borders are inclusive.
    pub(crate) fn query_hit(&self, point: Vec2, tolerance: f32, out: &mut Vec<ObjId>) {
        let Some(root) = self.root else {
            return;
        };
        let tolerance = if tolerance.is_finite() && tolerance > 0.0 {
            tolerance
        } else {
            0.0
        };
        let query = Rect::new(
            point.x - tolerance,
            point.y - tolerance,
            tolerance + tolerance,
            tolerance + tolerance,
        );
        let mut hits: Vec<(u32, ObjId)> = Vec::new();
        let mut stack = alloc::vec![root];
        while let Some(index) = stack.pop() {
            let Some(node) = self.nodes.get(index) else {
                continue;
            };
            if !aabb_intersects(node.aabb, query) {
                continue;
            }
            let start = usize_from_u32(node.range.start);
            let end = usize_from_u32(node.range.end);
            if node.leaf {
                for entry in &self.entries[start..end] {
                    if aabb_within_tolerance(entry.aabb, point, tolerance) {
                        hits.push((entry.z, entry.id));
                    }
                }
            } else {
                for child in start..end {
                    stack.push(child);
                }
            }
        }
        hits.sort_unstable_by_key(|entry| core::cmp::Reverse(entry.0));
        out.extend(hits.into_iter().map(|(_, id)| id));
    }

    /// Returns the number of indexed live objects.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Maps a parent-space rectangle through `matrix` and returns
/// `[min_x, min_y, max_x, max_y]`.
pub(crate) fn rect_aabb(matrix: Mat2x3, rect: Rect) -> [f32; 4] {
    let corners = [
        Vec2::new(rect.x, rect.y),
        Vec2::new(rect.x + rect.w, rect.y),
        Vec2::new(rect.x, rect.y + rect.h),
        Vec2::new(rect.x + rect.w, rect.y + rect.h),
    ];
    let mut aabb = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for corner in corners {
        let point = matrix.transform_point(corner);
        aabb[0] = aabb[0].min(point.x);
        aabb[1] = aabb[1].min(point.y);
        aabb[2] = aabb[2].max(point.x);
        aabb[3] = aabb[3].max(point.y);
    }
    aabb
}

/// The union AABB of a slice of entries.
fn entries_aabb(entries: &[Entry]) -> [f32; 4] {
    let mut aabb = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for entry in entries {
        aabb[0] = aabb[0].min(entry.aabb[0]);
        aabb[1] = aabb[1].min(entry.aabb[1]);
        aabb[2] = aabb[2].max(entry.aabb[2]);
        aabb[3] = aabb[3].max(entry.aabb[3]);
    }
    aabb
}

/// The union AABB of a slice of nodes.
fn nodes_aabb(nodes: &[Node]) -> [f32; 4] {
    let mut aabb = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for node in nodes {
        aabb[0] = aabb[0].min(node.aabb[0]);
        aabb[1] = aabb[1].min(node.aabb[1]);
        aabb[2] = aabb[2].max(node.aabb[2]);
        aabb[3] = aabb[3].max(node.aabb[3]);
    }
    aabb
}

/// The `x` centre of an AABB in the bitwise `f32` total order.
fn center_x(aabb: [f32; 4]) -> u32 {
    order_bits(aabb[0].midpoint(aabb[2]))
}

/// The `y` centre of an AABB in the bitwise `f32` total order.
fn center_y(aabb: [f32; 4]) -> u32 {
    order_bits(aabb[1].midpoint(aabb[3]))
}

/// Maps a finite `f32` to a `u32` whose integer order matches the float order.
fn order_bits(value: f32) -> u32 {
    let bits = value.to_bits();
    if bits & 0x8000_0000 == 0 {
        bits | 0x8000_0000
    } else {
        !bits
    }
}

/// True when the two AABBs overlap; borders are inclusive so touching
/// rectangles are hits.
fn aabb_intersects(aabb: [f32; 4], rect: Rect) -> bool {
    aabb[0] <= rect.x + rect.w
        && aabb[2] >= rect.x
        && aabb[1] <= rect.y + rect.h
        && aabb[3] >= rect.y
}

/// True when `point` lies inside `aabb` expanded by `tolerance` on every side.
fn aabb_within_tolerance(aabb: [f32; 4], point: Vec2, tolerance: f32) -> bool {
    point.x >= aabb[0] - tolerance
        && point.x <= aabb[2] + tolerance
        && point.y >= aabb[1] - tolerance
        && point.y <= aabb[3] + tolerance
}

/// The smallest integer whose square is at least `value`.
fn integer_sqrt_ceil(value: usize) -> usize {
    let mut root: usize = 0;
    while root.saturating_mul(root) < value {
        root += 1;
    }
    root
}

/// A lossless widening of a tree offset.
fn u32_from_usize(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// A lossless widening of a tree offset.
fn usize_from_u32(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}
