import Foundation

/// Drives the T0 eraser session and its preview highlights (`plan/59`
/// Task 16, `design/48 §4.3`, `§2.10`, `§2.12`).
///
/// M4 erases whole objects/strokes only (`EraserMode.object`): a Pencil
/// contact + move opens one `ff_tool_*` session, `ff_tool_update` highlights
/// the hit ids without touching the document, and `ff_tool_end` commits the
/// single `EraseOp::Delete` ChangeSet through the host apply path. Pencil
/// double-tap switching and finger long-press context menus never mutate the
/// document. Failures preserve `ff_status_key` for the localized dialog.
final class EraserPresenter: EraserControlling {
    /// Hit tolerance in points (`design/48 §4.3`).
    static let hitTolerance: Float = 8
    static let defaultMode: EraserMode = .object
    static let defaultRadius: Float = 8
    static let radiusRange: ClosedRange<Float> = 0.5...128
    static let strength: Float = 1

    private let tool: EraserToolSession

    private(set) var mode: EraserMode
    private(set) var radius: Float
    private(set) var preview: EraserPreview = .empty
    private(set) var isSessionActive: Bool
    private(set) var lastFailure: EraserFailure?

    var isUndoRedoDisabled: Bool { isSessionActive }

    init(
        tool: EraserToolSession,
        mode: EraserMode = .object,
        radius: Float = EraserPresenter.defaultRadius
    ) {
        self.tool = tool
        self.mode = mode
        self.radius = Self.clampRadius(radius)
        self.isSessionActive = tool.sessionActive
    }

    /// Selects Object/Split/Mask; M5 wire values are 0/1/2.
    func setMode(_ mode: EraserMode) {
        guard mode.isObjectLevel || EraserMode.pixelModesAvailable else { return }
        self.mode = mode
    }

    /// Clamps the pixel radius to 0.5...128 pt.
    func setRadius(_ radius: Float) {
        self.radius = Self.clampRadius(radius)
    }

    static func clampRadius(_ radius: Float) -> Float {
        guard radius.isFinite else { return defaultRadius }
        return min(max(radius, radiusRange.lowerBound), radiusRange.upperBound)
    }

    // MARK: - Tool session

    /// Begins one Pencil eraser gesture and seeds the preview with the
    /// contact point. Finger contact never opens an erasing session.
    func begin(at point: PointRef, inputKind: EraserInputKind = .pencil) throws {
        guard EraserMode.gesture(kind: inputKind, isLongPress: false) == .erase else {
            return
        }
        guard !isSessionActive else {
            let ffi = FastFormError(operation: "ff_tool_begin", status: 13)
            let failure = EraserError.ffi(
                operation: ffi.operation,
                status: ffi.status,
                key: ffi.key
            )
            lastFailure = failure.failure
            throw failure
        }
        do {
            if mode.isObjectLevel {
                try tool.begin(
                    eraserMode: mode.wireValue,
                    tolerance: Self.hitTolerance
                )
            } else {
                try tool.begin(
                    eraserMode: mode.wireValue,
                    radius: radius,
                    strength: Self.strength,
                    tolerance: 0
                )
            }
            isSessionActive = true
            lastFailure = nil
            let initial = SlotSample(
                x: point.x,
                y: point.y,
                pressure: 1,
                tiltX: 0,
                tiltY: 0,
                tMicros: 0
            )
            preview = EraserPreview(hitIDs: try tool.update(samples: [initial]))
        } catch {
            tool.cancel()
            isSessionActive = false
            preview = .empty
            let mapped = Self.map(error, operation: "ff_tool_begin")
            lastFailure = mapped.failure
            throw mapped
        }
    }

    /// Sends coalesced samples; the returned preview highlights hit ids and
    /// never mutates the document.
    @discardableResult
    func update(samples: [SlotSample]) throws -> EraserPreview {
        guard isSessionActive else {
            let ffi = FastFormError(operation: "ff_tool_update", status: 2)
            let failure = EraserError.ffi(
                operation: ffi.operation,
                status: ffi.status,
                key: ffi.key
            )
            lastFailure = failure.failure
            throw failure
        }
        do {
            let next = EraserPreview(hitIDs: try tool.update(samples: samples))
            preview = next
            return next
        } catch {
            tool.cancel()
            isSessionActive = false
            preview = .empty
            let mapped = Self.map(error, operation: "ff_tool_update")
            lastFailure = mapped.failure
            throw mapped
        }
    }

    /// Ends the gesture; `ff_tool_end` commits `EraseOp::Delete` through the
    /// host apply path, then the session handle is consumed.
    @discardableResult
    func end() throws -> EraserCommit {
        let hitIDs = preview.hitIDs
        do {
            let result = try tool.end()
            isSessionActive = false
            preview = .empty
            lastFailure = nil
            return EraserCommit(
                applied: result.applied,
                generation: result.generation,
                hitIDs: hitIDs
            )
        } catch {
            tool.cancel()
            isSessionActive = false
            preview = .empty
            let mapped = Self.map(error, operation: "ff_tool_end")
            lastFailure = mapped.failure
            throw mapped
        }
    }

    /// Discards the session without producing a ChangeSet.
    func cancel() {
        tool.cancel()
        isSessionActive = false
        preview = .empty
    }

    // MARK: - Context menu

    /// Finger long press opens the context menu; it never opens an eraser
    /// session and never mutates the document.
    func fingerLongPress(at point: PointRef) -> ContextMenuRequest? {
        guard EraserMode.gesture(kind: .finger, isLongPress: true) == .contextMenu else {
            return nil
        }
        return ContextMenuRequest(point: point)
    }

    // MARK: - Errors

    /// Maps an FFI `FastFormError` (which already carries `ff_status_key`)
    /// onto the dialog failure model.
    func failure(from error: Error, operation: String = "eraser") -> EraserFailure {
        Self.failure(from: error, operation: operation)
    }

    static func failure(from error: Error, operation: String = "eraser") -> EraserFailure {
        if let eraserError = error as? EraserError {
            return eraserError.failure
        }
        if let ffi = error as? FastFormError {
            return EraserFailure(
                operation: ffi.operation,
                status: ffi.status,
                key: ffi.key,
                dialog: .error
            )
        }
        return EraserFailure(
            operation: operation,
            status: nil,
            key: "error.internal",
            dialog: .error
        )
    }

    private static func map(_ error: Error, operation: String) -> EraserError {
        if let eraserError = error as? EraserError {
            return eraserError
        }
        if let ffi = error as? FastFormError {
            return .ffi(operation: ffi.operation, status: ffi.status, key: ffi.key)
        }
        return .internalFailure(operation: operation)
    }
}
