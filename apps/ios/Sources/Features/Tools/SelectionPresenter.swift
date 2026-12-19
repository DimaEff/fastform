import Foundation

/// Drives the T0 selection tool session and selection edit commands
/// (`plan/59` Task 15, `design/48 §2.4`, `§2.10`, `§4.4`).
///
/// The presenter owns the visible segmented mode (Pencil defaults to Lasso,
/// finger to Tap), feeds `ff_tool_*` through `SelectionToolSession`, converts
/// the end result into a normalized `SelectionModel`, and commits each edit
/// through `DocumentEditing` (one `ChangeSet`, one undo step per gesture).
/// Previews never mutate the document; destructive delete asks for
/// confirmation first, and every failure is mapped to a dialog key.
final class SelectionPresenter: SelectionControlling {
    /// Tap hit tolerance in points (`design/48 §2.4`: 8 pt).
    static let hitTolerance: Float = 8

    private let tool: SelectionToolSession
    private let editing: DocumentEditing
    private let parentLookup: (ObjIdRef) -> ObjIdRef?

    private(set) var selection: SelectionModel = .empty
    private(set) var mode: SelectionMode
    private(set) var preview: SelectionPreview = .empty
    private(set) var pendingDelete: [ObjIdRef]?
    private(set) var inputKind: SelectionInputKind
    private var manualMode: Bool

    init(
        tool: SelectionToolSession,
        editing: DocumentEditing,
        inputKind: SelectionInputKind = .finger,
        parentLookup: @escaping (ObjIdRef) -> ObjIdRef? = { _ in nil }
    ) {
        self.tool = tool
        self.editing = editing
        self.inputKind = inputKind
        self.parentLookup = parentLookup
        self.mode = Self.defaultMode(for: inputKind)
        self.manualMode = false
    }

    // MARK: - Mode

    /// Pencil defaults to Lasso; finger defaults to Tap (`design/48 §2.4`).
    static func defaultMode(for input: SelectionInputKind) -> SelectionMode {
        switch input {
        case .pencil: .lasso
        case .finger: .tap
        }
    }

    func selectMode(_ mode: SelectionMode) {
        self.mode = mode
        manualMode = true
    }

    func updateInputKind(_ kind: SelectionInputKind) {
        inputKind = kind
        if !manualMode {
            mode = Self.defaultMode(for: kind)
        }
    }

    /// The visible segmented Tap/Marquee/Lasso control in tool options.
    static func modeNode(mode: SelectionMode) -> UiNode {
        let options = SelectionMode.allCases.map { value -> SegmentedOption in
            let id: String
            switch value {
            case .tap: id = "selection.mode.tap"
            case .marquee: id = "selection.mode.marquee"
            case .lasso: id = "selection.mode.lasso"
            }
            return SegmentedOption(
                id: id,
                labelKey: value.labelKey,
                value: .string(id)
            )
        }
        return UiNode(
            id: "tool-options.selection-mode",
            slot: .overlay,
            content: .leaf(Leaf(
                kind: .segmented,
                fields: .segmented(options: options, valueRef: "selection.mode"),
                style: StyleRef()
            )),
            a11y: A11yNode(
                labelKey: "selection.mode",
                role: .adjustable,
                traits: [.selected]
            )
        )
    }

    // MARK: - Tool session

    func begin(at point: PointRef, inputKind: SelectionInputKind? = nil) throws {
        if let inputKind {
            updateInputKind(inputKind)
        }
        do {
            try tool.begin(mode: mode, tolerance: Self.hitTolerance)
            let initial = SlotSample(
                x: point.x,
                y: point.y,
                pressure: 1,
                tiltX: 0,
                tiltY: 0,
                tMicros: 0
            )
            preview = try tool.update(samples: [initial])
        } catch {
            tool.cancel()
            preview = .empty
            throw Self.map(error, operation: "ff_tool_begin")
        }
    }

    @discardableResult
    func update(samples: [SlotSample]) throws -> SelectionPreview {
        do {
            let next = try tool.update(samples: samples)
            preview = next
            return next
        } catch {
            tool.cancel()
            preview = .empty
            throw Self.map(error, operation: "ff_tool_update")
        }
    }

    @discardableResult
    func end() throws -> SelectionModel {
        do {
            let summary = try tool.end()
            let rawModel = SelectionModel(summary: summary)
            let model = rawModel.normalized(parentOf: parentLookup)
            selection = model
            preview = .empty
            return model
        } catch {
            preview = .empty
            throw Self.map(error, operation: "ff_tool_end")
        }
    }

    func cancel() {
        tool.cancel()
        preview = .empty
    }

    // MARK: - Selection normalization

    /// Normalizes a candidate selection (dedupe, parent wins over child).
    func normalize(_ ids: [ObjIdRef]) -> [ObjIdRef] {
        SelectionModel.normalize(ids: ids, parentOf: parentLookup)
    }

    // MARK: - Transform gestures

    /// Commits one accumulated gesture delta as a single semantic transform.
    /// Nothing is applied while the gesture is in progress; calling this once
    /// at gesture end produces one `ChangeSet` and one undo entry.
    func commitTransform(
        _ delta: TransformDelta,
        for model: SelectionModel? = nil
    ) -> SelectionEditOutcome {
        let ids = normalize((model ?? selection).ids)
        guard !ids.isEmpty, !delta.isIdentity else { return .ignored }
        let outcome = apply(
            .transform(delta.intent(ids: ids)),
            operation: "ff_edit_transform"
        )
        if case .applied = outcome {
            var updated = model ?? selection
            updated.ids = ids
            selection = updated
        }
        return outcome
    }

    // MARK: - Structure commands

    func group(_ ids: [ObjIdRef]? = nil) -> SelectionEditOutcome {
        let normalized = normalize(ids ?? selection.ids)
        guard !normalized.isEmpty else { return .ignored }
        let outcome = apply(.group(normalized), operation: "ff_edit_group")
        if case .applied(let receipt) = outcome {
            selection = SelectionModel(ids: receipt.ids)
        }
        return outcome
    }

    func ungroup(_ id: ObjIdRef? = nil) -> SelectionEditOutcome {
        guard let target = id ?? selection.ids.first else { return .ignored }
        let outcome = apply(.ungroup(target), operation: "ff_edit_ungroup")
        if case .applied = outcome {
            selection = .empty
        }
        return outcome
    }

    func arrange(
        _ op: ArrangeIntent,
        ids: [ObjIdRef]? = nil
    ) -> SelectionEditOutcome {
        let normalized = normalize(ids ?? selection.ids)
        guard !normalized.isEmpty else { return .ignored }
        return apply(.reorder(normalized, op), operation: "ff_edit_reorder")
    }

    // MARK: - Destructive delete

    /// Asks for confirmation before any deletion; the document is untouched
    /// until `confirmDelete()`.
    func requestDelete(ids: [ObjIdRef]? = nil) -> SelectionEditOutcome {
        let normalized = normalize(ids ?? selection.ids)
        guard !normalized.isEmpty else { return .ignored }
        pendingDelete = normalized
        return .confirmationRequired(.confirm)
    }

    func cancelDelete() {
        pendingDelete = nil
    }

    func confirmDelete() -> SelectionEditOutcome {
        guard let pending = pendingDelete else { return .ignored }
        pendingDelete = nil
        let outcome = apply(.delete(pending), operation: "ff_edit_delete")
        if case .applied = outcome {
            selection = .empty
        }
        return outcome
    }

    // MARK: - Errors

    private func apply(
        _ intent: EditIntent,
        operation: String
    ) -> SelectionEditOutcome {
        do {
            let receipt = try editing.apply(intent)
            return .applied(receipt)
        } catch {
            return .failed(Self.failure(from: error, operation: operation))
        }
    }

    /// Maps an FFI `FastFormError` (which already carries `ff_status_key`)
    /// onto the dialog failure model.
    static func failure(from error: Error, operation: String = "selection") -> SelectionFailure {
        if let ffi = error as? FastFormError {
            return SelectionFailure(
                operation: ffi.operation,
                status: ffi.status,
                key: ffi.key,
                dialog: dialog(for: ffi.status)
            )
        }
        return SelectionFailure.from(error, operation: operation)
    }

    /// Maps a numeric status to the host dialog; selection errors open the
    /// error dialog rather than failing silently.
    static func dialog(for status: Int32) -> DialogId {
        _ = status
        return .error
    }

    private static func map(_ error: Error, operation: String) -> SelectionError {
        if let selectionError = error as? SelectionError {
            return selectionError
        }
        if let ffi = error as? FastFormError {
            return .ffi(operation: ffi.operation, status: ffi.status, key: ffi.key)
        }
        return .internalFailure(operation: operation)
    }
}

/// Closed host commands that change the visible selection mode.
extension SelectionPresenter {
    @discardableResult
    func handleModeCommand(_ command: CommandId) -> Bool {
        guard let mode = SelectionMode(command: command) else { return false }
        selectMode(mode)
        return true
    }
}
