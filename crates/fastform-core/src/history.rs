//! Undo/redo history and the fresh change sets the core issues itself.
//!
//! History holds only local `User`/`Plugin` sets (`design/46 §1.6`). `Undo`
//! and `Redo` are ordinary change sets built at the moment of the gesture, so
//! `generation` grows and no revision is rolled back.

use alloc::vec;
use alloc::vec::Vec;

use fastform_api::{Base, ChangeSet, MAX_OPS, Op, Origin, Precondition, TxId};

use crate::document::Document;
use crate::error::ApplyError;

/// The maximum number of change sets kept for undo.
pub(crate) const HISTORY_LIMIT: usize = 256;

/// One recorded local change set and its inverse operations.
#[derive(Clone, Debug)]
pub(crate) struct HistoryEntry {
    /// The applied set; redo replays its operations.
    pub(crate) applied: ChangeSet,
    /// The inverse operations, already in application order.
    pub(crate) inverse: Vec<Op>,
    /// The unit of undo: `gesture` or the set's own transaction.
    pub(crate) group: TxId,
    /// The transaction this entry undoes or redoes.
    pub(crate) of: TxId,
}

/// The local undo and redo stacks.
#[derive(Debug, Default)]
pub(crate) struct History {
    pub(crate) undo: Vec<HistoryEntry>,
    pub(crate) redo: Vec<HistoryEntry>,
}

impl History {
    /// Returns the public snapshot of the stacks (`design/48 §1.3`).
    pub(crate) fn state(&self) -> HistoryState {
        HistoryState {
            can_undo: !self.undo.is_empty(),
            can_redo: !self.redo.is_empty(),
            undo_depth: u64::try_from(self.undo.len()).unwrap_or(u64::MAX),
            redo_depth: u64::try_from(self.redo.len()).unwrap_or(u64::MAX),
        }
    }
}

/// A snapshot of the local undo/redo stacks (`design/48 §1.3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryState {
    /// True when at least one local gesture can be undone.
    pub can_undo: bool,
    /// True when at least one undone gesture can be redone.
    pub can_redo: bool,
    /// The number of undo entries.
    pub undo_depth: u64,
    /// The number of redo entries.
    pub redo_depth: u64,
}

impl Document {
    /// Returns the undo/redo stack state (`design/48 §1.3`).
    #[must_use]
    pub fn history_state(&self) -> HistoryState {
        self.history.state()
    }

    /// Returns the lamport time of the next local set.
    pub(crate) fn next_lamport(&self) -> u64 {
        self.header
            .frontier
            .iter()
            .map(|leaf| leaf.lamport)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// Wraps operations into a fresh local change set.
    pub(crate) fn local_change_set(
        &self,
        origin: Origin,
        ops: Vec<Op>,
        gesture: Option<TxId>,
        pre: Vec<Precondition>,
    ) -> ChangeSet {
        ChangeSet {
            schema: fastform_api::CHANGESET_SCHEMA_V1,
            doc: self.header.document_id,
            tx: TxId {
                actor: self.local_actor,
                seq: self.next_seq,
            },
            lamport: self.next_lamport(),
            base: Base {
                rev: self.header.generation,
                deps: self.header.frontier.clone(),
            },
            start_op: self.next_op,
            origin,
            gesture,
            pre,
            ops,
            unknown: Vec::new(),
        }
    }

    /// Records a local set and makes it the newest undo entry.
    pub(crate) fn record_history(&mut self, entry: HistoryEntry) {
        self.history.undo.push(entry);
        self.history.redo.clear();
        trim(&mut self.history.undo);
    }

    /// Undoes the newest gesture.
    ///
    /// Returns the transaction of the undo set, or `None` when there is
    /// nothing to undo. The undo set applies atomically: on failure the
    /// history does not move.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::LimitExceeded`] when the combined inverse exceeds
    /// [`MAX_OPS`], and any error of [`Document::apply`] for the generated
    /// set.
    pub fn undo(&mut self) -> Result<Option<TxId>, ApplyError> {
        if self.poisoned {
            return Err(ApplyError::Poisoned);
        }
        let Some(group) = self.history.undo.last().map(|entry| entry.group) else {
            return Ok(None);
        };
        let start = group_start(&self.history.undo, group);
        let mut ops = Vec::new();
        for entry in self.history.undo[start..].iter().rev() {
            ops.extend(entry.inverse.iter().cloned());
        }
        if ops.len() > MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        let of = self.history.undo[start].of;
        let set = self.local_change_set(
            Origin::Undo { of },
            ops,
            Some(group),
            vec![Precondition::DocRev {
                rev: self.header.generation,
            }],
        );
        let tx = set.tx;
        self.apply(&set)?;
        let entries = self.history.undo.split_off(start);
        self.history.redo.extend(entries);
        Ok(Some(tx))
    }

    /// Redoes the newest undone gesture.
    ///
    /// Returns the transaction of the redo set, or `None` when there is
    /// nothing to redo.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::LimitExceeded`] when the combined operations
    /// exceed [`MAX_OPS`], and any error of [`Document::apply`] for the
    /// generated set.
    pub fn redo(&mut self) -> Result<Option<TxId>, ApplyError> {
        if self.poisoned {
            return Err(ApplyError::Poisoned);
        }
        let Some(group) = self.history.redo.last().map(|entry| entry.group) else {
            return Ok(None);
        };
        let start = group_start(&self.history.redo, group);
        let mut ops = Vec::new();
        for entry in &self.history.redo[start..] {
            ops.extend(entry.applied.ops.iter().cloned());
        }
        if ops.len() > MAX_OPS {
            return Err(ApplyError::LimitExceeded { limit: "ops" });
        }
        let of = self.history.redo[start].of;
        let set = self.local_change_set(
            Origin::Redo { of },
            ops,
            Some(group),
            vec![Precondition::DocRev {
                rev: self.header.generation,
            }],
        );
        let tx = set.tx;
        self.apply(&set)?;
        let entries = self.history.redo.split_off(start);
        self.history.undo.extend(entries);
        trim(&mut self.history.undo);
        Ok(Some(tx))
    }
}

/// Returns the first index of the trailing group `group`.
fn group_start(entries: &[HistoryEntry], group: TxId) -> usize {
    entries
        .iter()
        .rposition(|entry| entry.group != group)
        .map_or(0, |index| index.saturating_add(1))
}

/// Drops the oldest entries above [`HISTORY_LIMIT`].
fn trim(entries: &mut Vec<HistoryEntry>) {
    if entries.len() > HISTORY_LIMIT {
        let excess = entries.len() - HISTORY_LIMIT;
        entries.drain(..excess);
    }
}
