import XCTest
@testable import FastFormDemo

/// Accessibility conformance (`plan/59` Task 21, `design/48 §2.14`, `§3.8`):
/// descriptor labels/roles/focus order, Dynamic Type AX3 chrome, 4.5:1 text
/// contrast and the VoiceOver canvas container.
final class A11yConformanceTests: XCTestCase {
    private func sampleState(selection: SelectionSummary = .empty) -> UiState {
        UiState(
            generation: 3,
            tool: .select,
            selection: selection,
            stroke: StrokeSummary(
                brushId: "com.fastform.brush-pencil",
                size: 4,
                color: 0xFF1C1815,
                samples: 32
            )
        )
    }

    private func presenterTrees() -> [(String, UiNode)] {
        let selection = SelectionSummary(
            ids: [ObjIdRef(actor: 1, counter: 2)],
            bounds: RectRef(x: 0, y: 0, w: 10, h: 10)
        )
        var toolState = ToolState(activeTool: .select)
        toolState.select(.select)
        return [
            ("palette", ToolPalettePresenter.present(UiState(tool: .select), toolState: toolState)),
            ("tool-options", ToolOptionsPresenter.present(
                sampleState(),
                toolState: toolState,
                selectionMode: .lasso
            )),
            ("insert-options", ToolOptionsPresenter.present(UiState(tool: .insert))),
            ("selection-mode", SelectionPresenter.modeNode(mode: .marquee)),
            ("inspector-empty", InspectorPresenter.present(UiState())),
            ("inspector-selection", InspectorPresenter.present(sampleState(selection: selection))),
            ("empty-state", UiNode(
                id: "empty.container",
                slot: .emptyStatePrimary,
                content: .stack(
                    axis: .vertical,
                    gap: .space2,
                    children: EmptyStatePresenter.present(
                        documentEmpty: true,
                        recent: [],
                        hints: OnboardingHint.allCases,
                        target: .pad
                    )
                )
            )),
            ("export-dialog", ExportPresenter.dialogNode(
                request: ExportRequest(),
                enabled: true
            )),
            ("export-disabled", ExportPresenter.dialogNode(
                request: ExportRequest(),
                enabled: false
            )),
        ]
    }

    func testA11yLabelsRolesAndFocusOrder() throws {
        for (name, root) in presenterTrees() {
            XCTAssertNoThrow(try UiNodeValidator.validate(root), name)
            let issues = A11yAudit.issues(in: root)
            XCTAssertTrue(issues.isEmpty, "\(name): \(issues)")
            let order = try FocusOrder.resolve(root)
            let nodes = ConformanceRepo.collectNodes(root)
            XCTAssertEqual(order.nodeIDs, nodes.map(\.id), "\(name): focus order is tree order")
            XCTAssertEqual(Set(order.nodeIDs).count, order.nodeIDs.count, "\(name): unique focus order")
            let interactive = nodes.filter { node in
                if case .leaf(let leaf) = node.content {
                    return A11yAudit.isInteractive(leaf.kind)
                }
                return false
            }
            XCTAssertFalse(interactive.isEmpty, "\(name): audited tree has controls")
            for node in interactive {
                XCTAssertNotNil(A11yAudit.effectiveLabel(of: node), "\(name): \(node.id) label")
                let role = A11yAudit.effectiveRole(of: node)
                XCTAssertNotNil(role, "\(name): \(node.id) role")
                XCTAssertNotEqual(role, A11yRole.none, "\(name): \(node.id) role is not none")
            }
            let a11yIDs = nodes.compactMap { $0.a11y?.a11yID?.rawValue }
            XCTAssertEqual(Set(a11yIDs).count, a11yIDs.count, "\(name): unique a11y ids")
        }

        // The shared descriptor matrix also audits clean via effective fields.
        for state in ConformanceRepo.semanticStates {
            let data = try Data(contentsOf: ConformanceRepo.fixturesDirectory
                .appendingPathComponent(ConformanceRepo.fixtureName(for: state)))
            let node = try UiNodeValidator.validate(data)
            XCTAssertTrue(A11yAudit.issues(in: node).isEmpty, state)
            let order = try FocusOrder.resolve(node)
            XCTAssertEqual(Set(order.nodeIDs).count, order.nodeIDs.count, state)
        }

        // Seeded failures: a label-less button, duplicate a11y id and duplicate
        // explicit focus order are all rejected.
        let unlabeled = UiNode(
            id: "seeded.unlabeled",
            slot: .overlay,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: nil, valueRef: nil),
                style: StyleRef()
            )),
            a11y: A11yNode(labelKey: nil, role: A11yRole.staticText)
        )
        XCTAssertTrue(A11yAudit.issues(in: unlabeled).contains { $0.kind == .missingLabel })

        let duplicateFocus = UiNode(
            id: "seeded.focus.root",
            slot: .overlay,
            content: .stack(axis: .vertical, gap: .space1, children: [
                UiNode(
                    id: "seeded.focus.a",
                    slot: .overlay,
                    content: .leaf(Leaf(
                        kind: .button,
                        fields: .button(labelKey: "tool.brush", iconId: nil, role: nil),
                        style: StyleRef()
                    )),
                    focusOrder: 0
                ),
                UiNode(
                    id: "seeded.focus.b",
                    slot: .overlay,
                    content: .leaf(Leaf(
                        kind: .button,
                        fields: .button(labelKey: "tool.eraser", iconId: nil, role: nil),
                        style: StyleRef()
                    )),
                    focusOrder: 0
                ),
            ])
        )
        XCTAssertThrowsError(try FocusOrder.resolve(duplicateFocus)) { error in
            XCTAssertEqual(error as? FocusOrderError, .duplicateFocusOrder(0))
        }
        XCTAssertTrue(A11yAudit.issues(in: duplicateFocus).contains {
            $0.kind == .duplicateFocusOrder
        })

        let duplicateA11y = UiNode(
            id: "seeded.a11y.root",
            slot: .overlay,
            content: .stack(axis: .vertical, gap: .space1, children: [
                UiNode(
                    id: "seeded.a11y.a",
                    slot: .overlay,
                    content: .leaf(Leaf(
                        kind: .text,
                        fields: .text(textKey: "canvas.title", valueRef: nil),
                        style: StyleRef()
                    )),
                    a11y: A11yNode(a11yID: A11yID("seeded.same"), role: .staticText)
                ),
                UiNode(
                    id: "seeded.a11y.b",
                    slot: .overlay,
                    content: .leaf(Leaf(
                        kind: .text,
                        fields: .text(textKey: "canvas.title", valueRef: nil),
                        style: StyleRef()
                    )),
                    a11y: A11yNode(a11yID: A11yID("seeded.same"), role: .staticText)
                ),
            ])
        )
        XCTAssertThrowsError(try UiNodeValidator.validate(duplicateA11y))
    }

    func testDynamicTypeAx3KeepsChromeUsable() throws {
        let ax3 = DynamicTypeLimit.ax3Scale
        XCTAssertEqual(ax3, 2.35, accuracy: 0.0001)
        XCTAssertEqual(DynamicTypeLimit.clamp(ax3), ax3)
        XCTAssertEqual(DynamicTypeLimit.clamp(ax3 + 1.5), ax3, "Dynamic Type clamps at AX3")
        XCTAssertEqual(DynamicTypeLimit.clamp(0.5), 1)

        let metrics = SlotMetrics()
        let layout = metrics.chromeLayout(
            for: UiA11y(dynamicTypeScale: ax3, voiceOver: true),
            layout: .regular
        )
        XCTAssertEqual(layout.dynamicTypeScale, ax3, accuracy: 0.0001)
        XCTAssertGreaterThanOrEqual(layout.minHitTarget, 44)
        XCTAssertEqual(layout.bodyLineHeight, 20 * ax3, accuracy: 0.001)
        XCTAssertEqual(layout.captionLineHeight, 16 * ax3, accuracy: 0.001)
        XCTAssertEqual(layout.titleLineHeight, 28 * ax3, accuracy: 0.001)
        XCTAssertGreaterThanOrEqual(
            layout.paletteHeight,
            layout.bodyLineHeight + 2 * metrics.capsule.padding,
            "palette grows to fit an AX3 body line without dropping the hit target"
        )
        XCTAssertGreaterThanOrEqual(layout.paletteHeight, 44)
        XCTAssertGreaterThanOrEqual(layout.toolOptions.width ?? 0, 44)
        XCTAssertGreaterThanOrEqual(layout.toolOptions.height ?? 0, 44)
        XCTAssertGreaterThanOrEqual(layout.inspectorWidth, 280)

        let compact = metrics.chromeLayout(
            for: UiA11y(dynamicTypeScale: ax3),
            layout: .compact
        )
        XCTAssertGreaterThanOrEqual(compact.toolOptions.width ?? 0, 44)
        XCTAssertGreaterThanOrEqual(compact.toolOptions.height ?? 0, 44)
        XCTAssertEqual(compact.inspectorWidth, 280)

        // Over-limit Dynamic Type resolves to the same clamped chrome.
        let beyond = metrics.chromeLayout(for: UiA11y(dynamicTypeScale: 10))
        XCTAssertEqual(beyond, metrics.chromeLayout(for: UiA11y(dynamicTypeScale: ax3)))
        XCTAssertEqual(
            metrics.lineHeight(for: .body, dynamicTypeScale: 10),
            metrics.lineHeight(for: .body, dynamicTypeScale: ax3),
            accuracy: 0.001
        )
        XCTAssertEqual(
            metrics.intrinsicSize(for: .text, style: StyleRef(type: .body), dynamicTypeScale: ax3).height,
            layout.bodyLineHeight
        )

        let controls: [LeafKind] = [
            .icon, .button, .toggle, .slider, .colorSwatch, .segmented, .menu,
        ]
        for kind in controls {
            let size = metrics.intrinsicSize(for: kind, dynamicTypeScale: ax3)
            XCTAssertGreaterThanOrEqual(size.width ?? 0, 44, "\(kind.rawValue) width at AX3")
            XCTAssertGreaterThanOrEqual(size.height ?? 0, 44, "\(kind.rawValue) height at AX3")
        }
        for tool in ToolId.paletteOrder {
            let leaf = Leaf(
                kind: .button,
                fields: .button(labelKey: tool.labelKey, iconId: tool.iconId, role: nil),
                style: StyleRef(),
                command: tool.command
            )
            XCTAssertGreaterThanOrEqual(metrics.intrinsicSize(for: leaf).height ?? 0, 44)
        }
    }

    private func tokenColor(_ name: String, _ scheme: String, from color: [String: Any]) throws -> HexColor {
        let entry = try XCTUnwrap(color[name] as? [String: Any], "color.\(name)")
        let hex = try XCTUnwrap(entry[scheme] as? String, "color.\(name).\(scheme)")
        return try XCTUnwrap(HexColor(hex: hex), "\(name).\(scheme) = \(hex)")
    }

    func testTextContrastMeets4_5() throws {
        let tokensURL = conformanceRoot.appendingPathComponent("contracts/ui/tokens.json")
        let data = try Data(contentsOf: tokensURL)
        let tokens = try XCTUnwrap(
            JSONSerialization.jsonObject(with: data) as? [String: Any]
        )
        let color = try XCTUnwrap(tokens["color"] as? [String: Any])

        let black = try XCTUnwrap(HexColor(hex: "#000000"))
        let white = try XCTUnwrap(HexColor(hex: "#FFFFFF"))
        XCTAssertEqual(black.contrastRatio(with: white), 21.0, accuracy: 0.01)
        XCTAssertNil(HexColor(hex: "#XYZXYZ"))

        for scheme in ["light", "dark"] {
            let canvas = try tokenColor("canvas", scheme, from: color)
            let surface = try tokenColor("surface", scheme, from: color)
            let plugin = try tokenColor("plugin", scheme, from: color)
            let primary = scheme == "light" ? black : white
            for background in [canvas, surface] {
                XCTAssertGreaterThanOrEqual(
                    primary.contrastRatio(with: background),
                    TextContrast.minimumRatio,
                    "\(scheme): primary text on token background"
                )
                XCTAssertGreaterThanOrEqual(
                    plugin.contrastRatio(with: background),
                    TextContrast.minimumRatio,
                    "\(scheme): plugin text on token background"
                )
            }
        }

        // Every colour token with a hex value must parse through HexColor.
        for (_, value) in color {
            if let hex = value as? String {
                XCTAssertNotNil(HexColor(hex: hex), hex)
            } else if let entry = value as? [String: Any] {
                for scheme in ["light", "dark"] {
                    if let hex = entry[scheme] as? String {
                        XCTAssertNotNil(HexColor(hex: hex), "\(hex)")
                    }
                }
            }
        }

        let renderer = try String(
            contentsOf: conformanceRoot.appendingPathComponent(
                "apps/ios/Sources/Shared/UI/Render/LeafViews.swift"
            ),
            encoding: .utf8
        )
        XCTAssertFalse(
            renderer.contains("foregroundStyle(isActive ? UiTokens.Color.accent : Color.primary)"),
            "active button text must not switch to accent colour (contrast below 4.5:1)"
        )
    }

    func testVoiceOverCanvasContainerExposesSelection() throws {
        let first = ObjIdRef(actor: 1, counter: 2)
        let second = ObjIdRef(actor: 1, counter: 3)
        let summary = SelectionSummary(
            ids: [first, second],
            bounds: RectRef(x: 4, y: 6, w: 20, h: 12)
        )
        let frames = [first: RectRef(x: 4, y: 6, w: 8, h: 10)]
        let container = CanvasAccessibilityContainer(
            selection: summary,
            locale: .ru,
            frames: frames
        )
        XCTAssertEqual(container.identifier, A11yID("canvas.surface"))
        XCTAssertEqual(container.label, Strings.text("canvas.title", locale: .ru))
        XCTAssertFalse(container.label.isEmpty)
        XCTAssertEqual(container.items.count, 2)
        XCTAssertEqual(container.items.map(\.objectID), [first, second])
        XCTAssertTrue(container.items.allSatisfy(\.selected))
        XCTAssertTrue(container.items.allSatisfy { $0.role == .image })
        XCTAssertTrue(container.items.allSatisfy { !$0.label.isEmpty })
        XCTAssertEqual(Set(container.items.map(\.label)).count, 2)
        XCTAssertEqual(Set(container.items.map(\.a11yID.rawValue)).count, 2)
        XCTAssertEqual(container.items[0].bounds, frames[first])
        XCTAssertEqual(container.items[1].bounds, RectRef(x: 4, y: 6, w: 20, h: 12))
        XCTAssertFalse(container.isEmpty)

        let single = CanvasAccessibilityContainer(
            selection: SelectionSummary(
                ids: [first],
                bounds: RectRef(x: 1, y: 2, w: 3, h: 4)
            ),
            locale: .en
        )
        XCTAssertEqual(single.items.count, 1)
        XCTAssertEqual(single.items[0].bounds, RectRef(x: 1, y: 2, w: 3, h: 4))
        XCTAssertTrue(single.items[0].label.contains(
            Strings.text("canvas.object.selected", locale: .en)
        ))

        let empty = CanvasAccessibilityContainer(selection: .empty, locale: .en)
        XCTAssertTrue(empty.isEmpty)
        XCTAssertTrue(empty.items.isEmpty)
        XCTAssertEqual(empty.label, Strings.text("canvas.title", locale: .en))
    }
}
