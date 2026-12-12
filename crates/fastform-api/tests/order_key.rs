//! Contract properties of [`OrderKey`] (`design/46 §1.2`).

use fastform_api::{OrderKey, OrderKeyError};
use proptest::prelude::*;

const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn key(bytes: &[u8]) -> OrderKey {
    OrderKey::parse(bytes).expect("fixture key is base-62")
}

fn key_strategy() -> impl Strategy<Value = OrderKey> {
    proptest::collection::vec(proptest::sample::select(ALPHABET.as_slice()), 1..=64)
        .prop_map(|bytes| key(&bytes))
}

fn ordered(mut left: OrderKey, mut right: OrderKey) -> (OrderKey, OrderKey) {
    if right < left {
        core::mem::swap(&mut left, &mut right);
    }
    (left, right)
}

proptest! {
    #[test]
    fn between_is_strict_and_stays_in_the_alphabet(
        left in key_strategy(),
        right in key_strategy(),
    ) {
        let (left, right) = ordered(left, right);
        if left == right {
            prop_assert_eq!(
                OrderKey::between(Some(&left), Some(&right)),
                Err(OrderKeyError::InvalidOrder)
            );
            return Ok(());
        }
        match OrderKey::between(Some(&left), Some(&right)) {
            Ok(middle) => {
                prop_assert!(left < middle, "{left:?} < {middle:?}");
                prop_assert!(middle < right, "{middle:?} < {right:?}");
                prop_assert!(middle.as_bytes().iter().all(|byte| ALPHABET.contains(byte)));
                prop_assert!(middle.as_bytes().len() <= OrderKey::MAX_LEN);
            }
            Err(OrderKeyError::Exhausted) => {
                prop_assert!(OrderKey::parse(right.as_bytes()).is_some());
            }
            Err(OrderKeyError::InvalidOrder) => prop_assert!(false, "ordered pair rejected"),
        }
    }

    #[test]
    fn append_after_is_above_and_bounded(previous in key_strategy()) {
        let next = OrderKey::append_after(Some(&previous)).expect("room exists far below 64 bytes");
        prop_assert!(previous < next);
        prop_assert!(next.as_bytes().len() <= OrderKey::MAX_LEN);
        prop_assert!(next.as_bytes().iter().all(|byte| ALPHABET.contains(byte)));
    }
}

#[test]
fn no_space_between_empty_and_zero_is_exhausted() {
    assert_eq!(
        OrderKey::between(None, Some(&key(b"0"))),
        Err(OrderKeyError::Exhausted)
    );
}

#[test]
fn between_and_append_after_handle_the_empty_side() {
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
    assert_eq!(OrderKey::append_after(None).expect("ok").as_bytes(), b"V");
}

#[test]
fn an_inverted_pair_is_invalid_order() {
    assert_eq!(
        OrderKey::between(Some(&key(b"b")), Some(&key(b"a"))),
        Err(OrderKeyError::InvalidOrder)
    );
    assert_eq!(
        OrderKey::between(Some(&key(b"a")), Some(&key(b"a"))),
        Err(OrderKeyError::InvalidOrder)
    );
}

#[test]
fn the_key_never_exceeds_the_byte_window() {
    let full = key(&[b'z'; 64]);
    assert_eq!(
        OrderKey::append_after(Some(&full)),
        Err(OrderKeyError::Exhausted)
    );
}
