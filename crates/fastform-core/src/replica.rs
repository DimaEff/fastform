//! Replica sidecar counters and fresh replica identities (`design/48 §1.10`,
//! `design/45 §2.1`, `design/49 §7`).
//!
//! The logical document stores objects, tombstones and the actor counter
//! table, but the `(next_seq, next_op)` counters are host-side sidecar state.
//! Reopening with the sidecar keeps them monotone; opening without one gives
//! the document a fresh actor with the default `1/2` counters.

use fastform_api::{ActorId, ActorRecord, DocumentHeader};

use crate::error::ApplyError;

/// The replica identity and counters returned by `ff_doc_replica`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replica {
    /// The local actor that issues this replica's change sets.
    pub actor: ActorId,
    /// The next local transaction sequence number.
    pub next_seq: u64,
    /// The next local operation counter.
    pub next_op: u64,
}

impl Replica {
    /// The sequence number a fresh replica starts at.
    pub const FIRST_SEQ: u64 = 1;
    /// The operation counter a fresh replica starts at.
    pub const FIRST_OP: u64 = 2;

    /// Validates a sidecar replica and resolves its actor.
    ///
    /// A zero actor and zero or overflowed counters violate the sidecar
    /// contract (`design/49 §7`) and map to [`ApplyError::InvalidArgument`].
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for `actor == 0`, zero
    /// counters, or a counter at `u64::MAX`.
    pub fn from_sidecar(actor: u64, next_seq: u64, next_op: u64) -> Result<Self, ApplyError> {
        let actor = ActorId::new(actor).ok_or(ApplyError::InvalidArgument)?;
        validate_counters(next_seq, next_op)?;
        Ok(Self {
            actor,
            next_seq,
            next_op,
        })
    }

    /// Checks the explicit replica's counters against the sidecar contract.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError::InvalidArgument`] for zero or overflowed
    /// counters.
    pub fn validate(&self) -> Result<(), ApplyError> {
        validate_counters(self.next_seq, self.next_op)
    }
}

/// Rejects zero counters and counters that cannot advance without overflow.
fn validate_counters(next_seq: u64, next_op: u64) -> Result<(), ApplyError> {
    if next_seq == 0 || next_op == 0 || next_seq == u64::MAX || next_op == u64::MAX {
        Err(ApplyError::InvalidArgument)
    } else {
        Ok(())
    }
}

/// Derives a fresh replica for a document opened without a sidecar.
///
/// The core reads no clock and generates no randomness: the host-supplied
/// document id supplies the entropy, and any actor already present in the
/// header is skipped so the fresh replica cannot collide with an existing
/// one.
pub(crate) fn fresh_replica(header: &DocumentHeader) -> Replica {
    let bytes = header.document_id.as_bytes();
    let mut seed = u64::from_be_bytes(bytes[..8].try_into().expect("document id is 16 bytes"));
    let tail = u64::from_be_bytes(bytes[8..].try_into().expect("document id is 16 bytes"));
    seed ^= tail.rotate_left(17);
    if seed == 0 {
        seed = 1;
    }
    while header.actors.iter().any(|record| record.id.get() == seed) {
        seed = seed.wrapping_add(1);
        if seed == 0 {
            seed = 1;
        }
    }
    Replica {
        actor: ActorId::new(seed).expect("fresh actors are non-zero"),
        next_seq: Replica::FIRST_SEQ,
        next_op: Replica::FIRST_OP,
    }
}

/// Adds an actor record for `actor` when the header has none.
///
/// The counter starts above every existing id issued by `actor`, so an actor
/// reopened from a sidecar can continue allocating without reusing a
/// counter.
pub(crate) fn ensure_actor(
    header: &mut DocumentHeader,
    actor: ActorId,
    max_existing_counter: Option<u64>,
) {
    if header.actors.iter().any(|record| record.id == actor) {
        return;
    }
    let next_counter = max_existing_counter.map_or(2, |counter| counter.saturating_add(1).max(2));
    header.actors.push(ActorRecord {
        id: actor,
        name: None,
        color: None,
        next_counter,
    });
}
