//! Stable error codes and capability tokens.
//!
//! `design/45 §11.2` freezes the numbering and the i18n keys; `design/45
//! §11.1` fixes the `CapToken` shape and the deny-by-default grant rule that
//! `design/41 §8.2` describes.

use core::mem::{align_of, size_of};
use std::collections::BTreeSet;

use fastform_api::{Cap, CapToken, Denied, ErrorCode, GrantTable, PluginId, check_cap};

const PLUGIN_ID: &str = "com.example.x";

fn plugin() -> PluginId {
    PluginId::new(PLUGIN_ID).expect("the fixture plugin id is valid")
}

#[test]
fn every_code_has_a_unique_key() {
    let mut keys = BTreeSet::new();
    for code in ErrorCode::ALL {
        assert!(keys.insert(code.key()), "duplicate key for {code:?}");
    }
    assert_eq!(keys.len(), ErrorCode::ALL.len());
}

#[test]
fn every_code_has_a_unique_numeric_value() {
    assert_eq!(ErrorCode::ALL.len(), 15);
    let mut values = BTreeSet::new();
    for (index, code) in ErrorCode::ALL.into_iter().enumerate() {
        let expected = i32::try_from(index).expect("the index fits in i32");
        assert_eq!(code as i32, expected, "codes are numbered 0..=14");
        assert!(values.insert(code as i32), "duplicate value for {code:?}");
    }
    assert_eq!(values.len(), ErrorCode::ALL.len());
}

#[test]
fn error_keys_match_design_45_11_2() {
    let expected = [
        (ErrorCode::Ok, ""),
        (ErrorCode::Denied, "error.denied"),
        (ErrorCode::InvalidArgument, "error.invalid_argument"),
        (ErrorCode::Unsupported, "error.unsupported"),
        (ErrorCode::LimitExceeded, "error.limit"),
        (ErrorCode::Internal, "error.internal"),
        (ErrorCode::Cancelled, "error.cancelled"),
        (ErrorCode::Poisoned, "error.poisoned"),
        (ErrorCode::NotFound, "error.not_found"),
        (ErrorCode::Conflict, "error.conflict"),
        (ErrorCode::Malformed, "error.malformed"),
        (ErrorCode::BufferFull, "error.buffer_full"),
        (ErrorCode::FormatTooNew, "error.format_too_new"),
        (ErrorCode::Protocol, "error.protocol"),
        (ErrorCode::AlreadyApplied, "error.already_applied"),
    ];
    assert_eq!(expected.len(), ErrorCode::ALL.len());
    for (code, key) in expected {
        assert_eq!(code.key(), key, "{code:?}");
    }
}

#[test]
fn cap_token_is_eight_bytes_of_plain_data() {
    assert_eq!(size_of::<CapToken>(), 8);
    assert_eq!(align_of::<CapToken>(), 4);
    let token = CapToken {
        slot: 3,
        generation: 9,
    };
    assert_eq!((token.slot, token.generation), (3, 9));
}

#[test]
fn cap_all_lists_every_right_once() {
    assert_eq!(Cap::ALL.len(), 12);
    let mut caps = BTreeSet::new();
    for (index, cap) in Cap::ALL.into_iter().enumerate() {
        assert_eq!(cap as i32, i32::try_from(index).expect("fits"), "{cap:?}");
        assert!(caps.insert(cap), "duplicate right {cap:?}");
    }
    assert_eq!(caps.len(), Cap::ALL.len());
    assert!(caps.contains(&Cap::DocumentResourcesRead));
    assert!(caps.contains(&Cap::EmbeddedMedia));
}

#[test]
fn a_stale_generation_is_denied() {
    let table = GrantTable::fixture();
    let token = table
        .issue(plugin(), &[Cap::DocumentReadSelection])
        .expect("the fixture grants the right");
    table.revoke_all();
    assert_eq!(table.check(token, Cap::DocumentReadSelection), Err(Denied));
}

#[test]
fn every_right_is_denied_without_a_grant() {
    for cap in Cap::ALL {
        let table = GrantTable::empty();
        let plugin = PluginId::new("com.example.x").expect("valid");
        assert_eq!(table.issue(plugin.clone(), &[cap]), Err(Denied), "{cap:?}");
    }
}

#[test]
fn a_derived_token_cannot_widen_rights() {
    let table = GrantTable::fixture();
    let token = table
        .issue(plugin(), &[Cap::DocumentReadSelection])
        .expect("the fixture grants the right");
    let derived = table
        .narrow(token, Cap::DocumentReadSelection)
        .expect("the parent holds the right");
    assert_eq!(table.check(derived, Cap::DocumentWriteScene), Err(Denied));
    assert_eq!(table.check(derived, Cap::DocumentReadSelection), Ok(()));
}

#[test]
fn a_forged_slot_or_generation_is_denied() {
    let table = GrantTable::fixture();
    let forged = CapToken {
        slot: u32::MAX,
        generation: 0,
    };
    assert_eq!(table.check(forged, Cap::DocumentReadSelection), Err(Denied));

    let token = table
        .issue(plugin(), &[Cap::DocumentReadSelection])
        .expect("granted");
    let wrong_generation = CapToken {
        slot: token.slot,
        generation: token.generation.wrapping_add(1),
    };
    assert_eq!(
        table.check(wrong_generation, Cap::DocumentReadSelection),
        Err(Denied)
    );
}

#[test]
fn a_token_only_carries_the_rights_it_was_issued_with() {
    let table = GrantTable::fixture();
    let token = table
        .issue(plugin(), &[Cap::DocumentReadSelection])
        .expect("granted");
    for cap in Cap::ALL {
        let expected = if cap == Cap::DocumentReadSelection {
            Ok(())
        } else {
            Err(Denied)
        };
        assert_eq!(table.check(token, cap), expected, "{cap:?}");
    }
}

#[test]
fn narrowing_to_a_right_the_parent_lacks_is_denied() {
    let table = GrantTable::fixture();
    let token = table
        .issue(plugin(), &[Cap::DocumentReadSelection])
        .expect("granted");
    assert_eq!(table.narrow(token, Cap::DocumentWriteScene), Err(Denied));
}

#[test]
fn a_grant_is_the_second_key_for_every_right() {
    let table = GrantTable::empty();
    assert_eq!(table.issue(plugin(), &[Cap::StorageOwn]), Err(Denied));

    table.grant(&plugin(), &[Cap::StorageOwn]);
    let token = table.issue(plugin(), &[Cap::StorageOwn]).expect("granted");
    assert_eq!(table.check(token, Cap::StorageOwn), Ok(()));
    assert_eq!(table.check(token, Cap::Network), Err(Denied));
}

#[test]
fn the_two_added_matrix_rows_are_deny_by_default() {
    // `design/45 §11.1` adds two rows to the `design/41 §8.3` tier matrix:
    // `document.resources = read` and `embedded`. The tier ceiling is host
    // policy; this shape enforces the second key, so both rows behave like
    // every other right: no user grant, no token.
    for cap in [Cap::DocumentResourcesRead, Cap::EmbeddedMedia] {
        let empty = GrantTable::empty();
        assert_eq!(empty.issue(plugin(), &[cap]), Err(Denied), "{cap:?}");

        let granted = GrantTable::empty();
        granted.grant(&plugin(), &[cap]);
        let token = granted.issue(plugin(), &[cap]).expect("granted");
        assert_eq!(granted.check(token, cap), Ok(()), "{cap:?}");
    }
}

#[test]
fn revoke_all_kills_tokens_but_keeps_the_grant() {
    let table = GrantTable::fixture();
    let old = table.issue(plugin(), &[Cap::Network]).expect("granted");
    assert_eq!(table.check(old, Cap::Network), Ok(()));

    table.revoke_all();
    assert_eq!(table.check(old, Cap::Network), Err(Denied));

    let fresh = table
        .issue(plugin(), &[Cap::Network])
        .expect("the user grant survives revocation");
    assert_eq!(table.check(fresh, Cap::Network), Ok(()));
    assert_ne!(old, fresh);
}

#[test]
fn check_cap_matches_the_table_check() {
    let table = GrantTable::fixture();
    let token = table
        .issue(plugin(), &[Cap::ClipboardRead])
        .expect("granted");
    assert_eq!(check_cap(&table, token, Cap::ClipboardRead), Ok(()));
    assert_eq!(check_cap(&table, token, Cap::Network), Err(Denied));
}
