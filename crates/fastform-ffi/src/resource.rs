//! Read-only resource ABI (`design/48 §1.9`, `design/49 §6`).
//!
//! The core stores immutable content-addressed resources; this module exposes
//! their metadata and chunked bytes to the host. The core never decodes image
//! bytes, so `width` and `height` are always zero in the ABI and the host
//! fills them in its own copy after decoding. Nothing here adds resources.

use std::any::Any;
use std::mem;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;
use std::thread::{self, ThreadId};

use fastform_api::{
    DocView, ErrorCode, MAX_RESOURCE_ADD_BYTES, MediaType, ResourceError, ResourceId, ResourceView,
};

use crate::scene::copy_fixed_string;
use crate::{DocHandle, FfDoc, FfStatus, with_doc, with_doc_session_blocked};

/// The largest byte count one [`ff_resource_read`] call returns.
const MAX_READ_CHUNK: u64 = 64 * 1024;

/// Metadata of one stored resource (`design/48 §1.9`, `design/49 §6`),
/// 120 bytes.
///
/// `media_type` and `size` come from the core; `width` and `height` are zero
/// because the core does not decode images. The host fills them in its own
/// copy after `ImageIO` decoding.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FfResourceMeta {
    /// The content address of the resource.
    pub id: [u8; 32],
    /// The UTF-8 media type; `media_type_len` is authoritative.
    pub media_type: [u8; 64],
    /// The valid byte length of `media_type`.
    pub media_type_len: u32,
    /// The byte length of the resource.
    pub size: u64,
    /// Image width; always `0` from the core.
    pub width: u32,
    /// Image height; always `0` from the core.
    pub height: u32,
}

/// Writes the metadata of the resource `id` into `out`.
///
/// A missing resource returns [`ErrorCode::NotFound`] and leaves `out`
/// unchanged.
///
/// # Safety
///
/// `doc` must be a live handle, `id` must point to 32 readable bytes, and
/// `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_resource_meta(
    doc: *const FfDoc,
    id: *const u8,
    out: *mut FfResourceMeta,
) -> FfStatus {
    with_doc_session_blocked(doc.cast_mut(), |handle| {
        if id.is_null() || out.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: the caller guarantees 32 readable bytes behind `id`.
        let mut raw = [0_u8; 32];
        unsafe { ptr::copy_nonoverlapping(id, raw.as_mut_ptr(), raw.len()) };
        let resource = ResourceId::new(raw);
        let meta = handle
            .document
            .resource_meta(resource)
            .ok_or(ErrorCode::NotFound)?;
        let mut view = FfResourceMeta {
            id: raw,
            media_type: [0; 64],
            media_type_len: 0,
            size: meta.size,
            width: 0,
            height: 0,
        };
        copy_fixed_string(
            meta.media_type.as_str(),
            &mut view.media_type,
            &mut view.media_type_len,
        );
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { ptr::write(out, view) };
        Ok(())
    })
}

/// Reads one chunk of the resource `id` starting at `offset` into `buf`.
///
/// One call returns at most 64 KiB; the required chunk is
/// `min(64 KiB, size - offset)` and is reported in `*written`. When `buf` is
/// null or `cap` is smaller than the required chunk, nothing is written and
/// [`ErrorCode::BufferFull`] is returned so the host can retry. A missing
/// resource or an `offset >= size` returns [`ErrorCode::NotFound`].
///
/// # Safety
///
/// `doc` must be a live handle, `id` must point to 32 readable bytes,
/// `buf` must be null or point to `cap` writable bytes, and `written` must be
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ff_resource_read(
    doc: *const FfDoc,
    id: *const u8,
    offset: u64,
    buf: *mut u8,
    cap: usize,
    written: *mut usize,
) -> FfStatus {
    with_doc_session_blocked(doc.cast_mut(), |handle| {
        if id.is_null() || written.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        if buf.is_null() && cap > 0 {
            return Err(ErrorCode::InvalidArgument);
        }
        // SAFETY: `written` is non-null and writable by the contract above.
        unsafe { *written = 0 };
        // SAFETY: the caller guarantees 32 readable bytes behind `id`.
        let mut raw = [0_u8; 32];
        unsafe { ptr::copy_nonoverlapping(id, raw.as_mut_ptr(), raw.len()) };
        let resource = ResourceId::new(raw);
        let meta = handle
            .document
            .resource_meta(resource)
            .ok_or(ErrorCode::NotFound)?;
        if offset >= meta.size {
            return Err(ErrorCode::NotFound);
        }
        let remaining = meta.size - offset;
        let chunk = remaining.min(MAX_READ_CHUNK);
        let required = usize::try_from(chunk).map_err(|_| ErrorCode::LimitExceeded)?;
        if buf.is_null() || cap < required {
            // SAFETY: `written` is non-null and writable.
            unsafe { *written = required };
            return Err(ErrorCode::BufferFull);
        }
        // SAFETY: `buf` points to `cap >= required` writable bytes and
        // `required > 0` because `offset < size`.
        let destination = unsafe { slice::from_raw_parts_mut(buf, required) };
        let read = handle
            .document
            .read(resource, offset, destination)
            .map_err(|error| match error {
                ResourceError::Missing | ResourceError::OutOfRange => ErrorCode::NotFound,
                ResourceError::Io => ErrorCode::Internal,
            })?;
        // SAFETY: `written` is non-null and writable.
        unsafe { *written = read };
        Ok(())
    })
}

/// The opaque resource-add writer handle (`design/50 §8.2`).
///
/// Like `FfEdit` and `FfDoc` it has no `#[repr(C)]`: it only crosses the ABI
/// behind a pointer, so cbindgen emits a forward declaration when promoted.
pub(crate) struct FfResourceAdd {
    /// Keeps the type zero-sized and non-constructible from C.
    _private: [u8; 0],
}

impl std::fmt::Debug for FfResourceAdd {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FfResourceAdd")
    }
}

/// The state of one resource writer (`design/50 §8.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriterState {
    /// Accepting writes.
    Active,
    /// A write overflowed; only `finish` with a valid `out_id` retires it.
    Failed,
    /// Consumed or aborted; kept alive to answer `Protocol` safely.
    Retired,
}

/// The state behind one `FfResourceAdd` handle.
struct ResourceWriterHandle {
    /// The borrowed document handle.
    doc: *mut FfDoc,
    /// The parsed media type of the resource being uploaded.
    media_type: MediaType,
    /// The declared size reserved up front.
    expected_size: usize,
    /// The preallocated byte buffer.
    buffer: Vec<u8>,
    /// The document generation observed at `begin`.
    base_generation: u64,
    /// The thread that created the handle.
    owner: ThreadId,
    /// The writer state.
    state: WriterState,
    /// Set when a panic was caught at the boundary.
    poisoned: bool,
}

impl ResourceWriterHandle {
    /// Rejects a call from a thread other than the creating one.
    ///
    /// This is intentionally a panic: the thread contract is a programming
    /// error, and the boundary turns it into a poisoned document.
    fn ensure_thread(&self) {
        assert!(
            self.owner == thread::current().id(),
            "FfResourceAdd called from a different thread"
        );
    }
}

/// Starts one resource-add writer (`design/50 §8.2`).
///
/// M5a-04 keeps the symbol crate-private without the exported C attribute
/// until M5a-05 promotes it.
///
/// # Safety
///
/// `doc` must be a live handle; `media_type` must point to `media_type_len`
/// readable bytes; `out` must be writable.
#[allow(
    dead_code,
    reason = "M5a-04 keeps the private resource-add ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_resource_add_begin(
    doc: *mut FfDoc,
    media_type: *const u8,
    media_type_len: usize,
    expected_size: u64,
    out: *mut *mut FfResourceAdd,
) -> FfStatus {
    if out.is_null() {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    // SAFETY: `out` is non-null and writable by the contract above.
    unsafe { *out = ptr::null_mut() };
    let media = match read_media_type(media_type, media_type_len) {
        Ok(media) => media,
        Err(code) => return code as FfStatus,
    };
    if expected_size == 0 {
        return ErrorCode::InvalidArgument as FfStatus;
    }
    if expected_size > MAX_RESOURCE_ADD_BYTES {
        return ErrorCode::LimitExceeded as FfStatus;
    }
    let Ok(expected_size) = usize::try_from(expected_size) else {
        return ErrorCode::LimitExceeded as FfStatus;
    };
    with_doc(doc, false, |handle| {
        let mut buffer = Vec::new();
        if buffer.try_reserve_exact(expected_size).is_err() {
            return Err(ErrorCode::LimitExceeded);
        }
        let writer = Box::new(ResourceWriterHandle {
            doc,
            media_type: media,
            expected_size,
            buffer,
            base_generation: handle.document.generation(),
            owner: thread::current().id(),
            state: WriterState::Active,
            poisoned: false,
        });
        handle.resource_active = true;
        // SAFETY: `out` is non-null and writable by the contract above.
        unsafe { *out = Box::into_raw(writer).cast::<FfResourceAdd>() };
        Ok(())
    })
}

/// Appends bytes to a resource-add writer.
///
/// # Safety
///
/// `writer` must be a live handle; `bytes` must point to `len` readable bytes
/// (or be null when `len` is zero).
#[allow(
    dead_code,
    reason = "M5a-04 keeps the private resource-add ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_resource_add_write(
    writer: *mut FfResourceAdd,
    bytes: *const u8,
    len: usize,
) -> FfStatus {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<(), ErrorCode> {
        // SAFETY: `writer` is a live handle by the contract above.
        let Some(handle) = (unsafe { writer_mut(writer) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.state == WriterState::Retired {
            return Err(ErrorCode::Protocol);
        }
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.state == WriterState::Failed {
            return Err(ErrorCode::Protocol);
        }
        if len == 0 {
            return Ok(());
        }
        if bytes.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        let cap = usize::try_from(MAX_RESOURCE_ADD_BYTES).unwrap_or(usize::MAX);
        let Some(next) = handle.buffer.len().checked_add(len) else {
            handle.state = WriterState::Failed;
            return Err(ErrorCode::LimitExceeded);
        };
        if next > handle.expected_size || next > cap {
            handle.state = WriterState::Failed;
            return Err(ErrorCode::LimitExceeded);
        }
        // SAFETY: the caller guarantees `len` readable bytes behind `bytes`.
        let input = unsafe { slice::from_raw_parts(bytes, len) };
        handle.buffer.extend_from_slice(input);
        Ok(())
    }));
    match result {
        Ok(Ok(())) => ErrorCode::Ok as FfStatus,
        Ok(Err(code)) => code as FfStatus,
        Err(_) => {
            poison_resource_writer(writer);
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Finishes a resource-add writer and writes the new resource id.
///
/// # Safety
///
/// `writer` must be a live handle; `out_id` must be null or point to 32
/// writable bytes.
#[allow(
    dead_code,
    reason = "M5a-04 keeps the private resource-add ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_resource_add_finish(
    writer: *mut FfResourceAdd,
    out_id: *mut u8,
) -> FfStatus {
    let mut retire = false;
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<(), ErrorCode> {
        // SAFETY: `writer` is a live handle by the contract above.
        let Some(handle) = (unsafe { writer_mut(writer) }) else {
            return Err(ErrorCode::InvalidArgument);
        };
        handle.ensure_thread();
        if handle.state == WriterState::Retired {
            return Err(ErrorCode::Protocol);
        }
        if handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if handle.state == WriterState::Failed {
            if out_id.is_null() {
                return Err(ErrorCode::InvalidArgument);
            }
            retire = true;
            return Err(ErrorCode::Protocol);
        }
        if out_id.is_null() {
            return Err(ErrorCode::InvalidArgument);
        }
        retire = true;
        if handle.buffer.len() < handle.expected_size {
            return Err(ErrorCode::InvalidArgument);
        }
        let doc = handle.doc;
        if doc.is_null() {
            return Err(ErrorCode::Protocol);
        }
        // SAFETY: the document outlives the borrowed writer by contract.
        let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };
        doc_handle.ensure_thread();
        if doc_handle.poisoned {
            return Err(ErrorCode::Poisoned);
        }
        if doc_handle.tool_active {
            return Err(ErrorCode::Protocol);
        }
        if doc_handle.document.generation() != handle.base_generation {
            return Err(ErrorCode::Conflict);
        }
        let media_type = handle.media_type.clone();
        let bytes = mem::take(&mut handle.buffer);
        match doc_handle.document.add_resource(media_type, bytes) {
            Ok(id) => {
                // SAFETY: `out_id` points to 32 writable bytes by the contract.
                unsafe { ptr::copy_nonoverlapping(id.as_bytes().as_ptr(), out_id, 32) };
                Ok(())
            }
            Err(error) => Err(error.code()),
        }
    }));
    match result {
        Ok(Ok(())) => {
            if retire {
                // SAFETY: the writer is still a live handle owned by `doc`.
                unsafe { retire_writer(writer) };
            }
            ErrorCode::Ok as FfStatus
        }
        Ok(Err(code)) => {
            if retire {
                // SAFETY: the writer is still a live handle owned by `doc`.
                unsafe { retire_writer(writer) };
            }
            code as FfStatus
        }
        Err(_) => {
            poison_resource_writer(writer);
            ErrorCode::Poisoned as FfStatus
        }
    }
}

/// Aborts a resource-add writer without adding a resource.
///
/// # Safety
///
/// `writer` must be null or a live handle.
#[allow(
    dead_code,
    reason = "M5a-04 keeps the private resource-add ABI symbols until M5a-05 promotes and exports them"
)]
pub(crate) unsafe extern "C" fn ff_resource_add_abort(writer: *mut FfResourceAdd) {
    let result = catch_unwind(AssertUnwindSafe(|| -> bool {
        // SAFETY: `writer` is null or a live handle by the contract above.
        let Some(handle) = (unsafe { writer_mut(writer) }) else {
            return false;
        };
        if handle.state == WriterState::Retired {
            return false;
        }
        handle.ensure_thread();
        true
    }));
    match result {
        Ok(true) => {
            // SAFETY: the writer was live and not retired above.
            unsafe { retire_writer(writer) };
        }
        Ok(false) => {}
        Err(_) => poison_resource_writer(writer),
    }
}

/// Parses the media type bytes of `begin`.
fn read_media_type(pointer: *const u8, len: usize) -> Result<MediaType, ErrorCode> {
    if pointer.is_null() || len == 0 || len > 64 {
        return Err(ErrorCode::InvalidArgument);
    }
    // SAFETY: the caller guarantees `len` readable bytes behind `pointer`.
    let bytes = unsafe { slice::from_raw_parts(pointer, len) };
    let text = core::str::from_utf8(bytes).map_err(|_| ErrorCode::InvalidArgument)?;
    MediaType::new(text).ok_or(ErrorCode::InvalidArgument)
}

/// Returns the writer handle behind `writer`, or `None` for null.
///
/// # Safety
///
/// `writer` must be null or a live handle.
unsafe fn writer_mut<'a>(writer: *mut FfResourceAdd) -> Option<&'a mut ResourceWriterHandle> {
    // SAFETY: the caller guarantees a live handle when non-null.
    unsafe { writer.cast::<ResourceWriterHandle>().as_mut() }
}

/// Marks a writer handle and its document poisoned after a boundary panic.
fn poison_resource_writer(writer: *mut FfResourceAdd) {
    if writer.is_null() {
        return;
    }
    // SAFETY: the pointer is a live handle while the boundary unwinds.
    unsafe {
        let handle = &mut *writer.cast::<ResourceWriterHandle>();
        handle.poisoned = true;
        if !handle.doc.is_null() {
            (*handle.doc.cast::<DocHandle>()).poisoned = true;
        }
    }
}

/// Retires a writer into the document's retired list and releases its buffer.
///
/// # Safety
///
/// `writer` must be a live non-retired handle that is not borrowed elsewhere.
unsafe fn retire_writer(writer: *mut FfResourceAdd) {
    if writer.is_null() {
        return;
    }
    // SAFETY: the pointer came from `Box::into_raw(ResourceWriterHandle)`.
    let mut boxed = unsafe { Box::from_raw(writer.cast::<ResourceWriterHandle>()) };
    boxed.state = WriterState::Retired;
    boxed.buffer = Vec::new();
    let doc = boxed.doc;
    if doc.is_null() {
        return;
    }
    // SAFETY: the document outlives the borrowed writer by contract.
    let doc_handle = unsafe { &mut *doc.cast::<DocHandle>() };
    doc_handle.resource_active = false;
    doc_handle
        .retired_resource_writers
        .push(boxed as Box<dyn Any>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ptr;
    use std::sync::Mutex;

    use fastform_api::{
        ActorId, ActorRecord, DocumentHeader, DocumentId, GroupPayload, Mat2x3, ObjId,
        ObjectRecord, OrderKey, Payload, Rect,
    };
    use fastform_core::Document;

    use crate::FfObjId;

    const OK: FfStatus = 0;
    const INVALID_ARGUMENT: FfStatus = 2;
    const LIMIT_EXCEEDED: FfStatus = 4;
    const POISONED: FfStatus = 7;
    const NOT_FOUND: FfStatus = 8;
    const CONFLICT: FfStatus = 9;
    const BUFFER_FULL: FfStatus = 11;
    const PROTOCOL: FfStatus = 13;

    static HOOK_LOCK: Mutex<()> = Mutex::new(());

    fn actor() -> ActorId {
        ActorId::new(1).expect("1 is a valid actor")
    }

    fn id(counter: u64) -> ObjId {
        ObjId::new(actor(), counter).expect("valid object id")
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

    fn document_with_group() -> Document {
        let decoded = fastform_api::DecodedDocument {
            header: header(),
            objects: vec![ObjectRecord {
                id: id(2),
                parent: ObjId::ROOT,
                pos: key("A"),
                at: fastform_api::ObjStamp {
                    lamport: 0,
                    actor: actor(),
                },
                transform: Mat2x3::IDENTITY,
                bounds: Rect::new(0.0, 0.0, 10.0, 10.0),
                payload: Payload::Group(GroupPayload {
                    unknown: Vec::new(),
                }),
                ext: BTreeMap::new(),
                unknown: Vec::new(),
            }],
            tombstones: Vec::new(),
            resources: Vec::new(),
            unknown: Vec::new(),
        };
        Document::from_decoded(decoded, Vec::new()).expect("document opens")
    }

    struct OwnedDoc(*mut FfDoc);

    impl OwnedDoc {
        fn new() -> Self {
            Self(crate::allocate_doc_handle(
                Document::new(header(), actor(), 1, 2).expect("document"),
            ))
        }

        fn with_group() -> Self {
            Self(crate::allocate_doc_handle(document_with_group()))
        }

        fn as_mut(&self) -> *mut FfDoc {
            self.0
        }

        fn handle(&self) -> &crate::DocHandle {
            // SAFETY: the fixture owns a live handle for its whole lifetime.
            unsafe { &*self.0.cast::<crate::DocHandle>() }
        }

        fn generation(&self) -> u64 {
            // SAFETY: the fixture owns a live handle.
            unsafe { crate::ff_doc_generation(self.0) }
        }

        fn object_count(&self) -> u64 {
            // SAFETY: the fixture owns a live handle.
            unsafe { crate::ff_doc_object_count(self.0) }
        }

        fn resource_count(&self) -> usize {
            self.handle().document.to_decoded().0.resources.len()
        }
    }

    impl Drop for OwnedDoc {
        fn drop(&mut self) {
            // SAFETY: the fixture owns the handle and frees it once.
            unsafe { crate::ff_doc_free(self.0) };
        }
    }

    fn writer_handle(writer: *mut FfResourceAdd) -> &'static ResourceWriterHandle {
        // SAFETY: the test only calls this on a live or retired writer handle.
        unsafe { &*writer.cast::<ResourceWriterHandle>() }
    }

    fn begin(doc: &OwnedDoc, media: &str, expected: u64) -> Result<*mut FfResourceAdd, FfStatus> {
        let mut out = ptr::null_mut();
        // SAFETY: the fixture owns the document and the buffers are valid.
        let status = unsafe {
            ff_resource_add_begin(
                doc.as_mut(),
                media.as_ptr(),
                media.len(),
                expected,
                &raw mut out,
            )
        };
        if status == OK {
            assert!(!out.is_null(), "successful begin creates a writer");
            Ok(out)
        } else {
            assert!(out.is_null(), "failed begin leaves *out null");
            Err(status)
        }
    }

    fn write(writer: *mut FfResourceAdd, bytes: &[u8]) -> FfStatus {
        // SAFETY: the writer and byte slice are valid.
        unsafe { ff_resource_add_write(writer, bytes.as_ptr(), bytes.len()) }
    }

    fn finish(writer: *mut FfResourceAdd, out: &mut [u8; 32]) -> FfStatus {
        // SAFETY: the writer and output buffer are valid.
        unsafe { ff_resource_add_finish(writer, out.as_mut_ptr()) }
    }

    fn finish_null(writer: *mut FfResourceAdd) -> FfStatus {
        // SAFETY: a null out_id is explicitly allowed by the contract.
        unsafe { ff_resource_add_finish(writer, ptr::null_mut()) }
    }

    fn abort(writer: *mut FfResourceAdd) {
        // SAFETY: the writer may be null or a live/retired handle.
        unsafe { ff_resource_add_abort(writer) };
    }

    #[test]
    fn resource_add_writes_meta_and_bytes_and_is_idempotent() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        let doc = OwnedDoc::new();
        let bytes = b"small-png-content";
        let writer = begin(&doc, "image/png", bytes.len() as u64).expect("begin succeeds");
        assert_eq!(write(writer, &bytes[..5]), OK);
        assert_eq!(write(writer, &bytes[5..]), OK);
        let mut out = [0_u8; 32];
        assert_eq!(finish(writer, &mut out), OK);
        assert_eq!(out, *ResourceId::of_bytes(bytes).as_bytes());
        assert_eq!(doc.resource_count(), 1);
        assert_eq!(doc.generation(), 0);

        let mut meta: crate::FfResourceMeta = unsafe { std::mem::zeroed() };
        // SAFETY: the document, id and out pointers are valid.
        assert_eq!(
            unsafe { crate::ff_resource_meta(doc.as_mut(), out.as_ptr(), &raw mut meta) },
            OK
        );
        assert_eq!(meta.size, bytes.len() as u64);
        assert_eq!(
            &meta.media_type[..meta.media_type_len as usize],
            b"image/png"
        );

        let mut buffer = [0_u8; 64];
        let mut written = 0_usize;
        // SAFETY: the document, id, buffer and output pointers are valid.
        assert_eq!(
            unsafe {
                crate::ff_resource_read(
                    doc.as_mut(),
                    out.as_ptr(),
                    0,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            },
            OK
        );
        assert_eq!(&buffer[..written], bytes);

        let second = begin(&doc, "image/png", bytes.len() as u64).expect("duplicate begins");
        assert_eq!(write(second, bytes), OK);
        let mut duplicate = [0_u8; 32];
        assert_eq!(finish(second, &mut duplicate), OK);
        assert_eq!(duplicate, out);
        assert_eq!(
            doc.resource_count(),
            1,
            "duplicate content is not stored twice"
        );
    }

    #[test]
    fn resource_add_path_hashes_once() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        let doc = OwnedDoc::new();
        fastform_api::test_hooks::reset_hash_count();
        let writer = begin(&doc, "image/png", 5).expect("begin succeeds");
        assert_eq!(write(writer, b"12345"), OK);
        let mut out = [0_u8; 32];
        assert_eq!(finish(writer, &mut out), OK);
        assert_eq!(
            fastform_api::test_hooks::hash_count(),
            1,
            "finish hashes through Document::add_resource exactly once"
        );
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "the guard matrix keeps every blocked and allowed call in one flow"
    )]
    fn resource_add_blocks_doc_calls_while_active() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        let doc = OwnedDoc::with_group();
        let generation = doc.generation();

        let delete_id = FfObjId::from(id(2));
        let mut edit: *mut crate::FfEdit = ptr::null_mut();
        // SAFETY: doc and id are live; edit pointer is writable.
        assert_eq!(
            unsafe { crate::ff_edit_delete(doc.as_mut(), &raw const delete_id, 1, &raw mut edit) },
            OK
        );
        assert!(!edit.is_null());

        let brush = crate::FfBrushParams {
            size: 4.0,
            opacity: 1.0,
            color: 0xff00_0000,
            reserved: 0,
        };
        let mut stroke: *mut crate::FfStroke = ptr::null_mut();
        // SAFETY: params and out are valid.
        assert_eq!(
            unsafe { crate::ff_stroke_begin(&raw const brush, ptr::null(), 0, 7, &raw mut stroke) },
            OK
        );

        let writer = begin(&doc, "image/png", 4).expect("writer begins");
        assert_eq!(write(writer, b"ab"), OK);

        let empty = crate::empty_change_set();
        // SAFETY: the handle and byte slice are valid.
        assert_eq!(
            unsafe { crate::ff_doc_apply(doc.as_mut(), empty.as_ptr(), empty.len()) },
            PROTOCOL
        );
        // SAFETY: the handle is live.
        assert_eq!(unsafe { crate::ff_doc_undo(doc.as_mut()) }, PROTOCOL);
        // SAFETY: the handle is live.
        assert_eq!(unsafe { crate::ff_doc_redo(doc.as_mut()) }, PROTOCOL);

        let mut refused: *mut crate::FfEdit = ptr::null_mut();
        let refused_id = FfObjId::from(id(3));
        // SAFETY: doc and id are live; refused pointer is writable.
        assert_eq!(
            unsafe {
                crate::ff_edit_delete(doc.as_mut(), &raw const refused_id, 1, &raw mut refused)
            },
            PROTOCOL
        );
        assert!(refused.is_null());
        // SAFETY: the pre-existing edit handle is live.
        assert_eq!(unsafe { crate::ff_edit_commit(edit) }, PROTOCOL);
        let mut needed = 0_usize;
        // SAFETY: the edit handle and output pointer are valid.
        assert_eq!(
            unsafe { crate::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut needed) },
            PROTOCOL
        );

        let tool_params = crate::FfToolParams {
            selection_mode: 0,
            eraser_mode: 0,
            tolerance: 0.0,
            reserved: 0,
        };
        let mut tool: *mut crate::FfTool = ptr::null_mut();
        // SAFETY: doc, params and out are valid.
        assert_eq!(
            unsafe {
                crate::ff_tool_begin(
                    doc.as_mut(),
                    crate::FfToolKind::FF_TOOL_SELECTION,
                    &raw const tool_params,
                    &raw mut tool,
                )
            },
            PROTOCOL
        );
        assert!(tool.is_null());

        let mut written = 0_usize;
        // SAFETY: doc and stroke are live; written is writable.
        assert_eq!(
            unsafe {
                crate::ff_stroke_finish(doc.as_mut(), stroke, ptr::null_mut(), 0, &raw mut written)
            },
            PROTOCOL
        );
        // SAFETY: doc and written are live.
        assert_eq!(
            unsafe { crate::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut written) },
            PROTOCOL
        );

        let viewport = [0.0_f32, 0.0, 100.0, 100.0];
        let mut scene: crate::FfSceneView = unsafe { std::mem::zeroed() };
        // SAFETY: doc, viewport and scene are valid.
        assert_eq!(
            unsafe { crate::ff_scene_build_v2(doc.as_mut(), viewport.as_ptr(), &raw mut scene) },
            PROTOCOL
        );
        let mut geometry: crate::FfGeometryView = unsafe { std::mem::zeroed() };
        // SAFETY: doc, viewport and geometry are valid.
        assert_eq!(
            unsafe { crate::ff_scene_build(doc.as_mut(), viewport.as_ptr(), &raw mut geometry) },
            PROTOCOL
        );
        let mut dirty_count = 0_usize;
        let mut full_rebuild = 0_u32;
        // SAFETY: doc and outputs are valid.
        assert_eq!(
            unsafe {
                crate::ff_scene_dirty(
                    doc.as_mut(),
                    0,
                    ptr::null_mut(),
                    0,
                    &raw mut dirty_count,
                    &raw mut full_rebuild,
                )
            },
            PROTOCOL
        );

        let mut hits = [FfObjId::from(id(2)); 1];
        let mut hit_count = 0_usize;
        // SAFETY: doc and outputs are valid.
        assert_eq!(
            unsafe {
                crate::ff_doc_hit_test(
                    doc.as_mut(),
                    5.0,
                    5.0,
                    8.0,
                    hits.as_mut_ptr(),
                    hits.len(),
                    &raw mut hit_count,
                )
            },
            PROTOCOL
        );

        let resource = [0_u8; 32];
        let mut meta: crate::FfResourceMeta = unsafe { std::mem::zeroed() };
        // SAFETY: doc, id and out are valid.
        assert_eq!(
            unsafe { crate::ff_resource_meta(doc.as_mut(), resource.as_ptr(), &raw mut meta) },
            PROTOCOL
        );
        let mut buffer = [0_u8; 8];
        let mut resource_written = 0_usize;
        // SAFETY: doc, id, buffer and output are valid.
        assert_eq!(
            unsafe {
                crate::ff_resource_read(
                    doc.as_mut(),
                    resource.as_ptr(),
                    0,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut resource_written,
                )
            },
            PROTOCOL
        );
        let mut second: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe {
                ff_resource_add_begin(doc.as_mut(), b"image/png".as_ptr(), 9, 4, &raw mut second)
            },
            PROTOCOL
        );
        assert!(second.is_null());
        let new_id = [9_u8; 16];
        let mut cloned: *mut FfDoc = ptr::null_mut();
        // SAFETY: doc, id and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_clone(doc.as_mut(), new_id.as_ptr(), &raw mut cloned) },
            PROTOCOL
        );
        assert!(cloned.is_null());
        let mut bounds = [0.0_f32; 4];
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe { crate::ff_doc_bounds(doc.as_mut(), bounds.as_mut_ptr()) },
            PROTOCOL
        );

        // Pure counters stay readable and unchanged.
        assert_eq!(doc.generation(), generation);
        assert_eq!(doc.object_count(), 1);

        abort(writer);
        assert_eq!(
            unsafe { crate::ff_edit_commit(edit) },
            OK,
            "after abort the pre-existing edit commits"
        );
        assert_eq!(doc.object_count(), 0);
        // SAFETY: doc and written are live.
        assert_eq!(
            unsafe { crate::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut written) },
            BUFFER_FULL
        );
        assert!(written > 0);
        // SAFETY: doc, viewport and scene are valid.
        assert_eq!(
            unsafe { crate::ff_scene_build_v2(doc.as_mut(), viewport.as_ptr(), &raw mut scene) },
            OK
        );
        let after_abort = begin(&doc, "image/png", 4).expect("begin allowed after abort");
        abort(after_abort);

        // SAFETY: the stroke handle is still live after the refused finish.
        unsafe { crate::ff_stroke_abort(stroke) };
        // SAFETY: the stroke handle is freed once.
        unsafe { crate::ff_stroke_free(stroke) };

        // Failed writers keep the document blocked until consumed.
        let failed = begin(&doc, "image/png", 4).expect("failed writer begins");
        assert_eq!(write(failed, b"12345"), LIMIT_EXCEEDED);
        assert_eq!(write(failed, b""), PROTOCOL);
        assert_eq!(unsafe { crate::ff_doc_undo(doc.as_mut()) }, PROTOCOL);
        assert_eq!(
            unsafe { crate::ff_scene_build_v2(doc.as_mut(), viewport.as_ptr(), &raw mut scene) },
            PROTOCOL
        );
        assert_eq!(doc.generation(), generation + 1);
        assert_eq!(doc.object_count(), 0);
        let mut failed_id = [0xee_u8; 32];
        assert_eq!(finish(failed, &mut failed_id), PROTOCOL);
        assert_eq!(failed_id, [0xee_u8; 32], "failed finish writes no id");
        // SAFETY: doc and written are live.
        assert_eq!(
            unsafe { crate::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut written) },
            BUFFER_FULL
        );
        let after_failed = begin(&doc, "image/png", 4).expect("begin allowed after failed finish");
        abort(after_failed);
    }

    #[test]
    fn tool_session_blocks_resource_add_begin() {
        let doc = OwnedDoc::new();
        let generation = doc.generation();

        let params = crate::FfToolParams {
            selection_mode: 0,
            eraser_mode: 0,
            tolerance: 0.0,
            reserved: 0,
        };
        let mut tool: *mut crate::FfTool = ptr::null_mut();
        // SAFETY: doc, params and out are valid.
        assert_eq!(
            unsafe {
                crate::ff_tool_begin(
                    doc.as_mut(),
                    crate::FfToolKind::FF_TOOL_SELECTION,
                    &raw const params,
                    &raw mut tool,
                )
            },
            OK
        );
        let mut writer: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe {
                ff_resource_add_begin(doc.as_mut(), b"image/png".as_ptr(), 9, 4, &raw mut writer)
            },
            PROTOCOL
        );
        assert!(writer.is_null());
        assert_eq!(doc.generation(), generation);
        // SAFETY: the session handle is live and cancelled once.
        unsafe { crate::ff_tool_cancel(tool) };
        let allowed = begin(&doc, "image/png", 4).expect("begin allowed after cancel");
        abort(allowed);

        let params_v2 = crate::tool::FfToolParamsV2 {
            struct_version: 1,
            selection_mode: 0,
            eraser_mode: 0,
            eraser_strength: 0.0,
            eraser_radius: 0.0,
            tolerance: 0.0,
            reserved: [0, 0],
        };
        let mut tool_v2: *mut crate::FfTool = ptr::null_mut();
        // SAFETY: doc, params and out are valid.
        assert_eq!(
            unsafe {
                crate::tool::ff_tool_begin_v2(
                    doc.as_mut(),
                    crate::FfToolKind::FF_TOOL_SELECTION,
                    &raw const params_v2,
                    &raw mut tool_v2,
                )
            },
            OK
        );
        let mut writer_v2: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: doc and out are valid.
        assert_eq!(
            unsafe {
                ff_resource_add_begin(
                    doc.as_mut(),
                    b"image/png".as_ptr(),
                    9,
                    4,
                    &raw mut writer_v2,
                )
            },
            PROTOCOL
        );
        assert!(writer_v2.is_null());
        assert_eq!(doc.generation(), generation);
        // SAFETY: the session handle is live and cancelled once.
        unsafe { crate::ff_tool_cancel(tool_v2) };
        let allowed_v2 = begin(&doc, "image/png", 4).expect("begin allowed after v2 cancel");
        abort(allowed_v2);
    }

    #[test]
    fn resource_add_writer_state_machine_transitions() {
        let _guard = HOOK_LOCK.lock().expect("hook mutex");
        let doc = OwnedDoc::new();

        let writer = begin(&doc, "image/png", 4).expect("begin succeeds");
        assert_eq!(writer_handle(writer).state, WriterState::Active);
        assert_eq!(
            writer_handle(writer).buffer.capacity(),
            4,
            "begin preallocates exactly expected_size"
        );
        assert_eq!(write(writer, b"ab"), OK);
        assert_eq!(writer_handle(writer).buffer.len(), 2);
        assert_eq!(writer_handle(writer).buffer.capacity(), 4);

        assert_eq!(finish_null(writer), INVALID_ARGUMENT);
        assert_eq!(writer_handle(writer).state, WriterState::Active);
        assert_eq!(writer_handle(writer).buffer.len(), 2);
        assert_eq!(write(writer, b"cd"), OK);
        assert_eq!(writer_handle(writer).buffer.len(), 4);
        assert_eq!(finish_null(writer), INVALID_ARGUMENT);
        assert_eq!(
            writer_handle(writer).state,
            WriterState::Active,
            "finish with null out_id does not consume"
        );
        assert_eq!(write(writer, b"e"), LIMIT_EXCEEDED);
        assert_eq!(writer_handle(writer).state, WriterState::Failed);
        assert_eq!(finish_null(writer), INVALID_ARGUMENT);
        assert_eq!(writer_handle(writer).state, WriterState::Failed);
        let mut sentinel = [0xee_u8; 32];
        assert_eq!(finish(writer, &mut sentinel), PROTOCOL);
        assert_eq!(writer_handle(writer).state, WriterState::Retired);
        assert_eq!(sentinel, [0xee_u8; 32]);
        assert_eq!(doc.resource_count(), 0);
        assert_eq!(write(writer, b""), PROTOCOL);
        assert_eq!(finish_null(writer), PROTOCOL);
        assert_eq!(finish(writer, &mut sentinel), PROTOCOL);
        abort(writer);

        // Abort from Active retires and frees the preallocated buffer.
        let aborted = begin(&doc, "image/png", 3).expect("begin succeeds");
        assert_eq!(write(aborted, b"a"), OK);
        abort(aborted);
        assert_eq!(writer_handle(aborted).state, WriterState::Retired);
        assert_eq!(writer_handle(aborted).buffer.len(), 0);
        assert_eq!(writer_handle(aborted).buffer.capacity(), 0);
        abort(aborted);
        assert_eq!(doc.resource_count(), 0);

        // A short finish with a valid out_id returns InvalidArgument and retires.
        let short = begin(&doc, "image/png", 2).expect("begin succeeds");
        assert_eq!(write(short, b"a"), OK);
        let mut short_id = [0xee_u8; 32];
        assert_eq!(finish(short, &mut short_id), INVALID_ARGUMENT);
        assert_eq!(writer_handle(short).state, WriterState::Retired);
        assert_eq!(short_id, [0xee_u8; 32]);
        assert_eq!(write(short, b"b"), PROTOCOL);
        assert_eq!(finish(short, &mut short_id), PROTOCOL);
        assert_eq!(doc.resource_count(), 0);

        // A complete Active writer consumes on success and writes the id.
        let success = begin(&doc, "image/png", 3).expect("begin succeeds");
        assert_eq!(write(success, b"abc"), OK);
        let mut out = [0_u8; 32];
        assert_eq!(finish(success, &mut out), OK);
        assert_eq!(out, *blake3::hash(b"abc").as_bytes());
        assert_eq!(writer_handle(success).state, WriterState::Retired);
        assert_eq!(doc.resource_count(), 1);
        assert_eq!(doc.generation(), 0);
        assert_eq!(write(success, b""), PROTOCOL);
        assert_eq!(finish(success, &mut out), PROTOCOL);
        abort(success);
    }

    #[test]
    fn resource_add_rejects_bad_args_and_limits() {
        let doc = OwnedDoc::new();

        // SAFETY: null out is rejected before any handle is touched.
        assert_eq!(
            unsafe {
                ff_resource_add_begin(doc.as_mut(), b"image/png".as_ptr(), 9, 4, ptr::null_mut())
            },
            INVALID_ARGUMENT
        );
        for (media, len, expected, code) in [
            (ptr::null(), 9_usize, 4_u64, INVALID_ARGUMENT),
            (b"".as_ptr(), 0, 4, INVALID_ARGUMENT),
            (b"Image/PNG".as_ptr(), 9, 4, INVALID_ARGUMENT),
            (b"noslash".as_ptr(), 7, 4, INVALID_ARGUMENT),
            (b"image/png".as_ptr(), 9, 0, INVALID_ARGUMENT),
            (
                b"image/png".as_ptr(),
                9,
                MAX_RESOURCE_ADD_BYTES + 1,
                LIMIT_EXCEEDED,
            ),
        ] {
            let mut out: *mut FfResourceAdd = ptr::null_mut();
            // SAFETY: each pointer is either null or valid for `len` bytes.
            let status =
                unsafe { ff_resource_add_begin(doc.as_mut(), media, len, expected, &raw mut out) };
            assert_eq!(status, code);
            assert!(out.is_null());
        }
        let long_media = format!("image/{}", "a".repeat(59));
        assert_eq!(long_media.len(), 65);
        let mut out: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: the string bytes are valid for its length.
        assert_eq!(
            unsafe {
                ff_resource_add_begin(
                    doc.as_mut(),
                    long_media.as_ptr(),
                    long_media.len(),
                    4,
                    &raw mut out,
                )
            },
            INVALID_ARGUMENT
        );
        assert!(out.is_null());

        let writer = begin(&doc, "image/png", 4).expect("begin succeeds");
        // SAFETY: a zero-length write allows a null pointer.
        assert_eq!(unsafe { ff_resource_add_write(writer, ptr::null(), 0) }, OK);
        assert_eq!(write(writer, &[]), OK);
        // SAFETY: bytes null with len > 0 is invalid and leaves state alone.
        assert_eq!(
            unsafe { ff_resource_add_write(writer, ptr::null(), 1) },
            INVALID_ARGUMENT
        );
        assert_eq!(writer_handle(writer).state, WriterState::Active);
        assert_eq!(write(writer, b"abcd"), OK);
        assert_eq!(finish_null(writer), INVALID_ARGUMENT);
        assert_eq!(writer_handle(writer).state, WriterState::Active);
        abort(writer);

        let short = begin(&doc, "image/png", 4).expect("begin succeeds");
        assert_eq!(write(short, b"ab"), OK);
        let mut short_id = [0xee_u8; 32];
        assert_eq!(finish(short, &mut short_id), INVALID_ARGUMENT);
        assert_eq!(short_id, [0xee_u8; 32]);
        assert_eq!(writer_handle(short).state, WriterState::Retired);

        let failed = begin(&doc, "image/png", 4).expect("begin succeeds");
        assert_eq!(write(failed, b"12345"), LIMIT_EXCEEDED);
        assert_eq!(writer_handle(failed).state, WriterState::Failed);
        assert_eq!(write(failed, b"12345"), PROTOCOL);
        let mut failed_id = [0xee_u8; 32];
        assert_eq!(finish(failed, &mut failed_id), PROTOCOL);
        assert_eq!(failed_id, [0xee_u8; 32]);

        assert_eq!(doc.resource_count(), 0);
        assert_eq!(doc.generation(), 0);
        assert_eq!(doc.object_count(), 0);
    }

    #[test]
    fn resource_add_abort_and_retired_handles_protocol() {
        let doc = OwnedDoc::new();
        abort(ptr::null_mut());

        let writer = begin(&doc, "image/png", 5).expect("begin succeeds");
        assert_eq!(write(writer, b"abc"), OK);
        abort(writer);
        assert_eq!(doc.resource_count(), 0);
        assert_eq!(doc.generation(), 0);
        assert_eq!(writer_handle(writer).state, WriterState::Retired);
        assert_eq!(writer_handle(writer).buffer.len(), 0);
        assert_eq!(write(writer, b"d"), PROTOCOL);
        let mut out = [0xee_u8; 32];
        assert_eq!(finish(writer, &mut out), PROTOCOL);
        assert_eq!(finish_null(writer), PROTOCOL);
        assert_eq!(out, [0xee_u8; 32]);
        abort(writer);

        let other = begin(&doc, "image/png", 4).expect("begin allowed after abort");
        abort(other);
        let mut written = 0_usize;
        // SAFETY: doc and written are live.
        assert_eq!(
            unsafe { crate::ff_doc_save(doc.as_mut(), ptr::null_mut(), 0, &raw mut written) },
            BUFFER_FULL
        );
    }

    #[test]
    fn resource_add_poisoned_handle() {
        let doc = OwnedDoc::new();
        let writer = begin(&doc, "image/png", 4).expect("begin succeeds");
        assert_eq!(write(writer, b"ab"), OK);

        let address = writer as usize;
        // SAFETY: the writer stays alive and is not touched concurrently; the
        // wrong-thread call is exactly the contract violation under test.
        let status = std::thread::spawn(move || unsafe {
            ff_resource_add_write(address as *mut FfResourceAdd, b"x".as_ptr(), 1)
        })
        .join()
        .expect("worker thread joins");
        assert_eq!(status, POISONED);
        assert!(writer_handle(writer).poisoned);

        assert_eq!(write(writer, b"c"), POISONED);
        let mut out = [0xee_u8; 32];
        assert_eq!(finish(writer, &mut out), POISONED);
        assert_eq!(finish_null(writer), POISONED);
        assert_eq!(out, [0xee_u8; 32]);
        assert_eq!(doc.generation(), 0);

        abort(writer);
        assert_eq!(writer_handle(writer).state, WriterState::Retired);
        assert!(!doc.handle().resource_active);
        abort(writer);
        assert_eq!(write(writer, b""), PROTOCOL);
        assert_eq!(
            unsafe { crate::ff_doc_undo(doc.as_mut()) },
            POISONED,
            "the document is poisoned after the boundary panic"
        );
    }

    #[test]
    fn resource_add_finish_conflict_when_generation_advances_internal() {
        let fixture = crate::doc_fixture();
        let doc = fixture.as_mut_ptr();
        let mut writer: *mut FfResourceAdd = ptr::null_mut();
        // SAFETY: the fixture owns a live handle and out is writable.
        assert_eq!(
            unsafe { ff_resource_add_begin(doc, b"image/png".as_ptr(), 9, 4, &raw mut writer) },
            OK
        );
        assert_eq!(write(writer, b"data"), OK);

        // Advance the generation behind the writer's back.
        let target = FfObjId {
            actor: 1,
            counter: 2,
        };
        // SAFETY: the fixture document has that object and the helper bypasses
        // the writer guard on purpose.
        assert_eq!(
            unsafe { crate::fixture_apply_external_delete(doc, target) },
            OK
        );
        let generation = unsafe { crate::ff_doc_generation(doc) };

        let mut out = [0xee_u8; 32];
        // SAFETY: the writer and out buffer are valid.
        assert_eq!(finish(writer, &mut out), CONFLICT);
        assert_eq!(out, [0xee_u8; 32]);
        assert_eq!(unsafe { crate::ff_doc_generation(doc) }, generation);
        assert_eq!(writer_handle(writer).state, WriterState::Retired);
        assert_eq!(finish(writer, &mut out), PROTOCOL);

        let resource = ResourceId::new(*blake3::hash(b"data").as_bytes());
        let mut meta: crate::FfResourceMeta = unsafe { std::mem::zeroed() };
        // SAFETY: doc, id and out are valid.
        assert_eq!(
            unsafe { crate::ff_resource_meta(doc, resource.as_bytes().as_ptr(), &raw mut meta) },
            NOT_FOUND
        );
        // SAFETY: the fixture owns a live handle.
        let handle = unsafe { &*doc.cast::<crate::DocHandle>() };
        assert_eq!(handle.document.to_decoded().0.resources.len(), 0);
    }
}
