import Foundation

/// Host presentation of the tool-options popover/sheet (`design/48 §2.5`,
/// `§2.8`).
enum ToolOptionsPresentation: Equatable, Sendable {
    case popover(width: CGFloat, height: CGFloat)
    case sheet(width: CGFloat, height: CGFloat)

    var width: CGFloat {
        switch self {
        case .popover(let width, _), .sheet(let width, _): width
        }
    }

    var height: CGFloat {
        switch self {
        case .popover(_, let height), .sheet(_, let height): height
        }
    }

    var isCompact: Bool {
        if case .sheet = self { return true }
        return false
    }
}

/// Pure presenter for the tool-options popover (regular 320×220) and compact
/// sheet (320×260), anchored 8 pt above the capsule.
///
/// The T0 brush panel itself is mounted from `ff_brush_info` data in
/// `plugin-panel.tool-options` (Task 17); this presenter owns only host chrome
/// and the Insert menu's disabled-with-reason items. M4 enables no image/file
/// import (`design/48 §3.7`, D4/M5).
enum ToolOptionsPresenter {
    static let anchorGap: CGFloat = 8

    static func presentation(for layout: LayoutContext = .regular) -> ToolOptionsPresentation {
        let metrics = SlotMetrics()
        let size = metrics.toolOptionsSize(for: layout)
        let width = size.width ?? 320
        let height = size.height ?? (layout.sizeClass == .regular ? 220 : 260)
        if layout.sizeClass == .regular {
            return .popover(width: width, height: height)
        }
        return .sheet(width: width, height: height)
    }

    /// Pure function `UiState -> UiNode` with default tool chrome.
    ///
    /// The active selection tool options carry the visible Tap/Marquee/Lasso
    /// segmented control (`design/48 §2.4`). The M4 eraser has no pixel
    /// `Mask`/`Split` controls (`design/48 §4.3`); those are M5 only.
    static func present(
        _ state: UiState,
        toolState: ToolState = ToolState(),
        selectionMode: SelectionMode = .tap
    ) -> UiNode {
        let title = UiNode(
            id: "tool-options.title",
            slot: .overlay,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: state.tool.labelKey, valueRef: nil),
                style: StyleRef(type: .title)
            )),
            a11y: A11yNode(
                a11yID: A11yID("tool-options.title"),
                labelKey: state.tool.labelKey,
                role: .header
            )
        )
        var children = [title]
        if state.tool == .select {
            children.append(SelectionPresenter.modeNode(mode: selectionMode))
        }
        if state.tool == .insert {
            children.append(contentsOf: ToolState.insertMenuItems.map(insertRow))
        }
        return UiNode(
            id: "tool-options",
            slot: .overlay,
            content: .stack(axis: .vertical, gap: .space2, children: children)
        )
    }

    private static func insertRow(_ item: InsertMenuItem) -> UiNode {
        if item.isEnabled {
            let leaf = Leaf(
                kind: .button,
                fields: .button(labelKey: item.labelKey, iconId: item.iconId, role: .normal),
                style: StyleRef(),
                command: item.command
            )
            return UiNode(
                id: "tool-options.\(item.id)",
                slot: .overlay,
                content: .leaf(leaf),
                a11y: A11yNode(labelKey: item.labelKey, role: .button)
            )
        }
        let disabledButton = UiNode(
            id: "tool-options.\(item.id).button",
            slot: .overlay,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(labelKey: item.labelKey, iconId: item.iconId, role: .normal),
                style: StyleRef(),
                enabled: "tool.\(item.id).enabled"
            )),
            a11y: A11yNode(
                labelKey: item.labelKey,
                hintKey: item.disabledReasonKey,
                role: .button
            )
        )
        let reason = UiNode(
            id: "tool-options.\(item.id).reason",
            slot: .overlay,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(
                    textKey: item.disabledReasonKey ?? "insert.disabled.later",
                    valueRef: nil
                ),
                style: StyleRef(type: .caption)
            )),
            a11y: A11yNode(
                labelKey: item.disabledReasonKey ?? "insert.disabled.later",
                role: .staticText
            )
        )
        return UiNode(
            id: "tool-options.\(item.id)",
            slot: .overlay,
            content: .stack(axis: .vertical, gap: .space1, children: [disabledButton, reason])
        )
    }
}
