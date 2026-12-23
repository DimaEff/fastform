#![no_std]
#![forbid(unsafe_code)]

//! Shared conformance harness for `FastForm`.
//!
//! Golden documents and cross-target scenarios arrive in later milestones.
//! M0 provides the two primitive assertions every conformance test starts
//! from: byte equality and `size_of` equality across hosts. M2 adds the
//! `.ffgeom` golden geometry, its cross-target replay harness and the `push`
//! benchmark.

extern crate alloc;

pub mod bench;
pub mod geometry;
pub mod rc_bench;

/// Asserts that two byte slices are byte-for-byte identical.
///
/// Golden comparisons use this instead of `==` so a failure reports the first
/// differing offset and both lengths instead of dumping two whole documents.
///
/// # Panics
///
/// Panics with `byte mismatch` when the slices differ in length or content.
pub fn assert_same_bytes(a: &[u8], b: &[u8]) {
    assert!(
        a == b,
        "byte mismatch at offset {}: lengths {} and {}",
        first_difference(a, b),
        a.len(),
        b.len()
    );
}

/// Asserts that `T` has exactly the expected size in bytes.
///
/// The check is the portable stand-in for a cross-host golden: a layout drift
/// such as a feature changing `size_of::<T>()` must fail here before it can
/// change a golden.
///
/// # Panics
///
/// Panics with `size mismatch` when `size_of::<T>()` differs from `expected`.
pub fn assert_size<T>(expected: usize) {
    assert_eq!(
        core::mem::size_of::<T>(),
        expected,
        "size mismatch for `{}`",
        core::any::type_name::<T>()
    );
}

/// Index of the first byte where the slices differ, or the shorter length when
/// one slice is a prefix of the other.
fn first_difference(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .zip(b)
        .position(|(left, right)| left != right)
        .unwrap_or_else(|| a.len().min(b.len()))
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{assert_same_bytes, assert_size};

    #[test]
    fn assert_size_accepts_the_matching_layout() {
        assert_size::<u8>(1);
    }

    #[test]
    #[should_panic(expected = "size mismatch")]
    fn assert_size_rejects_a_wrong_layout() {
        assert_size::<u8>(2);
    }

    #[test]
    #[should_panic(expected = "byte mismatch at offset 0: lengths 4 and 5")]
    fn assert_same_bytes_rejects_different_slices() {
        assert_same_bytes(b"left", b"right");
    }

    proptest! {
        #[test]
        fn assert_same_bytes_accepts_equal_slices(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
            let copy = bytes.clone();
            assert_same_bytes(&bytes, &copy);
        }

        #[test]
        fn assert_same_bytes_rejects_unequal_slices(
            left in proptest::collection::vec(any::<u8>(), 0..64),
            right in proptest::collection::vec(any::<u8>(), 0..64),
        ) {
            prop_assume!(left != right);
            let outcome = std::panic::catch_unwind(|| assert_same_bytes(&left, &right));
            prop_assert!(outcome.is_err(), "unequal slices must panic");
        }
    }
}
