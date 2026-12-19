import Foundation

/// The frozen numeric status codes of the C ABI (`design/45 §11.2`).
///
/// The header imports `ErrorCode` as a C enum; comparing raw `Int32` values
/// keeps the bridge independent of how Clang names the enumerators in Swift.
enum FfCode {
    static let ok: Int32 = 0
    static let bufferFull: Int32 = 11
    static let poisoned: Int32 = 7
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

/// A copied snapshot of one `FfGeometryView`.
///
/// The C view borrows memory owned by the document or stroke handle, so the
/// bridge copies it immediately; the renderer then owns plain Swift arrays.
struct SceneGeometry {
    var vertices: [FfVertex]
    var indices: [UInt32]
    var batches: [FfDrawBatch]
    var bounds: SIMD4<Float>

    static let empty = SceneGeometry(vertices: [], indices: [], batches: [], bounds: .zero)
}

/// A thin wrapper over the M2 C ABI (`design/46 §7.3`).
///
/// The wrapper owns one document handle and performs no rendering logic. All
/// calls happen on the main thread, which satisfies the thread contract of
/// `FfDoc` documented in `fastform.h`.
final class FastForm {
    private(set) var doc: OpaquePointer?

    /// Creates an empty document. `nextSeq`/`nextOp` start the sidecar
    /// counters; the tests use `1`/`2`, so the demo does the same.
    init(actor: UInt64 = 1, nextSeq: UInt64 = 1, nextOp: UInt64 = 2) throws {
        try create(actor: actor, nextSeq: nextSeq, nextOp: nextOp)
    }

    deinit {
        if let doc {
            ff_doc_free(doc)
        }
    }

    private func create(actor: UInt64, nextSeq: UInt64, nextOp: UInt64) throws {
        var documentId = withUnsafeBytes(of: UUID().uuid) { Array($0) }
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
    }

    /// Drops the current document and starts a new empty one (the Clear
    /// button). The history is dropped with the handle.
    func reset() throws {
        if let doc {
            ff_doc_free(doc)
            self.doc = nil
        }
        try create(actor: 1, nextSeq: 1, nextOp: 2)
    }

    var generation: UInt64 {
        ff_doc_generation(doc)
    }

    var objectCount: Int {
        Int(ff_doc_object_count(doc))
    }

    // MARK: - Document

    func apply(_ changeSet: [UInt8]) throws {
        guard !changeSet.isEmpty else { return }
        let status = changeSet.withUnsafeBufferPointer { buffer in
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

    /// Builds (or returns the cached) scene for the document-space viewport.
    func scene(viewport: [Float]) throws -> SceneGeometry {
        var view = FfGeometryView()
        var rect = viewport
        let status = rect.withUnsafeMutableBufferPointer { buffer in
            ff_scene_build(doc, buffer.baseAddress, &view)
        }
        try Self.require(status, "ff_scene_build")
        return Self.copy(view)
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

    /// Returns the borrowed active-stroke geometry, copied.
    func strokeGeometry(_ stroke: OpaquePointer) throws -> SceneGeometry {
        var view = FfGeometryView()
        let status = ff_stroke_geometry(stroke, &view)
        try Self.require(status, "ff_stroke_geometry")
        return Self.copy(view)
    }

    /// Finishes the stroke and returns its canonical-CBOR `ChangeSet`.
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

    private static func copy(_ view: FfGeometryView) -> SceneGeometry {
        var vertices: [FfVertex] = []
        if let base = view.vertices, view.vertex_count > 0 {
            vertices = Array(UnsafeBufferPointer(start: base, count: view.vertex_count))
        }
        var indices: [UInt32] = []
        if let base = view.indices, view.index_count > 0 {
            indices = Array(UnsafeBufferPointer(start: base, count: view.index_count))
        }
        var batches: [FfDrawBatch] = []
        if let base = view.batches, view.batch_count > 0 {
            batches = Array(UnsafeBufferPointer(start: base, count: view.batch_count))
        }
        let xywh = view.bounds_xywh
        return SceneGeometry(
            vertices: vertices,
            indices: indices,
            batches: batches,
            bounds: SIMD4<Float>(xywh.0, xywh.1, xywh.2, xywh.3)
        )
    }

    private static func require(_ status: Int32, _ operation: String) throws {
        guard status == FfCode.ok else {
            throw FastFormError(operation: operation, status: status)
        }
    }
}
