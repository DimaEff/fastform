#![allow(
    unsafe_code,
    reason = "the integration test calls the crate's C ABI, which is unsafe by contract"
)]
#![allow(
    clippy::too_many_lines,
    reason = "the conformance suite keeps each named contract, its fixture and assertions in one readable flow"
)]
#![allow(
    clippy::float_cmp,
    reason = "fixture coordinates and defaults are exact small values from design/49"
)]

//! Task 8 ABI conformance (`plan/59` Task 8, `design/48 §1.11`, `design/49`
//! §8): additive header changes, POD sizes and alignments, the frozen API and
//! status-code tables, null-argument handling, the `BufferFull` size-query
//! contract, caught panics, and the compiled C smoke coverage.

use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::fmt::Write as _;
use std::mem::{align_of, size_of};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::slice;

use fastform_api::{
    ActorId, ActorRecord, DecodedDocument, DocumentHeader, DocumentId, ErrorCode, MediaType,
    ResourceBytes, ResourceId, ResourceMeta, Sample, Vertex, encode_container,
};
use fastform_ffi as ffi;
use fastform_ffi::FfStatus;
use tempfile::TempDir;

const OK: FfStatus = 0;
const INVALID_ARGUMENT: FfStatus = 2;
const POISONED: FfStatus = 7;
const BUFFER_FULL: FfStatus = 11;

const HEADER: &str = include_str!("../../../contracts/ffi/fastform.h");
const C_SMOKE: &str = include_str!("c_smoke.c");
const RESOURCE_BYTES: &[u8] = b"0123456789abcdef-resource";

// Compile-time `_Static_assert` equivalents (`design/49 §8`).
const _: () = {
    assert!(size_of::<ffi::FfVersion>() == 8);
    assert!(align_of::<ffi::FfVersion>() == 2);
    assert!(size_of::<ffi::FfObjId>() == 16);
    assert!(align_of::<ffi::FfObjId>() == 8);
    assert!(size_of::<ffi::FfHistoryView>() == 32);
    assert!(align_of::<ffi::FfHistoryView>() == 8);
    assert!(size_of::<ffi::FfObjInfo>() == 744);
    assert!(align_of::<ffi::FfObjInfo>() == 8);
    assert!(size_of::<ffi::FfTransform>() == 36);
    assert!(align_of::<ffi::FfTransform>() == 4);
    assert!(size_of::<ffi::FfArrange>() == 4);
    assert!(align_of::<ffi::FfArrange>() == 4);
    assert!(size_of::<ffi::FfReplica>() == 24);
    assert!(align_of::<ffi::FfReplica>() == 8);
    assert!(size_of::<ffi::FfToolKind>() == 4);
    assert!(align_of::<ffi::FfToolKind>() == 4);
    assert!(size_of::<ffi::FfSelectMode>() == 4);
    assert!(align_of::<ffi::FfSelectMode>() == 4);
    assert!(size_of::<ffi::FfToolParams>() == 16);
    assert!(align_of::<ffi::FfToolParams>() == 4);
    assert!(size_of::<ffi::FfToolPreview>() == 40);
    assert!(align_of::<ffi::FfToolPreview>() == 8);
    assert!(size_of::<ffi::FfHandleKind>() == 4);
    assert!(align_of::<ffi::FfHandleKind>() == 4);
    assert!(size_of::<ffi::FfSelectionHandle>() == 16);
    assert!(align_of::<ffi::FfSelectionHandle>() == 4);
    assert!(size_of::<ffi::FfSelection>() == 4280);
    assert!(align_of::<ffi::FfSelection>() == 8);
    assert!(size_of::<ffi::FfBrushId>() == 108);
    assert!(align_of::<ffi::FfBrushId>() == 4);
    assert!(size_of::<ffi::FfBrushInfo>() == 144);
    assert!(align_of::<ffi::FfBrushInfo>() == 4);
    assert!(size_of::<ffi::FfBrushParams>() == 16);
    assert!(align_of::<ffi::FfBrushParams>() == 4);
    assert!(size_of::<Sample>() == 32);
    assert!(align_of::<Sample>() == 8);
    assert!(size_of::<Vertex>() == 24);
    assert!(align_of::<Vertex>() == 4);
    assert!(size_of::<ffi::FfDrawBatch>() == 16);
    assert!(align_of::<ffi::FfDrawBatch>() == 4);
    assert!(size_of::<ffi::FfGeometryView>() == 64);
    assert!(align_of::<ffi::FfGeometryView>() == 8);
    assert!(size_of::<ffi::FfSceneItem>() == 64);
    assert!(align_of::<ffi::FfSceneItem>() == 8);
    assert!(size_of::<ffi::FfResourceRef>() == 108);
    assert!(align_of::<ffi::FfResourceRef>() == 4);
    assert!(size_of::<ffi::FfSceneView>() == 112);
    assert!(align_of::<ffi::FfSceneView>() == 8);
    assert!(size_of::<ffi::FfResourceMeta>() == 120);
    assert!(align_of::<ffi::FfResourceMeta>() == 8);
    assert!(size_of::<FfStatus>() == 4);
    assert!(align_of::<FfStatus>() == 4);
};

/// The complete M2 header prototypes (baseline before the additive M4 ABI).
const OLD_PROTOTYPES: [&str; 23] = [
    "uint32_t ff_api_version(void)",
    "const char *ff_status_key(FfStatus status)",
    "FfStatus ff_doc_create(const uint8_t *bytes, size_t len, struct FfDoc **out)",
    "FfStatus ff_doc_save(const struct FfDoc *doc, uint8_t *buf, size_t cap, size_t *written)",
    "void ff_doc_free(struct FfDoc *doc)",
    "uint64_t ff_doc_generation(const struct FfDoc *doc)",
    "uint64_t ff_doc_object_count(const struct FfDoc *doc)",
    "FfStatus ff_doc_bounds(const struct FfDoc *doc, float *out_xywh)",
    "FfStatus ff_doc_apply(struct FfDoc *doc, const uint8_t *cbor, size_t len)",
    "FfStatus ff_doc_undo(struct FfDoc *doc)",
    "FfStatus ff_doc_redo(struct FfDoc *doc)",
    "FfStatus ff_doc_new(const uint8_t *document_id, uint64_t actor, uint64_t next_seq, uint64_t next_op, struct FfDoc **out)",
    "FfStatus ff_doc_query(struct FfDoc *doc, const float *rect_xywh, struct FfObjId *out, size_t cap, size_t *count)",
    "FfStatus ff_scene_build(struct FfDoc *doc, const float *view_xywh, struct FfGeometryView *out)",
    "void ff_scene_invalidate(struct FfDoc *doc)",
    "FfStatus ff_stroke_begin(const struct FfBrushParams *params, const uint8_t *extra, size_t extra_len, uint64_t seed, struct FfStroke **out)",
    "FfStatus ff_stroke_push(struct FfStroke *stroke, const struct FfSample *samples, size_t count)",
    "FfStatus ff_stroke_flush(struct FfStroke *stroke)",
    "FfStatus ff_stroke_geometry(const struct FfStroke *stroke, struct FfGeometryView *out)",
    "uint64_t ff_stroke_last_push_ns(const struct FfStroke *stroke)",
    "FfStatus ff_stroke_finish(struct FfDoc *doc, struct FfStroke *stroke, uint8_t *cs_buf, size_t cap, size_t *written)",
    "void ff_stroke_abort(struct FfStroke *stroke)",
    "void ff_stroke_free(struct FfStroke *stroke)",
];

/// The additive M4 symbols (`design/48 §1.3–1.10`, `design/49 §2–§7`).
const NEW_FUNCTIONS: [&str; 47] = [
    "ff_brush_list",
    "ff_brush_info",
    "ff_brush_name",
    "ff_brush_icon_png",
    "ff_brush_params_schema",
    "ff_brush_defaults",
    "ff_brush_params_new",
    "ff_brush_params_set_size",
    "ff_brush_params_set_opacity",
    "ff_brush_params_set_color",
    "ff_brush_params_set_f32",
    "ff_brush_params_set_bool",
    "ff_brush_params_set_enum",
    "ff_brush_params_defaults",
    "ff_brush_params_finish",
    "ff_brush_params_free",
    "ff_edit_delete",
    "ff_edit_transform",
    "ff_edit_reorder",
    "ff_edit_group",
    "ff_edit_ungroup",
    "ff_edit_change_set",
    "ff_edit_commit",
    "ff_edit_cancel",
    "ff_doc_history",
    "ff_doc_object_info",
    "ff_doc_object_infos",
    "ff_doc_children",
    "ff_doc_hit_test",
    "ff_doc_selection_bounds",
    "ff_doc_create_ex",
    "ff_doc_replica",
    "ff_doc_clone",
    "ff_resource_meta",
    "ff_resource_read",
    "ff_scene_build_v2",
    "ff_scene_dirty",
    "ff_scene_build_selection",
    "ff_store_open",
    "ff_store_close",
    "ff_boot_report_schema",
    "ff_boot_report",
    "ff_tool_begin",
    "ff_tool_update",
    "ff_tool_end",
    "ff_tool_cancel",
    "ff_tool_geometry",
];

/// The additive M5 symbols (`design/50 §3.1`, §6.3, §8.2, §8.3).
const M5_FUNCTIONS: [&str; 10] = [
    "ff_tool_begin_v2",
    "ff_edit_restyle",
    "ff_doc_stroke_style",
    "ff_brush_params_load",
    "ff_resource_add_begin",
    "ff_resource_add_write",
    "ff_resource_add_finish",
    "ff_resource_add_abort",
    "ff_edit_insert_image",
    "ff_edit_insert_embedded",
];

/// The additive M5 `Ff*` types (`design/50 §3.1`).
const M5_TYPES: [&str; 5] = [
    "FfToolParamsV2",
    "FfStrokeStyle",
    "FfStrokeStyleView",
    "FfResourceAdd",
    "FfEmbeddedInsert",
];

const OLD_TYPES: [&str; 11] = [
    "FfDoc",
    "FfStroke",
    "FfStatus",
    "FfObjId",
    "FfVertex",
    "FfDrawBatch",
    "FfGeometryView",
    "FfBrushParams",
    "FfSample",
    "Cap",
    "ErrorCode",
];

const NEW_TYPES: [&str; 22] = [
    "FfVersion",
    "FfHistoryView",
    "FfObjInfo",
    "FfTransform",
    "FfArrange",
    "FfReplica",
    "FfToolKind",
    "FfSelectMode",
    "FfToolParams",
    "FfToolPreview",
    "FfHandleKind",
    "FfSelectionHandle",
    "FfSelection",
    "FfBrushId",
    "FfBrushInfo",
    "FfEdit",
    "FfTool",
    "FfBrushParamsBuilder",
    "FfSceneItem",
    "FfResourceRef",
    "FfSceneView",
    "FfResourceMeta",
];

/// One string constant of the M2 header trailer that must remain.
const OLD_STATIC_ASSERTS: [&str; 5] = [
    "_Static_assert(sizeof(FfSample) == 32, \"FfSample must be 32 bytes\");",
    "_Static_assert(sizeof(FfVertex) == 24, \"FfVertex must be 24 bytes\");",
    "_Static_assert(sizeof(FfObjId) == 16, \"FfObjId must be 16 bytes\");",
    "_Static_assert(sizeof(FfBrushParams) == 16, \"FfBrushParams must be 16 bytes\");",
    "_Static_assert(sizeof(FfDrawBatch) == 16, \"FfDrawBatch must be 16 bytes\");",
];

/// Static size assertions explicitly required by `design/49 §8` and
/// `design/50 §3.1`.
const DESIGN_STATIC_ASSERTS: [(&str, usize); 24] = [
    ("FfSample", 32),
    ("FfVertex", 24),
    ("FfObjId", 16),
    ("FfBrushParams", 16),
    ("FfDrawBatch", 16),
    ("FfVersion", 8),
    ("FfHistoryView", 32),
    ("FfObjInfo", 744),
    ("FfTransform", 36),
    ("FfReplica", 24),
    ("FfToolParams", 16),
    ("FfToolPreview", 40),
    ("FfSelectionHandle", 16),
    ("FfSelection", 4280),
    ("FfBrushId", 108),
    ("FfBrushInfo", 144),
    ("FfSceneItem", 64),
    ("FfResourceRef", 108),
    ("FfSceneView", 112),
    ("FfResourceMeta", 120),
    ("FfToolParamsV2", 32),
    ("FfStrokeStyle", 40),
    ("FfStrokeStyleView", 24),
    ("FfEmbeddedInsert", 172),
];

/// M5 POD sizes and alignments (`design/50 §3.1`, §6.3, §8.3).
const M5_LAYOUTS: [(&str, usize, usize); 4] = [
    ("FfToolParamsV2", 32, 4),
    ("FfStrokeStyle", 40, 8),
    ("FfStrokeStyleView", 24, 4),
    ("FfEmbeddedInsert", 172, 4),
];

/// The frozen status codes 0–14 and their i18n keys (`design/45 §11.2`).
const FROZEN_STATUSES: [(FfStatus, &str); 15] = [
    (0, ""),
    (1, "error.denied"),
    (2, "error.invalid_argument"),
    (3, "error.unsupported"),
    (4, "error.limit"),
    (5, "error.internal"),
    (6, "error.cancelled"),
    (7, "error.poisoned"),
    (8, "error.not_found"),
    (9, "error.conflict"),
    (10, "error.malformed"),
    (11, "error.buffer_full"),
    (12, "error.format_too_new"),
    (13, "error.protocol"),
    (14, "error.already_applied"),
];

/// An owned document handle.
struct Doc(*mut ffi::FfDoc);

impl Doc {
    /// Opens the standard fixture container.
    fn fixture() -> Self {
        Self::from_bytes(&ffi::fixture_container())
    }

    /// Opens an encoded `.fastform` container.
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut pointer = ptr::null_mut();
        // SAFETY: the buffer is valid for the duration of the call.
        let status = unsafe { ffi::ff_doc_create(bytes.as_ptr(), bytes.len(), &raw mut pointer) };
        assert_eq!(status, OK, "fixture container must decode");
        assert!(!pointer.is_null());
        Self(pointer)
    }

    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut ffi::FfDoc {
        self.0
    }

    /// Returns the mutable raw handle under the raw-pointer spelling.
    fn as_mut_ptr(&self) -> *mut ffi::FfDoc {
        self.0
    }

    /// Returns the read-only raw handle.
    fn as_ptr(&self) -> *const ffi::FfDoc {
        self.0
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and frees it once.
        unsafe { ffi::ff_doc_free(self.0) };
    }
}

/// An owned read-only store handle.
struct Store(*mut ffi::FfStore);

impl Store {
    /// Opens `path` through the C ABI.
    fn open(path: &Path) -> Self {
        let root = CString::new(path.to_str().expect("utf-8 temp path")).expect("no NUL");
        let mut pointer = ptr::null_mut();
        // SAFETY: `root` is NUL-terminated and `pointer` is writable.
        let status = unsafe { ffi::ff_store_open(root.as_ptr(), &raw mut pointer) };
        assert_eq!(status, OK, "ff_store_open must accept an empty store root");
        assert!(!pointer.is_null());
        Self(pointer)
    }

    /// Returns the mutable raw handle.
    fn as_mut(&self) -> *mut ffi::FfStore {
        self.0
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the fixture owns exactly one handle and closes it once.
        unsafe { ffi::ff_store_close(self.0) };
    }
}

/// A pointer that may be sent to one scoped thread for the poison test.
struct SendPtr<T>(*mut T);

// SAFETY: the test hands a live FFI handle or buffer to exactly one scoped
// thread and joins before touching it again; the owner-thread contract being
// tested is enforced by the FFI boundary itself.
unsafe impl<T> Send for SendPtr<T> {}

impl<T> SendPtr<T> {
    /// Wraps a pointer derived from a live local or handle.
    fn new(pointer: *mut T) -> Self {
        Self(pointer)
    }

    /// Returns the wrapped pointer.
    fn get(self) -> *mut T {
        self.0
    }
}

/// Runs `call` on a scoped thread and fails if a panic crosses the boundary.
fn on_other_thread(call: impl FnOnce() -> FfStatus + Send) -> FfStatus {
    std::thread::scope(|scope| {
        scope
            .spawn(call)
            .join()
            .expect("a panic must never cross the FFI boundary")
    })
}

/// A zeroed plain-data POD fixture.
fn zeroed<T>() -> T {
    // SAFETY: every caller uses a POD whose all-zero bit pattern is valid.
    unsafe { std::mem::zeroed() }
}

/// The group object id of the standard fixture.
fn object_id() -> ffi::FfObjId {
    ffi::FfObjId {
        actor: 1,
        counter: 2,
    }
}

/// The C form of `ROOT`.
fn root_id() -> ffi::FfObjId {
    ffi::FfObjId {
        actor: 0,
        counter: 0,
    }
}

/// A zeroed brush identifier.
fn zero_brush_id() -> ffi::FfBrushId {
    ffi::FfBrushId {
        id: [0; 96],
        id_len: 0,
        version: ffi::FfVersion {
            major: 0,
            minor: 0,
            patch: 0,
            _pad: 0,
        },
    }
}

/// Returns the first registered brush id.
fn first_brush() -> ffi::FfBrushId {
    let mut count = 0_usize;
    // SAFETY: `count` is writable; a null out is the size query.
    let status = unsafe { ffi::ff_brush_list(ptr::null_mut(), 0, &raw mut count) };
    assert_eq!(status, BUFFER_FULL);
    assert!(count > 0, "at least the T0 pencil must be registered");
    let mut ids = vec![zero_brush_id(); count];
    let mut written = 0_usize;
    // SAFETY: the buffer has `count` slots and `written` is writable.
    let status = unsafe { ffi::ff_brush_list(ids.as_mut_ptr(), ids.len(), &raw mut written) };
    assert_eq!(status, OK);
    assert_eq!(written, count);
    ids[0]
}

/// A translate transform.
fn translate(dx: f32, dy: f32) -> ffi::FfTransform {
    ffi::FfTransform {
        kind: 0,
        dx,
        dy,
        sx: 0.0,
        sy: 0.0,
        scale: 0.0,
        angle_rad: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
    }
}

/// Default eraser parameters: object mode and default tolerance.
fn eraser_params() -> ffi::FfToolParams {
    ffi::FfToolParams {
        selection_mode: 0,
        eraser_mode: 0,
        tolerance: 0.0,
        reserved: 0,
    }
}

/// Default selection parameters: tap mode and default tolerance.
fn tap_params() -> ffi::FfToolParams {
    ffi::FfToolParams {
        selection_mode: 0,
        eraser_mode: 0,
        tolerance: 0.0,
        reserved: 0,
    }
}

/// The content address of [`RESOURCE_BYTES`].
fn resource_id() -> [u8; 32] {
    *blake3::hash(RESOURCE_BYTES).as_bytes()
}

/// A minimal container with one stored resource and no objects.
fn resource_container() -> Vec<u8> {
    let id = ResourceId::new(resource_id());
    let header = DocumentHeader {
        format_version: 1,
        data_schema: 1,
        document_id: DocumentId::new([5; 16]),
        generation: 0,
        lamport: 0,
        frontier: Vec::new(),
        actors: vec![ActorRecord {
            id: ActorId::new(1).expect("nonzero actor"),
            name: None,
            color: None,
            next_counter: 2,
        }],
        produced_by: Vec::new(),
        requires: Vec::new(),
        unknown: Vec::new(),
    };
    let decoded = DecodedDocument {
        header,
        objects: Vec::new(),
        tombstones: Vec::new(),
        resources: vec![ResourceMeta {
            id,
            media_type: MediaType::new("application/octet-stream").expect("valid media type"),
            size: RESOURCE_BYTES.len() as u64,
            unknown: Vec::new(),
        }],
        unknown: Vec::new(),
    };
    let blobs = vec![ResourceBytes {
        id,
        bytes: RESOURCE_BYTES.to_vec(),
    }];
    encode_container(&decoded, &blobs).expect("resource fixture encodes")
}

/// Removes C comments while preserving line structure.
fn strip_c_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0_usize;
    let mut in_block = false;
    while index < bytes.len() {
        if in_block {
            if index + 1 < bytes.len() && bytes[index] == b'*' && bytes[index + 1] == b'/' {
                in_block = false;
                index += 2;
            } else {
                if bytes[index] == b'\n' {
                    output.push(b'\n');
                }
                index += 1;
            }
        } else if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
        } else if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'*' {
            in_block = true;
            index += 2;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

/// Removes preprocessor lines so only C declarations and statements remain.
fn strip_preprocessor(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for line in text.lines() {
        if line.trim_start().starts_with('#') {
            output.push('\n');
        } else {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

/// Normalized C function prototypes from a header.
fn prototypes(text: &str) -> Vec<String> {
    let cleaned = strip_preprocessor(&strip_c_comments(text));
    cleaned
        .split(';')
        .map(|statement| statement.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|statement| statement.contains("ff_") && statement.contains('('))
        .collect()
}

/// The function name of a normalized prototype.
fn prototype_name(prototype: &str) -> &str {
    prototype
        .split('(')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .next_back()
        .unwrap_or_default()
        .trim_start_matches('*')
}

/// Typedef names declared by a header.
fn header_types(text: &str) -> BTreeSet<String> {
    let cleaned = strip_preprocessor(&strip_c_comments(text));
    let bytes = cleaned.as_bytes();
    let mut names = BTreeSet::new();
    let mut index = 0_usize;
    while index < bytes.len() {
        if bytes[index] == b'}' {
            let mut cursor = index + 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            let start = cursor;
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
            {
                cursor += 1;
            }
            if cursor > start {
                let name = &cleaned[start..cursor];
                if name.starts_with("Ff") || name == "Cap" || name == "ErrorCode" {
                    names.insert(name.to_owned());
                }
            }
            index += 1;
        } else {
            index += 1;
        }
    }
    for statement in cleaned.split(';') {
        if !statement.split_whitespace().any(|token| token == "typedef") || statement.contains('{')
        {
            continue;
        }
        if let Some(name) = statement.split_whitespace().next_back() {
            names.insert(name.trim_end_matches(';').to_owned());
        }
    }
    names
}

/// Returns the repository root from this crate's manifest directory.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root resolves")
}

#[test]
fn header_additions_are_additive() {
    let current = prototypes(HEADER);
    for old in OLD_PROTOTYPES {
        assert!(
            current.iter().any(|prototype| prototype == old),
            "old header prototype changed or disappeared: {old}"
        );
    }
    let names: BTreeSet<&str> = current.iter().map(|p| prototype_name(p)).collect();
    let expected: BTreeSet<&str> = OLD_PROTOTYPES
        .iter()
        .map(|p| prototype_name(p))
        .chain(NEW_FUNCTIONS)
        .chain(M5_FUNCTIONS)
        .collect();
    assert_eq!(
        names, expected,
        "the M5 header must be exactly the M2 symbols plus additive M4 and M5 functions"
    );
    assert_eq!(
        current.len(),
        OLD_PROTOTYPES.len() + NEW_FUNCTIONS.len() + M5_FUNCTIONS.len()
    );
    for added in NEW_FUNCTIONS {
        assert!(
            names.contains(added),
            "new M4 symbol missing from the header: {added}"
        );
    }
    for added in M5_FUNCTIONS {
        assert!(
            names.contains(added),
            "new M5 symbol missing from the header: {added}"
        );
    }

    let types = header_types(HEADER);
    for old in OLD_TYPES {
        assert!(types.contains(old), "old header type disappeared: {old}");
    }
    for new in NEW_TYPES {
        assert!(types.contains(new), "new header type missing: {new}");
    }
    for new in M5_TYPES {
        assert!(types.contains(new), "new M5 type missing: {new}");
    }
    for assertion in OLD_STATIC_ASSERTS {
        assert!(
            HEADER.contains(assertion),
            "old layout assertion disappeared: {assertion}"
        );
    }
}

#[test]
fn every_new_pod_matches_design_49_size() {
    let mut c_source = String::from("#include \"fastform.h\"\n");
    macro_rules! check_pod {
        ($c_name:literal, $rust:ty, $size:expr, $align:expr) => {{
            assert_eq!(
                size_of::<$rust>(),
                $size,
                concat!($c_name, " size must match design/49 §8")
            );
            assert_eq!(
                align_of::<$rust>(),
                $align,
                concat!($c_name, " alignment must match design/49 §8")
            );
            c_source.push_str(&format!(
                "_Static_assert(sizeof({name}) == {size} && _Alignof({name}) == {align}, \"{name} layout\");\n",
                name = $c_name,
                size = $size,
                align = $align
            ));
        }};
    }
    check_pod!("FfVersion", ffi::FfVersion, 8, 2);
    check_pod!("FfObjId", ffi::FfObjId, 16, 8);
    check_pod!("FfHistoryView", ffi::FfHistoryView, 32, 8);
    check_pod!("FfObjInfo", ffi::FfObjInfo, 744, 8);
    check_pod!("FfTransform", ffi::FfTransform, 36, 4);
    check_pod!("FfArrange", ffi::FfArrange, 4, 4);
    check_pod!("FfReplica", ffi::FfReplica, 24, 8);
    check_pod!("FfToolKind", ffi::FfToolKind, 4, 4);
    check_pod!("FfSelectMode", ffi::FfSelectMode, 4, 4);
    check_pod!("FfToolParams", ffi::FfToolParams, 16, 4);
    check_pod!("FfToolPreview", ffi::FfToolPreview, 40, 8);
    check_pod!("FfHandleKind", ffi::FfHandleKind, 4, 4);
    check_pod!("FfSelectionHandle", ffi::FfSelectionHandle, 16, 4);
    check_pod!("FfSelection", ffi::FfSelection, 4280, 8);
    check_pod!("FfBrushId", ffi::FfBrushId, 108, 4);
    check_pod!("FfBrushInfo", ffi::FfBrushInfo, 144, 4);
    check_pod!("FfBrushParams", ffi::FfBrushParams, 16, 4);
    check_pod!("FfSample", Sample, 32, 8);
    check_pod!("FfVertex", Vertex, 24, 4);
    check_pod!("FfDrawBatch", ffi::FfDrawBatch, 16, 4);
    check_pod!("FfGeometryView", ffi::FfGeometryView, 64, 8);
    check_pod!("FfSceneItem", ffi::FfSceneItem, 64, 8);
    check_pod!("FfResourceRef", ffi::FfResourceRef, 108, 4);
    check_pod!("FfSceneView", ffi::FfSceneView, 112, 8);
    check_pod!("FfResourceMeta", ffi::FfResourceMeta, 120, 8);
    check_pod!("FfStatus", FfStatus, 4, 4);
    // M5 shapes (`design/50 §3.1`, §6.3, §8.3) are verified through the
    // generated header: the C compiler checks the cbindgen types against the
    // pinned sizes and alignments.
    for (name, size, align) in M5_LAYOUTS {
        let _ = writeln!(
            c_source,
            "_Static_assert(sizeof({name}) == {size} && _Alignof({name}) == {align}, \"{name} layout\");"
        );
    }
    c_source.push_str("int main(void) { return 0; }\n");

    for (name, size) in DESIGN_STATIC_ASSERTS {
        let assertion =
            format!("_Static_assert(sizeof({name}) == {size}, \"{name} must be {size} bytes\");");
        assert!(
            HEADER.contains(&assertion),
            "the generated header must carry the design/49 static_assert: {assertion}"
        );
    }

    let directory = TempDir::new().expect("temporary C directory");
    let source = directory.path().join("layout_check.c");
    std::fs::write(&source, c_source).expect("temporary C source writes");
    let compiler = std::env::var("CC").unwrap_or_else(|_| "clang".to_owned());
    let output = Command::new(&compiler)
        .args(["-std=c11", "-Wall", "-Werror", "-fsyntax-only", "-I"])
        .arg(repository_root().join("contracts/ffi"))
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("failed to run {compiler}: {error}"));
    assert!(
        output.status.success(),
        "C static asserts for design/49 failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn api_version_is_three_and_plugin_api_level_is_one() {
    assert_eq!(ffi::FF_API_VERSION, 3);
    assert_eq!(ffi::ff_api_version(), 3);
    assert!(HEADER.contains("uint32_t ff_api_version(void);"));
    assert!(
        C_SMOKE.contains("ff_api_version() != 3"),
        "c_smoke must assert the C ABI version is 3"
    );

    let brush = first_brush();
    let mut info: ffi::FfBrushInfo = zeroed();
    // SAFETY: `brush` is readable and `info` is writable.
    let status = unsafe { ffi::ff_brush_info(&raw const brush, &raw mut info) };
    assert_eq!(status, OK);
    assert_eq!(
        info.api_level, 1,
        "the plugin API level stays 1 while the C ABI version is 3"
    );
    assert!(
        C_SMOKE.contains("brush_info.api_level != 1"),
        "c_smoke must assert the plugin api_level is 1"
    );
}

#[test]
fn status_codes_are_frozen() {
    for (index, (status, key)) in FROZEN_STATUSES.iter().enumerate() {
        assert_eq!(
            ErrorCode::ALL[index] as FfStatus,
            *status,
            "ErrorCode numeric discriminant changed at index {index}"
        );
        assert_eq!(ErrorCode::ALL[index].key(), *key);
        // SAFETY: `ff_status_key` returns a process-lifetime static string.
        let reported = unsafe { CStr::from_ptr(ffi::ff_status_key(*status)) }
            .to_str()
            .expect("status keys are UTF-8");
        assert_eq!(reported, *key, "ff_status_key({status}) drifted");
    }
    assert_eq!(ErrorCode::ALL.len(), 15);
    for unknown in [15, 100, -1, FfStatus::MIN] {
        // SAFETY: `ff_status_key` returns a process-lifetime static string.
        let reported = unsafe { CStr::from_ptr(ffi::ff_status_key(unknown)) };
        assert_eq!(
            reported.to_bytes(),
            b"",
            "unknown status {unknown} must yield an empty key"
        );
    }
}

/// Asserts the size-query/retry contract for one brush byte payload.
fn check_brush_query(
    label: &str,
    query: unsafe extern "C" fn(*const ffi::FfBrushId, *mut u8, usize, *mut usize) -> FfStatus,
    brush: &ffi::FfBrushId,
) {
    let mut needed = 0_usize;
    // SAFETY: `brush` is readable and a null buffer is the size query.
    let status = unsafe { query(brush, ptr::null_mut(), 0, &raw mut needed) };
    if needed == 0 {
        assert_eq!(status, OK, "{label} empty payload size query must be Ok");
        let mut repeated = 0_usize;
        // SAFETY: the repeated empty query is identical.
        let status = unsafe { query(brush, ptr::null_mut(), 0, &raw mut repeated) };
        assert_eq!(status, OK, "{label} repeated empty size query");
        assert_eq!(repeated, 0);
        return;
    }
    assert_eq!(status, BUFFER_FULL, "{label} size query");
    let mut repeated = 0_usize;
    // SAFETY: the repeated size query is identical.
    let status = unsafe { query(brush, ptr::null_mut(), 0, &raw mut repeated) };
    assert_eq!(status, BUFFER_FULL, "{label} repeated size query");
    assert_eq!(repeated, needed, "{label} size query must be stable");

    let mut small = vec![0xAA_u8; needed - 1];
    let mut written = 0_usize;
    // SAFETY: the buffer is writable for its length; the query must not write.
    let status = unsafe { query(brush, small.as_mut_ptr(), small.len(), &raw mut written) };
    assert_eq!(status, BUFFER_FULL, "{label} small buffer");
    assert_eq!(written, needed, "{label} required size on BufferFull");
    assert!(
        small.iter().all(|byte| *byte == 0xAA),
        "{label} BufferFull wrote into the buffer"
    );

    let mut full = vec![0_u8; needed];
    let mut written = 0_usize;
    // SAFETY: the buffer is at least the reported required size.
    let status = unsafe { query(brush, full.as_mut_ptr(), full.len(), &raw mut written) };
    assert_eq!(status, OK, "{label} retry");
    assert_eq!(written, needed, "{label} written");
}

/// Returns a byte view of one `FfObjInfo` sentinel.
fn obj_info_bytes(value: &ffi::FfObjInfo) -> Vec<u8> {
    // SAFETY: all fields are plain data and the slice borrows `value`.
    unsafe {
        slice::from_raw_parts(
            (&raw const *value).cast::<u8>(),
            size_of::<ffi::FfObjInfo>(),
        )
        .to_vec()
    }
}

#[test]
fn buffer_full_writes_required_size_for_every_size_query() {
    let doc = Doc::fixture();
    let resource_doc = Doc::from_bytes(&resource_container());
    let id = object_id();
    let root = root_id();
    let ids = [id];
    let viewport = [0.0_f32, 0.0, 1_000.0, 1_000.0];

    // Existing document size queries keep the same contract.
    let mut needed = 0_usize;
    // SAFETY: a null buffer is the size query.
    let status = unsafe { ffi::ff_doc_save(doc.as_ptr(), ptr::null_mut(), 0, &raw mut needed) };
    assert_eq!(status, BUFFER_FULL);
    assert!(needed > 4);
    let mut small = [0xAA_u8; 4];
    let mut written = 0_usize;
    // SAFETY: the small buffer is writable and too small.
    let status = unsafe {
        ffi::ff_doc_save(
            doc.as_ptr(),
            small.as_mut_ptr(),
            small.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, needed);
    assert_eq!(small, [0xAA_u8; 4]);

    let mut count = 0_usize;
    // SAFETY: a null buffer is the query.
    let status = unsafe {
        ffi::ff_doc_query(
            doc.as_mut(),
            viewport.as_ptr(),
            ptr::null_mut(),
            0,
            &raw mut count,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(count, 1);
    let mut small_ids = [root; 1];
    let mut count = 0_usize;
    // SAFETY: the output has zero capacity, so nothing may be written.
    let status = unsafe {
        ffi::ff_doc_query(
            doc.as_mut(),
            viewport.as_ptr(),
            small_ids.as_mut_ptr(),
            0,
            &raw mut count,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(count, 1);
    assert_eq!(small_ids, [root]);

    // Read ABI.
    let mut slot = Box::new(zeroed::<ffi::FfObjInfo>());
    // SAFETY: fill the plain-data POD with a byte sentinel.
    unsafe {
        ptr::write_bytes(
            (&raw mut *slot).cast::<u8>(),
            0xA5,
            size_of::<ffi::FfObjInfo>(),
        );
    }
    let before = obj_info_bytes(&slot);
    let mut written = 0_usize;
    let mut missing = 0_usize;
    // SAFETY: a null output is the size query; counts are writable.
    let status = unsafe {
        ffi::ff_doc_object_infos(
            doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            ptr::null_mut(),
            0,
            &raw mut written,
            &raw mut missing,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!((written, missing), (1, 0));
    let mut written = 0_usize;
    let mut missing = 0_usize;
    // SAFETY: zero capacity with a non-null output must write nothing.
    let status = unsafe {
        ffi::ff_doc_object_infos(
            doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            (&raw mut *slot).cast::<ffi::FfObjInfo>(),
            0,
            &raw mut written,
            &raw mut missing,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!((written, missing), (1, 0));
    assert_eq!(
        obj_info_bytes(&slot),
        before,
        "BufferFull wrote an info slot"
    );

    let mut count = 0_usize;
    // SAFETY: a null output is the query.
    let status =
        unsafe { ffi::ff_doc_children(doc.as_mut(), root, ptr::null_mut(), 0, &raw mut count) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(count, 1);
    let mut small_ids = [root; 1];
    let mut count = 0_usize;
    // SAFETY: zero capacity must write nothing.
    let status = unsafe {
        ffi::ff_doc_children(
            doc.as_mut(),
            root,
            small_ids.as_mut_ptr(),
            0,
            &raw mut count,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(count, 1);
    assert_eq!(small_ids, [root]);

    let mut count = 0_usize;
    // SAFETY: a null output is the query.
    let status = unsafe {
        ffi::ff_doc_hit_test(
            doc.as_mut(),
            5.0,
            5.0,
            8.0,
            ptr::null_mut(),
            0,
            &raw mut count,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(count > 0);
    let mut small_ids = [root; 1];
    let mut count = 0_usize;
    // SAFETY: zero capacity must write nothing.
    let status = unsafe {
        ffi::ff_doc_hit_test(
            doc.as_mut(),
            5.0,
            5.0,
            8.0,
            small_ids.as_mut_ptr(),
            0,
            &raw mut count,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(count > 0);
    assert_eq!(small_ids, [root]);

    // Edit diagnostic size query: stable and non-mutating.
    let edit_doc = Doc::fixture();
    let transform = translate(1.0, 0.0);
    let mut edit = ptr::null_mut();
    // SAFETY: valid fixture, ids and transform.
    let status = unsafe {
        ffi::ff_edit_transform(
            edit_doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            &raw const transform,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    let mut edit_needed = 0_usize;
    // SAFETY: a null buffer is the size query.
    let status = unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut edit_needed) };
    assert_eq!(status, BUFFER_FULL);
    assert!(edit_needed > 4);
    let mut edit_needed_again = 0_usize;
    // SAFETY: repeated size query must return the same bytes length.
    let status =
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, &raw mut edit_needed_again) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(edit_needed_again, edit_needed);
    let mut small = [0xAA_u8; 4];
    let mut written = 0_usize;
    // SAFETY: the small buffer is too short and must stay untouched.
    let status =
        unsafe { ffi::ff_edit_change_set(edit, small.as_mut_ptr(), small.len(), &raw mut written) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, edit_needed);
    assert_eq!(small, [0xAA_u8; 4]);
    // SAFETY: the handle has not been consumed by a size query.
    unsafe { ffi::ff_edit_cancel(edit) };

    // Tool eraser end size query.
    let tool_doc = Doc::fixture();
    let params = eraser_params();
    let mut tool = ptr::null_mut();
    // SAFETY: valid fixture and parameters.
    let status = unsafe {
        ffi::ff_tool_begin(
            tool_doc.as_mut(),
            ffi::FfToolKind::FF_TOOL_ERASER,
            &raw const params,
            &raw mut tool,
        )
    };
    assert_eq!(status, OK);
    assert!(!tool.is_null());
    let mut tool_needed = 0_usize;
    // SAFETY: a null buffer is the size query; the handle stays live.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            ptr::null_mut(),
            0,
            &raw mut tool_needed,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(tool_needed > 1);
    let mut tool_needed_again = 0_usize;
    // SAFETY: repeated size query must be stable.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            ptr::null_mut(),
            0,
            &raw mut tool_needed_again,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(tool_needed_again, tool_needed);
    let mut small = [0xAA_u8; 1];
    let mut written = 0_usize;
    // SAFETY: the small buffer is too short and must stay untouched.
    let status = unsafe {
        ffi::ff_tool_end(
            tool,
            small.as_mut_ptr(),
            small.len(),
            &raw mut written,
            ptr::null_mut(),
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, tool_needed);
    assert_eq!(small, [0xAA_u8; 1]);
    // SAFETY: cancel frees the unconsumed handle.
    unsafe { ffi::ff_tool_cancel(tool) };

    // Brush byte queries, list and typed builder.
    let brush = first_brush();
    let mut brush_info: ffi::FfBrushInfo = zeroed();
    // SAFETY: the brush id is readable and `brush_info` is writable.
    let status = unsafe { ffi::ff_brush_info(&raw const brush, &raw mut brush_info) };
    assert_eq!(status, OK);
    let mut brush_count = 0_usize;
    // SAFETY: a null output is the query.
    let status = unsafe { ffi::ff_brush_list(ptr::null_mut(), 0, &raw mut brush_count) };
    assert_eq!(status, BUFFER_FULL);
    assert!(brush_count > 0);
    let mut repeated_count = 0_usize;
    // SAFETY: repeated query must be stable.
    let status = unsafe { ffi::ff_brush_list(ptr::null_mut(), 0, &raw mut repeated_count) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(repeated_count, brush_count);
    let mut brush_small = [zero_brush_id(); 1];
    let brush_small_before = brush_small;
    let mut written = 0_usize;
    // SAFETY: zero capacity must write nothing.
    let status = unsafe { ffi::ff_brush_list(brush_small.as_mut_ptr(), 0, &raw mut written) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, brush_count);
    assert_eq!(brush_small, brush_small_before);

    check_brush_query("brush_name", ffi::ff_brush_name, &brush);
    check_brush_query("brush_icon_png", ffi::ff_brush_icon_png, &brush);
    check_brush_query("brush_params_schema", ffi::ff_brush_params_schema, &brush);
    check_brush_query("brush_defaults", ffi::ff_brush_defaults, &brush);

    let mut builder = ptr::null_mut();
    // SAFETY: readable id and writable out pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    assert!(!builder.is_null());
    let key = b"w_min_ratio";
    // SAFETY: valid key in the pencil schema.
    let status =
        unsafe { ffi::ff_brush_params_set_f32(builder, key.as_ptr(), key.len(), 0.25_f32) };
    assert_eq!(status, OK);
    let sentinel = ffi::FfBrushParams {
        size: 7.0,
        opacity: 0.5,
        color: 0x1122_3344,
        reserved: 0,
    };
    let mut common = sentinel;
    let mut extra_needed = 0_usize;
    // SAFETY: a null extra buffer is the size query; out_common is writable.
    let status = unsafe {
        ffi::ff_brush_params_finish(
            builder,
            &raw mut common,
            ptr::null_mut(),
            0,
            &raw mut extra_needed,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(extra_needed > 1);
    assert_eq!(common, sentinel, "BufferFull must not write out_common");
    let mut extra_needed_again = 0_usize;
    // SAFETY: repeated size query must be stable.
    let status = unsafe {
        ffi::ff_brush_params_finish(
            builder,
            &raw mut common,
            ptr::null_mut(),
            0,
            &raw mut extra_needed_again,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(extra_needed_again, extra_needed);
    let mut small = [0xAA_u8; 1];
    let mut written = 0_usize;
    // SAFETY: small buffer must stay untouched and out_common must not be written.
    let status = unsafe {
        ffi::ff_brush_params_finish(
            builder,
            &raw mut common,
            small.as_mut_ptr(),
            small.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, extra_needed);
    assert_eq!(small, [0xAA_u8; 1]);
    assert_eq!(common, sentinel, "BufferFull must not write out_common");
    let mut full = vec![0_u8; extra_needed];
    let mut written = 0_usize;
    // SAFETY: the buffer is at least the reported required size.
    let status = unsafe {
        ffi::ff_brush_params_finish(
            builder,
            &raw mut common,
            full.as_mut_ptr(),
            full.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, extra_needed);
    assert_eq!(common.size, brush_info.default_size);
    assert_eq!(common.opacity, brush_info.default_opacity);
    assert_eq!(common.color, brush_info.default_color);
    assert_eq!(common.reserved, 0);
    // SAFETY: releases the builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    // Scene dirty size query.
    let scene_doc = Doc::fixture();
    let mut dirty_edit = ptr::null_mut();
    // SAFETY: valid fixture and transform.
    let status = unsafe {
        ffi::ff_edit_transform(
            scene_doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            &raw const transform,
            &raw mut dirty_edit,
        )
    };
    assert_eq!(status, OK);
    // SAFETY: commit applies the edit so the dirty journal has one entry.
    let status = unsafe { ffi::ff_edit_commit(dirty_edit) };
    assert_eq!(status, OK);
    let mut count = 0_usize;
    let mut full_rebuild = 0_u32;
    // SAFETY: a null output is the size query.
    let status = unsafe {
        ffi::ff_scene_dirty(
            scene_doc.as_mut(),
            5,
            ptr::null_mut(),
            0,
            &raw mut count,
            &raw mut full_rebuild,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(count > 0);
    let mut small_ids = [root; 1];
    let mut count = 0_usize;
    let mut full_rebuild = 0_u32;
    // SAFETY: zero capacity must write nothing.
    let status = unsafe {
        ffi::ff_scene_dirty(
            scene_doc.as_mut(),
            5,
            small_ids.as_mut_ptr(),
            0,
            &raw mut count,
            &raw mut full_rebuild,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert!(count > 0);
    assert_eq!(small_ids, [root]);

    // Resource read size query.
    let resource = resource_id();
    let mut resource_needed = 0_usize;
    // SAFETY: a null buffer is the size query.
    let status = unsafe {
        ffi::ff_resource_read(
            resource_doc.as_ptr(),
            resource.as_ptr(),
            0,
            ptr::null_mut(),
            0,
            &raw mut resource_needed,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(resource_needed, RESOURCE_BYTES.len());
    let mut small = [0xAA_u8; 2];
    let mut written = 0_usize;
    // SAFETY: the buffer is too small and must stay untouched.
    let status = unsafe {
        ffi::ff_resource_read(
            resource_doc.as_ptr(),
            resource.as_ptr(),
            0,
            small.as_mut_ptr(),
            small.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, resource_needed);
    assert_eq!(small, [0xAA_u8; 2]);

    // Boot report size query.
    let root = TempDir::new().expect("temporary store root");
    let store = Store::open(root.path());
    let mut report_needed = 0_usize;
    // SAFETY: a null buffer is the size query.
    let status =
        unsafe { ffi::ff_boot_report(store.as_mut(), ptr::null_mut(), 0, &raw mut report_needed) };
    assert_eq!(status, BUFFER_FULL);
    assert!(report_needed > 4 && report_needed <= 64 * 1024);
    let mut report_again = 0_usize;
    // SAFETY: repeated size query must be stable.
    let status =
        unsafe { ffi::ff_boot_report(store.as_mut(), ptr::null_mut(), 0, &raw mut report_again) };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(report_again, report_needed);
    let mut small = [0xAA_u8; 4];
    let mut written = 0_usize;
    // SAFETY: small buffer must stay untouched.
    let status = unsafe {
        ffi::ff_boot_report(
            store.as_mut(),
            small.as_mut_ptr(),
            small.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, BUFFER_FULL);
    assert_eq!(written, report_needed);
    assert_eq!(small, [0xAA_u8; 4]);
    let mut report = vec![0_u8; report_needed];
    let mut written = 0_usize;
    // SAFETY: the buffer is at least the reported required size.
    let status = unsafe {
        ffi::ff_boot_report(
            store.as_mut(),
            report.as_mut_ptr(),
            report.len(),
            &raw mut written,
        )
    };
    assert_eq!(status, OK);
    assert_eq!(written, report_needed);
    let _ = root;
}

#[test]
fn null_arguments_are_invalid_argument_not_panic() {
    let id = object_id();
    let root = root_id();
    let ids = [id];
    let transform = translate(1.0, 0.0);

    // Read ABI.
    let read_doc = Doc::fixture();
    let mut history: ffi::FfHistoryView = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_history(ptr::null(), &raw mut history) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_history(read_doc.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );

    let mut info: ffi::FfObjInfo = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_object_info(ptr::null_mut(), id, &raw mut info) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_object_info(read_doc.as_mut(), id, ptr::null_mut()) },
        INVALID_ARGUMENT
    );

    let mut written = 0_usize;
    let mut missing = 0_usize;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_object_infos(
                ptr::null_mut(),
                ids.as_ptr(),
                ids.len(),
                &raw mut info,
                1,
                &raw mut written,
                &raw mut missing,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_object_infos(
                read_doc.as_mut(),
                ptr::null(),
                ids.len(),
                &raw mut info,
                1,
                &raw mut written,
                &raw mut missing,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_object_infos(
                read_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                &raw mut info,
                1,
                ptr::null_mut(),
                &raw mut missing,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_object_infos(
                read_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                &raw mut info,
                1,
                &raw mut written,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    let mut child_out = [root; 1];
    let mut count = 0_usize;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_children(
                ptr::null_mut(),
                root,
                child_out.as_mut_ptr(),
                child_out.len(),
                &raw mut count,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_children(
                read_doc.as_mut(),
                root,
                child_out.as_mut_ptr(),
                child_out.len(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    let mut hit_out = [root; 1];
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_hit_test(
                ptr::null_mut(),
                5.0,
                5.0,
                8.0,
                hit_out.as_mut_ptr(),
                hit_out.len(),
                &raw mut count,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_hit_test(
                read_doc.as_mut(),
                5.0,
                5.0,
                8.0,
                hit_out.as_mut_ptr(),
                hit_out.len(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    let mut aabb = [0.0_f32; 4];
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_selection_bounds(
                ptr::null_mut(),
                ids.as_ptr(),
                ids.len(),
                aabb.as_mut_ptr(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_selection_bounds(
                read_doc.as_mut(),
                ptr::null(),
                ids.len(),
                aabb.as_mut_ptr(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_selection_bounds(
                read_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    // Replica and clone.
    let container = ffi::fixture_container();
    let mut out_doc = ptr::null_mut();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_doc_create_ex(
                container.as_ptr(),
                container.len(),
                ptr::null(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_create_ex(ptr::null(), 1, ptr::null(), &raw mut out_doc) },
        INVALID_ARGUMENT
    );
    assert!(out_doc.is_null());
    let mut replica: ffi::FfReplica = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_replica(ptr::null(), &raw mut replica) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_replica(read_doc.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let new_id = [9_u8; 16];
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_clone(ptr::null(), new_id.as_ptr(), &raw mut out_doc) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_clone(read_doc.as_ptr(), ptr::null(), &raw mut out_doc) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_doc_clone(read_doc.as_ptr(), new_id.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );

    // Edit constructors, diagnostics and commit.
    let edit_doc = Doc::fixture();
    let mut edit_out = ptr::null_mut();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_delete(ptr::null_mut(), ids.as_ptr(), ids.len(), &raw mut edit_out) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_delete(edit_doc.as_mut(), ptr::null(), ids.len(), &raw mut edit_out)
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_delete(edit_doc.as_mut(), ids.as_ptr(), ids.len(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_transform(
                ptr::null_mut(),
                ids.as_ptr(),
                ids.len(),
                &raw const transform,
                &raw mut edit_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_transform(
                edit_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                ptr::null(),
                &raw mut edit_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_transform(
                edit_doc.as_mut(),
                ptr::null(),
                ids.len(),
                &raw const transform,
                &raw mut edit_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_transform(
                edit_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                &raw const transform,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_reorder(
                ptr::null_mut(),
                ids.as_ptr(),
                ids.len(),
                ffi::FfArrange::FF_ARRANGE_FORWARD,
                &raw mut edit_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_reorder(
                edit_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                ffi::FfArrange::FF_ARRANGE_FORWARD,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_group(
                ptr::null_mut(),
                ids.as_ptr(),
                ids.len(),
                ptr::null_mut(),
                &raw mut edit_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_group(
                edit_doc.as_mut(),
                ptr::null(),
                ids.len(),
                ptr::null_mut(),
                &raw mut edit_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_edit_group(
                edit_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_ungroup(ptr::null_mut(), id, &raw mut edit_out) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_ungroup(edit_doc.as_mut(), id, ptr::null_mut()) },
        INVALID_ARGUMENT
    );

    let mut edit = ptr::null_mut();
    // SAFETY: valid fixture, ids, transform and output pointer.
    let status = unsafe {
        ffi::ff_edit_transform(
            edit_doc.as_mut(),
            ids.as_ptr(),
            ids.len(),
            &raw const transform,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    assert!(!edit.is_null());
    let mut edit_written = 0_usize;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_change_set(ptr::null(), ptr::null_mut(), 0, &raw mut edit_written) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_change_set(edit, ptr::null_mut(), 0, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_edit_commit(ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    // SAFETY: null cancel is a no-op.
    unsafe { ffi::ff_edit_cancel(ptr::null_mut()) };
    // SAFETY: the handle was not consumed by the null calls.
    unsafe { ffi::ff_edit_cancel(edit) };

    // Tool ABI.
    let tool_doc = Doc::fixture();
    let params = eraser_params();
    let mut tool_out = ptr::null_mut();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_tool_begin(
                ptr::null_mut(),
                ffi::FfToolKind::FF_TOOL_ERASER,
                &raw const params,
                &raw mut tool_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_tool_begin(
                tool_doc.as_mut(),
                ffi::FfToolKind::FF_TOOL_ERASER,
                ptr::null(),
                &raw mut tool_out,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_tool_begin(
                tool_doc.as_mut(),
                ffi::FfToolKind::FF_TOOL_ERASER,
                &raw const params,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    let mut tool = ptr::null_mut();
    // SAFETY: valid fixture, kind, params and output pointer.
    let status = unsafe {
        ffi::ff_tool_begin(
            tool_doc.as_mut(),
            ffi::FfToolKind::FF_TOOL_ERASER,
            &raw const params,
            &raw mut tool,
        )
    };
    assert_eq!(status, OK);
    assert!(!tool.is_null());
    let sample = [Sample::new(10.0, 10.0, 1.0, 0.0, 0.0, 1_000)];
    let mut preview: ffi::FfToolPreview = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_tool_update(
                ptr::null_mut(),
                sample.as_ptr(),
                sample.len(),
                &raw mut preview,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_tool_update(tool, ptr::null(), 0, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_tool_update(tool, ptr::null(), 1, &raw mut preview) },
        INVALID_ARGUMENT
    );
    let mut tool_written = 0_usize;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_tool_end(
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                &raw mut tool_written,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_tool_end(tool, ptr::null_mut(), 0, ptr::null_mut(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut geometry: ffi::FfGeometryView = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_tool_geometry(ptr::null(), &raw mut geometry) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_tool_geometry(tool, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    // SAFETY: null cancel is a no-op and `tool` is still live.
    unsafe { ffi::ff_tool_cancel(ptr::null_mut()) };
    // SAFETY: consumes the live session.
    unsafe { ffi::ff_tool_cancel(tool) };

    let select_params = tap_params();
    let mut selection_tool = ptr::null_mut();
    // SAFETY: valid fixture and selection parameters.
    let status = unsafe {
        ffi::ff_tool_begin(
            tool_doc.as_mut(),
            ffi::FfToolKind::FF_TOOL_SELECTION,
            &raw const select_params,
            &raw mut selection_tool,
        )
    };
    assert_eq!(status, OK);
    let mut selection_out: ffi::FfSelection = zeroed();
    let mut tool_written = 0_usize;
    assert_eq!(
        // SAFETY: selection end requires a non-null selection output.
        unsafe {
            ffi::ff_tool_end(
                selection_tool,
                ptr::null_mut(),
                0,
                &raw mut tool_written,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: selection end leaves the handle live on InvalidArgument.
    unsafe { ffi::ff_tool_cancel(selection_tool) };
    let _ = &mut selection_out;

    // Brush ABI.
    let brush = first_brush();
    let mut brush_out = ptr::null_mut();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_list(ptr::null_mut(), 0, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut brush_info: ffi::FfBrushInfo = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_info(ptr::null(), &raw mut brush_info) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_info(&raw const brush, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let queries: [unsafe extern "C" fn(
        *const ffi::FfBrushId,
        *mut u8,
        usize,
        *mut usize,
    ) -> FfStatus; 4] = [
        ffi::ff_brush_name,
        ffi::ff_brush_icon_png,
        ffi::ff_brush_params_schema,
        ffi::ff_brush_defaults,
    ];
    let mut brush_written = 0_usize;
    for query in queries {
        assert_eq!(
            // SAFETY: null arguments are the deliberate test input.
            unsafe { query(ptr::null(), ptr::null_mut(), 0, &raw mut brush_written) },
            INVALID_ARGUMENT
        );
        assert_eq!(
            // SAFETY: null arguments are the deliberate test input.
            unsafe { query(&raw const brush, ptr::null_mut(), 0, ptr::null_mut()) },
            INVALID_ARGUMENT
        );
    }
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_new(ptr::null(), &raw mut brush_out) },
        INVALID_ARGUMENT
    );
    assert!(brush_out.is_null());
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_new(&raw const brush, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    assert!(!builder.is_null());
    let key = b"w_min_ratio";
    let value = b"x";
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_size(ptr::null_mut(), 4.0) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_opacity(ptr::null_mut(), 0.5) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_color(ptr::null_mut(), 0x1122_3344) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_f32(ptr::null_mut(), key.as_ptr(), key.len(), 1.0) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_f32(builder, ptr::null(), 0, 1.0) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_f32(builder, ptr::null(), 1, 1.0) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_bool(ptr::null_mut(), key.as_ptr(), key.len(), 1) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_bool(builder, ptr::null(), 0, 1) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_brush_params_set_enum(
                ptr::null_mut(),
                key.as_ptr(),
                key.len(),
                value.as_ptr(),
                value.len(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_set_enum(builder, key.as_ptr(), key.len(), ptr::null(), 1) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_brush_params_defaults(ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut common: ffi::FfBrushParams = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_brush_params_finish(
                ptr::null_mut(),
                &raw mut common,
                ptr::null_mut(),
                0,
                &raw mut brush_written,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_brush_params_finish(
                builder,
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                &raw mut brush_written,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_brush_params_finish(
                builder,
                &raw mut common,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    // SAFETY: null free is a no-op; the builder is still live.
    unsafe { ffi::ff_brush_params_free(ptr::null_mut()) };
    // SAFETY: releases the builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    // Scene and resource ABI.
    let scene_doc = Doc::fixture();
    let viewport = [0.0_f32, 0.0, 1_000.0, 1_000.0];
    let mut scene_view: ffi::FfSceneView = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_scene_build_v2(ptr::null_mut(), viewport.as_ptr(), &raw mut scene_view) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_scene_build_v2(scene_doc.as_mut(), ptr::null(), &raw mut scene_view) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_scene_build_v2(scene_doc.as_mut(), viewport.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut dirty_ops = [root; 1];
    let mut count = 0_usize;
    let mut full_rebuild = 0_u32;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_scene_dirty(
                ptr::null_mut(),
                0,
                dirty_ops.as_mut_ptr(),
                dirty_ops.len(),
                &raw mut count,
                &raw mut full_rebuild,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_scene_dirty(
                scene_doc.as_mut(),
                0,
                dirty_ops.as_mut_ptr(),
                dirty_ops.len(),
                ptr::null_mut(),
                &raw mut full_rebuild,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_scene_dirty(
                scene_doc.as_mut(),
                0,
                dirty_ops.as_mut_ptr(),
                dirty_ops.len(),
                &raw mut count,
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_scene_build_selection(ptr::null_mut(), ptr::null(), 0, &raw mut scene_view)
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_scene_build_selection(
                scene_doc.as_mut(),
                ptr::null(),
                ids.len(),
                &raw mut scene_view,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_scene_build_selection(
                scene_doc.as_mut(),
                ids.as_ptr(),
                ids.len(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    let resource_doc = Doc::from_bytes(&resource_container());
    let resource = resource_id();
    let mut meta: ffi::FfResourceMeta = zeroed();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_resource_meta(ptr::null(), resource.as_ptr(), &raw mut meta) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_resource_meta(resource_doc.as_ptr(), ptr::null(), &raw mut meta) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_resource_meta(resource_doc.as_ptr(), resource.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut resource_buf = [0_u8; 8];
    let mut resource_written = 0_usize;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_resource_read(
                ptr::null(),
                resource.as_ptr(),
                0,
                resource_buf.as_mut_ptr(),
                resource_buf.len(),
                &raw mut resource_written,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_resource_read(
                resource_doc.as_ptr(),
                ptr::null(),
                0,
                resource_buf.as_mut_ptr(),
                resource_buf.len(),
                &raw mut resource_written,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_resource_read(
                resource_doc.as_ptr(),
                resource.as_ptr(),
                0,
                ptr::null_mut(),
                resource_buf.len(),
                &raw mut resource_written,
            )
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_resource_read(
                resource_doc.as_ptr(),
                resource.as_ptr(),
                0,
                resource_buf.as_mut_ptr(),
                resource_buf.len(),
                ptr::null_mut(),
            )
        },
        INVALID_ARGUMENT
    );

    // Boot/report ABI.
    let root_dir = TempDir::new().expect("temporary store root");
    let root_text =
        CString::new(root_dir.path().to_str().expect("utf-8 temp path")).expect("path has no NUL");
    let mut store_out = ptr::null_mut();
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_store_open(ptr::null(), &raw mut store_out) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_store_open(root_text.as_ptr(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let mut store = ptr::null_mut();
    // SAFETY: valid UTF-8 root path and writable output.
    let status = unsafe { ffi::ff_store_open(root_text.as_ptr(), &raw mut store) };
    assert_eq!(status, OK);
    assert!(!store.is_null());
    let mut report_written = 0_usize;
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe {
            ffi::ff_boot_report(ptr::null_mut(), ptr::null_mut(), 0, &raw mut report_written)
        },
        INVALID_ARGUMENT
    );
    assert_eq!(
        // SAFETY: null arguments are the deliberate test input.
        unsafe { ffi::ff_boot_report(store, ptr::null_mut(), 0, ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    // SAFETY: null close is a no-op; the live store closes once.
    unsafe { ffi::ff_store_close(ptr::null_mut()) };
    // SAFETY: releases the store handle once.
    unsafe { ffi::ff_store_close(store) };
}

#[test]
fn panic_is_reported_as_poisoned_for_every_new_entry_point() {
    // Every status-returning M4 entry point that carries a live handle is
    // called from a foreign thread, which triggers the boundary's owner-thread
    // panic; the catch must report `Poisoned` without unwinding across C.
    let id = object_id();
    let root = root_id();
    let ids = [id];
    let transform = translate(1.0, 0.0);
    let viewport = [0.0_f32, 0.0, 1_000.0, 1_000.0];

    let doc = Doc::fixture();
    let mut history: ffi::FfHistoryView = zeroed();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let out = SendPtr::new(&raw mut history);
    let status = on_other_thread(move || {
        // SAFETY: `handle` is live until it is dropped after the join.
        unsafe { ffi::ff_doc_history(handle.get().cast_const(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_history");

    let mut info: ffi::FfObjInfo = zeroed();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let out = SendPtr::new(&raw mut info);
    let status = on_other_thread(move || {
        // SAFETY: `handle` is live until it is dropped after the join.
        unsafe { ffi::ff_doc_object_info(handle.get(), id, out.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_object_info");

    let mut info: ffi::FfObjInfo = zeroed();
    let mut written = 0_usize;
    let mut missing = 0_usize;
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut info);
    let written_ptr = SendPtr::new(&raw mut written);
    let missing_ptr = SendPtr::new(&raw mut missing);
    let status = on_other_thread(move || {
        // SAFETY: `handle` and `ids_ptr` are live until the join.
        unsafe {
            ffi::ff_doc_object_infos(
                handle.get(),
                ids_ptr.get(),
                ids.len(),
                out.get(),
                1,
                written_ptr.get(),
                missing_ptr.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_doc_object_infos");

    let mut child_out = [root; 1];
    let mut count = 0_usize;
    let handle = SendPtr::new(doc.as_mut_ptr());
    let out = SendPtr::new(child_out.as_mut_ptr());
    let count_ptr = SendPtr::new(&raw mut count);
    let status = on_other_thread(move || {
        // SAFETY: `handle` and `out` are live until the join.
        unsafe { ffi::ff_doc_children(handle.get(), root, out.get(), 1, count_ptr.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_children");

    let mut hit_out = [root; 1];
    let mut count = 0_usize;
    let handle = SendPtr::new(doc.as_mut_ptr());
    let out = SendPtr::new(hit_out.as_mut_ptr());
    let count_ptr = SendPtr::new(&raw mut count);
    let status = on_other_thread(move || {
        // SAFETY: `handle` and `out` are live until the join.
        unsafe { ffi::ff_doc_hit_test(handle.get(), 5.0, 5.0, 8.0, out.get(), 1, count_ptr.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_hit_test");

    let mut aabb = [0.0_f32; 4];
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let out = SendPtr::new(aabb.as_mut_ptr());
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `ids_ptr` and `out` are live until the join.
        unsafe { ffi::ff_doc_selection_bounds(handle.get(), ids_ptr.get(), 1, out.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_selection_bounds");

    let mut replica: ffi::FfReplica = zeroed();
    let handle = SendPtr::new(doc.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut replica);
    let status = on_other_thread(move || {
        // SAFETY: `handle` is live until it is dropped after the join.
        unsafe { ffi::ff_doc_replica(handle.get().cast_const(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_replica");

    let new_id = [9_u8; 16];
    let mut out_doc = ptr::null_mut();
    let handle = SendPtr::new(doc.as_ptr().cast_mut());
    let new_id_ptr = SendPtr::new(new_id.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut out_doc);
    let status = on_other_thread(move || {
        // SAFETY: `handle` and `new_id_ptr` are live until the join.
        unsafe { ffi::ff_doc_clone(handle.get().cast_const(), new_id_ptr.get(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_doc_clone");

    let mut scene_view: ffi::FfSceneView = zeroed();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let view_ptr = SendPtr::new(viewport.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut scene_view);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `view_ptr` and `out` are live until the join.
        unsafe { ffi::ff_scene_build_v2(handle.get(), view_ptr.get(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_scene_build_v2");

    let mut dirty_out = [root; 1];
    let mut count = 0_usize;
    let mut full_rebuild = 0_u32;
    let handle = SendPtr::new(doc.as_mut_ptr());
    let out = SendPtr::new(dirty_out.as_mut_ptr());
    let count_ptr = SendPtr::new(&raw mut count);
    let full_ptr = SendPtr::new(&raw mut full_rebuild);
    let status = on_other_thread(move || {
        // SAFETY: `handle` and outputs are live until the join.
        unsafe {
            ffi::ff_scene_dirty(
                handle.get(),
                0,
                out.get(),
                1,
                count_ptr.get(),
                full_ptr.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_scene_dirty");

    let mut scene_view: ffi::FfSceneView = zeroed();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut scene_view);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `ids_ptr` and `out` are live until the join.
        unsafe { ffi::ff_scene_build_selection(handle.get(), ids_ptr.get(), 1, out.get()) }
    });
    assert_eq!(status, POISONED, "ff_scene_build_selection");

    let resource = resource_id();
    let mut meta: ffi::FfResourceMeta = zeroed();
    let handle = SendPtr::new(doc.as_ptr().cast_mut());
    let resource_ptr = SendPtr::new(resource.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut meta);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `resource_ptr` and `out` are live until the join.
        unsafe { ffi::ff_resource_meta(handle.get().cast_const(), resource_ptr.get(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_resource_meta");

    let mut resource_buf = [0_u8; 8];
    let mut written = 0_usize;
    let handle = SendPtr::new(doc.as_ptr().cast_mut());
    let resource_ptr = SendPtr::new(resource.as_ptr().cast_mut());
    let buf_ptr = SendPtr::new(resource_buf.as_mut_ptr());
    let written_ptr = SendPtr::new(&raw mut written);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `resource_ptr`, `buf_ptr` and `written_ptr` are live until the join.
        unsafe {
            ffi::ff_resource_read(
                handle.get().cast_const(),
                resource_ptr.get(),
                0,
                buf_ptr.get(),
                resource_buf.len(),
                written_ptr.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_resource_read");

    // The edit constructors and commit paths each need a fresh unpoisoned doc.
    let doc = Doc::fixture();
    let mut edit_out = ptr::null_mut();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut edit_out);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `ids_ptr` and `out` are live until the join.
        unsafe { ffi::ff_edit_delete(handle.get(), ids_ptr.get(), 1, out.get()) }
    });
    assert_eq!(status, POISONED, "ff_edit_delete");

    let doc = Doc::fixture();
    let mut edit_out = ptr::null_mut();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let transform_ptr = SendPtr::new((&raw const transform).cast_mut());
    let out = SendPtr::new(&raw mut edit_out);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `ids_ptr`, `transform_ptr` and `out` are live until the join.
        unsafe {
            ffi::ff_edit_transform(
                handle.get(),
                ids_ptr.get(),
                1,
                transform_ptr.get(),
                out.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_edit_transform");

    let doc = Doc::fixture();
    let mut edit_out = ptr::null_mut();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut edit_out);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `ids_ptr` and `out` are live until the join.
        unsafe {
            ffi::ff_edit_reorder(
                handle.get(),
                ids_ptr.get(),
                1,
                ffi::FfArrange::FF_ARRANGE_FORWARD,
                out.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_edit_reorder");

    let doc = Doc::fixture();
    let mut edit_out = ptr::null_mut();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let ids_ptr = SendPtr::new(ids.as_ptr().cast_mut());
    let out = SendPtr::new(&raw mut edit_out);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `ids_ptr` and `out` are live until the join.
        unsafe { ffi::ff_edit_group(handle.get(), ids_ptr.get(), 1, ptr::null_mut(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_edit_group");

    let doc = Doc::fixture();
    let mut edit_out = ptr::null_mut();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let out = SendPtr::new(&raw mut edit_out);
    let status = on_other_thread(move || {
        // SAFETY: `handle` and `out` are live until the join.
        unsafe { ffi::ff_edit_ungroup(handle.get(), id, out.get()) }
    });
    assert_eq!(status, POISONED, "ff_edit_ungroup");

    let doc = Doc::fixture();
    let mut edit = ptr::null_mut();
    // SAFETY: valid fixture, ids, transform and output pointer.
    let status = unsafe {
        ffi::ff_edit_transform(
            doc.as_mut(),
            ids.as_ptr(),
            1,
            &raw const transform,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    let mut written = 0_usize;
    let edit_ptr = SendPtr::new(edit);
    let written_ptr = SendPtr::new(&raw mut written);
    let status = on_other_thread(move || {
        // SAFETY: the edit handle is live until the join.
        unsafe {
            ffi::ff_edit_change_set(
                edit_ptr.get().cast_const(),
                ptr::null_mut(),
                0,
                written_ptr.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_edit_change_set");
    // SAFETY: the poisoned handle is still owned by the test.
    unsafe { ffi::ff_edit_cancel(edit) };

    let doc = Doc::fixture();
    let mut edit = ptr::null_mut();
    // SAFETY: valid fixture, ids, transform and output pointer.
    let status = unsafe {
        ffi::ff_edit_transform(
            doc.as_mut(),
            ids.as_ptr(),
            1,
            &raw const transform,
            &raw mut edit,
        )
    };
    assert_eq!(status, OK);
    let edit_ptr = SendPtr::new(edit);
    let status = on_other_thread(move || {
        // SAFETY: the edit handle is live until the join.
        unsafe { ffi::ff_edit_commit(edit_ptr.get()) }
    });
    assert_eq!(status, POISONED, "ff_edit_commit");
    // SAFETY: the poisoned handle is still owned by the test.
    unsafe { ffi::ff_edit_cancel(edit) };

    // Tool entry points.
    let doc = Doc::fixture();
    let params = eraser_params();
    let mut tool_out = ptr::null_mut();
    let handle = SendPtr::new(doc.as_mut_ptr());
    let params_ptr = SendPtr::new((&raw const params).cast_mut());
    let out = SendPtr::new(&raw mut tool_out);
    let status = on_other_thread(move || {
        // SAFETY: `handle`, `params_ptr` and `out` are live until the join.
        unsafe {
            ffi::ff_tool_begin(
                handle.get(),
                ffi::FfToolKind::FF_TOOL_ERASER,
                params_ptr.get(),
                out.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_tool_begin");

    let doc = Doc::fixture();
    let params = eraser_params();
    let mut tool = ptr::null_mut();
    // SAFETY: valid fixture, kind, params and output pointer.
    let status = unsafe {
        ffi::ff_tool_begin(
            doc.as_mut(),
            ffi::FfToolKind::FF_TOOL_ERASER,
            &raw const params,
            &raw mut tool,
        )
    };
    assert_eq!(status, OK);
    let mut preview: ffi::FfToolPreview = zeroed();
    let tool_ptr = SendPtr::new(tool);
    let out = SendPtr::new(&raw mut preview);
    let status = on_other_thread(move || {
        // SAFETY: the tool handle is live until the join.
        unsafe { ffi::ff_tool_update(tool_ptr.get(), ptr::null(), 0, out.get()) }
    });
    assert_eq!(status, POISONED, "ff_tool_update");
    // SAFETY: the tool handle remains owned by the test.
    unsafe { ffi::ff_tool_cancel(tool) };

    let doc = Doc::fixture();
    let params = eraser_params();
    let mut tool = ptr::null_mut();
    // SAFETY: valid fixture, kind, params and output pointer.
    let status = unsafe {
        ffi::ff_tool_begin(
            doc.as_mut(),
            ffi::FfToolKind::FF_TOOL_ERASER,
            &raw const params,
            &raw mut tool,
        )
    };
    assert_eq!(status, OK);
    let mut written = 0_usize;
    let tool_ptr = SendPtr::new(tool);
    let written_ptr = SendPtr::new(&raw mut written);
    let status = on_other_thread(move || {
        // SAFETY: the tool handle is live until the join.
        unsafe {
            ffi::ff_tool_end(
                tool_ptr.get(),
                ptr::null_mut(),
                0,
                written_ptr.get(),
                ptr::null_mut(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_tool_end");
    // SAFETY: the tool handle remains owned by the test.
    unsafe { ffi::ff_tool_cancel(tool) };

    let doc = Doc::fixture();
    let params = eraser_params();
    let mut tool = ptr::null_mut();
    // SAFETY: valid fixture, kind, params and output pointer.
    let status = unsafe {
        ffi::ff_tool_begin(
            doc.as_mut(),
            ffi::FfToolKind::FF_TOOL_ERASER,
            &raw const params,
            &raw mut tool,
        )
    };
    assert_eq!(status, OK);
    let mut geometry: ffi::FfGeometryView = zeroed();
    let tool_ptr = SendPtr::new(tool);
    let out = SendPtr::new(&raw mut geometry);
    let status = on_other_thread(move || {
        // SAFETY: the tool handle is live until the join.
        unsafe { ffi::ff_tool_geometry(tool_ptr.get().cast_const(), out.get()) }
    });
    assert_eq!(status, POISONED, "ff_tool_geometry");
    // SAFETY: the tool handle remains owned by the test.
    unsafe { ffi::ff_tool_cancel(tool) };

    // Typed brush builder entry points: every setter and finish.
    let brush = first_brush();
    let key = b"w_min_ratio";
    let value = b"x";
    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let status = on_other_thread(move || {
        // SAFETY: the builder handle is live until the join.
        unsafe { ffi::ff_brush_params_set_size(builder_ptr.get(), 4.0) }
    });
    assert_eq!(status, POISONED, "ff_brush_params_set_size");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let status = on_other_thread(move || {
        // SAFETY: the builder handle is live until the join.
        unsafe { ffi::ff_brush_params_set_opacity(builder_ptr.get(), 0.5) }
    });
    assert_eq!(status, POISONED, "ff_brush_params_set_opacity");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let status = on_other_thread(move || {
        // SAFETY: the builder handle is live until the join.
        unsafe { ffi::ff_brush_params_set_color(builder_ptr.get(), 0x1122_3344) }
    });
    assert_eq!(status, POISONED, "ff_brush_params_set_color");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let key_ptr = SendPtr::new(key.as_ptr().cast_mut());
    let status = on_other_thread(move || {
        // SAFETY: the builder and key are live until the join.
        unsafe { ffi::ff_brush_params_set_f32(builder_ptr.get(), key_ptr.get(), key.len(), 0.25) }
    });
    assert_eq!(status, POISONED, "ff_brush_params_set_f32");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let key_ptr = SendPtr::new(key.as_ptr().cast_mut());
    let status = on_other_thread(move || {
        // SAFETY: the builder and key are live until the join.
        unsafe { ffi::ff_brush_params_set_bool(builder_ptr.get(), key_ptr.get(), key.len(), 1) }
    });
    assert_eq!(status, POISONED, "ff_brush_params_set_bool");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let key_ptr = SendPtr::new(key.as_ptr().cast_mut());
    let value_ptr = SendPtr::new(value.as_ptr().cast_mut());
    let status = on_other_thread(move || {
        // SAFETY: the builder, key and value are live until the join.
        unsafe {
            ffi::ff_brush_params_set_enum(
                builder_ptr.get(),
                key_ptr.get(),
                key.len(),
                value_ptr.get(),
                value.len(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_brush_params_set_enum");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let builder_ptr = SendPtr::new(builder);
    let status = on_other_thread(move || {
        // SAFETY: the builder handle is live until the join.
        unsafe { ffi::ff_brush_params_defaults(builder_ptr.get()) }
    });
    assert_eq!(status, POISONED, "ff_brush_params_defaults");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    let mut builder = ptr::null_mut();
    // SAFETY: valid brush id and writable output pointer.
    let status = unsafe { ffi::ff_brush_params_new(&raw const brush, &raw mut builder) };
    assert_eq!(status, OK);
    let mut common: ffi::FfBrushParams = zeroed();
    let mut written = 0_usize;
    let builder_ptr = SendPtr::new(builder);
    let common_ptr = SendPtr::new(&raw mut common);
    let written_ptr = SendPtr::new(&raw mut written);
    let status = on_other_thread(move || {
        // SAFETY: the builder and outputs are live until the join.
        unsafe {
            ffi::ff_brush_params_finish(
                builder_ptr.get(),
                common_ptr.get(),
                ptr::null_mut(),
                0,
                written_ptr.get(),
            )
        }
    });
    assert_eq!(status, POISONED, "ff_brush_params_finish");
    // SAFETY: releases the poisoned builder once.
    unsafe { ffi::ff_brush_params_free(builder) };

    // Boot/report entry point.
    let root_dir = TempDir::new().expect("temporary store root");
    let root_text =
        CString::new(root_dir.path().to_str().expect("utf-8 temp path")).expect("path has no NUL");
    let mut store = ptr::null_mut();
    // SAFETY: valid UTF-8 root and writable output pointer.
    let status = unsafe { ffi::ff_store_open(root_text.as_ptr(), &raw mut store) };
    assert_eq!(status, OK);
    let mut written = 0_usize;
    let store_ptr = SendPtr::new(store);
    let written_ptr = SendPtr::new(&raw mut written);
    let status = on_other_thread(move || {
        // SAFETY: the store handle is live until the join.
        unsafe { ffi::ff_boot_report(store_ptr.get(), ptr::null_mut(), 0, written_ptr.get()) }
    });
    assert_eq!(status, POISONED, "ff_boot_report");
    // SAFETY: releases the store handle once.
    unsafe { ffi::ff_store_close(store) };
}

#[test]
fn c_smoke_covers_edit_tool_brush_scene_boot_resource() {
    for required in [
        "ff_edit_transform",
        "ff_edit_change_set",
        "ff_edit_commit",
        "ff_tool_begin",
        "ff_tool_update",
        "ff_tool_end",
        "ff_tool_cancel",
        "ff_brush_list",
        "ff_brush_params_finish",
        "ff_scene_build_v2",
        "ff_scene_dirty",
        "ff_scene_build_selection",
        "ff_boot_report",
        "ff_store_open",
        "ff_resource_meta",
        "ff_resource_read",
        "FF_CONFLICT",
        "FF_PROTOCOL",
        "FF_BUFFER_FULL",
        "FF_NOT_FOUND",
        "ff_doc_apply(fresh, changeset",
        "ff_tool_begin_v2",
        "ff_edit_restyle",
        "ff_doc_stroke_style",
        "ff_brush_params_load",
        "ff_resource_add_begin",
        "ff_resource_add_write",
        "ff_resource_add_finish",
        "ff_resource_add_abort",
        "ff_edit_insert_image",
        "ff_edit_insert_embedded",
    ] {
        assert!(
            C_SMOKE.contains(required),
            "c_smoke.c must exercise `{required}`"
        );
    }

    let root = repository_root();
    let staticlib = build_staticlib(&root);
    let header = root.join("contracts/ffi");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/c_smoke.c");
    let directory = TempDir::new().expect("temporary C smoke directory");
    let executable = directory.path().join("c_smoke");
    let compiler = std::env::var("CC").unwrap_or_else(|_| "clang".to_owned());
    let output = Command::new(&compiler)
        .args(["-std=c11", "-Wall", "-Werror"])
        .arg("-I")
        .arg(&header)
        .arg(&source)
        .arg(&staticlib)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap_or_else(|error| panic!("failed to run {compiler}: {error}"));
    assert!(
        output.status.success(),
        "C smoke did not compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let container = directory.path().join("fixture.fastform");
    std::fs::write(&container, ffi::fixture_container()).expect("fixture is written");
    let change_set = directory.path().join("empty.cbor");
    std::fs::write(&change_set, ffi::empty_change_set()).expect("change set is written");
    let output = Command::new(&executable)
        .arg(&container)
        .arg(&change_set)
        .output()
        .expect("C smoke runs");
    assert_eq!(
        output.status.code(),
        Some(0),
        "C smoke failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Builds the `staticlib` and returns its path.
fn build_staticlib(root: &Path) -> PathBuf {
    let output = Command::new(env!("CARGO"))
        .args(["build", "--locked", "-p", "fastform-ffi", "--lib"])
        .current_dir(root)
        .output()
        .expect("cargo build runs");
    assert!(
        output.status.success(),
        "cargo build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let directory = target_directory(root).join("debug");
    for candidate in ["libfastform_ffi.a", "fastform_ffi.lib"] {
        let path = directory.join(candidate);
        if path.is_file() {
            return path;
        }
    }
    panic!("no staticlib in {}", directory.display());
}

/// Cargo's target directory, parsed from `cargo metadata`.
fn target_directory(root: &Path) -> PathBuf {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(root)
        .output()
        .expect("cargo metadata runs");
    assert!(
        output.status.success(),
        "cargo metadata failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("metadata is JSON");
    PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .expect("target_directory is a string"),
    )
}
