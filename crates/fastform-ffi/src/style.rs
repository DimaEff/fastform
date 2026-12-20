//! Stroke style read ABI (`design/50 §6.3`): `FfStrokeStyle`,
//! `FfStrokeStyleView` and `ff_doc_stroke_style`.
//!
//! Restyle writes take the borrowed `FfStrokeStyle`; the read path returns
//! the fixed `FfStrokeStyleView` plus the opaque `extra` bytes through the
//! size-query/retry contract. Until M5a-05 the symbols stay `pub(crate)` and
//! carry no C export marker.

#![allow(
    dead_code,
    reason = "M5a-03 keeps the private restyle/style ABI symbols until M5a-05 promotes and exports them"
)]

use std::ptr;

use fastform_api::{DocView, ErrorCode, ObjId, Payload};

use crate::{FfDoc, FfObjId, FfStatus, with_doc_session_blocked};

/// The ABI version of both stroke-style structures.
const STROKE_STYLE_VERSION: u32 = 1;

/// The stroke style passed to `ff_edit_restyle`, 40 bytes, align 8.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FfStrokeStyle {
    /// The structure version; `1`.
    pub(crate) struct_version: u32,
    /// Stroke width in document units, `0 < size <= 1024`.
    pub(crate) size: f32,
    /// Opacity in `0.0..=1.0`.
    pub(crate) opacity: f32,
    /// `RGBA8` color.
    pub(crate) color: u32,
    /// Borrowed `extra` bytes; may be null when `extra_len == 0`.
    pub(crate) extra: *const u8,
    /// Length of `extra`; at most 4096.
    pub(crate) extra_len: usize,
    /// Reserved; must be zero.
    pub(crate) reserved: u32,
}

/// The fixed part of a stroke style view, 24 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FfStrokeStyleView {
    /// The structure version; `1`.
    pub(crate) struct_version: u32,
    /// Stroke width in document units.
    pub(crate) size: f32,
    /// Opacity in `0.0..=1.0`.
    pub(crate) opacity: f32,
    /// `RGBA8` color.
    pub(crate) color: u32,
    /// Actual `extra` length, `0..=4096`.
    pub(crate) extra_len: u32,
    /// Reserved; always zero.
    pub(crate) reserved: u32,
}

/// Reads the stroke style of `id` with the size-query/retry contract.
///
/// A non-empty `extra` returns [`ErrorCode::BufferFull`] when `extra_buf` is
/// null or smaller than `extra_len`; `*out` still carries the style and
/// `extra_len`, `*extra_written` reports the required size, and nothing is
/// written into `extra_buf`. An empty `extra` is always `Ok` with
/// `*extra_written = 0`.
///
/// # Safety
///
/// `doc` must be null or a live handle; `out` and `extra_written` must be
/// writable; `extra_buf` must be null or point to `extra_cap` writable bytes.
pub(crate) unsafe extern "C" fn ff_doc_stroke_style(
    doc: *mut FfDoc,
    id: FfObjId,
    out: *mut FfStrokeStyleView,
    extra_buf: *mut u8,
    extra_cap: usize,
    extra_written: *mut usize,
) -> FfStatus {
    with_doc_session_blocked(doc, |handle| {
        if out.is_null() || extra_written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `extra_written` is writable by the contract above.
        unsafe { *extra_written = 0 };
        if extra_buf.is_null() && extra_cap > 0 {
            return Err(ErrorCode::InvalidArgument);
        }
        let Some(object_id) = convert_id(id) else {
            return Err(ErrorCode::NotFound);
        };
        let Some(record) = handle.document.object(object_id) else {
            return Err(ErrorCode::NotFound);
        };
        let Payload::Stroke(stroke) = &record.payload else {
            return Err(ErrorCode::Unsupported);
        };
        let extra = stroke.style.extra.as_slice();
        let extra_len = u32::try_from(extra.len()).map_err(|_| ErrorCode::LimitExceeded)?;
        let view = FfStrokeStyleView {
            struct_version: STROKE_STYLE_VERSION,
            size: stroke.style.size,
            opacity: stroke.style.opacity,
            color: stroke.style.color.0,
            extra_len,
            reserved: 0,
        };
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, view) };
        // SAFETY: `extra_written` is non-null and writable by the contract.
        unsafe { *extra_written = extra.len() };
        if extra.is_empty() {
            return Ok(());
        }
        if extra_buf.is_null() || extra_cap < extra.len() {
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `extra_buf` points to `extra_cap >= extra.len()` writable bytes.
        unsafe { ptr::copy_nonoverlapping(extra.as_ptr(), extra_buf, extra.len()) };
        Ok(())
    })
}

/// Converts a C object id; `None` covers the non-canonical sentinel forms.
fn convert_id(value: FfObjId) -> Option<ObjId> {
    if value.actor == 0 {
        match value.counter {
            0 => Some(ObjId::ROOT),
            1 => Some(ObjId::NONE),
            _ => None,
        }
    } else {
        let actor = fastform_api::ActorId::new(value.actor)?;
        ObjId::new(actor, value.counter)
    }
}

#[cfg(test)]
#[allow(
    clippy::too_many_lines,
    reason = "named contract tests keep each fixture and all assertions in one flow"
)]
mod tests {
    use super::{FfStrokeStyle, FfStrokeStyleView, ff_doc_stroke_style};
    use core::mem::{align_of, size_of};
    use std::ptr;

    use fastform_api::{
        ActorId, ActorRecord, Color, DecodedDocument, DocumentHeader, DocumentId, GroupPayload,
        ObjId, ObjStamp, ObjectRecord, Op, OrderKey, Payload, PluginId, PluginRef, PrefixVersion,
        Rect, Sample, StrokeStyle,
    };
    use fastform_core::{Document, StrokeCommit};

    use crate::{FfDoc, FfObjId, FfStatus};

    const OK: FfStatus = 0;
    const INVALID_ARGUMENT: FfStatus = 2;
    const UNSUPPORTED: FfStatus = 3;
    const NOT_FOUND: FfStatus = 8;
    const BUFFER_FULL: FfStatus = 11;
    const PROTOCOL: FfStatus = 13;
    const PENCIL_ID: &str = "com.fastform.brush.pencil";
    const EXTRA: [u8; 4] = [0xa1, 0x61, b'a', 0x01];

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn id(counter: u64) -> ObjId {
        ObjId::new(actor(), counter).expect("valid object id")
    }

    fn ff_id(counter: u64) -> FfObjId {
        FfObjId { actor: 1, counter }
    }

    fn key(text: &str) -> OrderKey {
        OrderKey::parse(text.as_bytes()).expect("valid order key")
    }

    fn header() -> DocumentHeader {
        DocumentHeader {
            format_version: 1,
            data_schema: 1,
            document_id: DocumentId::new([7; 16]),
            generation: 0,
            lamport: 0,
            frontier: Vec::new(),
            actors: vec![ActorRecord {
                id: actor(),
                name: None,
                color: None,
                next_counter: 1_000,
            }],
            produced_by: Vec::new(),
            requires: Vec::new(),
            unknown: Vec::new(),
        }
    }

    fn style(size: f32, opacity: f32, color: u32, extra: Vec<u8>) -> StrokeStyle {
        StrokeStyle {
            size,
            color: Color(color),
            opacity,
            extra,
        }
    }

    fn commit_stroke(
        document: &mut Document,
        stroke_style: &StrokeStyle,
        samples: &[Sample],
    ) -> ObjId {
        let brush = PluginRef {
            id: PluginId::new(PENCIL_ID).expect("valid brush id"),
            version: PrefixVersion::new(0, 1, 0),
        };
        let change = document
            .build_stroke_change(&StrokeCommit {
                brush,
                seed: 7,
                samples,
                style: stroke_style,
                bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            })
            .expect("stroke change builds");
        let object_id = match &change.ops[0] {
            Op::Add { object } => object.id,
            other => panic!("expected one Add, got {other:?}"),
        };
        document.apply(&change).expect("stroke change applies");
        object_id
    }

    /// A document with a group, a stroke with extra, and a stroke without.
    fn fixture() -> (Document, ObjId, ObjId, ObjId) {
        let group_id = id(2);
        let group = ObjectRecord {
            id: group_id,
            parent: ObjId::ROOT,
            pos: key("A"),
            at: ObjStamp {
                lamport: 0,
                actor: actor(),
            },
            transform: fastform_api::Mat2x3::IDENTITY,
            bounds: Rect::new(0.0, 0.0, 10.0, 10.0),
            payload: Payload::Group(GroupPayload {
                unknown: Vec::new(),
            }),
            ext: std::collections::BTreeMap::new(),
            unknown: Vec::new(),
        };
        let decoded = DecodedDocument {
            header: header(),
            objects: vec![group],
            tombstones: Vec::new(),
            resources: Vec::new(),
            unknown: Vec::new(),
        };
        let mut document = Document::from_decoded(decoded, Vec::new()).expect("document opens");
        let samples = [
            Sample::new(0.0, 0.0, 0.5, 0.0, 0.0, 0),
            Sample::new(10.0, 0.0, 0.5, 0.0, 0.0, 1),
        ];
        let with_extra = commit_stroke(
            &mut document,
            &style(5.5, 0.7, 0x1122_3344, EXTRA.to_vec()),
            &samples,
        );
        let without_extra = commit_stroke(
            &mut document,
            &style(4.0, 1.0, 0xff00_0000, Vec::new()),
            &samples,
        );
        (document, group_id, with_extra, without_extra)
    }

    struct OwnedDoc(*mut FfDoc);

    impl OwnedDoc {
        fn open(document: Document) -> Self {
            Self(crate::allocate_doc_handle(document))
        }

        fn set_tool_active(&self, active: bool) {
            // SAFETY: the fixture owns a live handle and tests are single-threaded.
            unsafe {
                (*self.0.cast::<crate::DocHandle>()).tool_active = active;
            }
        }

        fn generation(&self) -> u64 {
            // SAFETY: the fixture owns a live handle.
            unsafe { crate::ff_doc_generation(self.0) }
        }
    }

    impl Drop for OwnedDoc {
        fn drop(&mut self) {
            // SAFETY: the fixture owns the handle and frees it once.
            unsafe { crate::ff_doc_free(self.0) };
        }
    }

    fn sentinel_view() -> FfStrokeStyleView {
        FfStrokeStyleView {
            struct_version: 0,
            size: -1.0,
            opacity: -2.0,
            color: 0xDEAD_BEEF,
            extra_len: 0xFFFF_FFFF,
            reserved: 1,
        }
    }

    fn read(
        doc: &OwnedDoc,
        object_id: FfObjId,
        out: &mut FfStrokeStyleView,
        buffer: *mut u8,
        cap: usize,
        written: &mut usize,
    ) -> FfStatus {
        // SAFETY: the fixture owns the document and all pointers are valid.
        unsafe { ff_doc_stroke_style(doc.0, object_id, out, buffer, cap, written) }
    }

    #[test]
    fn stroke_style_size_is_40() {
        assert_eq!(size_of::<FfStrokeStyle>(), 40);
        assert_eq!(align_of::<FfStrokeStyle>(), 8);
    }

    #[test]
    fn stroke_style_view_size_is_24() {
        assert_eq!(size_of::<FfStrokeStyleView>(), 24);
        assert_eq!(align_of::<FfStrokeStyleView>(), 4);
    }

    #[test]
    fn stroke_style_view_size_query_contract() {
        let (document, group_id, _with_extra, _without_extra) = fixture();
        let doc = OwnedDoc::open(document);
        let before_generation = doc.generation();

        // Non-empty extra: size query reports the style and extra length but
        // returns BufferFull with a null buffer.
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                ptr::null_mut(),
                0,
                &mut written
            ),
            BUFFER_FULL
        );
        assert_eq!(
            out,
            FfStrokeStyleView {
                struct_version: 1,
                size: 5.5,
                opacity: 0.7,
                color: 0x1122_3344,
                extra_len: 4,
                reserved: 0,
            }
        );
        assert_eq!(written, EXTRA.len());

        // A too-small buffer is BufferFull and writes nothing into it.
        let mut small = [0xAA_u8; 3];
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                small.as_mut_ptr(),
                small.len(),
                &mut written,
            ),
            BUFFER_FULL
        );
        assert_eq!(small, [0xAA_u8; 3]);
        assert_eq!(out.extra_len, 4);
        assert_eq!(written, EXTRA.len());

        // Exact capacity copies the bytes and returns Ok.
        let mut buffer = [0_u8; 4];
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut written,
            ),
            OK
        );
        assert_eq!(buffer, EXTRA);
        assert_eq!(written, EXTRA.len());
        assert_eq!(out.struct_version, 1);
        assert_eq!(out.extra_len, 4);

        // Null buffer with a positive capacity is InvalidArgument.
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                ptr::null_mut(),
                8,
                &mut written
            ),
            INVALID_ARGUMENT
        );

        // Empty extra is Ok with written = 0 for every valid buffer shape.
        let empty_id = ff_id(1001);
        for (buffer, cap) in [(ptr::null_mut(), 0), (ptr::null_mut(), 4)] {
            let mut out = sentinel_view();
            let mut written = 99_usize;
            let status = read(&doc, empty_id, &mut out, buffer, cap, &mut written);
            if cap == 0 {
                assert_eq!(status, OK);
                assert_eq!(out.struct_version, 1);
                assert_eq!(out.size, 4.0);
                assert_eq!(out.opacity, 1.0);
                assert_eq!(out.color, 0xff00_0000);
                assert_eq!(out.extra_len, 0);
                assert_eq!(out.reserved, 0);
                assert_eq!(written, 0);
            } else {
                assert_eq!(status, INVALID_ARGUMENT);
            }
        }
        let mut dummy = [0xAA_u8; 4];
        let mut out = sentinel_view();
        let mut written = 99_usize;
        assert_eq!(
            read(
                &doc,
                empty_id,
                &mut out,
                dummy.as_mut_ptr(),
                0,
                &mut written,
            ),
            OK
        );
        assert_eq!(written, 0);
        assert_eq!(out.extra_len, 0);
        let mut out = sentinel_view();
        let mut written = 99_usize;
        assert_eq!(
            read(
                &doc,
                empty_id,
                &mut out,
                dummy.as_mut_ptr(),
                dummy.len(),
                &mut written,
            ),
            OK
        );
        assert_eq!(written, 0);
        assert_eq!(out.extra_len, 0);

        // Missing, non-stroke, invalid sentinel and null pointers.
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(&doc, ff_id(999), &mut out, ptr::null_mut(), 0, &mut written),
            NOT_FOUND
        );
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                FfObjId {
                    actor: 1,
                    counter: group_id.counter(),
                },
                &mut out,
                ptr::null_mut(),
                0,
                &mut written,
            ),
            UNSUPPORTED
        );
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                FfObjId {
                    actor: 0,
                    counter: 7,
                },
                &mut out,
                ptr::null_mut(),
                0,
                &mut written,
            ),
            NOT_FOUND
        );
        let mut written = 0_usize;
        // SAFETY: null out is deliberately invalid.
        assert_eq!(
            unsafe {
                ff_doc_stroke_style(
                    doc.0,
                    ff_id(1000),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    0,
                    &raw mut written,
                )
            },
            INVALID_ARGUMENT
        );
        let mut out = sentinel_view();
        // SAFETY: null extra_written is deliberately invalid.
        assert_eq!(
            unsafe {
                ff_doc_stroke_style(
                    doc.0,
                    ff_id(1000),
                    &raw mut out,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                )
            },
            INVALID_ARGUMENT
        );
        // SAFETY: null doc is deliberately invalid.
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            unsafe {
                ff_doc_stroke_style(
                    ptr::null_mut(),
                    ff_id(1000),
                    &raw mut out,
                    ptr::null_mut(),
                    0,
                    &raw mut written,
                )
            },
            INVALID_ARGUMENT
        );

        // An active tool session blocks the read with Protocol.
        doc.set_tool_active(true);
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                ptr::null_mut(),
                0,
                &mut written
            ),
            PROTOCOL
        );
        doc.set_tool_active(false);

        assert_eq!(doc.generation(), before_generation, "reads do not mutate");
    }

    #[test]
    fn ff_doc_stroke_style_reads_extra_and_handles_errors() {
        let (document, group_id, with_extra, without_extra) = fixture();
        assert_eq!(with_extra, id(1000));
        assert_eq!(without_extra, id(1001));
        let doc = OwnedDoc::open(document);
        let before_generation = doc.generation();

        let mut out = sentinel_view();
        let mut buffer = [0_u8; 16];
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut written,
            ),
            OK
        );
        assert_eq!(
            out,
            FfStrokeStyleView {
                struct_version: 1,
                size: 5.5,
                opacity: 0.7,
                color: 0x1122_3344,
                extra_len: 4,
                reserved: 0,
            }
        );
        assert_eq!(written, EXTRA.len());
        assert_eq!(&buffer[..written], &EXTRA);

        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1001),
                &mut out,
                ptr::null_mut(),
                0,
                &mut written,
            ),
            OK
        );
        assert_eq!(out.size, 4.0);
        assert_eq!(out.opacity, 1.0);
        assert_eq!(out.color, 0xff00_0000);
        assert_eq!(out.extra_len, 0);
        assert_eq!(written, 0);

        // Error handling: missing, non-stroke, invalid pointers and session.
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(&doc, ff_id(42), &mut out, ptr::null_mut(), 0, &mut written),
            NOT_FOUND
        );
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                FfObjId {
                    actor: group_id.actor().get(),
                    counter: group_id.counter(),
                },
                &mut out,
                ptr::null_mut(),
                0,
                &mut written,
            ),
            UNSUPPORTED
        );
        let mut out = sentinel_view();
        let mut written = 0_usize;
        // SAFETY: null doc is deliberately invalid.
        assert_eq!(
            unsafe {
                ff_doc_stroke_style(
                    ptr::null_mut(),
                    ff_id(1000),
                    &raw mut out,
                    ptr::null_mut(),
                    0,
                    &raw mut written,
                )
            },
            INVALID_ARGUMENT
        );
        doc.set_tool_active(true);
        let mut out = sentinel_view();
        let mut written = 0_usize;
        assert_eq!(
            read(
                &doc,
                ff_id(1000),
                &mut out,
                ptr::null_mut(),
                0,
                &mut written
            ),
            PROTOCOL
        );
        doc.set_tool_active(false);
        assert_eq!(doc.generation(), before_generation, "reads keep generation");
        assert_eq!(doc.generation(), 2);
    }
}
