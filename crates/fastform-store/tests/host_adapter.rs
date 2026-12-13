//! Host adapter grammar: `id@x.y.z` and `namespace:name@v`
//! (`design/47 §8.1a`).

use fastform_api::PrefixVersion;
use fastform_store::{StoreError, parse_interface_ref, parse_plugin_ref};

#[test]
fn interface_ref_u16_grammar() {
    let parsed = parse_interface_ref("fastform:brush@1").expect("valid interface ref");
    assert_eq!(parsed.version, 1);
    assert_eq!(parsed.name.as_str(), "fastform:brush");

    assert_eq!(
        parse_interface_ref("fastform:brush@0")
            .expect("zero version")
            .version,
        0
    );
    assert_eq!(
        parse_interface_ref("fastform:brush@65535")
            .expect("max version")
            .version,
        65_535
    );
}

#[test]
fn interface_ref_prefix_version_rejected() {
    assert!(matches!(
        parse_interface_ref("fastform:brush@1.2.0"),
        Err(StoreError::InvalidArgument { .. })
    ));
}

#[test]
fn interface_ref_requires_at_a_name_and_a_single_u16() {
    for text in [
        "fastform:brush",
        "fastform:brush@",
        "@1",
        "fastform@1",
        "fastform:brush@01",
        "fastform:brush@65536",
        "fastform:brush@-1",
        "fastform:brush@1@2",
    ] {
        assert!(
            matches!(
                parse_interface_ref(text),
                Err(StoreError::InvalidArgument { .. })
            ),
            "{text}"
        );
    }
}

#[test]
fn plugin_ref_parses_exact_semver() {
    let parsed = parse_plugin_ref("com.example.a@1.2.3").expect("valid plugin ref");
    assert_eq!(parsed.id.as_str(), "com.example.a");
    assert_eq!(parsed.version, PrefixVersion::new(1, 2, 3));

    assert_eq!(
        parse_plugin_ref("com.example.a@0.0.0")
            .expect("zero version")
            .version,
        PrefixVersion::new(0, 0, 0)
    );
}

#[test]
fn plugin_ref_requires_an_at_and_three_components() {
    for text in [
        "com.example.a",
        "com.example.a@",
        "com.example.a@1",
        "com.example.a@1.2",
        "com.example.a@1.2.3.4",
        "com.example.a@01.2.3",
        "com.example.a@1.02.3",
        "com.example.a@1.2.03",
        "com.example.a@1.2.x",
        "example@1.2.3",
        "com.example.a@1.2.3@4",
    ] {
        assert!(
            matches!(
                parse_plugin_ref(text),
                Err(StoreError::InvalidArgument { .. })
            ),
            "{text}"
        );
    }
}
