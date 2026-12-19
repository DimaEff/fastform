/// Selection gesture modes (`design/48 §2.4`, `§4.4`, `design/49 §4`).
enum SelectionMode: UInt32, CaseIterable, Equatable, Hashable, Sendable {
    case tap = 0
    case marquee = 1
    case lasso = 2

    /// Localized label key of the visible segmented control.
    var labelKey: I18nKey {
        switch self {
        case .tap: "selection.mode.tap"
        case .marquee: "selection.mode.marquee"
        case .lasso: "selection.mode.lasso"
        }
    }

    /// The closed host command that selects this mode.
    var command: CommandId {
        switch self {
        case .tap: .selectionModeTap
        case .marquee: .selectionModeMarquee
        case .lasso: .selectionModeLasso
        }
    }

    init?(command: CommandId) {
        switch command {
        case .selectionModeTap: self = .tap
        case .selectionModeMarquee: self = .marquee
        case .selectionModeLasso: self = .lasso
        default: return nil
        }
    }
}

/// The input source whose default selection mode applies
/// (`design/48 §2.4`: Pencil = Lasso, finger = Tap).
enum SelectionInputKind: Equatable, Hashable, Sendable {
    case pencil
    case finger
}

/// One handle position in the neutral selection snapshot (`FfSelection`).
struct SelectionHandleSummary: Equatable, Hashable, Sendable {
    /// Raw `FfHandleKind` (`0` N … `7` NW).
    var kind: UInt32
    var position: PointRef

    init(kind: UInt32, position: PointRef) {
        self.kind = kind
        self.position = position
    }
}

/// A neutral snapshot of the current selection for presenters and slot state.
struct SelectionSummary: Equatable, Hashable, Sendable {
    var ids: [ObjIdRef]
    var bounds: RectRef?
    /// OBB (single) or AABB (multi) handles from `ff_tool_end`.
    var handles: [SelectionHandleSummary]
    /// `Mat2x3` `[a, b, tx, c, d, ty]` for a single selection; empty otherwise.
    var transform: [Float]

    static let empty = SelectionSummary()

    init(
        ids: [ObjIdRef] = [],
        bounds: RectRef? = nil,
        handles: [SelectionHandleSummary] = [],
        transform: [Float] = []
    ) {
        self.ids = ids
        self.bounds = bounds
        self.handles = handles
        self.transform = transform
    }

    var count: Int { ids.count }

    var isEmpty: Bool { ids.isEmpty }

    var isSingle: Bool { ids.count == 1 }

    var isMulti: Bool { ids.count > 1 }

    var selected: Bool { !ids.isEmpty }
}

/// Borrowed per-frame selection preview copied from the tool preview view before the
/// next `update`/`end`/`cancel`. It never mutates the document.
struct SelectionPreview: Equatable, Sendable {
    var path: [SlotSample]
    var hits: [ObjIdRef]

    init(path: [SlotSample] = [], hits: [ObjIdRef] = []) {
        self.path = path
        self.hits = hits
    }

    static let empty = SelectionPreview()

    var count: Int { hits.count }

    var isEmpty: Bool { path.isEmpty && hits.isEmpty }
}

/// A selection failure mapped to the stable status key and error dialog.
struct SelectionFailure: Equatable, Sendable {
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

    /// Maps any boundary error to the error dialog; `ff_status_key` already
    /// turned the numeric status into a localized key.
    static func from(_ error: Error, operation: String = "selection") -> SelectionFailure {
        if let selectionError = error as? SelectionError {
            return selectionError.failure
        }
        if let failure = error as? SelectionFailure {
            return failure
        }
        return SelectionFailure(
            operation: operation,
            status: nil,
            key: "error.internal",
            dialog: .error
        )
    }
}

/// Errors thrown by the selection session/presenter; the numeric FFI status
/// and its `ff_status_key` are preserved for the dialog.
enum SelectionError: Error, Equatable, Sendable {
    case ffi(operation: String, status: Int32, key: String)
    case internalFailure(operation: String)

    var failure: SelectionFailure {
        switch self {
        case .ffi(let operation, let status, let key):
            return SelectionFailure(
                operation: operation,
                status: status,
                key: key,
                dialog: .error
            )
        case .internalFailure(let operation):
            return SelectionFailure(
                operation: operation,
                status: nil,
                key: "error.internal",
                dialog: .error
            )
        }
    }
}

/// Outcome of one selection edit command. Destructive delete returns
/// `.confirmationRequired(.confirm)` before any mutation.
enum SelectionEditOutcome: Equatable, Sendable {
    case applied(EditReceipt)
    case confirmationRequired(DialogId)
    case failed(SelectionFailure)
    case ignored

    var receipt: EditReceipt? {
        if case .applied(let receipt) = self { return receipt }
        return nil
    }

    var dialog: DialogId? {
        switch self {
        case .confirmationRequired(let dialog): return dialog
        case .failed(let failure): return failure.dialog
        default: return nil
        }
    }
}
