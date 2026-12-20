import Foundation

/// Read model of one object copied from `FfObjInfo` (`design/48 §1.3`).
struct ObjectInfo: Equatable, Sendable {
    var id: ObjIdRef
    var parent: ObjIdRef
    /// `0 stroke | 1 image | 2 group | 3 embedded | 4 plugin | 5 unavailable`.
    var kind: UInt32
    var flags: UInt32
    var boundsParent: RectRef
    var boundsWorld: RectRef
    /// `Mat2x3` in parent coordinates: `[a, b, tx, c, d, ty]`.
    var transformParent: [Float]
    /// Stroke brush id and version (`major.minor.patch`), empty for non-strokes.
    var brushId: String
    var brushVersion: String
}

/// Undo/redo stack snapshot from `ff_doc_history` (`design/48 §1.3`).
struct HistorySnapshot: Equatable, Sendable {
    var canUndo: Bool
    var canRedo: Bool
    var undoDepth: UInt64
    var redoDepth: UInt64
    var generation: UInt64
}

extension FastForm {
    /// Reads one object's neutral read model (`ff_doc_object_info`).
    func objectInfo(id: ObjIdRef) throws -> ObjectInfo {
        guard let doc else {
            throw FastFormError(operation: "ff_doc_object_info", status: FfCode.poisoned)
        }
        var raw = FfObjInfo()
        let status = ff_doc_object_info(doc, FfiMapping.ffObjId(id), &raw)
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_doc_object_info", status: status)
        }
        let transform: [Float] = withUnsafePointer(to: raw.transform_parent) { pointer in
            pointer.withMemoryRebound(to: Float.self, capacity: 6) { base in
                Array(UnsafeBufferPointer(start: base, count: 6))
            }
        }
        let brushLength = min(Int(raw.brush_id_len), 96)
        let brushBytes = withUnsafeBytes(of: raw.brush_id) { bytes in
            Array(bytes.prefix(brushLength))
        }
        let brushId = String(decoding: brushBytes, as: UTF8.self)
        let brushVersion = "\(raw.brush_version.major).\(raw.brush_version.minor).\(raw.brush_version.patch)"
        return ObjectInfo(
            id: FfiMapping.objIdRef(raw.id),
            parent: FfiMapping.objIdRef(raw.parent),
            kind: raw.kind,
            flags: raw.flags,
            boundsParent: RectRef(
                x: raw.bounds_parent.0,
                y: raw.bounds_parent.1,
                w: raw.bounds_parent.2,
                h: raw.bounds_parent.3
            ),
            boundsWorld: RectRef(
                x: raw.bounds_world.0,
                y: raw.bounds_world.1,
                w: raw.bounds_world.2,
                h: raw.bounds_world.3
            ),
            transformParent: transform,
            brushId: brushId,
            brushVersion: brushVersion
        )
    }

    /// Lists the children of `parent` in z-order (`ff_doc_children`).
    /// Pass `.root` for the top-level objects.
    func children(of parent: ObjIdRef) throws -> [ObjIdRef] {
        guard let doc else {
            throw FastFormError(operation: "ff_doc_children", status: FfCode.poisoned)
        }
        var count = 0
        let rawParent = FfiMapping.ffObjId(parent)
        let query = ff_doc_children(doc, rawParent, nil, 0, &count)
        guard query == FfCode.ok || query == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_doc_children", status: query)
        }
        guard count > 0 else { return [] }
        var raw = [FfObjId](repeating: FfObjId(), count: count)
        var written = 0
        let status = raw.withUnsafeMutableBufferPointer { buffer in
            ff_doc_children(doc, rawParent, buffer.baseAddress, buffer.count, &written)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_doc_children", status: status)
        }
        return raw.prefix(min(written, raw.count)).map(FfiMapping.objIdRef)
    }

    /// The full undo/redo view (`ff_doc_history`), including stack depths.
    func historyView() throws -> HistorySnapshot {
        var view = FfHistoryView()
        let status = ff_doc_history(doc, &view)
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_doc_history", status: status)
        }
        return HistorySnapshot(
            canUndo: view.can_undo != 0,
            canRedo: view.can_redo != 0,
            undoDepth: view.undo_depth,
            redoDepth: view.redo_depth,
            generation: view.generation
        )
    }

    /// Hit-tests live objects at `(x, y)` within `tolerance` points
    /// (`ff_doc_hit_test`, topmost first).
    func hitTest(x: Float, y: Float, tolerance: Float) throws -> [ObjIdRef] {
        guard let doc else {
            throw FastFormError(operation: "ff_doc_hit_test", status: FfCode.poisoned)
        }
        var count = 0
        let query = ff_doc_hit_test(doc, x, y, tolerance, nil, 0, &count)
        guard query == FfCode.ok || query == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_doc_hit_test", status: query)
        }
        guard count > 0 else { return [] }
        var raw = [FfObjId](repeating: FfObjId(), count: count)
        var written = 0
        let status = raw.withUnsafeMutableBufferPointer { buffer in
            ff_doc_hit_test(doc, x, y, tolerance, buffer.baseAddress, buffer.count, &written)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_doc_hit_test", status: status)
        }
        return raw.prefix(min(written, raw.count)).map(FfiMapping.objIdRef)
    }
}
