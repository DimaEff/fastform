import Foundation

/// Production `ToolABI` over the Rust T0 `ff_tool_*` C ABI.
///
/// This file lives in `Shared/FFI`; handler/plugin files never import FFI.
final class CFFToolABI: ToolABI {
    private let doc: OpaquePointer
    private var tool: OpaquePointer?
    /// The Rust session keeps the last `FfToolPreview` pointer until the next
    /// update/end/cancel, so the storage must outlive `update`.
    private var previewStorage = FfToolPreview()

    init(doc: OpaquePointer) {
        self.doc = doc
    }

    deinit {
        if let tool {
            ff_tool_cancel(tool)
        }
    }

    func begin(kind: ToolId, params: ToolSlotParameters) throws {
        let ffKind: FfToolKind
        switch kind {
        case .eraser: ffKind = FF_TOOL_ERASER
        case .select: ffKind = FF_TOOL_SELECTION
        default: throw SlotError.invalidInput
        }
        var ffParams = FfToolParams()
        ffParams.selection_mode = params.selectionMode
        ffParams.eraser_mode = params.eraserMode
        ffParams.tolerance = params.tolerance
        ffParams.reserved = params.reserved
        var out: OpaquePointer?
        let status = ff_tool_begin(doc, ffKind, &ffParams, &out)
        guard status == FfCode.ok, let out else {
            throw Self.mapStatus(status)
        }
        tool = out
    }

    func update(samples: [SlotSample]) throws -> ToolPreview? {
        guard let tool else { throw SlotError.invalidInput }
        let ffSamples = samples.map { sample in
            var value = FfSample()
            value.x = sample.x
            value.y = sample.y
            value.pressure = sample.pressure
            value.tilt_x = sample.tiltX
            value.tilt_y = sample.tiltY
            value.t_micros = sample.tMicros
            return value
        }
        var preview = FfToolPreview()
        let status = ffSamples.withUnsafeBufferPointer { buffer in
            ff_tool_update(tool, buffer.baseAddress, buffer.count, &previewStorage)
        }
        preview = previewStorage
        guard status == FfCode.ok else { throw Self.mapStatus(status) }
        guard preview.valid == 1 else { return nil }
        if preview.path_count > 0, let path = preview.path {
            let samples = UnsafeBufferPointer(start: path, count: preview.path_count).map { value in
                SlotSample(
                    x: value.x,
                    y: value.y,
                    pressure: value.pressure,
                    tiltX: value.tilt_x,
                    tiltY: value.tilt_y,
                    tMicros: value.t_micros
                )
            }
            return .path(samples)
        }
        if preview.hit_count > 0, let hits = preview.hit_ids {
            let ids = UnsafeBufferPointer(start: hits, count: preview.hit_count).map { value in
                ObjIdRef(actor: value.actor, counter: value.counter)
            }
            return .highlight(ids)
        }
        return nil
    }

    func end() throws -> ToolEndResult {
        guard let tool else { throw SlotError.invalidInput }
        var selection = FfSelection()
        var written = 0
        var status = ff_tool_end(tool, nil, 0, &written, &selection)
        var bytes: [UInt8] = []
        if status == FfCode.bufferFull, written > 0 {
            var buffer = [UInt8](repeating: 0, count: written)
            status = buffer.withUnsafeMutableBufferPointer { pointer in
                ff_tool_end(tool, pointer.baseAddress, pointer.count, &written, &selection)
            }
            guard status == FfCode.ok else { throw Self.mapStatus(status) }
            bytes = Array(buffer.prefix(written))
        } else if status != FfCode.ok {
            throw Self.mapStatus(status)
        }
        self.tool = nil
        return ToolEndResult(
            canonicalBytes: bytes,
            selection: Self.selectionSummary(selection)
        )
    }

    func cancel() {
        if let tool {
            ff_tool_cancel(tool)
            self.tool = nil
        }
    }

    func geometry() -> ToolPreview? {
        guard let tool else { return nil }
        var view = FfGeometryView()
        guard ff_tool_geometry(tool, &view) == FfCode.ok else { return nil }
        return nil
    }

    private static func selectionSummary(_ selection: FfSelection) -> SelectionSummary? {
        let count = Int(selection.id_count)
        guard count > 0, count <= 256 else { return nil }
        let ids: [ObjIdRef] = withUnsafePointer(to: selection.ids) { pointer in
            pointer.withMemoryRebound(to: FfObjId.self, capacity: count) { base in
                UnsafeBufferPointer(start: base, count: count).map { value in
                    ObjIdRef(actor: value.actor, counter: value.counter)
                }
            }
        }
        let bounds = RectRef(
            x: selection.bounds_world.0,
            y: selection.bounds_world.1,
            w: selection.bounds_world.2,
            h: selection.bounds_world.3
        )
        return SelectionSummary(ids: ids, bounds: bounds)
    }

    private static func mapStatus(_ status: Int32) -> SlotError {
        switch status {
        case 1: .denied
        case 2: .invalidInput
        case 4: .limit
        case 10: .trap
        default: .internalError
        }
    }
}
