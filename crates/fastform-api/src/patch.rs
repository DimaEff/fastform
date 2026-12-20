//! Field-level patches: a closed set of declared fields, never a whole object.
//!
//! A patch changes only the fields it names, so two actors that touch
//! different fields do not overwrite each other at the field level. The wire
//! form of [`Patch`] is a closed map: one key per field variant, and a
//! repeated variant is malformed.

use alloc::vec::Vec;

use fastform_math::{Mat2x3, Rect};

use crate::Unknown;
use crate::error::ErrorCode;
use crate::geometry::{Sample, Sampling, StrokeStyle};
use crate::order::OrderKey;

/// The maximum number of field patches in one [`Patch`].
pub const MAX_PATCH_FIELDS: usize = 16;

/// The maximum encoded size of brush parameters or embedded settings.
pub const MAX_OPAQUE_BYTES: usize = 4096;

/// The maximum encoded size of one payload, including stroke samples.
pub const MAX_PAYLOAD_BYTES: usize = 1_048_576;

/// The conservative budget reserved for the fields that frame a payload's
/// declared bytes in the encoded map: the `kind` tag, type-specific fields
/// and the surrounding CBOR map/byte-string headers.
///
/// [`MAX_PAYLOAD_BYTES`] caps the whole encoded payload, not just its declared
/// bytes. For a stroke with an empty `style.extra` those fields take roughly
/// 128 bytes, so reserving 1 KiB guarantees that the largest sample block
/// accepted here — `(MAX_PAYLOAD_BYTES - MAX_PAYLOAD_OVERHEAD) / 32 = 32_736`
/// samples — still encodes. The same reserve guards plugin `data`, embedded
/// `settings` and unavailable `original_bytes`, and the unknown maps of every
/// payload variant. Without it a validator would accept a payload that
/// [`encode_document`](crate::encode_document) must reject.
pub const MAX_PAYLOAD_OVERHEAD: usize = 1024;

/// A conservative encoded cost of an [`Unknown`] map.
///
/// Every entry contributes its key, its value and 8 bytes of CBOR framing
/// (key head, value head, and slack for the enclosing map). The sum
/// saturates, so an absurd input can never wrap into an accepted size.
#[must_use]
pub fn unknown_encoded_cost(unknown: &Unknown) -> usize {
    unknown.iter().fold(0_usize, |total, (key, value)| {
        total
            .saturating_add(key.len())
            .saturating_add(value.len())
            .saturating_add(8)
    })
}

/// Rejects a payload whose declared bytes, framing reserve and unknown map
/// exceed [`MAX_PAYLOAD_BYTES`].
///
/// # Errors
///
/// Returns [`ErrorCode::LimitExceeded`] when the sum does not fit.
pub(crate) fn validate_payload_budget(bytes: usize, unknown: &Unknown) -> Result<(), ErrorCode> {
    let total = bytes
        .checked_add(MAX_PAYLOAD_OVERHEAD)
        .and_then(|total| total.checked_add(unknown_encoded_cost(unknown)));
    match total {
        Some(total) if total <= MAX_PAYLOAD_BYTES => Ok(()),
        _ => Err(ErrorCode::LimitExceeded),
    }
}

/// A set of field changes applied together.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    /// The changed fields; at most [`MAX_PATCH_FIELDS`], one per variant.
    pub fields: Vec<FieldPatch>,
}

impl Patch {
    /// Validates the count, duplicate variants and per-field limits.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::LimitExceeded`] for more than 16 fields or an
    /// oversized value, and [`ErrorCode::Malformed`] when the same field
    /// variant appears twice.
    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.fields.len() > MAX_PATCH_FIELDS {
            return Err(ErrorCode::LimitExceeded);
        }
        let mut seen = 0_u8;
        for field in &self.fields {
            let bit = field.variant_bit();
            if seen & bit != 0 {
                return Err(ErrorCode::Malformed);
            }
            seen |= bit;
            field.validate()?;
        }
        Ok(())
    }
}

/// One changed field.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldPatch {
    /// Replace the object transform.
    Transform(Mat2x3),
    /// Replace the object bounds.
    Bounds(Rect),
    /// Reorder the object inside its current parent.
    Pos(OrderKey),
    /// Replace the stroke appearance.
    StrokeStyle(StrokeStyle),
    /// Change part of the payload instead of replacing the object.
    Payload(PayloadPatch),
}

impl FieldPatch {
    /// The bit that identifies this variant for duplicate detection.
    fn variant_bit(&self) -> u8 {
        match self {
            Self::Transform(_) => 1,
            Self::Bounds(_) => 2,
            Self::Pos(_) => 4,
            Self::StrokeStyle(_) => 8,
            Self::Payload(_) => 16,
        }
    }

    /// Validates the per-field size limits.
    fn validate(&self) -> Result<(), ErrorCode> {
        match self {
            Self::Transform(_) | Self::Bounds(_) | Self::Pos(_) => Ok(()),
            Self::StrokeStyle(style) => validate_opaque(&style.extra),
            Self::Payload(patch) => patch.validate(),
        }
    }
}

/// A change to one part of a payload.
#[derive(Clone, Debug, PartialEq)]
pub enum PayloadPatch {
    /// Append or replace the stroke samples.
    StrokeSamples {
        /// The incoming samples.
        samples: Vec<Sample>,
        /// Whether the samples extend or replace the existing ones.
        mode: SampleMode,
    },
    /// Change the image filtering mode.
    ImageSampling(Sampling),
    /// Replace embedded viewing settings; at most 4 KiB.
    EmbeddedSettings(Vec<u8>),
}

impl PayloadPatch {
    /// Validates the sample and settings size limits.
    fn validate(&self) -> Result<(), ErrorCode> {
        match self {
            Self::StrokeSamples { samples, .. } => validate_samples(samples),
            Self::ImageSampling(_) => Ok(()),
            Self::EmbeddedSettings(settings) => validate_opaque(settings),
        }
    }
}

/// How incoming samples combine with the existing stroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleMode {
    /// Extend the stroke with the incoming samples.
    Append,
    /// Replace the stroke samples.
    Replace,
}

/// Rejects samples whose encoded size plus [`MAX_PAYLOAD_OVERHEAD`] exceeds
/// [`MAX_PAYLOAD_BYTES`].
///
/// # Errors
///
/// Returns [`ErrorCode::LimitExceeded`] when `samples` is too large.
pub(crate) fn validate_samples(samples: &[Sample]) -> Result<(), ErrorCode> {
    let encoded = samples
        .len()
        .checked_mul(core::mem::size_of::<Sample>())
        .and_then(|bytes| bytes.checked_add(MAX_PAYLOAD_OVERHEAD));
    match encoded {
        Some(bytes) if bytes <= MAX_PAYLOAD_BYTES => Ok(()),
        _ => Err(ErrorCode::LimitExceeded),
    }
}

/// True when `bytes` is empty or one canonical CBOR item.
///
/// The canonical form is checked by decoding and re-encoding: the bytes must
/// equal `cbor2`'s canonical encoding of the decoded value. Empty bytes mean
/// "no brush parameters" and are valid.
#[must_use]
pub fn is_canonical_cbor(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let Ok(value) = cbor2::from_slice::<cbor2::Value>(bytes) else {
        return false;
    };
    cbor2::to_canonical_vec(&value).is_ok_and(|canonical| canonical == bytes)
}

/// Rejects opaque bytes larger than [`MAX_OPAQUE_BYTES`].
///
/// # Errors
///
/// Returns [`ErrorCode::LimitExceeded`] when `bytes` is too large.
pub(crate) fn validate_opaque(bytes: &[u8]) -> Result<(), ErrorCode> {
    if bytes.len() > MAX_OPAQUE_BYTES {
        Err(ErrorCode::LimitExceeded)
    } else {
        Ok(())
    }
}
