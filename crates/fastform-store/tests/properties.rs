//! Roundtrip properties of the identifiers and `Hash` (`design/47 §1.5`).

use fastform_store::{GenerationId, Hash, ProfileName};
use proptest::prelude::*;

proptest! {
    #[test]
    fn hash_roundtrips_through_display_and_from_str(bytes in prop::array::uniform32(any::<u8>())) {
        let hash = Hash::from_bytes(bytes);
        let parsed: Hash = hash.to_string().parse().expect("display output must parse");
        prop_assert_eq!(parsed, hash);
    }

    #[test]
    fn generation_id_roundtrips(value in 1u32..=999_999) {
        let id = GenerationId::new(value).expect("property range is valid");
        let parsed: GenerationId = id.to_string().parse().expect("display output must parse");
        prop_assert_eq!(parsed, id);
    }

    #[test]
    fn hash_accepts_only_sixty_four_lowercase_hex_digits(text in "[ -~]{0,80}") {
        let candidate = format!("blake3:{text}");
        let valid = text.len() == 64
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        prop_assert_eq!(candidate.parse::<Hash>().is_ok(), valid, "{}", candidate);
    }

    #[test]
    fn profile_name_roundtrips(name in "[a-z0-9][a-z0-9-]{0,31}") {
        let profile = ProfileName::new(&name).expect("strategy emits the grammar");
        prop_assert_eq!(profile.as_str(), name);
    }
}
