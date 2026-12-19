//! Eraser session logic (`design/41 §6.2`, `design/48 §4.3`).
//!
//! The plugin-owned [`Eraser`] is pure; this session batches samples into
//! [`Probe`]s, accumulates unique hits and asks the eraser for one
//! object-level plan. The host builds the [`ChangeSet`] from that plan without
//! mutating the document first, so a rejected plan leaves no trace.

use alloc::vec::Vec;

use fastform_api::{
    ChangeSet, DocView, EditPlan, EraseMode, EraseOp, Eraser, Hit, ObjId, Probe, Sample,
};

use crate::{ApplyError, Document};

/// One live eraser gesture.
#[derive(Clone, Debug, Default)]
pub struct EraserSession {
    /// The unique hits, in first-hit order.
    hits: Vec<Hit>,
}

impl EraserSession {
    /// Starts an empty eraser session.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one sample batch to the eraser and returns the accumulated hits.
    ///
    /// The batch is split into probes of at most eight points; every sample is
    /// part of the gesture, so a long sweep hits every object it crosses.
    pub fn update(
        &mut self,
        eraser: &dyn Eraser,
        doc: &dyn DocView,
        samples: &[Sample],
        tolerance: f32,
    ) -> &[Hit] {
        let radius = if tolerance.is_finite() && tolerance > 0.0 {
            tolerance
        } else {
            0.0
        };
        for chunk in samples.chunks(8) {
            let probe = Probe::new(chunk, radius);
            for hit in eraser.hit_test(doc, probe) {
                if !self.hits.iter().any(|existing| existing.id == hit.id) {
                    self.hits.push(hit);
                }
            }
        }
        &self.hits
    }

    /// Returns the accumulated hits.
    #[must_use]
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// Asks the eraser for one object-level plan over the accumulated hits.
    #[must_use]
    pub fn plan(&self, eraser: &dyn Eraser) -> EditPlan {
        eraser.plan(&self.hits, EraseMode::Object)
    }
}

/// Builds the single `ChangeSet` for a plan without applying it.
///
/// Only object-level `EraseOp::Delete` is valid in M4; an empty plan yields a
/// canonical no-op set so the size query stays stable. The hit ids are passed
/// to [`Document::edit_delete`] so the host keeps ownership of the semantic
/// delete and its cascade.
///
/// # Errors
///
/// Returns [`ApplyError::Unsupported`] for M5 split/mask operations, and the
/// errors of [`Document::edit_delete`] for a missing id or a limit overflow.
pub fn plan_to_change_set(doc: &mut Document, plan: &EditPlan) -> Result<ChangeSet, ApplyError> {
    let mut ids: Vec<ObjId> = Vec::new();
    for op in &plan.ops {
        match op {
            EraseOp::Delete { ids: batch } => {
                for &id in batch {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            EraseOp::Split { .. } | EraseOp::Mask { .. } => {
                return Err(ApplyError::Unsupported);
            }
        }
    }
    if ids.is_empty() {
        doc.noop_change_set()
    } else {
        doc.edit_delete(&ids)
    }
}
