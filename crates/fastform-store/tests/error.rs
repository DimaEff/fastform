//! Error-code mapping of every `StoreError` variant (`design/47 §1.4`).

use std::collections::BTreeSet;

use fastform_api::ErrorCode;
use fastform_store::StoreError;

#[test]
fn store_error_maps_every_variant_to_a_frozen_error_code() {
    for error in StoreError::all_variants() {
        let code = error.error_code();
        assert!(ErrorCode::ALL.contains(&code), "{error:?}");
        assert!(error.store_code().starts_with("store."));
        assert_eq!(error.i18n_key(), format!("error.{}", error.store_code()));
    }
}

#[test]
fn store_codes_and_i18n_keys_are_unique() {
    let mut seen = BTreeSet::new();
    for error in StoreError::all_variants() {
        assert!(
            seen.insert(error.store_code()),
            "duplicate {}",
            error.store_code()
        );
    }
}

#[test]
fn display_truncates_detail_to_512_bytes() {
    let error = StoreError::TierMismatch {
        id: "я".repeat(600),
        claimed: "core".to_owned(),
        source: "catalog",
    };
    let text = error.to_string();
    assert_ne!(text, "");
    assert!(text.len() <= 512, "{} bytes", text.len());
}
