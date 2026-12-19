import XCTest
@testable import FastFormDemo

/// Tool options popover/sheet metrics, Insert disabled items and M4's
/// no-import boundary (`plan/59` Task 14, `design/48 §2.3`, `§2.5`, `§2.8`,
/// `§3.7`).
final class ToolOptionsTests: XCTestCase {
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

    func testToolOptionsPopoverIs320By220() throws {
        XCTAssertEqual(
            ToolOptionsPresenter.presentation(for: .regular),
            .popover(width: 320, height: 220)
        )
        XCTAssertEqual(
            ToolOptionsPresenter.presentation(for: .compact),
            .sheet(width: 320, height: 260)
        )
        XCTAssertEqual(ToolOptionsPresenter.anchorGap, 8)
        let popover = ToolOptionsPresenter.presentation(for: .regular)
        XCTAssertEqual(popover.width, 320)
        XCTAssertEqual(popover.height, 220)
        XCTAssertFalse(popover.isCompact)
        let sheet = ToolOptionsPresenter.presentation(for: .compact)
        XCTAssertEqual(sheet.width, 320)
        XCTAssertEqual(sheet.height, 260)
        XCTAssertTrue(sheet.isCompact)

        let metrics = SlotMetrics()
        XCTAssertEqual(metrics.toolOptionsPopover, SlotSize(width: 320, height: 220))
        XCTAssertEqual(metrics.toolOptionsSheet, SlotSize(width: 320, height: 260))
        XCTAssertEqual(metrics.toolOptionsAnchorGap, 8)

        // Insert menu: six entries; Image and PDF/File are disabled with a
        // visible reason until D4/M5.
        let items = ToolState.insertMenuItems
        XCTAssertEqual(
            items.map(\.command),
            [.insertNote, .insertText, .insertShape, .insertImage, .insertFile, .insertDrawing]
        )
        XCTAssertTrue(ToolState.isInsertEnabled(.insertNote))
        XCTAssertTrue(ToolState.isInsertEnabled(.insertText))
        XCTAssertTrue(ToolState.isInsertEnabled(.insertShape))
        XCTAssertTrue(ToolState.isInsertEnabled(.insertDrawing))
        XCTAssertFalse(ToolState.isInsertEnabled(.insertImage))
        XCTAssertFalse(ToolState.isInsertEnabled(.insertFile))
        XCTAssertNotNil(ToolState.disabledReason(for: .insertImage))
        XCTAssertNotNil(ToolState.disabledReason(for: .insertFile))
        XCTAssertNil(ToolState.disabledReason(for: .insertNote))

        // M4 has no pasteboard, drag-and-drop or image import data path.
        XCTAssertFalse(ToolState.pasteboardImportAllowed)
        XCTAssertFalse(ToolState.dragDropImportAllowed)
        XCTAssertFalse(ToolState.imageImportAllowed)

        let node = ToolOptionsPresenter.present(UiState(tool: .insert))
        XCTAssertEqual(node.id, "tool-options")
        try UiNodeValidator.validate(node)
        let nodes = collectNodes(node)

        let imageRow = try XCTUnwrap(nodes.first { $0.id == "tool-options.insert.image" })
        let imageNodes = collectNodes(imageRow)
        let imageButton = try XCTUnwrap(
            imageNodes.first { $0.id == "tool-options.insert.image.button" }.flatMap(leaf(of:))
        )
        XCTAssertNil(imageButton.command, "a disabled Insert item cannot dispatch a command")
        XCTAssertEqual(imageButton.enabled, "tool.insert.image.enabled")
        let reasonLeaf = try XCTUnwrap(
            imageNodes.first { $0.id == "tool-options.insert.image.reason" }.flatMap(leaf(of:))
        )
        XCTAssertEqual(reasonLeaf.kind, .text)
        guard case .text(let reasonKey, _) = reasonLeaf.fields else {
            return XCTFail("disabled reason is not a text leaf")
        }
        XCTAssertEqual(reasonKey, ToolState.disabledReason(for: .insertImage))

        let fileRow = try XCTUnwrap(nodes.first { $0.id == "tool-options.insert.file" })
        let fileButton = try XCTUnwrap(
            collectNodes(fileRow).first { $0.id == "tool-options.insert.file.button" }.flatMap(leaf(of:))
        )
        XCTAssertNil(fileButton.command, "a disabled Insert item cannot dispatch a command")
        XCTAssertNotNil(
            collectNodes(fileRow).first { $0.id == "tool-options.insert.file.reason" }
        )

        let noteRow = try XCTUnwrap(nodes.first { $0.id == "tool-options.insert.note" })
        let noteLeaf = try XCTUnwrap(leaf(of: noteRow))
        XCTAssertEqual(noteLeaf.kind, .button)
        XCTAssertEqual(noteLeaf.command, .insertNote)
        XCTAssertNil(noteLeaf.enabled)
    }
}
