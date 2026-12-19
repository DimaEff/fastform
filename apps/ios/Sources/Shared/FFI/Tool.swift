import Foundation

/// Selection-tool session over `ff_tool_*` (`design/48 §1.5`, `§4.4`).
///
/// `begin` borrows the document for the whole session; `update` returns a
/// copied preview (the `FfToolPreview` borrow is valid only until the next
/// call); `end` returns the neutral `FfSelection` snapshot and consumes the
/// handle. None of these calls mutates the document.
protocol SelectionToolSession: AnyObject {
    var sessionActive: Bool { get }
    func begin(mode: SelectionMode, tolerance: Float) throws
    func update(samples: [SlotSample]) throws -> SelectionPreview
    func end() throws -> SelectionSummary
    func cancel()
}

/// Production `SelectionToolSession` directly over `ff_tool_*`.
///
/// Handles and the single-selection transform come from `FfSelection` at
/// `ff_tool_end`; the selection never produces a `ChangeSet`.
final class CFFSelectionSession: SelectionToolSession {
    private static let invalidArgument: Int32 = 2
    private static let protocolViolation: Int32 = 13

    private let doc: OpaquePointer
    private var tool: OpaquePointer?
    /// `ff_tool_update` keeps this output pointer until the next update, end
    /// or cancel writes the invalidated preview back into it; the storage
    /// therefore has to survive past the `update` call.
    private var previewStorage = FfToolPreview()

    init(doc: OpaquePointer) {
        self.doc = doc
    }

    deinit {
        if let tool {
            ff_tool_cancel(tool)
        }
    }

    var sessionActive: Bool { tool != nil }

    func begin(mode: SelectionMode, tolerance: Float) throws {
        guard tool == nil else {
            throw FastFormError(operation: "ff_tool_begin", status: Self.protocolViolation)
        }
        var params = FfToolParams()
        params.selection_mode = mode.rawValue
        params.eraser_mode = 0
        params.tolerance = tolerance
        params.reserved = 0
        var out: OpaquePointer?
        let status = ff_tool_begin(doc, FF_TOOL_SELECTION, &params, &out)
        guard status == FfCode.ok, let out else {
            throw FastFormError(operation: "ff_tool_begin", status: status)
        }
        tool = out
    }

    func update(samples: [SlotSample]) throws -> SelectionPreview {
        guard let tool else {
            throw FastFormError(
                operation: "ff_tool_update",
                status: Self.invalidArgument
            )
        }
        let raw = samples.map { sample -> FfSample in
            var value = FfSample()
            value.x = sample.x
            value.y = sample.y
            value.pressure = sample.pressure
            value.tilt_x = sample.tiltX
            value.tilt_y = sample.tiltY
            value._reserved = 0
            value.t_micros = sample.tMicros
            return value
        }
        var preview = FfToolPreview()
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_tool_update(tool, buffer.baseAddress, buffer.count, &previewStorage)
        }
        preview = previewStorage
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_tool_update", status: status)
        }
        guard preview.valid == 1 else { return .empty }
        var path: [SlotSample] = []
        if preview.path_count > 0, let pointer = preview.path {
            path = UnsafeBufferPointer(start: pointer, count: preview.path_count).map { value in
                SlotSample(
                    x: value.x,
                    y: value.y,
                    pressure: value.pressure,
                    tiltX: value.tilt_x,
                    tiltY: value.tilt_y,
                    tMicros: value.t_micros
                )
            }
        }
        var hits: [ObjIdRef] = []
        if preview.hit_count > 0, let pointer = preview.hit_ids {
            hits = UnsafeBufferPointer(start: pointer, count: preview.hit_count).map { value in
                ObjIdRef(actor: value.actor, counter: value.counter)
            }
        }
        return SelectionPreview(path: path, hits: hits)
    }

    func end() throws -> SelectionSummary {
        guard let tool else {
            throw FastFormError(operation: "ff_tool_end", status: Self.invalidArgument)
        }
        let raw = UnsafeMutableRawPointer.allocate(
            byteCount: MemoryLayout<FfSelection>.size,
            alignment: MemoryLayout<FfSelection>.alignment
        )
        defer { raw.deallocate() }
        var written = 0
        let selection = raw.assumingMemoryBound(to: FfSelection.self)
        let status = ff_tool_end(tool, nil, 0, &written, selection)
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_tool_end", status: status)
        }
        self.tool = nil
        return FfiMapping.selectionSummary(UnsafePointer(selection))
    }

    func cancel() {
        if let tool {
            ff_tool_cancel(tool)
            self.tool = nil
        }
    }
}
