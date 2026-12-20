import Foundation

/// Eraser-tool session over `ff_tool_*` (`design/48 §1.5`, `§4.3`).
///
/// `begin` borrows the document for the whole gesture; `update` returns the
/// copied hit ids of the borrowed `FfToolPreview` without mutating the
/// document; `end` performs the `ff_tool_end` size query/retry, commits the
/// returned canonical ChangeSet through the host apply path, and consumes the
/// handle; `cancel` discards without change. M4 sends only `eraser_mode = 0`
/// (object/stroke-level).
protocol EraserToolSession: AnyObject {
    var sessionActive: Bool { get }
    func begin(eraserMode: UInt32, tolerance: Float) throws
    /// M5 tool ABI v2: pixel modes carry `radius` and hard-erase `strength`.
    func begin(
        eraserMode: UInt32,
        radius: Float,
        strength: Float,
        tolerance: Float
    ) throws
    func update(samples: [SlotSample]) throws -> [ObjIdRef]
    func end() throws -> (applied: Bool, generation: UInt64)
    func cancel()
}

extension EraserToolSession {
    /// Default for M4 test doubles: delegates to the v1 begin signature.
    func begin(
        eraserMode: UInt32,
        radius: Float,
        strength: Float,
        tolerance: Float
    ) throws {
        _ = (radius, strength)
        try begin(eraserMode: eraserMode, tolerance: tolerance)
    }
}

/// Production `EraserToolSession` over the Rust T0 `ff_tool_*` C ABI.
///
/// The document stays borrowed until `ff_tool_end` consumes the handle or
/// `ff_tool_cancel` discards it; the returned ChangeSet is applied only after
/// the session ends, through `FastForm.apply` (the host path).
final class CFFEraserSession: EraserToolSession {
    private static let invalidArgument: Int32 = 2
    private static let protocolViolation: Int32 = 13

    private let bridge: FastForm
    private var tool: OpaquePointer?
    /// `ff_tool_update` keeps this output pointer until the next update, end
    /// or cancel writes the invalidated preview back into it; the storage
    /// therefore has to survive past the `update` call.
    private var previewStorage = FfToolPreview()

    init(bridge: FastForm) {
        self.bridge = bridge
    }

    deinit {
        if let tool {
            ff_tool_cancel(tool)
        }
    }

    var sessionActive: Bool { tool != nil }

    func begin(eraserMode: UInt32, tolerance: Float) throws {
        if eraserMode == 0 {
            try begin(
                eraserMode: 0,
                radius: 0,
                strength: 0,
                tolerance: tolerance
            )
        } else {
            try begin(
                eraserMode: eraserMode,
                radius: 0,
                strength: 1,
                tolerance: 0
            )
        }
    }

    func begin(
        eraserMode: UInt32,
        radius: Float,
        strength: Float,
        tolerance: Float
    ) throws {
        guard tool == nil else {
            throw FastFormError(operation: "ff_tool_begin_v2", status: Self.protocolViolation)
        }
        guard let doc = bridge.doc else {
            throw FastFormError(operation: "ff_tool_begin_v2", status: FfCode.poisoned)
        }
        var params = FfToolParamsV2()
        params.struct_version = 1
        params.selection_mode = 0
        params.eraser_mode = eraserMode
        params.eraser_strength = strength
        params.eraser_radius = radius
        params.tolerance = tolerance
        params.reserved = (0, 0)
        var out: OpaquePointer?
        let status = ff_tool_begin_v2(doc, FF_TOOL_ERASER, &params, &out)
        guard status == FfCode.ok, let out else {
            throw FastFormError(operation: "ff_tool_begin_v2", status: status)
        }
        tool = out
    }

    func update(samples: [SlotSample]) throws -> [ObjIdRef] {
        guard let tool else {
            throw FastFormError(operation: "ff_tool_update", status: Self.invalidArgument)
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
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_tool_update(tool, buffer.baseAddress, buffer.count, &previewStorage)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_tool_update", status: status)
        }
        let preview = previewStorage
        guard preview.valid == 1,
              preview.hit_count > 0,
              let pointer = preview.hit_ids else {
            return []
        }
        return UnsafeBufferPointer(start: pointer, count: preview.hit_count).map { value in
            ObjIdRef(actor: value.actor, counter: value.counter)
        }
    }

    func end() throws -> (applied: Bool, generation: UInt64) {
        guard let tool else {
            throw FastFormError(operation: "ff_tool_end", status: Self.invalidArgument)
        }
        var needed = 0
        var status = ff_tool_end(tool, nil, 0, &needed, nil)
        guard status == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_tool_end", status: status)
        }
        var bytes = [UInt8](repeating: 0, count: needed)
        var written = 0
        status = bytes.withUnsafeMutableBufferPointer { buffer in
            ff_tool_end(tool, buffer.baseAddress, buffer.count, &written, nil)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_tool_end", status: status)
        }
        self.tool = nil
        let before = bridge.generation
        try bridge.apply(Array(bytes.prefix(written)))
        return (bridge.generation != before, bridge.generation)
    }

    func cancel() {
        if let tool {
            ff_tool_cancel(tool)
            self.tool = nil
        }
    }
}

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
