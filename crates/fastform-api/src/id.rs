//! Identifiers: actors, objects, documents and transactions.

/// A stable replica identifier.
///
/// The host issues one random value per `(installation, document)`. The value
/// `0` is reserved for the [`ObjId::ROOT`] and [`ObjId::NONE`] sentinels and
/// is never issued.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActorId(u64);

impl ActorId {
    /// Creates an actor id, rejecting the reserved value `0`.
    #[must_use]
    pub const fn new(value: u64) -> Option<Self> {
        if value == 0 { None } else { Some(Self(value)) }
    }

    /// Returns the raw actor value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A globally unique object identifier: an actor and a per-actor counter.
///
/// Counters start at `2` because `0` and `1` are the [`ObjId::ROOT`] and
/// [`ObjId::NONE`] sentinels. Sorting by `(actor, counter)` is deterministic
/// and independent of insertion order. The pair is encoded as a 16-byte
/// `bstr`: `actor.to_be_bytes() || counter.to_be_bytes()`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjId {
    actor: ActorId,
    counter: u64,
}

impl ObjId {
    /// The parent of top-level objects.
    pub const ROOT: Self = Self {
        actor: ActorId(0),
        counter: 0,
    };

    /// The "no reference" sentinel.
    pub const NONE: Self = Self {
        actor: ActorId(0),
        counter: 1,
    };

    /// Creates an object id.
    ///
    /// Returns `None` when `actor` is the reserved `0` or when `counter` is
    /// below `2`, because those values name the sentinels.
    #[must_use]
    pub const fn new(actor: ActorId, counter: u64) -> Option<Self> {
        if actor.get() == 0 || counter < 2 {
            None
        } else {
            Some(Self { actor, counter })
        }
    }

    /// Returns the actor that issued the id.
    #[must_use]
    pub const fn actor(self) -> ActorId {
        self.actor
    }

    /// Returns the per-actor counter.
    #[must_use]
    pub const fn counter(self) -> u64 {
        self.counter
    }
}

/// The identity of a document: a `UUIDv7`-compatible 16-byte value.
///
/// The host creates it; the core never reads a clock or generates randomness.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentId([u8; 16]);

impl DocumentId {
    /// Creates a document id from its 16 bytes.
    #[must_use]
    pub const fn new(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Returns the 16 raw bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// The identity of one `ChangeSet`: an actor and a monotonic sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxId {
    /// The actor that produced the set.
    pub actor: ActorId,
    /// The actor's sequence number; it increases by one per set.
    pub seq: u64,
}

#[cfg(test)]
mod tests {
    use super::{ActorId, DocumentId, ObjId, TxId};
    use core::mem::size_of;

    #[test]
    fn actor_id_rejects_zero_and_round_trips() {
        assert!(ActorId::new(0).is_none());
        let actor = ActorId::new(7).expect("7 is a valid actor");
        assert_eq!(actor.get(), 7);
        assert_eq!(
            u64::MAX,
            ActorId::new(u64::MAX).expect("max is valid").get()
        );
    }

    #[test]
    fn obj_id_round_trips_and_reserves_sentinels() {
        let actor = ActorId::new(3).expect("3 is a valid actor");
        let id = ObjId::new(actor, 9).expect("9 is a valid counter");
        assert_eq!(id.actor(), actor);
        assert_eq!(id.counter(), 9);
        assert!(ObjId::new(actor, 0).is_none());
        assert!(ObjId::new(actor, 1).is_none());
        assert_eq!(ObjId::ROOT.counter(), 0);
        assert_eq!(ObjId::NONE.counter(), 1);
        assert_eq!(ObjId::ROOT.actor().get(), 0);
        assert_eq!(ObjId::NONE.actor().get(), 0);
        assert_ne!(ObjId::ROOT, ObjId::NONE);
        assert_eq!(size_of::<ObjId>(), 16);
        assert_eq!(
            ObjId::new(actor, u64::MAX).expect("the counter is not limited to 48 bits"),
            ObjId::new(actor, u64::MAX).expect("deterministic")
        );
    }

    #[test]
    fn obj_id_ordering_is_actor_then_counter() {
        let low_actor = ActorId::new(1).expect("valid");
        let high_actor = ActorId::new(2).expect("valid");
        let a = ObjId::new(low_actor, u64::MAX).expect("valid");
        let b = ObjId::new(high_actor, 2).expect("valid");
        assert!(a < b);
    }

    #[test]
    fn document_id_is_sixteen_bytes() {
        let bytes = [0x01; 16];
        let id = DocumentId::new(bytes);
        assert_eq!(id.as_bytes(), &bytes);
        assert_eq!(size_of::<DocumentId>(), 16);
    }

    #[test]
    fn tx_id_carries_actor_and_sequence() {
        let actor = ActorId::new(5).expect("valid");
        let tx = TxId { actor, seq: 42 };
        assert_eq!(tx.actor.get(), 5);
        assert_eq!(tx.seq, 42);
        assert_eq!(tx, TxId { actor, seq: 42 });
    }

    #[test]
    fn test_hooks_hash_count_tracks_records_and_resets_to_zero() {
        use crate::test_hooks::{hash_count, record_hash, reset_hash_count};

        reset_hash_count();
        assert_eq!(hash_count(), 0);
        record_hash();
        assert_eq!(hash_count(), 1);
        record_hash();
        assert_eq!(hash_count(), 2);
        reset_hash_count();
        assert_eq!(hash_count(), 0);
    }
}
