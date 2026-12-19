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

/// Pure presenter for the inspector (`design/48 §2.4`, `§3.5`).
///
/// The inspector shows selection actions and, for a selected stroke, the
/// read-only parameters brush/size/color/samples. Restyling a committed
/// stroke is M5; there is no interactive control in the stroke section.
enum InspectorPresenter {
    /// Restyle of a committed stroke is M5, not M4.
    static let strokeRestyleEnabled = false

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
                ))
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
                UiNode(
                    id: "inspector.group",
                    slot: .inspectorContextual,
                    content: .leaf(Leaf(
                        kind: .button,
                        fields: .button(
                            labelKey: "edit.group",
                            iconId: nil,
                            role: .normal
                        ),
                        command: .editGroup,
                        enabled: "selection.multi"
                    ))
                ),
                UiNode(
                    id: "inspector.duplicate",
                    slot: .inspectorContextual,
                    content: .leaf(Leaf(
                        kind: .button,
                        fields: .button(
                            labelKey: "edit.duplicate",
                            iconId: nil,
                            role: .normal
                        ),
                        command: .editDuplicate,
                        enabled: "selection.nonempty"
                    ))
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
                    ))
                ),
            ]
            children.append(UiNode(
                id: "inspector.actions",
                slot: .inspectorContextual,
                content: .stack(axis: .horizontal, gap: .space2, children: actions)
            ))
        }
        if let stroke = state.stroke, state.selection.isSingle {
            children.append(strokeSection(stroke))
        }
        return UiNode(
            id: "inspector.root",
            slot: .inspectorProperties,
            content: .stack(axis: .vertical, gap: .space2, children: children)
        )
    }

    /// Selected stroke rows are text-only and command-free: read-only
    /// brush/size/color/samples. Editing them is M5.
    private static func strokeSection(_ stroke: StrokeSummary) -> UiNode {
        _ = stroke
        let title = UiNode(
            id: "inspector.stroke.title",
            slot: .inspectorProperties,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "inspector.stroke.title", valueRef: nil),
                style: StyleRef(type: .title)
            )),
            a11y: A11yNode(labelKey: "inspector.stroke.title", role: .header)
        )
        let rows: [UiNode] = [
            ("brush", "inspector.stroke.brush"),
            ("size", "inspector.stroke.size"),
            ("color", "inspector.stroke.color"),
            ("samples", "inspector.stroke.samples"),
        ].map { name, ref in
            UiNode(
                id: "inspector.stroke.\(name)",
                slot: .inspectorProperties,
                content: .leaf(Leaf(
                    kind: .text,
                    fields: .text(textKey: ref, valueRef: ref),
                    style: StyleRef(type: .body)
                )),
                a11y: A11yNode(labelKey: ref, role: .staticText)
            )
        }
        return UiNode(
            id: "inspector.stroke",
            slot: .inspectorProperties,
            content: .stack(axis: .vertical, gap: .space1, children: [title] + rows)
        )
    }
}
