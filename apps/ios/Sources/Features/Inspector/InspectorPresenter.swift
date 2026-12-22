import Combine
import Foundation

/// Adaptivity of the inspector (`design/48 §2.4`, `§2.8`).
enum InspectorPresentation: Equatable, Sendable {
    /// Regular width: 320 pt panel on the right.
    case sidePanel(width: CGFloat)
    /// Compact overlay: 280 pt.
    case overlay(width: CGFloat)
    /// Compact portrait bottom sheet: 280 pt.
    case bottomSheet(width: CGFloat)

    var width: CGFloat {
        switch self {
        case .sidePanel(let width), .overlay(let width), .bottomSheet(let width):
            width
        }
    }

    var isCompact: Bool {
        if case .sidePanel = self { return false }
        return true
    }
}

/// Presenter for the inspector (`design/48 §2.4`, `§3.5`, `design/50 §6.5`,
/// `§10.3`).
///
/// `present(_:)` is the pure `UiState -> UiNode` tree builder. The instance
/// API drives the interactive restyle draft: it reads the selected stroke
/// style through the neutral `StrokeStyleReading` boundary, stages control
/// edits in `UiState.restyleDraft` and emits one `EditIntent.restyle` on
/// release (`commitDraft`). It never calls FFI directly; the production
/// reader/drafting adapter is injected from `Shared/FFI/StrokeStyleAdapter`.
final class InspectorPresenter: ObservableObject {
    /// Restyling a committed stroke is available in M5.
    static let strokeRestyleEnabled = true

    static let sizeMin: Double = 1
    static let sizeMax: Double = 64
    static let sizeStep: Double = 0.5
    static let extraNumberMin: Double = 0
    static let extraNumberMax: Double = 1
    static let extraNumberStep: Double = 0.01

    private var reader: StrokeStyleReading?
    private var drafting: BrushParamsDrafting?

    @Published private(set) var draft: RestyleDraftState?
    private var brush: BrushRef?
    private var initialExtra: [String: ControlValue] = [:]
    private var extraChanged = false
    private var lastSelectionIDs: [ObjIdRef] = []
    private var lastTool: ToolId?

    init(
        reader: StrokeStyleReading? = nil,
        drafting: BrushParamsDrafting? = nil
    ) {
        self.reader = reader
        self.drafting = drafting
    }

    /// Injects the neutral style reader/drafting adapter after the document
    /// bridge exists (screen wiring). `Features/Inspector` never imports FFI.
    func configure(
        reader: StrokeStyleReading?,
        drafting: BrushParamsDrafting? = nil
    ) {
        self.reader = reader
        self.drafting = drafting ?? (reader as? BrushParamsDrafting)
    }

    // MARK: - Layout

    static func presentation(for layout: LayoutContext = .regular) -> InspectorPresentation {
        let width = SlotMetrics().inspectorWidth(for: layout)
        switch layout.sizeClass {
        case .regular:
            return .sidePanel(width: width)
        case .compact:
            // Narrow compact (portrait) docks as a bottom sheet; wider compact
            // (Split View) uses the 280 pt overlay.
            return layout.width >= 600
                ? .overlay(width: width)
                : .bottomSheet(width: width)
        }
    }

    // MARK: - Pure tree

    /// Pure function `UiState -> UiNode`.
    static func present(_ state: UiState) -> UiNode {
        var children: [UiNode] = []
        if state.selection.isEmpty {
            children.append(UiNode(
                id: "inspector.empty",
                slot: .inspectorProperties,
                content: .leaf(Leaf(
                    kind: .text,
                    fields: .text(textKey: "inspector.empty", valueRef: nil),
                    style: StyleRef(type: .caption)
                )),
                a11y: A11yNode(
                    a11yID: A11yID("inspector.empty"),
                    labelKey: "inspector.empty",
                    role: .staticText
                )
            ))
        } else {
            children.append(UiNode(
                id: "inspector.selection",
                slot: .inspectorProperties,
                content: .leaf(Leaf(
                    kind: .text,
                    fields: .text(
                        textKey: "inspector.selection.count",
                        valueRef: "selection.count"
                    ),
                    style: StyleRef(type: .body)
                )),
                a11y: A11yNode(
                    labelKey: "inspector.selection.count",
                    role: .staticText
                )
            ))
            let actions: [UiNode] = [
                actionNode(
                    id: "inspector.group",
                    labelKey: "edit.group",
                    command: .editGroup,
                    enabled: "selection.multi"
                ),
                actionNode(
                    id: "inspector.duplicate",
                    labelKey: "edit.duplicate",
                    command: .editDuplicate,
                    enabled: "selection.nonempty"
                ),
                actionNode(
                    id: "inspector.arrange.forward",
                    labelKey: "edit.arrange.forward",
                    command: .editArrangeForward,
                    enabled: "selection.nonempty"
                ),
                actionNode(
                    id: "inspector.arrange.backward",
                    labelKey: "edit.arrange.backward",
                    command: .editArrangeBackward,
                    enabled: "selection.nonempty"
                ),
                actionNode(
                    id: "inspector.arrange.front",
                    labelKey: "edit.arrange.front",
                    command: .editArrangeFront,
                    enabled: "selection.nonempty"
                ),
                actionNode(
                    id: "inspector.arrange.back",
                    labelKey: "edit.arrange.back",
                    command: .editArrangeBack,
                    enabled: "selection.nonempty"
                ),
                UiNode(
                    id: "inspector.delete",
                    slot: .inspectorContextual,
                    content: .leaf(Leaf(
                        kind: .button,
                        fields: .button(
                            labelKey: "edit.delete",
                            iconId: nil,
                            role: .danger
                        ),
                        style: StyleRef(color: .colorDanger),
                        command: .editDelete,
                        enabled: "selection.nonempty"
                    )),
                    a11y: A11yNode(
                        a11yID: A11yID("inspector.delete"),
                        labelKey: "edit.delete",
                        role: .button
                    )
                ),
            ]
            children.append(UiNode(
                id: "inspector.actions",
                slot: .inspectorContextual,
                content: .stack(axis: .horizontal, gap: .space2, children: actions)
            ))
        }
        if state.selection.isSingle, let styleSection = styleSection(for: state) {
            children.append(styleSection)
        }
        return UiNode(
            id: "inspector.root",
            slot: .inspectorProperties,
            content: .stack(axis: .vertical, gap: .space2, children: children)
        )
    }

    /// One command action button with an explicit accessibility label/role.
    private static func actionNode(
        id: StableID,
        labelKey: I18nKey,
        command: CommandId,
        enabled: ValueRef
    ) -> UiNode {
        UiNode(
            id: id,
            slot: .inspectorContextual,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(labelKey: labelKey, iconId: nil, role: .normal),
                command: command,
                enabled: enabled
            )),
            a11y: A11yNode(
                a11yID: A11yID(id),
                labelKey: labelKey,
                role: .button
            )
        )
    }

    /// Interactive style controls for a single selected stroke
    /// (`design/50 §6.5`, `§10.1`, `state-restyle`).
    private static func styleSection(for state: UiState) -> UiNode? {
        let draftStyle: StrokeStyleDraft
        let extraFields: [String: ControlValue]
        if let draft = state.restyleDraft {
            draftStyle = draft.style
            extraFields = draft.style.extra
        } else if let stroke = state.stroke {
            draftStyle = StrokeStyleDraft(
                size: Float(stroke.size),
                opacity: Float(stroke.opacity),
                color: stroke.color,
                extra: [:],
                enabled: stroke.editable,
                disabledReasonKey: stroke.editable ? nil : "inspector.restyle.readonly"
            )
            extraFields = [:]
        } else {
            return nil
        }

        var children: [UiNode] = []
        children.append(UiNode(
            id: "inspector.style.title",
            slot: .inspectorProperties,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "inspector.style.title", valueRef: nil),
                style: StyleRef(type: .title)
            )),
            a11y: A11yNode(
                a11yID: A11yID("inspector.style.title"),
                labelKey: "inspector.style.title",
                role: .header
            )
        ))
        if let reason = draftStyle.disabledReasonKey {
            children.append(UiNode(
                id: "inspector.style.reason",
                slot: .inspectorProperties,
                content: .leaf(Leaf(
                    kind: .text,
                    fields: .text(textKey: reason, valueRef: nil),
                    style: StyleRef(type: .caption)
                )),
                a11y: A11yNode(
                    a11yID: A11yID("inspector.style.reason"),
                    labelKey: reason,
                    role: .staticText
                )
            ))
        }
        children.append(controlNode(
            id: "inspector.style.size",
            leaf: Leaf(
                kind: .slider,
                fields: .slider(
                    labelKey: "inspector.style.size",
                    valueRef: "inspector.style.size",
                    min: sizeMin,
                    max: sizeMax,
                    step: sizeStep
                ),
                enabled: "inspector.style.editable"
            ),
            labelKey: "inspector.style.size",
            role: .slider
        ))
        children.append(controlNode(
            id: "inspector.style.opacity",
            leaf: Leaf(
                kind: .slider,
                fields: .slider(
                    labelKey: "inspector.style.opacity",
                    valueRef: "inspector.style.opacity",
                    min: 0,
                    max: 100,
                    step: 1
                ),
                enabled: "inspector.style.editable"
            ),
            labelKey: "inspector.style.opacity",
            role: .slider
        ))
        children.append(controlNode(
            id: "inspector.style.color",
            leaf: Leaf(
                kind: .colorSwatch,
                fields: .colorSwatch(labelKey: "inspector.style.color", valueRef: "inspector.style.color"),
                style: StyleRef(color: .colorAccent),
                enabled: "inspector.style.editable"
            ),
            labelKey: "inspector.style.color",
            role: .adjustable
        ))
        for key in extraFields.keys.sorted() {
            let value = extraFields[key]
            let ref = "inspector.style.extra.\(key)"
            let labelKey = "inspector.style.extra.\(key)"
            let leaf: Leaf
            switch value {
            case .some(.bool):
                leaf = Leaf(
                    kind: .toggle,
                    fields: .toggle(labelKey: labelKey, valueRef: ref),
                    enabled: "inspector.style.editable"
                )
            case .some(.integer):
                leaf = Leaf(
                    kind: .slider,
                    fields: .slider(
                        labelKey: labelKey,
                        valueRef: ref,
                        min: 2,
                        max: 8,
                        step: 1
                    ),
                    enabled: "inspector.style.editable"
                )
            case .some(.string(let text)):
                leaf = Leaf(
                    kind: .segmented,
                    fields: .segmented(
                        options: [
                            SegmentedOption(
                                id: "\(ref).value",
                                labelKey: labelKey,
                                value: .string(text)
                            )
                        ],
                        valueRef: ref
                    ),
                    enabled: "inspector.style.editable"
                )
            default:
                leaf = Leaf(
                    kind: .slider,
                    fields: .slider(
                        labelKey: labelKey,
                        valueRef: ref,
                        min: extraNumberMin,
                        max: extraNumberMax,
                        step: extraNumberStep
                    ),
                    enabled: "inspector.style.editable"
                )
            }
            children.append(controlNode(
                id: ref,
                leaf: leaf,
                labelKey: labelKey,
                role: leaf.kind == .toggle ? .switchButton : .slider
            ))
        }
        return UiNode(
            id: "inspector.style",
            slot: .inspectorProperties,
            content: .stack(axis: .vertical, gap: .space1, children: children)
        )
    }

    private static func controlNode(
        id: StableID,
        leaf: Leaf,
        labelKey: I18nKey,
        role: A11yRole
    ) -> UiNode {
        UiNode(
            id: id,
            slot: .inspectorProperties,
            content: .leaf(leaf),
            a11y: A11yNode(
                a11yID: A11yID(id),
                labelKey: labelKey,
                role: role
            )
        )
    }

    // MARK: - Interactive draft

    /// Clears the draft and remembers the new selection/tool. Changing the
    /// selection or the active tool drops the staged values.
    func selectionChanged(ids: [ObjIdRef], tool: ToolId) {
        if ids != lastSelectionIDs || tool != lastTool {
            resetDraft()
        }
        lastSelectionIDs = ids
        lastTool = tool
    }

    func resetDraft() {
        draft = nil
        brush = nil
        initialExtra = [:]
        extraChanged = false
    }

    /// Seeds the draft from `StrokeStyleReading` for the selected ids. Mixed
    /// brushes, non-strokes, read-only and missing brushes become disabled
    /// drafts with their reason key.
    @discardableResult
    func updateSelection(
        ids: [ObjIdRef],
        tool: ToolId,
        brush: BrushRef? = nil,
        readOnly: Bool = false
    ) throws -> RestyleDraftState? {
        selectionChanged(ids: ids, tool: tool)
        guard !ids.isEmpty else {
            resetDraft()
            return nil
        }
        if readOnly {
            return makeDisabledDraft(ids: ids, reason: "inspector.restyle.readonly")
        }
        guard let reader else {
            resetDraft()
            return nil
        }
        let result = try reader.readStrokeStyle(ids)
        switch result {
        case .mixed:
            return makeDisabledDraft(ids: ids, reason: "inspector.restyle.mixed")
        case .unsupported:
            return makeDisabledDraft(ids: ids, reason: "inspector.restyle.nonstroke")
        case .single(let info):
            let style = StrokeStyleDraft(
                size: info.size,
                opacity: info.opacity,
                color: info.color,
                extra: info.extraFields,
                enabled: info.enabled,
                disabledReasonKey: info.disabledReasonKey
            )
            let state = RestyleDraftState(style: style, targetIds: ids)
            draft = state
            self.brush = brush
            initialExtra = info.extraFields
            extraChanged = false
            return state
        }
    }

    private func makeDisabledDraft(ids: [ObjIdRef], reason: I18nKey) -> RestyleDraftState {
        let style = StrokeStyleDraft(
            size: 0,
            opacity: 1,
            color: 0,
            extra: [:],
            enabled: false,
            disabledReasonKey: reason
        )
        let state = RestyleDraftState(style: style, targetIds: ids)
        draft = state
        brush = nil
        initialExtra = [:]
        extraChanged = false
        return state
    }

    /// Applies one interactive control value to the staged draft only; the
    /// document is never touched until `commitDraft()`.
    @discardableResult
    func applyControl(ref: ValueRef, value: ControlValue) -> Bool {
        guard var current = draft, current.style.enabled else { return false }
        switch ref {
        case "inspector.style.size":
            guard let size = Self.numeric(value) else { return false }
            guard size.isFinite, size > 0, size <= 1024 else { return false }
            current.style.size = Float(size)
        case "inspector.style.opacity":
            guard let percent = Self.numeric(value) else { return false }
            guard percent.isFinite, percent >= 0, percent <= 100 else { return false }
            current.style.opacity = Float(percent / 100)
        case "inspector.style.color":
            guard let color = Self.colorValue(value) else { return false }
            current.style.color = color
        default:
            let prefix = "inspector.style.extra."
            guard ref.hasPrefix(prefix) else { return false }
            let key = String(ref.dropFirst(prefix.count))
            guard !key.isEmpty else { return false }
            current.style.extra[key] = value
            extraChanged = true
        }
        draft = current
        return true
    }

    /// Builds the single restyle intent for the staged draft. Returns `nil`
    /// while the draft is disabled, empty, or `extra` cannot be encoded by
    /// the injected Rust builder.
    func commitDraft() -> EditIntent? {
        guard let current = draft,
              current.style.enabled,
              !current.targetIds.isEmpty
        else {
            return nil
        }
        let patch: ExtraPatch
        if !extraChanged {
            // Size/opacity/color only: preserve the existing extra bytes.
            patch = .preserve
        } else if current.style.extra.isEmpty, !initialExtra.isEmpty {
            patch = .clear
        } else if let drafting, let brush {
            do {
                let bytes = try drafting.draftExtra(brush: brush, fields: current.style.extra)
                patch = .bytes(bytes)
            } catch {
                return nil
            }
        } else {
            return nil
        }
        return .restyle(
            ids: current.targetIds,
            style: StrokeStylePatch(
                size: current.style.size,
                opacity: current.style.opacity,
                color: current.style.color,
                extra: patch
            )
        )
    }

    private static func numeric(_ value: ControlValue) -> Double? {
        switch value {
        case .number(let number):
            return number
        case .integer(let integer):
            return Double(integer)
        default:
            return nil
        }
    }

    private static func colorValue(_ value: ControlValue) -> UInt32? {
        switch value {
        case .integer(let number):
            return UInt32(truncatingIfNeeded: number)
        case .string(let hex):
            var text = hex.trimmingCharacters(in: .whitespacesAndNewlines)
            if text.hasPrefix("#") { text.removeFirst() }
            guard text.count == 6, let rgb = UInt32(text, radix: 16) else { return nil }
            return 0xFF00_0000 | rgb
        default:
            return nil
        }
    }
}
