#![no_std]
#![forbid(unsafe_code)]

//! Shared conformance harness for `FastForm`.
//!
//! Golden documents and cross-target scenarios arrive in later milestones.
//! M0 provides the two primitive assertions every conformance test starts
//! from: byte equality and `size_of` equality across hosts.

/// Asserts that two byte slices are byte-for-byte identical.
///
/// Golden comparisons use this instead of `==` so a failure names the
/// conformance violation and not just "false".
///
/// # Panics
///
/// Panics with `byte mismatch` when the slices differ in length or content.
pub fn assert_same_bytes(a: &[u8], b: &[u8]) {
    assert_eq!(a, b, "byte mismatch");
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
    #[should_panic(expected = "byte mismatch")]
    fn assert_same_bytes_rejects_different_slices() {
        assert_same_bytes(b"left", b"right");
    }

    proptest! {
        #[test]
        fn assert_same_bytes_accepts_equal_slices(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
            let copy = bytes.clone();
            assert_same_bytes(&bytes, &copy);
        }
    }
}
