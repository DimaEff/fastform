//! Minisign verification and the TOFU trust store (`design/47 §3.3`, §9.2).
//!
//! The signed message is `SIGNATURE_DOMAIN || u32_le(len(plugin.toml)) ||
//! plugin.toml || tree_hash`. `tree_hash` is the canonical tree hash computed
//! with exactly the `[signature].file` path excluded, so the signature file's
//! own bytes never enter the signed identity.
//!
//! The trust store is `state/trust/keys/<key_id>.pub`, where `key_id` is the
//! BLAKE3 of the decoded public-key material (`2 + 32` bytes: algorithm and
//! key) and the file name is its first 16 bytes in lowercase hex. A file whose
//! name does not match its decoded content is ignored, never trusted.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::error::{SignatureFault, StoreError};
use crate::hash::{Hash, SIGNATURE_DOMAIN, bytes_hash};
use crate::manifest::PluginManifest;

/// Longest trust-store key file accepted.
const MAX_TRUST_KEY_BYTES: u64 = 16 * 1024;

/// Where trust comes from during installation.
///
/// `AcceptAll` exists only for the crash harness: production builds have no
/// public constructor that can select it (`design/47 §9.2`).
#[allow(
    dead_code,
    reason = "`AcceptAll` is compiled only into the crash harness"
)]
pub(crate) enum SignaturePolicy {
    /// Verify against a key already present in the trust store.
    TrustStore,
    /// Crash-harness policy: trust and signature math are skipped.
    ///
    /// The seed fabricates per-plugin archives with distinct ids/versions and
    /// the repository holds no signing key, so these bytes cannot be re-signed.
    /// Only a store opened with [`crate::Store::open_harness`] selects this
    /// policy; ordinary builds and ordinary tests keep [`Self::TrustStore`],
    /// which is where signature verification stays covered.
    #[cfg(feature = "crash-harness")]
    AcceptAll,
}

/// The signature policy of this store: harness stores accept fixtures.
pub(crate) fn policy_for(store: &crate::store::Store) -> SignaturePolicy {
    #[cfg(feature = "crash-harness")]
    if store.accepts_all_signatures() {
        return SignaturePolicy::AcceptAll;
    }
    let _ = store;
    SignaturePolicy::TrustStore
}

/// The `state/trust/keys` directory (`design/47 §9.2`).
pub(crate) struct TrustStore {
    keys: PathBuf,
}

impl TrustStore {
    /// Binds the trust store to an already-created keys directory.
    pub(crate) fn new(keys: PathBuf) -> Self {
        Self { keys }
    }

    /// Verifies `signature_bytes` over the `plugin.toml` and tree hash.
    ///
    /// Returns the trusted key id and `BLAKE3` of the signature bytes, the two
    /// values `generation.toml` records for a non-bundled plugin.
    ///
    /// # Errors
    ///
    /// [`StoreError::SignatureInvalid`] for a malformed or bad signature,
    /// [`StoreError::UnknownSigningKey`] when the key is absent or its file is
    /// corrupt, and [`StoreError::Io`] for an unreadable trust directory.
    pub(crate) fn verify(
        &self,
        policy: &SignaturePolicy,
        manifest: &PluginManifest,
        plugin_toml: &[u8],
        tree_hash: Hash,
        signature_bytes: &[u8],
    ) -> Result<(String, Hash), StoreError> {
        #[cfg(feature = "crash-harness")]
        if matches!(policy, SignaturePolicy::AcceptAll) {
            return Ok((String::from("crash-harness"), bytes_hash(signature_bytes)));
        }
        let declared =
            manifest
                .signature_public_key
                .as_deref()
                .ok_or(StoreError::SignatureInvalid {
                    fault: SignatureFault::MissingSignature,
                })?;
        let (declared_bytes, material) =
            decode_public_key(declared).ok_or(StoreError::SignatureInvalid {
                fault: SignatureFault::Malformed,
            })?;
        let key_id = key_id_hex(&material);
        let public_key_b64 = match policy {
            SignaturePolicy::TrustStore => self.trusted_key(&key_id, &material, &declared_bytes)?,
            #[cfg(feature = "crash-harness")]
            SignaturePolicy::AcceptAll => declared.to_owned(),
        };

        let text =
            std::str::from_utf8(signature_bytes).map_err(|_| StoreError::SignatureInvalid {
                fault: SignatureFault::Malformed,
            })?;
        let signature =
            minisign_verify::Signature::decode(text).map_err(|_| StoreError::SignatureInvalid {
                fault: SignatureFault::Malformed,
            })?;
        let public_key =
            minisign_verify::PublicKey::from_base64(&public_key_b64).map_err(|_| {
                StoreError::SignatureInvalid {
                    fault: SignatureFault::Malformed,
                }
            })?;

        let message = signed_message(plugin_toml, tree_hash);
        public_key
            .verify(&message, &signature, true)
            .map_err(|error| map_verify_error(&error))?;
        Ok((key_id, bytes_hash(signature_bytes)))
    }

    /// Returns the declared public key when the trust store holds it under
    /// the expected name with identical bytes.
    fn trusted_key(
        &self,
        key_id: &str,
        material: &[u8],
        declared_bytes: &[u8],
    ) -> Result<String, StoreError> {
        let path = self.keys.join(format!("{key_id}.pub"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata)
                if metadata.is_file()
                    && !metadata.file_type().is_symlink()
                    && metadata.len() <= MAX_TRUST_KEY_BYTES =>
            {
                metadata
            }
            // A corrupt, oversized or non-regular key file is ignored, so a
            // signature that needs it is unknown (fail closed).
            Ok(_) => return Err(StoreError::UnknownSigningKey),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::UnknownSigningKey);
            }
            Err(source) => {
                return Err(StoreError::Io {
                    path: path.clone(),
                    source,
                });
            }
        };
        let _ = metadata;

        let bytes = fs::read(&path).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        let text = std::str::from_utf8(&bytes).map_err(|_| StoreError::UnknownSigningKey)?;
        let base64_line = text
            .lines()
            .nth(1)
            .map(str::trim)
            .ok_or(StoreError::UnknownSigningKey)?;
        let (file_bytes, file_material) =
            decode_public_key(base64_line).ok_or(StoreError::UnknownSigningKey)?;
        let file_key_id = key_id_hex(&file_material);
        if file_key_id != key_id || file_material != material || file_bytes != declared_bytes {
            return Err(StoreError::UnknownSigningKey);
        }
        // The verifier receives the trusted file's own base64, never the
        // untrusted manifest string (`design/47 §9.2`).
        Ok(base64_line.to_owned())
    }
}

/// Maps a `minisign-verify` failure onto the store vocabulary.
fn map_verify_error(error: &minisign_verify::Error) -> StoreError {
    let fault = match error {
        minisign_verify::Error::InvalidSignature => SignatureFault::BadSignature,
        minisign_verify::Error::UnexpectedKeyId => SignatureFault::KeyMismatch,
        _ => SignatureFault::Malformed,
    };
    StoreError::SignatureInvalid { fault }
}

/// The exact bytes covered by the signature (`design/47 §3.3`).
#[must_use]
pub(crate) fn signed_message(plugin_toml: &[u8], tree_hash: Hash) -> Vec<u8> {
    let mut message = Vec::with_capacity(SIGNATURE_DOMAIN.len() + 4 + plugin_toml.len() + 32);
    message.extend_from_slice(SIGNATURE_DOMAIN);
    let length = u32::try_from(plugin_toml.len()).unwrap_or(u32::MAX);
    message.extend_from_slice(&length.to_le_bytes());
    message.extend_from_slice(plugin_toml);
    message.extend_from_slice(tree_hash.as_bytes());
    message
}

/// Decodes a minisign public key into its 42-byte form and the material the
/// key id hashes: the algorithm and key, without the 8-byte minisign key id
/// (`design/47 §9.2`).
fn decode_public_key(base64_text: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let decoded = decode_base64(base64_text)?;
    if decoded.len() != 42 {
        return None;
    }
    if &decoded[..2] != b"Ed" && &decoded[..2] != b"ED" {
        return None;
    }
    let mut material = Vec::with_capacity(34);
    material.extend_from_slice(&decoded[..2]);
    material.extend_from_slice(&decoded[10..42]);
    Some((decoded, material))
}

/// The trust-store file name: `BLAKE3(material)` truncated to 16 bytes.
fn key_id_hex(material: &[u8]) -> String {
    let hash = blake3::hash(material);
    let mut text = String::with_capacity(32);
    for byte in &hash.as_bytes()[..16] {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Standard base64 with optional padding.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    let mut padding = 0usize;

    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(u8::try_from(buffer >> bits).ok()?);
            buffer &= (1 << bits) - 1;
        }
    }

    if padding > 2 || bits >= 6 || buffer != 0 {
        return None;
    }
    Some(output)
}

/// Standard base64 with padding; the test oracle for [`decode_base64`].
#[cfg(test)]
fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = chunk.get(1).copied().map_or(0, u32::from);
        let third = chunk.get(2).copied().map_or(0, u32::from);
        let value = (first << 16) | (second << 8) | third;
        text.push(char::from(ALPHABET[((value >> 18) & 0x3f) as usize]));
        text.push(char::from(ALPHABET[((value >> 12) & 0x3f) as usize]));
        if chunk.len() > 1 {
            text.push(char::from(ALPHABET[((value >> 6) & 0x3f) as usize]));
        } else {
            text.push('=');
        }
        if chunk.len() > 2 {
            text.push(char::from(ALPHABET[(value & 0x3f) as usize]));
        } else {
            text.push('=');
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{decode_base64, encode_base64, key_id_hex, signed_message};
    use crate::Hash;

    #[test]
    fn base64_roundtrip_handles_every_padding_length() {
        for bytes in [
            b"".as_slice(),
            b"a".as_slice(),
            b"ab".as_slice(),
            b"abc".as_slice(),
            b"abcd".as_slice(),
            b"fastform".as_slice(),
        ] {
            let encoded = encode_base64(bytes);
            assert_eq!(decode_base64(&encoded).as_deref(), Some(bytes), "{encoded}");
        }
    }

    #[test]
    fn base64_rejects_malformed_input() {
        for bad in ["A", "A===", "A=A=", "****", "AB=C"] {
            assert!(decode_base64(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn signed_message_is_domain_length_manifest_tree_hash() {
        let tree = Hash::from_bytes([0xab; 32]);
        let message = signed_message(b"plugin", tree);
        assert_eq!(&message[..b"fastform/sig/v1".len()], b"fastform/sig/v1");
        let length = u32::from_le_bytes(
            message[b"fastform/sig/v1".len()..b"fastform/sig/v1".len() + 4]
                .try_into()
                .expect("four bytes"),
        );
        assert_eq!(length, 6);
        assert_eq!(&message[message.len() - 32..], &[0xab; 32]);
    }

    #[test]
    fn key_id_is_the_first_16_bytes_of_the_material_hash() {
        let id = key_id_hex(b"material");
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}
