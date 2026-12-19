import XCTest
@testable import FastFormDemo

/// Tool palette capsule state and presenter (`plan/59` Task 14,
/// `design/48 §2.3`, `§3.5`).
final class PaletteTests: XCTestCase {
    private func collectNodes(_ node: UiNode) -> [UiNode] {
        var result = [node]
        switch node.content {
        case .empty, .leaf, .pluginPanel:
            break
        case .stack(_, _, let children):
            for child in children {
                result.append(contentsOf: collectNodes(child))
            }
        case .keyed(let child):
            result.append(contentsOf: collectNodes(child))
        case .list(let items, _):
            for item in items {
                result.append(contentsOf: collectNodes(item))
            }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: collectNodes(then))
            if let otherwise {
                result.append(contentsOf: collectNodes(otherwise))
            }
        case .slot(_, let child):
            result.append(contentsOf: collectNodes(child))
        }
        return result
    }

    private func leaf(of node: UiNode) -> Leaf? {
        if case .leaf(let leaf) = node.content {
            return leaf
        }
        return nil
    }

    func testPaletteHasFourToolsAtMinHitTarget() throws {
        let node = ToolPalettePresenter.present(UiState(tool: .brush))
        XCTAssertEqual(node.id, "tool-palette")
        XCTAssertEqual(node.slot, .overlay)
        try UiNodeValidator.validate(node)

        let toolNodes = collectNodes(node).filter { $0.id.hasPrefix("tool-palette.tool.") }
        XCTAssertEqual(toolNodes.count, 4, "the capsule holds exactly four tools")
        for toolNode in toolNodes {
            let leaf = try XCTUnwrap(leaf(of: toolNode), toolNode.id)
            XCTAssertEqual(leaf.kind, .button)
            guard case .button(let labelKey, let iconId, _) = leaf.fields else {
                return XCTFail("\(toolNode.id) is not a button leaf")
            }
            XCTAssertFalse(labelKey.isEmpty, "each tool carries a visible label")
            XCTAssertNotNil(iconId, "each tool carries a closed symbol id")
            XCTAssertNotNil(leaf.command, "each tool maps to its palette command")
            let size = SlotMetrics().intrinsicSize(for: leaf)
            XCTAssertGreaterThanOrEqual(size.width ?? 0, 44, toolNode.id)
            XCTAssertGreaterThanOrEqual(size.height ?? 0, 44, toolNode.id)
        }
        let presentedTools = Set(
            toolNodes.compactMap { $0.id.split(separator: ".").last.map(String.init) }
        )
        XCTAssertEqual(presentedTools, Set(ToolId.allCases.map(\.rawValue)))

        let metrics = SlotMetrics()
        XCTAssertEqual(metrics.minHitTarget, 44)
        XCTAssertEqual(metrics.capsule.height, 56)
        XCTAssertEqual(metrics.capsule.toolSize, 44)
        XCTAssertEqual(metrics.capsule.gap, 4)
        XCTAssertEqual(metrics.capsule.padding, 6)
        XCTAssertEqual(ToolPalettePresenter.capsuleHeight, 56)
        XCTAssertEqual(ToolPalettePresenter.toolSize, 44)
        XCTAssertEqual(ToolPalettePresenter.gap, 4)
        XCTAssertEqual(ToolPalettePresenter.padding, 6)
    }

    func testActiveToolUsesAccentAndLabel() throws {
        var toolState = ToolState(activeTool: .brush)
        toolState.select(.eraser)
        XCTAssertEqual(toolState.activeTool, .eraser)
        XCTAssertTrue(toolState.showsActiveToolLabel)
        XCTAssertEqual(ToolState.activeLabelDuration, 1.5)

        let node = ToolPalettePresenter.present(
            UiState(tool: .eraser),
            toolState: toolState
        )
        try UiNodeValidator.validate(node)
        let nodes = collectNodes(node)

        let activeID = "tool-palette.tool.eraser"
        let activeNode = try XCTUnwrap(nodes.first { $0.id == activeID })
        let activeLeaf = try XCTUnwrap(leaf(of: activeNode))
        XCTAssertEqual(activeLeaf.style.color, .colorAccent, "active tool has an accent fill")
        XCTAssertEqual(activeLeaf.style.role, .primary)
        XCTAssertEqual(activeLeaf.selected, "tool.active")
        guard case .button(let activeLabel, _, let activeRole) = activeLeaf.fields else {
            return XCTFail("active tool is not a button leaf")
        }
        XCTAssertEqual(activeLabel, "tool.eraser", "the label is carried, not color alone")
        XCTAssertEqual(activeRole, .primary)

        for tool in ToolId.paletteOrder where tool != .eraser {
            let otherNode = try XCTUnwrap(nodes.first { $0.id == "tool-palette.tool.\(tool.rawValue)" })
            let other = try XCTUnwrap(leaf(of: otherNode))
            XCTAssertNotEqual(other.style.color, .colorAccent, tool.rawValue)
            XCTAssertNil(other.selected, tool.rawValue)
            XCTAssertNil(other.style.role, tool.rawValue)
        }

        let labelNode = try XCTUnwrap(nodes.first { $0.id == "tool-palette.active-label" })
        let labelLeaf = try XCTUnwrap(leaf(of: labelNode))
        XCTAssertEqual(labelLeaf.kind, .text)
        guard case .text(let textKey, _) = labelLeaf.fields else {
            return XCTFail("active label is not a text leaf")
        }
        XCTAssertEqual(textKey, "tool.eraser")

        // The transient label disappears after 1.5 s; the active tool still
        // carries accent + label key + selected ref, never color alone.
        toolState.tick(by: 1.5)
        XCTAssertFalse(toolState.showsActiveToolLabel)
        let after = ToolPalettePresenter.present(UiState(tool: .eraser), toolState: toolState)
        let afterNodes = collectNodes(after)
        XCTAssertNil(afterNodes.first { $0.id == "tool-palette.active-label" })
        let stillActive = try XCTUnwrap(afterNodes.first { $0.id == activeID }.flatMap(leaf(of:)))
        XCTAssertEqual(stillActive.style.color, .colorAccent)
        XCTAssertEqual(stillActive.selected, "tool.active")
        guard case .button(let stillLabel, _, _) = stillActive.fields else {
            return XCTFail("active tool lost its button fields")
        }
        XCTAssertEqual(stillLabel, "tool.eraser", "not color alone after the transient label")
    }
}
