//! Change sets: the atomic unit of document mutation.
//!
//! A change set is applied whole or not at all. Its envelope carries the
//! document id (so a set cannot be replayed into another document), the
//! transaction identity `(actor, seq)`, the lamport clock, the causal base and
//! the operations themselves. The wire layout is `design/45 §8.1`; the
//! semantics are `design/45 §5`.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::Unknown;
use crate::document::{ObjectRecord, Payload};
use crate::error::ErrorCode;
use crate::geometry::Sample;
use crate::id::{ActorId, DocumentId, ObjId, TxId};
use crate::order::OrderKey;
use crate::patch::{
    MAX_PAYLOAD_BYTES, MAX_PAYLOAD_OVERHEAD, Patch, validate_opaque, validate_samples,
};
use crate::version::PluginId;

/// The change set envelope version understood by this build.
pub const CHANGESET_SCHEMA_V1: u16 = 1;

/// The maximum number of operations in one change set.
pub const MAX_OPS: usize = 4096;

/// The maximum encoded `CBOR` size of one change set.
///
/// `design/45 §5` fixes the envelope at 1 MiB: a larger set is
/// [`ErrorCode::LimitExceeded`] and is never partially applied. The encoder
/// refuses to write such a set so a Rust host cannot produce a file the reader
/// rejects.
pub const MAX_CHANGESET_BYTES: usize = 1_048_576;

/// One atomic set of document changes.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSet {
    /// The envelope version; `1` in `M1`.
    pub schema: u16,
    /// The document this set belongs to.
    pub doc: DocumentId,
    /// The transaction identity: actor and monotonic sequence number.
    pub tx: TxId,
    /// The lamport time: `1 + max(deps.lamport)`, `1` for the first set.
    pub lamport: u64,
    /// The local revision and the causal parents.
    pub base: Base,
    /// The counter of the first operation; the `i`-th op has `start_op + i`.
    pub start_op: u64,
    /// Why the set was produced.
    pub origin: Origin,
    /// The first set of a gesture; `None` for a standalone step.
    pub gesture: Option<TxId>,
    /// Preconditions checked before applying; empty in `M1`.
    pub pre: Vec<Precondition>,
    /// The operations; `0..=4096`, an empty set is a valid no-op.
    pub ops: Vec<Op>,
    /// Unknown envelope fields; preserved but never applied.
    pub unknown: Unknown,
}

impl ChangeSet {
    /// Validates the envelope and every operation against the `M1` limits.
    ///
    /// The check is local to the set: it verifies counts, sample and payload
    /// sizes, the sequence number, the schema version, the `Add` actor rule
    /// and that no removal leaves a live child that the same set creates or
    /// moves. Whether an existing document object still has live children is
    /// checked by `apply`, which is the only place that sees the document.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Unsupported`] for an unknown schema,
    /// [`ErrorCode::Protocol`] for `seq == 0`, [`ErrorCode::LimitExceeded`]
    /// for a count or size above the limit, [`ErrorCode::Malformed`] for an
    /// invalid field combination, [`ErrorCode::Denied`] when an `Add` id
    /// belongs to another actor or a plugin writes a foreign `Ext` or
    /// `Add.ext` namespace, and [`ErrorCode::Conflict`] when a removal leaves
    /// a live child inside the set.
    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.schema != CHANGESET_SCHEMA_V1 {
            return Err(ErrorCode::Unsupported);
        }
        if self.tx.seq == 0 {
            return Err(ErrorCode::Protocol);
        }
        if self.ops.len() > MAX_OPS {
            return Err(ErrorCode::LimitExceeded);
        }
        for op in &self.ops {
            op.validate(self.tx.actor, &self.origin)?;
        }
        self.validate_removals()
    }

    /// Rejects a removal whose child stays live in the same set.
    ///
    /// Only objects touched by this set are visible. A child that exists in
    /// the document but is not mentioned here is enforced by `apply`.
    fn validate_removals(&self) -> Result<(), ErrorCode> {
        let mut final_state: BTreeMap<ObjId, Option<ObjId>> = BTreeMap::new();
        for op in &self.ops {
            match op {
                Op::Add { object } => {
                    final_state.insert(object.id, Some(object.parent));
                }
                Op::Remove { id } => {
                    final_state.insert(*id, None);
                }
                Op::Move { id, parent, .. } => {
                    final_state.insert(*id, Some(*parent));
                }
                Op::Modify { .. } | Op::Ext { .. } => {}
            }
        }
        for state in final_state.values() {
            let Some(parent) = state else {
                continue;
            };
            if final_state.get(parent) == Some(&None) {
                return Err(ErrorCode::Conflict);
            }
        }
        Ok(())
    }
}

/// A reference to one applied change set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeRef {
    /// The change set identity.
    pub tx: TxId,
    /// The change set lamport time.
    pub lamport: u64,
}

/// The local revision and the causal parents of a change set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    /// The local document revision; a hint for remote sets.
    pub rev: u64,
    /// The causal parents; empty or one leaf in linear mode.
    pub deps: Vec<ChangeRef>,
}

/// Who produced a change set and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A local user action.
    User,
    /// A plugin action inside its granted capabilities.
    Plugin(PluginId),
    /// A set received from another replica.
    Remote(ActorId),
    /// A replay of a recorded set.
    Replay,
    /// A set derived by the core, for example an inverse.
    Derived,
    /// Undo of an earlier transaction.
    Undo {
        /// The transaction being undone.
        of: TxId,
    },
    /// Redo of an earlier transaction.
    Redo {
        /// The transaction being redone.
        of: TxId,
    },
}

/// A condition that must hold before the set is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precondition {
    /// The document is at this revision.
    DocRev {
        /// The expected revision.
        rev: u64,
    },
    /// The object exists.
    Exists {
        /// The object id.
        id: ObjId,
    },
    /// The object does not exist.
    Absent {
        /// The object id.
        id: ObjId,
    },
    /// The record was last changed at this stamp.
    RecordAt {
        /// The object id.
        id: ObjId,
        /// The expected lamport time.
        lamport: u64,
        /// The expected actor.
        actor: ActorId,
    },
    /// The object has this parent.
    Parent {
        /// The object id.
        id: ObjId,
        /// The expected parent.
        parent: ObjId,
    },
}

/// One document mutation.
#[allow(
    clippy::large_enum_variant,
    reason = "`design/45 §5` fixes `Op::Add` to inline the whole `ObjectRecord`; boxing it would change the contract shape"
)]
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Insert a new object; `parent` and `pos` live inside the record.
    Add {
        /// The complete object record.
        object: ObjectRecord,
    },
    /// Remove an object; its id survives as a tombstone.
    Remove {
        /// The object id.
        id: ObjId,
    },
    /// Change declared fields of an object.
    Modify {
        /// The object id.
        id: ObjId,
        /// The changed fields.
        patch: Patch,
    },
    /// Change the parent and the sibling position in one step.
    Move {
        /// The object id.
        id: ObjId,
        /// The new parent; [`ObjId::ROOT`] for the top level.
        parent: ObjId,
        /// The new sibling order key.
        pos: OrderKey,
    },
    /// Write plugin data in the plugin's own namespace.
    Ext {
        /// The object id.
        id: ObjId,
        /// The plugin namespace.
        ns: PluginId,
        /// The previous value, filled by the host.
        before: Option<Vec<u8>>,
        /// The new value; `None` removes the key.
        after: Option<Vec<u8>>,
    },
}

impl Op {
    /// Validates one operation against the set-level identity and limits.
    fn validate(&self, tx_actor: ActorId, origin: &Origin) -> Result<(), ErrorCode> {
        match self {
            Self::Add { object } => {
                validate_object_id(object.id)?;
                if object.parent == ObjId::NONE || object.parent == object.id {
                    return Err(ErrorCode::Malformed);
                }
                if let Some(expected) = expected_add_actor(origin, tx_actor)
                    && object.id.actor() != expected
                {
                    return Err(ErrorCode::Denied);
                }
                // `design/45 §5`: a plugin may write only its own namespace.
                // An `Add` carries its `ext` entries inline, so the same rule
                // applies to every key there, not only to `Op::Ext`.
                if let Origin::Plugin(owner) = origin
                    && object.ext.keys().any(|namespace| namespace != owner)
                {
                    return Err(ErrorCode::Denied);
                }
                validate_payload(&object.payload)?;
                for bytes in object.ext.values() {
                    validate_opaque(bytes)?;
                }
                Ok(())
            }
            Self::Remove { id } => validate_object_id(*id),
            Self::Modify { id, patch } => {
                validate_object_id(*id)?;
                patch.validate()
            }
            Self::Move { id, parent, .. } => {
                validate_object_id(*id)?;
                if *parent == ObjId::NONE || *parent == *id {
                    return Err(ErrorCode::Malformed);
                }
                Ok(())
            }
            Self::Ext {
                id,
                ns,
                before,
                after,
            } => {
                validate_object_id(*id)?;
                // `design/45 §5`: a plugin may write only its own namespace;
                // the host decides `User`/`Undo`/`Redo` namespaces.
                if let Origin::Plugin(owner) = origin
                    && owner != ns
                {
                    return Err(ErrorCode::Denied);
                }
                if let Some(bytes) = before {
                    validate_opaque(bytes)?;
                }
                if let Some(bytes) = after {
                    validate_opaque(bytes)?;
                }
                Ok(())
            }
        }
    }
}

/// Rejects the sentinel ids as operation targets.
fn validate_object_id(id: ObjId) -> Result<(), ErrorCode> {
    if id == ObjId::ROOT || id == ObjId::NONE {
        Err(ErrorCode::Malformed)
    } else {
        Ok(())
    }
}

/// The actor an `Add` id must belong to, or `None` when undo/redo may restore
/// any original actor.
fn expected_add_actor(origin: &Origin, tx_actor: ActorId) -> Option<ActorId> {
    match origin {
        Origin::User | Origin::Plugin(_) | Origin::Replay | Origin::Derived => Some(tx_actor),
        Origin::Remote(actor) => Some(*actor),
        Origin::Undo { .. } | Origin::Redo { .. } => None,
    }
}

/// Validates the size limits of a payload carried by `Add`.
fn validate_payload(payload: &Payload) -> Result<(), ErrorCode> {
    match payload {
        Payload::Stroke(stroke) => {
            validate_samples(&stroke.samples)?;
            validate_opaque(&stroke.style.extra)?;
            // The encoder caps the whole payload, so the style extras share
            // the sample budget rather than sitting outside it.
            let encoded = stroke
                .samples
                .len()
                .saturating_mul(core::mem::size_of::<Sample>())
                .saturating_add(MAX_PAYLOAD_OVERHEAD)
                .saturating_add(stroke.style.extra.len());
            if encoded > MAX_PAYLOAD_BYTES {
                return Err(ErrorCode::LimitExceeded);
            }
            Ok(())
        }
        Payload::Embedded(embedded) => validate_opaque(&embedded.settings),
        Payload::Plugin(plugin) => {
            if plugin.schema == 0 || !plugin.type_id.is_valid() {
                return Err(ErrorCode::Malformed);
            }
            // `data` sits inside the 1 MiB payload map, so reserve the same
            // framing budget the stroke path uses. Otherwise the validator
            // would accept a record the encoder must reject (`I2`).
            let framed = plugin.data.len().checked_add(MAX_PAYLOAD_OVERHEAD);
            if framed.is_none_or(|bytes| bytes > MAX_PAYLOAD_BYTES) {
                return Err(ErrorCode::LimitExceeded);
            }
            Ok(())
        }
        Payload::Unavailable(unavailable) => {
            if unavailable.original_bytes.len() > MAX_PAYLOAD_BYTES {
                Err(ErrorCode::LimitExceeded)
            } else {
                Ok(())
            }
        }
        Payload::Image(_) | Payload::Group(_) => Ok(()),
    }
}
