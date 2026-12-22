import Combine
import Foundation

/// Pure presenter for the floating tool capsule (`design/48 §2.3`, `§3.5`).
///
/// The capsule is 56 pt high with four 44×44 pt tools, a 4 pt gap and 6 pt
/// padding. The active tool has an accent fill, a selected reference and a
/// label (never color alone); the transient label under the capsule stays
/// visible for 1.5 s via `ToolState`.
enum ToolPalettePresenter {
    static let capsuleHeight: CGFloat = 56
    static let toolSize: CGFloat = 44
    static let gap: CGFloat = 4
    static let padding: CGFloat = 6

    static var metrics: ToolPaletteMetrics {
        ToolPaletteMetrics(
            height: capsuleHeight,
            toolSize: toolSize,
            gap: gap,
            padding: padding
        )
    }

    /// Pure function `UiState -> UiNode`. `ToolState` contributes only the
    /// ephemeral 1.5 s active-label window; the active tool itself comes from
    /// the immutable `UiState`.
    static func present(_ state: UiState, toolState: ToolState = ToolState()) -> UiNode {
        let toolNodes = ToolId.paletteOrder.map { tool in
            toolNode(tool, isActive: tool == state.tool)
        }
        let capsule = UiNode(
            id: "tool-palette.capsule",
            slot: .overlay,
            content: .stack(axis: .horizontal, gap: .space1, children: toolNodes)
        )
        var children = [capsule]
        if toolState.showsActiveToolLabel {
            children.append(UiNode(
                id: "tool-palette.active-label",
                slot: .overlay,
                content: .leaf(Leaf(
                    kind: .text,
                    fields: .text(textKey: state.tool.labelKey, valueRef: nil),
                    style: StyleRef(type: .caption)
                )),
                a11y: A11yNode(
                    labelKey: state.tool.labelKey,
                    role: .staticText
                )
            ))
        }
        return UiNode(
            id: "tool-palette",
            slot: .overlay,
            content: .stack(axis: .vertical, gap: .space1, children: children)
        )
    }

    private static func toolNode(_ tool: ToolId, isActive: Bool) -> UiNode {
        let leaf = Leaf(
            kind: .button,
            fields: .button(
                labelKey: tool.labelKey,
                iconId: tool.iconId,
                role: isActive ? .primary : .normal
            ),
            style: isActive
                ? StyleRef(color: .colorAccent, role: .primary)
                : StyleRef(),
            command: tool.command,
            selected: isActive ? "tool.active" : nil
        )
        return UiNode(
            id: "tool-palette.tool.\(tool.rawValue)",
            slot: .overlay,
            content: .leaf(leaf),
            a11y: A11yNode(
                a11yID: A11yID("tool-palette.tool.\(tool.rawValue)"),
                labelKey: tool.labelKey,
                role: .button,
                traits: isActive ? [.selected] : nil
            )
        )
    }
}

/// Observable owner of ephemeral tool palette/options state for one screen.
///
/// Semantic tool selection still flows through `UiState`/`CommandDispatcher`;
/// this store holds `ToolState` (active-label timer, popover presentation).
final class ToolStateStore: ObservableObject {
    @Published private(set) var state: ToolState

    init(state: ToolState = ToolState()) {
        self.state = state
    }

    func select(_ tool: ToolId) {
        state.select(tool)
    }

    func tick(by delta: TimeInterval) {
        state.tick(by: delta)
    }

    func setToolOptionsPresented(_ presented: Bool) {
        state.isToolOptionsPresented = presented
    }

    func setEraserMode(_ mode: EraserMode) {
        state.setEraserMode(mode)
    }

    func setEraserRadius(_ radius: Float) {
        state.setEraserRadius(radius)
    }

    func syncActiveTool(_ tool: ToolId) {
        if state.activeTool != tool {
            state.select(tool)
        }
    }

    func replace(_ newState: ToolState) {
        state = newState
    }
}
