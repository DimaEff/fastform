//! Contract tests for the FFRM v1 container (`design/45 §8.3`).

use fastform_api::{
    ContainerError, DecodedDocument, DocumentHeader, DocumentId, MediaType, ResourceBytes,
    ResourceId, ResourceMeta, decode_container, encode_container,
};

fn header() -> DocumentHeader {
    DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([3; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: Vec::new(),
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    }
}

fn document(resources: Vec<ResourceMeta>) -> DecodedDocument {
    DecodedDocument {
        header: header(),
        objects: Vec::new(),
        tombstones: Vec::new(),
        resources,
        unknown: Vec::new(),
    }
}

fn resource(bytes: &[u8]) -> ResourceBytes {
    ResourceBytes {
        id: ResourceId::new(*blake3::hash(bytes).as_bytes()),
        bytes: bytes.to_vec(),
    }
}

fn metadata(resource: &ResourceBytes) -> ResourceMeta {
    ResourceMeta {
        id: resource.id,
        media_type: MediaType::new("application/octet-stream").expect("valid media type"),
        size: u64::try_from(resource.bytes.len()).expect("fits"),
        unknown: Vec::new(),
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[test]
fn container_round_trips_with_sorted_resources() {
    let first = resource(b"first-resource");
    let second = resource(b"second-resource");
    let mut metadata = vec![metadata(&second), metadata(&first)];
    metadata.sort_by_key(|item| item.id);
    let document = document(metadata);
    let bytes = encode_container(&document, &[second.clone(), first.clone()]).expect("encode");

    assert_eq!(&bytes[..4], b"FFRM");
    assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 1);
    assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 0);
    assert_eq!(
        u64::from_le_bytes(bytes[8..16].try_into().expect("header")),
        u64::try_from(bytes.len()).expect("fits")
    );
    // The document chunk is first: type 1, store codec, zero id, zero reserved.
    assert_eq!(u16::from_le_bytes([bytes[16], bytes[17]]), 1);
    assert_eq!(bytes[18], 0);
    assert_eq!(bytes[19], 0);
    assert_eq!(&bytes[20..52], &[0_u8; 32]);
    assert_eq!(&bytes[52..56], &[0_u8; 4]);

    let decoded = decode_container(&bytes).expect("decode");
    assert_eq!(decoded.document, document);
    let ids: Vec<ResourceId> = decoded.resources.iter().map(|item| item.id).collect();
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(decoded.resources.len(), 2);
}

#[test]
fn encoded_container_pads_every_chunk_payload_to_eight_bytes() {
    let mut document_residues = std::collections::BTreeSet::new();
    let mut resource_residues = std::collections::BTreeSet::new();
    for extra in 0_u8..=7 {
        let mut payload = vec![0x80 | extra; usize::from(extra) + 1];
        payload[0] = extra + 1;
        let resource = resource(&payload);
        let mut doc = document(vec![metadata(&resource)]);
        let mut value = vec![0x40 + extra];
        value.resize(usize::from(extra) + 1, 0);
        doc.unknown = vec![(String::from("pad"), value)];

        let bytes = encode_container(&doc, std::slice::from_ref(&resource)).expect("encode");
        assert_eq!(bytes.len() % 8, 0);

        let document_len = usize::try_from(u64::from_le_bytes(
            bytes[16 + 48..16 + 56].try_into().expect("len"),
        ))
        .expect("fits");
        let document_pad = (8 - document_len % 8) % 8;
        let document_payload = 16 + 56;
        assert!(
            bytes[document_payload + document_len..document_payload + document_len + document_pad]
                .iter()
                .all(|&byte| byte == 0),
            "document padding must be zero"
        );

        let resource_chunk = document_payload + document_len + document_pad;
        let resource_len = usize::try_from(u64::from_le_bytes(
            bytes[resource_chunk + 48..resource_chunk + 56]
                .try_into()
                .expect("len"),
        ))
        .expect("fits");
        let resource_pad = (8 - resource_len % 8) % 8;
        let resource_payload = resource_chunk + 56;
        assert_eq!(resource_len, payload.len());
        assert_eq!(
            &bytes[resource_payload..resource_payload + resource_len],
            payload
        );
        assert!(
            bytes[resource_payload + resource_len..resource_payload + resource_len + resource_pad]
                .iter()
                .all(|&byte| byte == 0),
            "resource padding must be zero"
        );
        assert_eq!(resource_payload + resource_len + resource_pad, bytes.len());

        let decoded = decode_container(&bytes).expect("decode");
        assert_eq!(decoded.document, doc);
        assert_eq!(decoded.resources, vec![resource]);
        document_residues.insert(document_len % 8);
        resource_residues.insert(resource_len % 8);
    }
    assert_eq!(document_residues.len(), 8);
    assert_eq!(resource_residues.len(), 8);
}

#[test]
fn encoded_container_handles_resource_payloads_longer_than_one_padding_block() {
    let payload = vec![0xab_u8; 72];
    let resource = resource(&payload);
    let doc = document(vec![metadata(&resource)]);
    let bytes = encode_container(&doc, std::slice::from_ref(&resource)).expect("encode");
    assert_eq!(bytes.len() % 8, 0);
    let decoded = decode_container(&bytes).expect("decode");
    assert_eq!(decoded.document, doc);
    assert_eq!(decoded.resources, vec![resource]);
}

#[test]
fn resources_are_sorted_by_id_on_encode() {
    let low = resource(b"aaa");
    let high = resource(b"zzz");
    assert!(low.id < high.id);
    let bytes =
        encode_container(&document(Vec::new()), &[high.clone(), low.clone()]).expect("encode");
    let decoded = decode_container(&bytes).expect("decode");
    assert_eq!(decoded.resources, vec![low, high]);
}

#[test]
fn trailing_bytes_are_rejected() {
    let bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    let mut extended = bytes;
    extended.push(0);
    assert_eq!(
        decode_container(&extended),
        Err(ContainerError::TrailingBytes)
    );
}

#[test]
fn bad_magic_is_rejected() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    bytes[0] = b'X';
    assert_eq!(decode_container(&bytes), Err(ContainerError::Malformed));
}

#[test]
fn newer_container_version_is_rejected_before_parsing() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    bytes[4] = 2;
    assert_eq!(decode_container(&bytes), Err(ContainerError::FormatTooNew));
}

#[test]
fn unsupported_container_version_is_rejected() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    bytes[4] = 0;
    assert_eq!(decode_container(&bytes), Err(ContainerError::Unsupported));
}

#[test]
fn non_zero_flags_are_rejected() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    bytes[6] = 1;
    assert_eq!(decode_container(&bytes), Err(ContainerError::Malformed));
}

#[test]
fn file_length_mismatch_is_rejected() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    let declared = u64::try_from(bytes.len()).expect("fits") + 1;
    bytes[8..16].copy_from_slice(&declared.to_le_bytes());
    assert_eq!(
        decode_container(&bytes),
        Err(ContainerError::LengthMismatch)
    );
}

#[test]
fn resource_hash_mismatch_is_rejected() {
    let resource = resource(b"01234567");
    let mut bytes =
        encode_container(&document(Vec::new()), std::slice::from_ref(&resource)).expect("encode");
    let position = find(&bytes, &resource.bytes).expect("resource payload");
    bytes[position] ^= 0xff;
    assert_eq!(decode_container(&bytes), Err(ContainerError::HashMismatch));
}

#[test]
fn document_chunk_must_come_first() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    bytes[16] = 2;
    assert_eq!(decode_container(&bytes), Err(ContainerError::Malformed));
}

#[test]
fn duplicate_resources_are_rejected_on_encode() {
    let resource = resource(b"same");
    let error = encode_container(&document(Vec::new()), &[resource.clone(), resource]);
    assert_eq!(error, Err(ContainerError::Malformed));
}

#[test]
fn wrong_resource_address_is_rejected_on_encode() {
    let wrong = ResourceBytes {
        id: ResourceId::new([0; 32]),
        bytes: b"not-zero-hash".to_vec(),
    };
    assert_eq!(
        encode_container(&document(Vec::new()), &[wrong]),
        Err(ContainerError::HashMismatch)
    );
}

#[test]
fn non_zero_padding_is_rejected() {
    let resource = resource(b"abc");
    let mut bytes = encode_container(&document(Vec::new()), &[resource]).expect("encode");
    let last = bytes.len() - 1;
    assert_eq!(bytes[last], 0, "the fixture must have padding");
    bytes[last] = 1;
    assert_eq!(decode_container(&bytes), Err(ContainerError::TrailingBytes));
}

#[test]
fn document_chunk_codec_must_be_store() {
    let mut bytes = encode_container(&document(Vec::new()), &[]).expect("encode");
    bytes[18] = 1;
    assert_eq!(decode_container(&bytes), Err(ContainerError::Unsupported));
}
