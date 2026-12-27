//! Dev-only counters for resource-add tests (`design/50 §4.3`).
//!
//! The module is compiled only with the `test-hooks` Cargo feature, which is
//! enabled solely through dev-dependencies. `ResourceId::of_bytes` increments
//! the counter under the same `cfg`, so production builds carry no hook.

use core::sync::atomic::{AtomicU64, Ordering};

/// Number of `ResourceId::of_bytes` calls since the last reset.
static HASH_COUNT: AtomicU64 = AtomicU64::new(0);

/// Resets the hash call counter to zero.
pub fn reset_hash_count() {
    HASH_COUNT.store(0, Ordering::SeqCst);
}

/// Returns the number of `ResourceId::of_bytes` calls since the last reset.
#[must_use]
pub fn hash_count() -> u64 {
    HASH_COUNT.load(Ordering::SeqCst)
}

/// Records one `ResourceId::of_bytes` call.
pub(crate) fn record_hash() {
    HASH_COUNT.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::{hash_count, record_hash, reset_hash_count};

    #[test]
    fn hash_count_tracks_records_and_resets_to_zero() {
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
