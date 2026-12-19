import XCTest
@testable import FastFormDemo

/// Renderer purity/identity, placeholder fallback, plugin-panel placement,
/// command/predicate registries, intrinsic size table and canvas-preview scope
/// (`plan/59` Task 14, `design/48 §3.3–3.9`).
final class RendererTests: XCTestCase {
    private final class RecordingSink: HostCommandSink {
        var commands: [CommandId] = []

        func perform(_ command: CommandId) -> SlotError? {
            commands.append(command)
            return nil
        }
    }

    private func collectUiNodes(_ node: UiNode) -> [UiNode] {
        var result = [node]
        switch node.content {
        case .empty, .leaf, .pluginPanel:
            break
        case .stack(_, _, let children):
            for child in children {
                result.append(contentsOf: collectUiNodes(child))
            }
        case .keyed(let child):
            result.append(contentsOf: collectUiNodes(child))
        case .list(let items, _):
            for item in items {
                result.append(contentsOf: collectUiNodes(item))
            }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: collectUiNodes(then))
            if let otherwise {
                result.append(contentsOf: collectUiNodes(otherwise))
            }
        case .slot(_, let child):
            result.append(contentsOf: collectUiNodes(child))
        }
        return result
    }

    private func collectRenderNodes(_ node: RenderNode) -> [RenderNode] {
        var result = [node]
        switch node.content {
        case .empty, .leaf, .pluginPanel, .placeholder:
            break
        case .stack(_, _, let children):
            for child in children {
                result.append(contentsOf: collectRenderNodes(child))
            }
        case .keyed(let child):
            result.append(contentsOf: collectRenderNodes(child))
        case .list(let items, _):
            for item in items {
                result.append(contentsOf: collectRenderNodes(item))
            }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: collectRenderNodes(then))
            if let otherwise {
                result.append(contentsOf: collectRenderNodes(otherwise))
            }
        case .slot(_, let child):
            result.append(contentsOf: collectRenderNodes(child))
        }
        return result
    }

    private func makePanel(zone: PanelZone = .toolOptions) -> PanelNode {
        PanelNode(
            zone: zone,
            titleKey: "panel.brush.title",
            root: PanelElement(
                kind: .column,
                id: "panel.root",
                children: [
                    PanelElement(
                        kind: .slider,
                        id: "panel.size",
                        labelKey: "panel.brush.size",
                        valueRef: "panel.brush.size",
                        min: 1,
                        max: 64,
                        step: 1
                    ),
                ]
            )
        )
    }

    private func renderNode(
        _ id: String,
        slot: SlotId,
        panel: PanelNode,
        instance: String = "p1"
    ) -> UiNode {
        UiNode(
            id: id,
            slot: slot,
            content: .pluginPanel(zone: panel.zone, pluginInstance: instance, panel: panel)
        )
    }

    func testUnknownLeafKindRendersPlaceholder() throws {
        let json = """
        {"id":"unknown.node","slot":"overlay","content":{"type":"leaf","leaf":{"kind":"sparkline","fields":{"value_ref":"tool.active"},"style":{}}}}
        """
        let decoded = try XCTUnwrap(DescriptorFallback.decodeForRendering(Data(json.utf8)))
        let planned = DescriptorRenderer.plan(decoded)
        guard case .leaf(let leaf, let primitive) = planned.content else {
            return XCTFail("fallback leaf did not plan as a leaf")
        }
        XCTAssertEqual(leaf.kind, .placeholder)
        XCTAssertEqual(primitive, .placeholder)

        XCTAssertEqual(
            DescriptorRenderer.primitive(forRawKind: "sparkline"),
            .placeholder
        )
        XCTAssertEqual(
            DescriptorRenderer.primitive(forRawKind: "button"),
            .button
        )
        let placeholder = DescriptorRenderer.placeholderView(forRawKind: "sparkline")
        XCTAssertTrue(type(of: placeholder) == PlaceholderView.self)
        XCTAssertEqual(placeholder.reasonKey, DescriptorFallback.unknownKindReasonKey)

        // Direct placeholder leaves also map to the placeholder primitive.
        let placeholderLeaf = DescriptorFallback.placeholderLeaf()
        XCTAssertEqual(DescriptorRenderer.primitive(for: placeholderLeaf.kind), .placeholder)
    }

    func testPluginPanelNeverRendersUnderCanvas() throws {
        let panel = makePanel()
        for ancestor in [SlotId.canvas, .toolbar, .overlay] {
            let child = renderNode("panel.child", slot: .pluginPanelToolOptions, panel: panel)
            let root = UiNode(
                id: "root.\(ancestor.rawValue.replacingOccurrences(of: ".", with: "_"))",
                slot: ancestor,
                content: .stack(axis: .vertical, gap: .space2, children: [child])
            )
            let planned = DescriptorRenderer.plan(root)
            let plannedNodes = collectRenderNodes(planned)
            let mountedPanels = plannedNodes.filter { node in
                if case .pluginPanel = node.content { return true }
                return false
            }
            XCTAssertTrue(
                mountedPanels.isEmpty,
                "plugin-panel content must not mount under \(ancestor.rawValue)"
            )
            let placeholders = plannedNodes.compactMap { node -> I18nKey? in
                if case .placeholder(let reason) = node.content { return reason }
                return nil
            }
            XCTAssertTrue(
                placeholders.contains(RenderPlaceholderReason.pluginPanelOutsideSlot),
                "\(ancestor.rawValue) subtree renders a placeholder"
            )
        }

        // A plugin panel whose own slot is not plugin-panel.* is downgraded.
        let directPanel = renderNode("root.direct", slot: .canvas, panel: panel)
        XCTAssertEqual(
            DescriptorRenderer.plan(directPanel).content,
            .placeholder(reasonKey: RenderPlaceholderReason.pluginPanelOutsideSlot)
        )

        // PanelHost also refuses non-plugin-panel slots.
        XCTAssertEqual(
            PanelHost.outcome(slot: .canvas, panel: panel),
            .placeholder(reasonKey: PanelHostPlaceholder.outsideSlot)
        )
        XCTAssertEqual(
            PanelHost.outcome(slot: .toolbar, panel: panel),
            .placeholder(reasonKey: PanelHostPlaceholder.outsideSlot)
        )
        XCTAssertEqual(
            PanelHost.outcome(slot: .overlay, panel: panel),
            .placeholder(reasonKey: PanelHostPlaceholder.outsideSlot)
        )

        // The valid plugin-panel mount still renders the panel.
        let valid = renderNode(
            "plugin-panel.tool-options.root",
            slot: .pluginPanelToolOptions,
            panel: panel
        )
        try UiNodeValidator.validate(valid)
        let planned = DescriptorRenderer.plan(valid)
        guard case .pluginPanel(let zone, let instance, let mounted) = planned.content else {
            return XCTFail("valid plugin panel did not plan as pluginPanel")
        }
        XCTAssertEqual(zone, .toolOptions)
        XCTAssertEqual(instance, "p1")
        XCTAssertEqual(mounted, panel)
    }

    func testPluginPanelOutsidePluginSlotIsRejected() throws {
        let toolPanel = makePanel(zone: .toolOptions)
        let inspectorPanel = makePanel(zone: .inspector)

        // Zone mismatch inside plugin-panel.tool-options.
        let wrongZone = renderNode(
            "plugin-panel.tool-options.wrong",
            slot: .pluginPanelToolOptions,
            panel: inspectorPanel
        )
        XCTAssertThrowsError(try UiNodeValidator.validate(wrongZone))
        guard case .placeholder(let reason) = DescriptorRenderer.plan(wrongZone).content else {
            return XCTFail("zone-mismatched panel must render a placeholder")
        }
        XCTAssertEqual(reason, RenderPlaceholderReason.pluginPanelZoneMismatch)

        // Panel declared for another slot is rejected by PanelHost.
        let pluginID = try XCTUnwrap(PluginId("com.example.panel"))
        let host = PanelHost()
        let outside = host.mount(
            instance: "p1",
            pluginId: pluginID,
            slot: .inspectorProperties,
            panel: toolPanel
        )
        switch outside {
        case .success:
            XCTFail("a non-plugin-panel slot must reject the panel")
        case .failure(let error):
            XCTAssertEqual(error, .slotNotPluginPanel(.inspectorProperties))
        }
        let mismatch = host.mount(
            instance: "p1",
            pluginId: pluginID,
            slot: .pluginPanelInspector,
            panel: toolPanel
        )
        switch mismatch {
        case .success:
            XCTFail("a panel declared for tool-options must not mount in inspector")
        case .failure(let error):
            XCTAssertEqual(
                error,
                .zoneMismatch(
                    slot: .pluginPanelInspector,
                    slotZone: .inspector,
                    panelZone: .toolOptions
                )
            )
        }
        XCTAssertTrue(host.isEmpty, "rejected panels leave no mounted UI")

        // Correct zone inside plugin-panel.inspector mounts.
        let ok = host.mount(
            instance: "p1",
            pluginId: pluginID,
            slot: .pluginPanelInspector,
            panel: inspectorPanel
        )
        switch ok {
        case .success(let mounted):
            XCTAssertEqual(mounted.zone, .inspector)
            XCTAssertEqual(mounted.slot, .pluginPanelInspector)
        case .failure(let error):
            XCTFail("valid plugin-panel mount failed: \(error)")
        }
        XCTAssertFalse(host.isEmpty)
        XCTAssertEqual(
            PanelHost.outcome(slot: .pluginPanelInspector, panel: toolPanel),
            .placeholder(reasonKey: PanelHostPlaceholder.zoneMismatch)
        )
    }

    func testCommandRegistryRejectsUnknownCommand() throws {
        XCTAssertEqual(CommandId.allCases.count, 46)
        XCTAssertEqual(CommandRegistry.count, 46)
        XCTAssertEqual(CommandRegistry.resolve("edit.undo"), .editUndo)
        XCTAssertNil(CommandRegistry.resolve("edit.explode"))
        XCTAssertThrowsError(try CommandRegistry.validate("edit.explode")) { error in
            XCTAssertEqual(
                error as? CommandRegistryError,
                .unknownCommand("edit.explode")
            )
        }
        XCTAssertNil(CommandRegistry.resolve("plugin.com.example.run"))
        XCTAssertThrowsError(try CommandRegistry.validate("plugin.com.example.run"))

        let router = CommandRouter()
        let dispatcher = CommandDispatcher(router: router)
        let host = RecordingSink()
        let unknown = CommandId.plugin("com.example.unknown.cmd")
        var slotInvocations = 0
        XCTAssertThrowsError(
            try dispatcher.dispatch(unknown, host: host) { _ in
                slotInvocations += 1
                return .success([])
            }
        ) { error in
            XCTAssertEqual(error as? CommandRouteError, .unknownCommand(unknown))
        }
        XCTAssertTrue(host.commands.isEmpty)
        XCTAssertEqual(slotInvocations, 0)

        // Known host commands route through CommandRouter and are not effects.
        let dispatched = try dispatcher.dispatch(.editUndo, host: host) { _ in
            slotInvocations += 1
            return .failure(.invalidInput)
        }
        guard case .success(let result) = dispatched else {
            return XCTFail("host command must dispatch")
        }
        XCTAssertEqual(result.route, .host)
        XCTAssertTrue(result.effects.isEmpty)
        XCTAssertEqual(host.commands, [.editUndo])
        XCTAssertEqual(slotInvocations, 0)

        XCTAssertThrowsError(
            try dispatcher.dispatch(UiAction.command(unknown), host: host) { _ in .success([]) }
        )

        // One store owns immutable snapshots per screen.
        let store = UiStateStore()
        let snapshot = store.snapshot()
        let updated = store.update { $0.tool = .eraser }
        XCTAssertEqual(updated.tool, .eraser)
        XCTAssertEqual(store.state.tool, .eraser)
        XCTAssertEqual(snapshot.tool, .brush)
        store.replace(with: UiState())
        XCTAssertEqual(store.state.tool, .brush)
        XCTAssertEqual(snapshot.tool, .brush)
    }

    func testPredicateRegistryRejectsExpressions() throws {
        XCTAssertEqual(PredicateId.allCases.count, 13)
        for predicate in PredicateId.allCases {
            XCTAssertEqual(PredicateId(rawValue: predicate.rawValue), predicate)
            XCTAssertEqual(PredicateRegistry.resolve(predicate.rawValue), predicate)
            XCTAssertFalse(predicate.rawValue.contains(" "))
            XCTAssertFalse(predicate.rawValue.hasPrefix("layout."))
            XCTAssertFalse(predicate.rawValue.hasPrefix("theme."))
        }
        for expression in [
            "selection.count > 0",
            "tool == brush",
            "layout.compact",
            "theme.dark",
            "presentation.compact",
        ] {
            XCTAssertNil(PredicateId(rawValue: expression), expression)
            XCTAssertNil(PredicateRegistry.resolve(expression), expression)
        }

        for invalid in ["selection.count > 0", "layout.compact", "theme.dark"] {
            let json = """
            {"id":"root","slot":"toolbar.trailing","content":{"type":"when","predicate":"\(invalid)","then":{"id":"child","slot":"toolbar.trailing","content":{"type":"empty"}}}}
            """
            XCTAssertThrowsError(
                try UiNodeValidator.validate(Data(json.utf8)),
                invalid
            )
        }
        let valid = """
        {"id":"root","slot":"toolbar.trailing","content":{"type":"when","predicate":"selection.nonempty","then":{"id":"child","slot":"toolbar.trailing","content":{"type":"empty"}}}}
        """
        XCTAssertNoThrow(try UiNodeValidator.validate(Data(valid.utf8)))
    }

    func testDescriptorRendererIsPure() throws {
        let state = UiState(
            generation: 4,
            tool: .select,
            selection: SelectionSummary(
                ids: [ObjIdRef(actor: 1, counter: 2)],
                bounds: RectRef(x: 0, y: 0, w: 20, h: 10)
            ),
            camera: CameraState(center: PointRef(x: 2, y: 3), zoom: 1.5),
            saveState: .dirty,
            history: HistoryState(
                canUndo: true,
                canRedo: false,
                undoDepth: 1,
                redoDepth: 0,
                generation: 4
            ),
            presence: .empty,
            stroke: StrokeSummary(
                brushId: "com.fastform.brush-pencil",
                size: 8,
                color: 0xFF000000,
                samples: 32
            )
        )
        let toolState = ToolState(activeTool: .select)
        let stateBefore = state
        let toolBefore = toolState

        let palette1 = ToolPalettePresenter.present(state, toolState: toolState)
        let palette2 = ToolPalettePresenter.present(state, toolState: toolState)
        let options1 = ToolOptionsPresenter.present(state, toolState: toolState)
        let options2 = ToolOptionsPresenter.present(state, toolState: toolState)
        let inspector1 = InspectorPresenter.present(state)
        let inspector2 = InspectorPresenter.present(state)

        XCTAssertEqual(palette1, palette2)
        XCTAssertEqual(options1, options2)
        XCTAssertEqual(inspector1, inspector2)
        XCTAssertEqual(
            try DescriptorCodec.encode(palette1),
            try DescriptorCodec.encode(palette2)
        )
        XCTAssertEqual(
            try DescriptorCodec.encode(inspector1),
            try DescriptorCodec.encode(inspector2)
        )
        try UiNodeValidator.validate(palette1)
        try UiNodeValidator.validate(options1)
        try UiNodeValidator.validate(inspector1)

        let plan1 = DescriptorRenderer.plan(palette1)
        let plan2 = DescriptorRenderer.plan(palette2)
        XCTAssertEqual(plan1, plan2)
        XCTAssertEqual(DescriptorRenderer.plan(inspector1), DescriptorRenderer.plan(inspector2))

        // Theme and layout are renderer inputs, never part of the descriptor.
        let lightRegular = SlotEnvironment(theme: .light, layout: .regular)
        let darkCompact = SlotEnvironment(theme: .dark, layout: .compact)
        XCTAssertEqual(
            DescriptorRenderer.view(for: palette1, environment: lightRegular).plan,
            DescriptorRenderer.view(for: palette1, environment: darkCompact).plan
        )
        XCTAssertEqual(state, stateBefore, "presenters and renderer do not mutate UiState")
        XCTAssertEqual(toolState, toolBefore)
    }

    func testRenderedNodeUsesUiNodeId() throws {
        let itemA = UiNode(
            id: "item.a",
            slot: .inspectorProperties,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "tool.brush", valueRef: nil),
                style: StyleRef(type: .body)
            ))
        )
        let itemB = UiNode(
            id: "item.b",
            slot: .inspectorProperties,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "tool.eraser", valueRef: nil),
                style: StyleRef(type: .body)
            ))
        )
        let keyedChild = UiNode(
            id: "keyed.child",
            slot: .inspectorProperties,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "tool.select", valueRef: nil),
                style: StyleRef(type: .body)
            ))
        )
        let root = UiNode(
            id: "list.root",
            slot: .inspectorProperties,
            content: .stack(
                axis: .vertical,
                gap: .space2,
                children: [
                    UiNode(
                        id: "keyed.root",
                        slot: .inspectorProperties,
                        content: .keyed(child: keyedChild)
                    ),
                    UiNode(
                        id: "list.root.list",
                        slot: .inspectorProperties,
                        content: .list(items: [itemA, itemB], itemKey: "document.id")
                    ),
                ]
            )
        )
        try UiNodeValidator.validate(root)

        let planned = DescriptorRenderer.plan(root)
        XCTAssertEqual(DescriptorRenderer.identity(for: root), "list.root")
        XCTAssertEqual(
            collectRenderNodes(planned).map(\.id),
            ["list.root", "keyed.root", "keyed.child", "list.root.list", "item.a", "item.b"]
        )
        let expectedIDs = collectUiNodes(root).map(\.id)
        XCTAssertEqual(collectRenderNodes(planned).map(\.id), expectedIDs)

        guard
            case .stack(_, _, let topChildren) = planned.content,
            case .list(let items, let itemKey) = topChildren[1].content
        else {
            return XCTFail("list did not preserve its plan shape")
        }
        XCTAssertEqual(items.map(\.id), ["item.a", "item.b"], "list items use item ids")
        XCTAssertEqual(itemKey, "document.id")

        let view = DescriptorRenderer.view(for: root)
        XCTAssertEqual(view.plan, planned, "each rendered node carries its UiNode id")
    }

    func testIntrinsicSizesAndMinHitPerKind() throws {
        let metrics = SlotMetrics()
        XCTAssertEqual(metrics.minHitTarget, 44)
        XCTAssertEqual(metrics.capsule.height, 56)
        XCTAssertEqual(metrics.capsule.toolSize, 44)
        XCTAssertEqual(metrics.capsule.gap, 4)
        XCTAssertEqual(metrics.capsule.padding, 6)
        XCTAssertEqual(metrics.handleSize, SlotSize(width: 44, height: 44))
        XCTAssertEqual(Set(LeafKind.allCases).count, LeafKind.allCases.count)
        XCTAssertEqual(LeafKind.allCases.count, 16)

        let controls: [LeafKind] = [
            .icon, .button, .toggle, .slider, .colorSwatch, .segmented, .menu,
        ]
        for kind in LeafKind.allCases {
            let size = metrics.intrinsicSize(for: kind)
            switch kind {
            case .text:
                XCTAssertNil(size.width, "text sizes to its container width")
                let title = metrics.intrinsicSize(for: kind, style: StyleRef(type: .title))
                let body = metrics.intrinsicSize(for: kind, style: StyleRef(type: .body))
                let caption = metrics.intrinsicSize(for: kind, style: StyleRef(type: .caption))
                XCTAssertEqual(title.height, metrics.lineHeight(for: .title))
                XCTAssertEqual(body.height, metrics.lineHeight(for: .body))
                XCTAssertEqual(caption.height, metrics.lineHeight(for: .caption))
                XCTAssertLessThan(metrics.lineHeight(for: .caption), metrics.lineHeight(for: .body))
                XCTAssertLessThan(metrics.lineHeight(for: .body), metrics.lineHeight(for: .title))
            case .canvasSurface:
                XCTAssertEqual(size, .fill, "canvas-surface fills its slot")
            case .poster, .imageThumb:
                XCTAssertEqual(size.width, 88)
                XCTAssertEqual(size.height, 66)
                XCTAssertEqual(
                    try XCTUnwrap(size.width) / XCTUnwrap(size.height),
                    4.0 / 3.0,
                    accuracy: 0.0001,
                    "\(kind.rawValue) is 4:3"
                )
            case .placeholder:
                XCTAssertEqual(size, SlotSize(width: 88, height: 66))
            case .canvasPreview:
                let s = metrics.intrinsicSize(
                    for: kind,
                    fields: .canvasPreview(previewRef: "selection", previewSize: .s)
                )
                let m = metrics.intrinsicSize(
                    for: kind,
                    fields: .canvasPreview(previewRef: "selection", previewSize: .m)
                )
                let l = metrics.intrinsicSize(
                    for: kind,
                    fields: .canvasPreview(previewRef: "selection", previewSize: .l)
                )
                XCTAssertEqual(s, SlotSize(width: 64, height: 64))
                XCTAssertEqual(m, SlotSize(width: 96, height: 96))
                XCTAssertEqual(l, SlotSize(width: 128, height: 128))
                XCTAssertEqual(metrics.previewSize(for: .s), SlotSize(width: 64, height: 64))
                XCTAssertEqual(metrics.previewSize(for: .m), SlotSize(width: 96, height: 96))
                XCTAssertEqual(metrics.previewSize(for: .l), SlotSize(width: 128, height: 128))
            case .progress:
                XCTAssertNil(size.width, "progress width comes from its slot")
                XCTAssertEqual(size.height, 44)
            case .spacer:
                XCTAssertEqual(size, SlotSize(width: 8, height: 8))
            case .divider:
                XCTAssertNil(size.width)
                XCTAssertEqual(size.height, 1)
            case .icon, .button, .toggle, .slider, .colorSwatch, .segmented, .menu:
                XCTAssertGreaterThanOrEqual(size.width ?? 0, 44, kind.rawValue)
                XCTAssertGreaterThanOrEqual(size.height ?? 0, 44, kind.rawValue)
            }
        }

        for kind in controls {
            let size = metrics.intrinsicSize(for: kind)
            let minSide = Swift.min(size.width ?? 0, size.height ?? 0)
            XCTAssertGreaterThanOrEqual(minSide, 44, "no control below 44x44: \(kind.rawValue)")
        }
        XCTAssertEqual(metrics.intrinsicSize(for: .icon), SlotSize(width: 44, height: 44))
    }

    func testCanvasPreviewScopeIsSelectionOrViewportOnly() throws {
        XCTAssertEqual(CanvasPreviewScope.resolve("selection"), .selection)
        XCTAssertEqual(CanvasPreviewScope.resolve("viewport"), .viewport)
        XCTAssertNil(CanvasPreviewScope.resolve("page.2"))
        XCTAssertNil(CanvasPreviewScope.resolve("region.other"))
        XCTAssertTrue(CanvasPreviewScope.isAllowed("selection"))
        XCTAssertTrue(CanvasPreviewScope.isAllowed("viewport"))
        XCTAssertFalse(CanvasPreviewScope.isAllowed("page.2"))

        func previewNode(_ ref: String) -> UiNode {
            UiNode(
                id: "canvas-preview.node",
                slot: .pluginPanelToolOptions,
                content: .leaf(Leaf(
                    kind: .canvasPreview,
                    fields: .canvasPreview(previewRef: ref, previewSize: .m),
                    style: StyleRef()
                ))
            )
        }

        for allowed in ["selection", "viewport"] {
            XCTAssertNoThrow(
                try UiNodeValidator.validate(previewNode(allowed)),
                allowed
            )
            let planned = DescriptorRenderer.plan(previewNode(allowed))
            guard case .leaf(let leaf, let primitive) = planned.content else {
                return XCTFail("\(allowed) preview did not plan as a leaf")
            }
            XCTAssertEqual(leaf.kind, .canvasPreview)
            XCTAssertEqual(primitive, .canvasPreview)
        }
        for denied in ["page.2", "region.other", "page.two"] {
            XCTAssertThrowsError(
                try UiNodeValidator.validate(previewNode(denied)),
                "\(denied) is outside selection/viewport"
            )
            let planned = DescriptorRenderer.plan(previewNode(denied))
            guard case .placeholder(let reason) = planned.content else {
                return XCTFail("\(denied) preview must render a placeholder")
            }
            XCTAssertEqual(reason, RenderPlaceholderReason.canvasPreviewOutOfScope)
        }
    }
}
