//! Public `StoreError` behaviour: frozen code mapping, stable codes and the
//! 512-byte display cap (`design/47 §1.4`).

use fastform_api::ErrorCode;
use fastform_store::{GenerationId, SafeModeReason, SignatureFault, StoreError};

#[test]
fn public_variants_map_to_their_frozen_error_codes() {
    let cases = [
        (
            StoreError::Io {
                path: "store.lock".into(),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            },
            ErrorCode::Internal,
        ),
        (
            StoreError::Parse { file: "boot.json" },
            ErrorCode::Malformed,
        ),
        (
            StoreError::Unsupported { what: "kind" },
            ErrorCode::Unsupported,
        ),
        (
            StoreError::LimitExceeded { limit: "entries" },
            ErrorCode::LimitExceeded,
        ),
        (StoreError::AlreadyOpen, ErrorCode::Conflict),
        (
            StoreError::InvalidArgument { what: "arg" },
            ErrorCode::InvalidArgument,
        ),
        (
            StoreError::PathEscape { path: "profile" },
            ErrorCode::InvalidArgument,
        ),
        (
            StoreError::GenerationNotFound(GenerationId::new(1).unwrap()),
            ErrorCode::NotFound,
        ),
        (
            StoreError::SignatureInvalid {
                fault: SignatureFault::BadSignature,
            },
            ErrorCode::Denied,
        ),
        (
            StoreError::FormatTooNew {
                file: "generation.toml",
                version: 2,
            },
            ErrorCode::FormatTooNew,
        ),
        (StoreError::DiagnosticsRefused, ErrorCode::InvalidArgument),
    ];
    for (error, expected) in cases {
        assert_eq!(error.error_code(), expected, "{error:?}");
    }
}

#[test]
fn public_store_codes_are_stable_and_match_i18n_keys() {
    for error in [
        StoreError::AlreadyOpen,
        StoreError::PathEscape { path: "profile" },
        StoreError::SafeModeRequired {
            reason: SafeModeReason::CorruptQuarantine,
        },
    ] {
        assert!(error.store_code().starts_with("store."));
        assert_eq!(error.i18n_key(), format!("error.{}", error.store_code()));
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
