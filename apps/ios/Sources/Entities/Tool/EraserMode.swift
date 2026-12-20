import Foundation

/// The host-owned eraser mode (`design/48 §4.3`, `design/50 §5.1`, `§10.3`).
///
/// M5 adds the pixel modes: `Object` deletes whole strokes, `Split` cuts the
/// center line and `Mask` removes covered samples. Wire values are frozen:
/// `0` object, `1` split, `2` mask.
enum EraserMode: UInt32, CaseIterable, Equatable, Hashable, Sendable {
    /// Whole-object/stroke deletion (`EraseOp::Delete`).
    case object = 0
    /// Pixel split at path intersections (`0 -> 1`).
    case split = 1
    /// Pixel mask of covered samples (`0 -> 2`).
    case mask = 2

    /// `FfToolParamsV2.eraser_mode` wire value.
    var wireValue: UInt32 { rawValue }

    /// True for the object/stroke-level mode.
    var isObjectLevel: Bool { self == .object }

    /// Pixel eraser modes are available in M5.
    static let supportsPixelMask = true
    static let supportsSplit = true
    static let pixelModesAvailable = true
    static let m4Mode: EraserMode = .object
}

/// Which input modality touches the eraser (`design/48 §2.10`).
enum EraserInputKind: Equatable, Hashable, Sendable {
    case pencil
    case finger
}

/// The eraser behavior for one input (`design/48 §2.10`, `§4.3`).
enum EraserGesture: Equatable, Hashable, Sendable {
    /// Pencil contact + move erases objects.
    case erase
    /// Finger long press opens the object context menu, never a mutation.
    case contextMenu
    /// Finger navigation or another non-erasing touch.
    case navigate
}

extension EraserMode {
    /// Pencil contact + move erases; finger long press opens the context
    /// menu; finger navigation and Pencil long press never mutate.
    static func gesture(kind: EraserInputKind, isLongPress: Bool) -> EraserGesture {
        switch (kind, isLongPress) {
        case (.pencil, false):
            return .erase
        case (.finger, true):
            return .contextMenu
        case (.pencil, true), (.finger, false):
            return .navigate
        }
    }
}

/// Borrowed per-frame eraser preview: the hit ids `ff_tool_update`
/// highlights. It never mutates the document.
struct EraserPreview: Equatable, Sendable {
    var hitIDs: [ObjIdRef]

    init(hitIDs: [ObjIdRef] = []) {
        self.hitIDs = hitIDs
    }

    static let empty = EraserPreview()

    var isEmpty: Bool { hitIDs.isEmpty }
    var count: Int { hitIDs.count }
}

/// Result of ending one eraser gesture: the host committed the canonical
/// ChangeSet produced by `ff_tool_end` when `applied` is true.
struct EraserCommit: Equatable, Sendable {
    var applied: Bool
    var generation: UInt64
    var hitIDs: [ObjIdRef]

    static let empty = EraserCommit()

    init(
        applied: Bool = false,
        generation: UInt64 = 0,
        hitIDs: [ObjIdRef] = []
    ) {
        self.applied = applied
        self.generation = generation
        self.hitIDs = hitIDs
    }
}

/// A context-menu request from a finger long press; opening the menu never
/// edits the document.
struct ContextMenuRequest: Equatable, Sendable {
    var point: PointRef

    init(point: PointRef) {
        self.point = point
    }
}

/// An eraser failure mapped to the stable `ff_status_key` and error dialog.
struct EraserFailure: Equatable, Sendable {
    var operation: String
    var status: Int32?
    var key: String
    var dialog: DialogId

    init(operation: String, status: Int32?, key: String, dialog: DialogId) {
        self.operation = operation
        self.status = status
        self.key = key
        self.dialog = dialog
    }
}

/// Errors surfaced by the eraser presenter, preserving the FFI status key.
enum EraserError: Error, Equatable, Sendable {
    case ffi(operation: String, status: Int32, key: String)
    case internalFailure(operation: String)

    var failure: EraserFailure {
        switch self {
        case .ffi(let operation, let status, let key):
            return EraserFailure(
                operation: operation,
                status: status,
                key: key,
                dialog: .error
            )
        case .internalFailure(let operation):
            return EraserFailure(
                operation: operation,
                status: nil,
                key: "error.internal",
                dialog: .error
            )
        }
    }
}

/// The boundary `CanvasPresenter` drives for eraser gestures (`plan/59`
/// Task 16). `EraserPresenter` in `Features/Tools` implements it;
/// `Features/Drawing` depends only on this Entities protocol.
protocol EraserControlling: AnyObject {
    var mode: EraserMode { get }
    var isSessionActive: Bool { get }
    var preview: EraserPreview { get }
    var isUndoRedoDisabled: Bool { get }
    var lastFailure: EraserFailure? { get }

    func begin(at point: PointRef, inputKind: EraserInputKind) throws
    @discardableResult
    func update(samples: [SlotSample]) throws -> EraserPreview
    @discardableResult
    func end() throws -> EraserCommit
    func cancel()
    func fingerLongPress(at point: PointRef) -> ContextMenuRequest?
    func failure(from error: Error, operation: String) -> EraserFailure
}
