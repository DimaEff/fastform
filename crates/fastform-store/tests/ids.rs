//! Identifier grammar and formatting (`design/47 §1.5`).

use fastform_store::{GenerationId, ProfileName, StoreError};

#[test]
fn generation_id_accepts_one_through_999999_and_formats_six_digits() {
    assert_eq!(GenerationId::new(1).unwrap().to_string(), "000001");
    assert_eq!(GenerationId::new(999_999).unwrap().to_string(), "999999");
    assert_eq!(
        GenerationId::new(0),
        Err(StoreError::InvalidArgument {
            what: "generation_id"
        })
    );
    assert_eq!(
        GenerationId::new(1_000_000),
        Err(StoreError::InvalidArgument {
            what: "generation_id"
        })
    );
}

#[test]
fn profile_name_grammar_is_exact() {
    assert!(ProfileName::new("default").is_ok());
    assert!(ProfileName::new("a").is_ok());
    assert!(ProfileName::new("default-2").is_ok());
    for bad in ["", "Default", "-default", "default_", "../default"] {
        assert!(ProfileName::new(bad).is_err(), "{bad}");
    }
    assert!(ProfileName::new(&"a".repeat(33)).is_err());
}

#[test]
fn profile_plugin_version_traversal_rejected() {
    assert_eq!(
        ProfileName::new("../default"),
        Err(StoreError::PathEscape { path: "profile" })
    );
    assert!(fastform_api::PluginId::new("../core").is_none()); // api-тип уже строг
}
