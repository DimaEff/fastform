import XCTest
@testable import FastFormDemo

/// Inspector adaptivity and the read-only selected-stroke section
/// (`plan/59` Task 14, `design/48 §2.4`, `§2.8`).
final class InspectorTests: XCTestCase {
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

    private func collectLeaves(_ node: UiNode) -> [Leaf] {
        collectNodes(node).compactMap { node in
            if case .leaf(let leaf) = node.content {
                return leaf
            }
            return nil
        }
    }

    func testInspectorIs320RegularAndSheetCompact() throws {
        let regular = InspectorPresenter.presentation(for: .regular)
        XCTAssertEqual(regular, .sidePanel(width: 320))
        XCTAssertEqual(regular.width, 320)
        XCTAssertFalse(regular.isCompact)

        let compact = InspectorPresenter.presentation(for: .compact)
        XCTAssertTrue(compact.isCompact)
        XCTAssertEqual(compact.width, 280)
        XCTAssertEqual(compact, .bottomSheet(width: 280))

        let compactOverlay = InspectorPresenter.presentation(
            for: LayoutContext(sizeClass: .compact, width: 700)
        )
        XCTAssertEqual(compactOverlay, .overlay(width: 280))
        XCTAssertEqual(compactOverlay.width, 280)
        XCTAssertTrue(compactOverlay.isCompact)

        // Compact is overlay/bottom sheet, never the 320 pt side panel.
        for presentation in [compact, compactOverlay] {
            switch presentation {
            case .overlay, .bottomSheet:
                break
            case .sidePanel:
                XCTFail("compact inspector must not present as a side panel")
            }
        }

        // The pure metrics type carries the same 320/280 split.
        let metrics = SlotMetrics()
        XCTAssertEqual(metrics.inspectorRegularWidth, 320)
        XCTAssertEqual(metrics.inspectorCompactWidth, 280)
    }

    func testInspectorStrokeParametersAreReadOnly() throws {
        let objectID = ObjIdRef(actor: 1, counter: 7)
        let stroke = StrokeSummary(
            brushId: "com.fastform.brush-pencil",
            size: 4,
            color: 0xFF1C1815,
            samples: 128
        )
        let state = UiState(
            generation: 2,
            tool: .brush,
            selection: SelectionSummary(
                ids: [objectID],
                bounds: RectRef(x: 0, y: 0, w: 10, h: 10)
            ),
            stroke: stroke
        )
        let node = InspectorPresenter.present(state)
        XCTAssertEqual(node.slot, .inspectorProperties)
        try UiNodeValidator.validate(node)

        let strokeNode = try XCTUnwrap(
            collectNodes(node).first { $0.id == "inspector.stroke" }
        )
        let strokeLeaves = collectLeaves(strokeNode)
        XCTAssertEqual(strokeLeaves.count, 5, "a title plus brush/size/color/samples")
        for leaf in strokeLeaves {
            XCTAssertNil(leaf.command, "selected-stroke rows carry no command")
            XCTAssertEqual(leaf.kind, .text, "selected-stroke rows render as read-only text")
        }
        let valueRefs = Set(
            strokeLeaves.compactMap { leaf -> String? in
                if case .text(_, let valueRef) = leaf.fields {
                    return valueRef
                }
                return nil
            }
        )
        XCTAssertEqual(
            valueRefs,
            [
                "inspector.stroke.brush",
                "inspector.stroke.size",
                "inspector.stroke.color",
                "inspector.stroke.samples",
            ]
        )
        XCTAssertFalse(
            InspectorPresenter.strokeRestyleEnabled,
            "restyling a selected stroke is M5, not M4"
        )
        let interactiveKinds: Set<LeafKind> = [
            .slider, .toggle, .segmented, .menu, .colorSwatch, .canvasPreview,
        ]
        XCTAssertTrue(strokeLeaves.allSatisfy { !interactiveKinds.contains($0.kind) })

        // Without a selected stroke summary the read-only section is absent.
        let noStroke = InspectorPresenter.present(UiState(selection: state.selection))
        XCTAssertNil(collectNodes(noStroke).first { $0.id == "inspector.stroke" })
        XCTAssertFalse(collectLeaves(noStroke).contains { leaf in
            if case .text(_, let ref) = leaf.fields {
                return ref?.hasPrefix("inspector.stroke.") == true
            }
            return false
        })
    }
}
