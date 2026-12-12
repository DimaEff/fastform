//! Fractional sibling ordering.
//!
//! Siblings are ordered by an ASCII `base-62` string. A new object gets a key
//! strictly between its neighbours, so no sibling list has to be renumbered
//! and two actors never rewrite each other's indices. The algorithm is part
//! of the contract because it affects deterministic output and future merges.

use alloc::vec::Vec;

/// The `base-62` alphabet, in `ASCII` order: `0..9 A..Z a..z`.
const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// The longest key, in bytes.
const MAX_LEN: usize = 64;

/// Returns the alphabet position of `byte`.
fn position(byte: u8) -> Option<u8> {
    ALPHABET
        .iter()
        .position(|&candidate| candidate == byte)
        .and_then(|index| u8::try_from(index).ok())
}

/// Returns the alphabet byte at `index`.
fn digit(index: u8) -> u8 {
    ALPHABET[usize::from(index)]
}

/// Returns the next alphabet byte after `byte`, if any.
fn successor(byte: u8) -> Option<u8> {
    let index = position(byte)?.checked_add(1)?;
    ALPHABET.get(usize::from(index)).copied()
}

/// A sibling order key: a non-empty ASCII `base-62` string of at most 64
/// bytes.
///
/// Comparison is bytewise, so it matches `ASCII` order and does not depend on
/// insertion order.
#[repr(transparent)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrderKey(Vec<u8>);

impl OrderKey {
    /// The longest key, in bytes.
    pub const MAX_LEN: usize = MAX_LEN;

    /// Parses a key.
    ///
    /// Returns `None` for an empty key, a key longer than 64 bytes, or a byte
    /// outside the `base-62` alphabet.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_LEN {
            return None;
        }
        if !bytes.iter().all(|&byte| position(byte).is_some()) {
            return None;
        }
        Some(Self(bytes.to_vec()))
    }

    /// Returns the raw `base-62` bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Returns a key strictly between `prev` and `next`.
    ///
    /// A `None` bound means "no neighbour on that side"; `between(None, None)`
    /// returns the first key.
    ///
    /// # Errors
    ///
    /// Returns [`OrderKeyError::InvalidOrder`] when `prev >= next`, and
    /// [`OrderKeyError::Exhausted`] when no key fits in the 64-byte window.
    pub fn between(prev: Option<&Self>, next: Option<&Self>) -> Result<Self, OrderKeyError> {
        match (prev, next) {
            (None, None) => Ok(Self(alloc::vec![b'V'])),
            (Some(prev), None) => Self::append_after(Some(prev)),
            (None, Some(next)) => Self::between_bytes(&[], next.as_bytes()),
            (Some(prev), Some(next)) => {
                if prev.as_bytes() >= next.as_bytes() {
                    return Err(OrderKeyError::InvalidOrder);
                }
                Self::between_bytes(prev.as_bytes(), next.as_bytes())
            }
        }
    }

    /// Returns a key greater than `prev`, or the first key when `prev` is
    /// `None`.
    ///
    /// The last non-`z` byte is incremented and the tail is dropped, so
    /// repeated appends grow only at the alphabet boundary instead of adding
    /// one byte per object.
    ///
    /// # Errors
    ///
    /// Returns [`OrderKeyError::Exhausted`] when the key cannot grow within
    /// 64 bytes.
    pub fn append_after(prev: Option<&Self>) -> Result<Self, OrderKeyError> {
        match prev {
            None => Ok(Self(alloc::vec![b'V'])),
            Some(prev) => Self::append_after_bytes(prev.as_bytes()),
        }
    }

    /// Builds a key from `bytes` that the caller has already validated except
    /// for the length window.
    fn from_generated(bytes: Vec<u8>) -> Result<Self, OrderKeyError> {
        if bytes.len() > MAX_LEN {
            Err(OrderKeyError::Exhausted)
        } else {
            Ok(Self(bytes))
        }
    }

    /// Implements `append_after` on raw, possibly empty bytes.
    fn append_after_bytes(tail: &[u8]) -> Result<Self, OrderKeyError> {
        if tail.is_empty() {
            return Ok(Self(alloc::vec![b'V']));
        }
        let mut bytes = tail.to_vec();
        match bytes.iter().rposition(|&byte| byte != b'z') {
            Some(index) => {
                bytes[index] = successor(bytes[index]).ok_or(OrderKeyError::Exhausted)?;
                bytes.truncate(index + 1);
            }
            None => bytes.push(b'V'),
        }
        Self::from_generated(bytes)
    }

    /// Implements `between` on two raw, already ordered bounds.
    fn between_bytes(left: &[u8], right: &[u8]) -> Result<Self, OrderKeyError> {
        if left >= right {
            return Err(OrderKeyError::InvalidOrder);
        }
        let common = left
            .iter()
            .zip(right)
            .take_while(|(left_byte, right_byte)| left_byte == right_byte)
            .count();
        if common == left.len() {
            // `left` is a strict prefix of `right`.
            let right_index = position(right[common]).ok_or(OrderKeyError::InvalidOrder)?;
            let mut bytes = left.to_vec();
            if right_index == 0 {
                // Only `left + "0"` can follow `left` immediately. If that is
                // exactly `right`, nothing fits; otherwise `left + "0"` is a
                // strict prefix of `right` and therefore between the bounds.
                if common + 1 == right.len() {
                    return Err(OrderKeyError::Exhausted);
                }
                bytes.push(b'0');
                return Self::from_generated(bytes);
            }
            bytes.push(digit(right_index / 2));
            return Self::from_generated(bytes);
        }
        let left_index = position(left[common]).ok_or(OrderKeyError::InvalidOrder)?;
        let right_index = position(right[common]).ok_or(OrderKeyError::InvalidOrder)?;
        let mut bytes = left[..common].to_vec();
        if right_index - left_index >= 2 {
            bytes.push(digit(u8::midpoint(left_index, right_index)));
            return Self::from_generated(bytes);
        }
        // The neighbours are adjacent: descend into `left`'s suffix.
        bytes.push(left[common]);
        bytes.extend_from_slice(Self::append_after_bytes(&left[common + 1..])?.as_bytes());
        Self::from_generated(bytes)
    }
}

/// Why an [`OrderKey`] could not be generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OrderKeyError {
    /// The left bound is not strictly below the right bound.
    InvalidOrder,
    /// The 64-byte window has no room for another key.
    Exhausted,
}

#[cfg(test)]
mod tests {
    use super::{ALPHABET, OrderKey, OrderKeyError};
    use alloc::vec::Vec;
    use proptest::prelude::*;

    fn key(bytes: &[u8]) -> OrderKey {
        OrderKey::parse(bytes).expect("valid fixture key")
    }

    /// Arbitrary valid keys: 1..=64 bytes from the `base-62` alphabet.
    fn key_strategy() -> impl Strategy<Value = Vec<u8>> {
        proptest::collection::vec(proptest::sample::select(ALPHABET.as_slice()), 1..=64)
    }

    /// True when no key of length `1..=5` over the seeded alphabet fits
    /// strictly between `left` and `right`.
    fn no_small_witness(left: &[u8], right: &[u8]) -> bool {
        !keys_up_to(5)
            .iter()
            .any(|candidate| left < candidate.as_slice() && candidate.as_slice() < right)
    }

    /// Every non-empty key of length `1..=max_len` over the seeded alphabet
    /// `{0, 1, z}`.
    fn keys_up_to(max_len: usize) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        let mut level: Vec<Vec<u8>> = alloc::vec![Vec::new()];
        for _ in 0..max_len {
            let mut next = Vec::new();
            for prefix in &level {
                for &byte in b"01z" {
                    let mut candidate = prefix.clone();
                    candidate.push(byte);
                    next.push(candidate);
                }
            }
            all.extend(next.iter().cloned());
            level = next;
        }
        all
    }

    #[test]
    fn parse_accepts_only_the_base62_alphabet_and_the_length_window() {
        assert!(OrderKey::parse(b"0").is_some());
        assert!(OrderKey::parse(b"0Az0Az").is_some());
        assert!(OrderKey::parse(b"").is_none());
        assert!(OrderKey::parse(b"!").is_none());
        assert!(OrderKey::parse(b"a b").is_none());
        assert!(OrderKey::parse(b"\xff").is_none());
        assert!(OrderKey::parse(&[b'a'; 64]).is_some());
        assert!(OrderKey::parse(&[b'a'; 65]).is_none());
    }

    #[test]
    fn between_returns_a_key_strictly_between_the_neighbours() {
        let cases: [(&[u8], &[u8], &[u8]); 5] = [
            (b"A", b"B", b"AV"),
            (b"a", b"a2", b"a1"),
            (b"zV", b"zz", b"zk"),
            (b"0A", b"0B", b"0AV"),
            (b"1", b"3", b"2"),
        ];
        for (left, right, expected) in cases {
            let a = key(left);
            let b = key(right);
            let middle = OrderKey::between(Some(&a), Some(&b)).expect("room exists");
            assert_eq!(middle.as_bytes(), expected, "{a:?} < {middle:?} < {b:?}");
        }
    }

    #[test]
    fn between_handles_one_sided_bounds() {
        assert_eq!(OrderKey::between(None, None).expect("ok").as_bytes(), b"V");
        assert_eq!(
            OrderKey::between(None, Some(&key(b"1")))
                .expect("ok")
                .as_bytes(),
            b"0"
        );
        assert_eq!(
            OrderKey::between(Some(&key(b"a")), None)
                .expect("ok")
                .as_bytes(),
            b"b"
        );
    }

    #[test]
    fn between_rejects_order_and_reports_exhaustion() {
        let a = key(b"b");
        let earlier = key(b"a");
        assert_eq!(
            OrderKey::between(Some(&a), Some(&earlier)),
            Err(OrderKeyError::InvalidOrder)
        );
        assert_eq!(
            OrderKey::between(Some(&a), Some(&a)),
            Err(OrderKeyError::InvalidOrder)
        );
        let zero = key(b"0");
        let zero_zero = key(b"00");
        assert_eq!(
            OrderKey::between(Some(&zero), Some(&zero_zero)),
            Err(OrderKeyError::Exhausted)
        );
        assert_eq!(
            OrderKey::between(None, Some(&zero)),
            Err(OrderKeyError::Exhausted)
        );
    }

    #[test]
    fn prefix_then_zero_has_room_unless_zero_is_the_last_byte() {
        assert_eq!(
            OrderKey::between(Some(&key(b"a")), Some(&key(b"a00")))
                .expect("a0 is between")
                .as_bytes(),
            b"a0"
        );
        assert_eq!(
            OrderKey::between(None, Some(&key(b"00")))
                .expect("0 is between")
                .as_bytes(),
            b"0"
        );
        assert_eq!(
            OrderKey::between(Some(&key(b"a")), Some(&key(b"a0"))),
            Err(OrderKeyError::Exhausted)
        );
    }

    #[test]
    fn seeded_pairs_have_a_middle_or_provably_none() {
        let keys = keys_up_to(4);
        let oracle = keys_up_to(5);
        for left in &keys {
            for right in &keys {
                if left >= right {
                    continue;
                }
                let a = key(left);
                let b = key(right);
                match OrderKey::between(Some(&a), Some(&b)) {
                    Ok(middle) => {
                        assert!(a < middle, "{a:?} < {middle:?} < {b:?}");
                        assert!(middle < b, "{a:?} < {middle:?} < {b:?}");
                    }
                    Err(OrderKeyError::Exhausted) => {
                        let witness = oracle.iter().find(|candidate| {
                            left.as_slice() < candidate.as_slice()
                                && candidate.as_slice() < right.as_slice()
                        });
                        assert!(
                            witness.is_none(),
                            "between({a:?}, {b:?}) exhausted but {witness:?} fits"
                        );
                    }
                    Err(OrderKeyError::InvalidOrder) => {
                        panic!("ordered pair {a:?} < {b:?} was rejected");
                    }
                }
            }
        }
    }

    #[test]
    fn append_after_is_above_every_existing_key() {
        let cases: [&[u8]; 6] = [b"1", b"A", b"a", b"z", b"z0", b"zz"];
        for bytes in cases {
            let previous = key(bytes);
            let next = OrderKey::append_after(Some(&previous)).expect("room exists");
            assert!(previous < next, "{previous:?} < {next:?}");
            assert!(OrderKey::parse(next.as_bytes()).is_some());
        }
        assert_eq!(OrderKey::append_after(None).expect("ok").as_bytes(), b"V");
        assert_eq!(
            OrderKey::append_after(Some(&key(b"az")))
                .expect("ok")
                .as_bytes(),
            b"b"
        );
        assert_eq!(
            OrderKey::append_after(Some(&key(b"zz")))
                .expect("ok")
                .as_bytes(),
            b"zzV"
        );
    }

    #[test]
    fn append_after_exhausts_a_full_key() {
        let full = key(&[b'z'; 64]);
        assert_eq!(
            OrderKey::append_after(Some(&full)),
            Err(OrderKeyError::Exhausted)
        );
    }

    #[test]
    fn every_pair_has_a_strict_middle() {
        let keys = ["1", "3", "A", "F", "V", "a", "b", "z", "zV", "zz"];
        for (index, left) in keys.iter().enumerate() {
            for right in &keys[index + 1..] {
                let a = key(left.as_bytes());
                let b = key(right.as_bytes());
                let middle = OrderKey::between(Some(&a), Some(&b)).expect("room exists");
                assert!(a < middle, "{a:?} < {middle:?}");
                assert!(middle < b, "{middle:?} < {b:?}");
                assert!(OrderKey::parse(middle.as_bytes()).is_some());
            }
        }
    }

    proptest! {
        #[test]
        fn randomized_pairs_obey_the_between_contract(
            left in key_strategy(),
            right in key_strategy(),
        ) {
            let a = key(&left);
            let b = key(&right);
            match OrderKey::between(Some(&a), Some(&b)) {
                Ok(middle) => {
                    prop_assert!(a < middle, "{a:?} < {middle:?}");
                    prop_assert!(middle < b, "{middle:?} < {b:?}");
                    prop_assert!(middle.as_bytes().len() <= OrderKey::MAX_LEN);
                }
                Err(OrderKeyError::InvalidOrder) => prop_assert!(a >= b),
                Err(OrderKeyError::Exhausted) => {
                    prop_assert!(a < b);
                    prop_assert!(no_small_witness(a.as_bytes(), b.as_bytes()));
                }
            }
        }

        #[test]
        fn randomized_append_after_stays_above_and_bounded(previous in key_strategy()) {
            let prev = key(&previous);
            match OrderKey::append_after(Some(&prev)) {
                Ok(next) => {
                    prop_assert!(prev < next);
                    prop_assert!(next.as_bytes().len() <= OrderKey::MAX_LEN);
                }
                Err(OrderKeyError::Exhausted) => {}
                Err(OrderKeyError::InvalidOrder) => {
                    prop_assert!(false, "append_after cannot report InvalidOrder");
                }
            }
        }
    }
}
