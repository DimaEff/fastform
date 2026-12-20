import Foundation

/// The frozen numeric status codes of the C ABI (`design/45 §11.2`).
///
/// The header imports `ErrorCode` as a C enum; comparing raw `Int32` values
/// keeps the bridge independent of how Clang names the enumerators in Swift.
enum FfCode {
    static let ok: Int32 = 0
    static let limitExceeded: Int32 = 4
    static let poisoned: Int32 = 7
    static let bufferFull: Int32 = 11
}

/// A failed FFI call: the numeric status plus its stable i18n key.
struct FastFormError: Error, CustomStringConvertible {
    let operation: String
    let status: Int32

    var key: String {
        guard let text = ff_status_key(status) else { return "" }
        return String(cString: text)
    }

    var description: String {
        "\(operation) failed with status \(status) (\(key))"
    }
}

/// A thin wrapper over the Rust C ABI (`design/46 §7.3`, `design/48 §1`).
///
/// The wrapper owns one document handle and performs no rendering logic. All
/// calls happen on the main thread, which satisfies the thread contract of
/// `FfDoc` documented in `fastform.h`.
final class FastForm {
    private(set) var doc: OpaquePointer?
    private(set) var documentID: String = ""

    /// Creates an empty document. `nextSeq`/`nextOp` start the sidecar
    /// counters; tests use `1`/`2`, so the demo does the same. An explicit
    /// `documentId` lets the library key the file/thumbnail by the same id.
    init(
        documentId: UUID? = nil,
        actor: UInt64 = 1,
        nextSeq: UInt64 = 1,
        nextOp: UInt64 = 2
    ) throws {
        try create(
            documentId: documentId ?? UUID(),
            actor: actor,
            nextSeq: nextSeq,
            nextOp: nextOp
        )
    }

    /// Adopts an existing handle returned by `ff_doc_create_ex` or
    /// `ff_doc_clone` (`Shared/FFI/Replica.swift`).
    init(adopting doc: OpaquePointer, documentID: String) {
        self.doc = doc
        self.documentID = documentID
    }

    deinit {
        if let doc {
            ff_doc_free(doc)
        }
    }

    private func create(
        documentId uuid: UUID,
        actor: UInt64,
        nextSeq: UInt64,
        nextOp: UInt64
    ) throws {
        var documentId = withUnsafeBytes(of: uuid.uuid) { Array($0) }
        precondition(documentId.count == 16)
        var pointer: OpaquePointer?
        let status = documentId.withUnsafeMutableBufferPointer { buffer in
            ff_doc_new(buffer.baseAddress, actor, nextSeq, nextOp, &pointer)
        }
        try Self.require(status, "ff_doc_new")
        guard let pointer else {
            throw FastFormError(operation: "ff_doc_new", status: FfCode.poisoned)
        }
        doc = pointer
        documentID = uuid.uuidString
    }

    /// Drops the current document and starts a new empty one (the Clear
    /// button). The history is dropped with the handle.
    func reset() throws {
        if let doc {
            ff_doc_free(doc)
            self.doc = nil
        }
        try create(documentId: UUID(), actor: 1, nextSeq: 1, nextOp: 2)
    }

    var generation: UInt64 {
        ff_doc_generation(doc)
    }

    var objectCount: Int {
        Int(ff_doc_object_count(doc))
    }

    // MARK: - Document

    func apply(_ bytes: [UInt8]) throws {
        guard !bytes.isEmpty else { return }
        let status = bytes.withUnsafeBufferPointer { buffer in
            ff_doc_apply(doc, buffer.baseAddress, buffer.count)
        }
        try Self.require(status, "ff_doc_apply")
    }

    func undo() throws {
        try Self.require(ff_doc_undo(doc), "ff_doc_undo")
    }

    func redo() throws {
        try Self.require(ff_doc_redo(doc), "ff_doc_redo")
    }

    /// The undo/redo stack availability and generation (`ff_doc_history`).
    func history() throws -> (canUndo: Bool, canRedo: Bool) {
        var view = FfHistoryView()
        try Self.require(ff_doc_history(doc, &view), "ff_doc_history")
        return (view.can_undo != 0, view.can_redo != 0)
    }

    /// The document content bounds (`ff_doc_bounds`); an empty document
    /// yields a zero rectangle.
    func bounds() throws -> RectRef {
        var values = [Float](repeating: 0, count: 4)
        let status = values.withUnsafeMutableBufferPointer { buffer in
            ff_doc_bounds(doc, buffer.baseAddress)
        }
        try Self.require(status, "ff_doc_bounds")
        return RectRef(x: values[0], y: values[1], w: values[2], h: values[3])
    }

    // MARK: - Scene v2

    /// Queries the object ids changed since `since` (`ff_scene_dirty`).
    func dirty(since sinceGeneration: UInt64) throws -> SceneDirtyReport {
        var count = 0
        var fullRebuild: UInt32 = 0
        let queryStatus = ff_scene_dirty(
            doc,
            sinceGeneration,
            nil,
            0,
            &count,
            &fullRebuild
        )
        if queryStatus == FfCode.ok, count == 0 {
            return SceneDirtyReport(
                changed: [],
                fullRebuild: fullRebuild != 0,
                generation: generation
            )
        }
        guard queryStatus == FfCode.bufferFull || queryStatus == FfCode.ok else {
            throw FastFormError(operation: "ff_scene_dirty", status: queryStatus)
        }
        var raw = [FfObjId](repeating: FfObjId(), count: count)
        var written = 0
        var full: UInt32 = 0
        let status = raw.withUnsafeMutableBufferPointer { buffer in
            ff_scene_dirty(
                doc,
                sinceGeneration,
                buffer.baseAddress,
                buffer.count,
                &written,
                &full
            )
        }
        try Self.require(status, "ff_scene_dirty")
        let changed = raw.prefix(min(written, raw.count)).map(FfiMapping.objIdRef)
        return SceneDirtyReport(
            changed: changed,
            fullRebuild: full != 0,
            generation: generation
        )
    }

    /// Builds or returns the cached v2 committed scene frame.
    func buildScene(viewport: RectRef) throws -> CanvasFrame {
        var view = FfSceneView()
        var rect = [viewport.x, viewport.y, viewport.w, viewport.h]
        let status = rect.withUnsafeMutableBufferPointer { buffer in
            ff_scene_build_v2(doc, buffer.baseAddress, &view)
        }
        try Self.require(status, "ff_scene_build_v2")
        return FfiMapping.canvasFrame(view)
    }

    /// Builds the selection preview sub-frame without mutating the document.
    func buildSelection(ids: [ObjIdRef]) throws -> CanvasFrame? {
        var view = FfSceneView()
        let raw = ids.map(FfiMapping.ffObjId)
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_scene_build_selection(
                doc,
                buffer.baseAddress,
                buffer.count,
                &view
            )
        }
        try Self.require(status, "ff_scene_build_selection")
        return FfiMapping.canvasFrame(view)
    }

    // MARK: - Stroke

    func beginStroke(params: FfBrushParams, seed: UInt64) throws -> OpaquePointer {
        var params = params
        var pointer: OpaquePointer?
        let status = ff_stroke_begin(&params, nil, 0, seed, &pointer)
        try Self.require(status, "ff_stroke_begin")
        guard let pointer else {
            throw FastFormError(operation: "ff_stroke_begin", status: FfCode.poisoned)
        }
        return pointer
    }

    func push(_ samples: [FfSample], into stroke: OpaquePointer) throws {
        guard !samples.isEmpty else { return }
        let status = samples.withUnsafeBufferPointer { buffer in
            ff_stroke_push(stroke, buffer.baseAddress, buffer.count)
        }
        try Self.require(status, "ff_stroke_push")
    }

    func flush(_ stroke: OpaquePointer) throws {
        try Self.require(ff_stroke_flush(stroke), "ff_stroke_flush")
    }

    /// Returns the borrowed active-stroke geometry, copied into a neutral
    /// frame.
    func strokeGeometry(_ stroke: OpaquePointer) throws -> CanvasFrame {
        var view = FfGeometryView()
        let status = ff_stroke_geometry(stroke, &view)
        try Self.require(status, "ff_stroke_geometry")
        return FfiMapping.canvasFrame(view)
    }

    /// Finishes the stroke and returns its canonical-CBOR bytes.
    ///
    /// The first call is the size query: `BufferFull` is the expected answer
    /// because no buffer is passed.
    func finish(_ stroke: OpaquePointer) throws -> [UInt8] {
        var written = 0
        let query = ff_stroke_finish(doc, stroke, nil, 0, &written)
        if query != FfCode.bufferFull {
            try Self.require(query, "ff_stroke_finish(size)")
        }
        var buffer = [UInt8](repeating: 0, count: written)
        let status = buffer.withUnsafeMutableBufferPointer { bytes in
            ff_stroke_finish(doc, stroke, bytes.baseAddress, bytes.count, &written)
        }
        try Self.require(status, "ff_stroke_finish")
        return Array(buffer.prefix(written))
    }

    func abort(_ stroke: OpaquePointer) {
        ff_stroke_abort(stroke)
    }

    func free(_ stroke: OpaquePointer) {
        ff_stroke_free(stroke)
    }

    // MARK: - Helpers

    static func require(_ status: Int32, _ operation: String) throws {
        guard status == FfCode.ok else {
            throw FastFormError(operation: operation, status: status)
        }
    }
}

extension FastForm: SceneSource {}
