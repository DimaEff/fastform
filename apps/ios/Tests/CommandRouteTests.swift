import XCTest
@testable import FastFormDemo

final class RecordingHostSink: HostCommandSink {
    var commands: [CommandId] = []
    var error: SlotError?

    func perform(_ command: CommandId) -> SlotError? {
        commands.append(command)
        return error
    }
}

final class CommandRouteTests: XCTestCase {
    func testCommandRouteRegistryAssignsExactlyOneRoute() throws {
        let router = CommandRouter()
        XCTAssertEqual(CommandId.allCases.count, 48)
        XCTAssertEqual(router.routes.count, 48)
        for command in CommandId.allCases {
            XCTAssertEqual(try router.route(for: command), .host, "\(command.rawValue)")
        }
        XCTAssertEqual(Set(router.routes.keys), Set(CommandId.allCases))

        let pluginCommand = CommandId.plugin("com.example.viewer.run")
        XCTAssertThrowsError(try router.route(for: pluginCommand)) { error in
            XCTAssertEqual(error as? CommandRouteError, .unknownCommand(pluginCommand))
        }
        try router.registerPluginCommand(pluginCommand)
        XCTAssertEqual(try router.route(for: pluginCommand), .slot(.command))
        XCTAssertEqual(router.routes.count, 49)

        XCTAssertThrowsError(try router.registerPluginCommand(pluginCommand)) { error in
            XCTAssertEqual(error as? CommandRouteError, .duplicateRoute(pluginCommand))
        }
        XCTAssertThrowsError(try router.register(.editUndo, route: .host)) { error in
            XCTAssertEqual(error as? CommandRouteError, .duplicateRoute(.editUndo))
        }
        XCTAssertThrowsError(try router.register(.editUndo, route: .slot(.command))) { error in
            XCTAssertEqual(error as? CommandRouteError, .duplicateRoute(.editUndo))
        }
        XCTAssertThrowsError(
            try CommandRouter().register(.plugin("com.example.viewer.run"), route: .host)
        ) { error in
            XCTAssertEqual(
                error as? CommandRouteError,
                .invalidRoute(.plugin("com.example.viewer.run"), .host)
            )
        }
        var invalidRoutes: [CommandId: CommandRoute] = [:]
        for command in CommandId.allCases {
            invalidRoutes[command] = command == .editUndo ? .slot(.command) : .host
        }
        XCTAssertThrowsError(try CommandRouter(routes: invalidRoutes)) { error in
            XCTAssertEqual(
                error as? CommandRouteError,
                .invalidRoute(.editUndo, .slot(.command))
            )
        }
    }

    func testHostCommandsBypassSlotRuntimeAndAreNotEffects() throws {
        let router = CommandRouter()
        let host = RecordingHostSink()
        var slotInvocations = 0
        let hostCommands: [CommandId] = [.editUndo, .editRedo, .documentSave, .documentOpen, .documentExport]

        for command in hostCommands {
            let result = try router.dispatch(command, host: host) { _ in
                slotInvocations += 1
                return .failure(.internalError)
            }
            guard case .success(let dispatch) = result else {
                return XCTFail("host command \(command.rawValue) must dispatch")
            }
            XCTAssertEqual(dispatch.route, .host)
            XCTAssertTrue(dispatch.effects.isEmpty)
        }
        XCTAssertEqual(host.commands, hostCommands)
        XCTAssertEqual(slotInvocations, 0, "host commands never enter SlotRuntime")

        // A plugin command routes to the command slot and its effects are the
        // closed `Effect` vocabulary; host commands have no EffectKind.
        let pluginCommand = CommandId.plugin("com.example.viewer.run")
        try router.registerPluginCommand(pluginCommand)
        let pluginResult = try router.dispatch(pluginCommand, host: host) { command in
            slotInvocations += 1
            XCTAssertEqual(command, pluginCommand)
            return .success([.requestRender])
        }
        guard case .success(let pluginDispatch) = pluginResult else {
            return XCTFail("plugin command must route to the slot runtime")
        }
        XCTAssertEqual(pluginDispatch.route, .slot(.command))
        XCTAssertEqual(pluginDispatch.effects, [.requestRender])
        XCTAssertEqual(slotInvocations, 1)
        XCTAssertEqual(host.commands, hostCommands)

        let effectKinds = Set(EffectKind.allCases.map(\.rawValue))
        let hostCommandStrings: Set<String> = [
            "undo", "redo", "save", "open", "export", "document.save", "edit.undo", "document.open",
        ]
        XCTAssertTrue(effectKinds.isDisjoint(with: hostCommandStrings))

        let sampleEffects: [Effect] = [
            .applyEdit(.group([testObjID])),
            .beginTool(.brush),
            .commitTool,
            .cancelTool,
            .select(.empty),
            .setCamera(CameraState()),
            .openDialog(.export),
            .focus("canvas.root"),
            .haptic(.selection),
            .announce(.selectionChanged),
            .persistPreference(.brushSize, .number(0.5)),
            .requestRender,
        ]
        XCTAssertTrue(sampleEffects.allSatisfy { !Self.containsCommandID($0) })
    }

    func testUnknownCommandRouteIsRejected() throws {
        let router = CommandRouter()
        let unknown = CommandId.plugin("com.example.unknown.cmd")
        XCTAssertThrowsError(try router.route(for: unknown)) { error in
            XCTAssertEqual(error as? CommandRouteError, .unknownCommand(unknown))
        }

        var slotInvocations = 0
        let host = RecordingHostSink()
        XCTAssertThrowsError(
            try router.dispatch(unknown, host: host) { _ in
                slotInvocations += 1
                return .success([])
            }
        ) { error in
            XCTAssertEqual(error as? CommandRouteError, .unknownCommand(unknown))
        }
        XCTAssertTrue(host.commands.isEmpty)
        XCTAssertEqual(slotInvocations, 0)
        XCTAssertNil(CommandId(rawValue: "edit.explode"))
        XCTAssertThrowsError(try CommandRouter(routes: [:]))
    }

    func testRequiredCapDeniesHostUiToPlugin() {
        let table = RequiredCapTable()
        for effectKind in [EffectKind.setCamera, .openDialog, .focus, .haptic, .announce] {
            let requirement = table.requiredCap(slot: .toolbar, kind: .command, effect: effectKind)
            XCTAssertEqual(requirement.need, .hostUi, "\(effectKind)")
            XCTAssertTrue(requirement.isHostOnly, "\(effectKind) is host-only")
        }

        let authority = CapabilityAuthority()
        let token = authority.issue(needs: [.hostUi])
        let plugin = pluginOrigin(token: token)
        for effect in [
            Effect.setCamera(CameraState()),
            .openDialog(.export),
            .focus("canvas.root"),
        ] {
            XCTAssertEqual(
                table.authorize(
                    effect,
                    allowedEffects: [effect.kind],
                    slot: .toolbar,
                    kind: .command,
                    origin: plugin,
                    authority: authority
                ),
                .denied,
                "plugin \(effect.kind) must be denied even with a hostile host.ui grant"
            )
        }

        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(document: document, ui: ui, authority: authority)
        for effect in [
            Effect.setCamera(CameraState()),
            .openDialog(.export),
            .focus("canvas.root"),
        ] {
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult, effects: [effect])
            }
            let call = makeSlotCall(kind: .command, allowed: [], origin: plugin)
            XCTAssertEqual(runtime.invoke(call, using: handler).failureError, .denied)
        }
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertEqual(document.generation, 0)

        let hostHandler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [.setCamera(CameraState()), .openDialog(.settings)]
            )
        }
        let hostCall = makeSlotCall(
            kind: .command,
            allowed: [.setCamera, .openDialog],
            origin: .host
        )
        XCTAssertNil(runtime.invoke(hostCall, using: hostHandler).failureError)
        XCTAssertEqual(ui.staged.count, 2)
    }

    func testPanelWithOnlyUiPanelCannotApplyEditOrOpenDialog() {
        let table = RequiredCapTable()
        XCTAssertTrue(table.requiredCap(
            slot: .pluginPanelToolOptions,
            kind: .panel,
            effect: .applyEdit
        ).isDenied)
        XCTAssertTrue(table.requiredCap(
            slot: .pluginPanelToolOptions,
            kind: .panel,
            effect: .openDialog
        ).isDenied)
        XCTAssertEqual(
            table.requiredCap(
                slot: .pluginPanelToolOptions,
                kind: .panel,
                effect: .requestRender
            ),
            .allowed(need: .uiPanel, hostOnly: false)
        )

        let authority = CapabilityAuthority()
        let token = authority.issue(needs: [.uiPanel])
        let origin = pluginOrigin(token: token)
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(document: document, ui: ui, authority: authority)
        let input = PanelInput(
            panelInstance: "p1",
            panel: PanelNode(zone: .toolOptions, root: PanelElement(kind: .column, children: [])),
            event: nil
        )
        func panelCall() -> SlotCall<PanelInput, PanelOutput> {
            SlotCall(
                slot: .pluginPanelToolOptions,
                node: "panel.tool_options",
                kind: .panel,
                input: input,
                output: .panelTree,
                allowedEffects: [.requestRender],
                deadline: .milliseconds(50),
                origin: origin
            )
        }
        let panelOutput = PanelOutput(
            panel: PanelNode(zone: .toolOptions, root: PanelElement(kind: .column, children: []))
        )
        let forbidden: [Effect] = [
            .applyEdit(.group([testObjID])),
            .openDialog(.export),
            .focus("panel.tool_options"),
            .persistPreference(.drawWithFinger, .flag(true)),
        ]
        for effect in forbidden {
            let handler = TestSlotHandler<PanelInput, PanelOutput> { _ in
                .success(SlotOutput(value: panelOutput, effects: [effect]))
            }
            XCTAssertEqual(
                runtime.invoke(panelCall(), using: handler).failureError,
                .denied,
                "panel ui.panel may not return \(effect.kind)"
            )
        }
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertEqual(document.generation, 0)

        let allowedHandler = TestSlotHandler<PanelInput, PanelOutput> { _ in
            .success(SlotOutput(value: panelOutput, effects: [.requestRender]))
        }
        XCTAssertNil(runtime.invoke(panelCall(), using: allowedHandler).failureError)
        XCTAssertEqual(ui.staged.count, 1)
        XCTAssertEqual(ui.staged.first?.kind, .requestRender)
    }

    private static func containsCommandID(_ value: Any) -> Bool {
        if value is CommandId {
            return true
        }
        let mirror = Mirror(reflecting: value)
        if mirror.displayStyle == .enum {
            return mirror.children.contains { containsCommandID($0.value) }
        }
        return false
    }

    private func allNodes(_ node: UiNode) -> [UiNode] {
        var result = [node]
        switch node.content {
        case .stack(_, _, let children):
            for child in children { result.append(contentsOf: allNodes(child)) }
        case .keyed(let child), .slot(_, let child):
            result.append(contentsOf: allNodes(child))
        case .list(let items, _):
            for item in items { result.append(contentsOf: allNodes(item)) }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: allNodes(then))
            if let otherwise { result.append(contentsOf: allNodes(otherwise)) }
        case .empty, .leaf, .pluginPanel:
            break
        }
        return result
    }

    func testExportAreaAndFrameCommandsRoute() throws {
        let router = CommandRouter()
        XCTAssertEqual(try router.route(for: .exportFrameEdit), .host)
        XCTAssertEqual(try router.route(for: .exportFrameReset), .host)
        XCTAssertTrue(CommandId.allCases.contains(.exportFrameEdit))
        XCTAssertTrue(CommandId.allCases.contains(.exportFrameReset))
        XCTAssertEqual(router.routes.count, 48)

        let host = RecordingHostSink()
        let dispatcher = CommandDispatcher(router: router)
        let editResult = try dispatcher.dispatch(.exportFrameEdit, host: host)
        guard case .success(let editDispatch) = editResult else {
            return XCTFail("export.frame.edit must dispatch to the host")
        }
        XCTAssertEqual(editDispatch.route, .host)
        _ = try dispatcher.dispatch(.exportFrameReset, host: host)
        XCTAssertEqual(host.commands, [.exportFrameEdit, .exportFrameReset])

        let content = ExportFrameState(mode: .content)
        let custom = ExportFrameState(
            mode: .custom,
            frame: RectRef(x: 10, y: 10, w: 100, h: 80)
        )
        XCTAssertFalse(
            StateValueResolver(state: UiState(objectCount: 1, exportFrame: content))
                .isEnabled("exportFrame.custom")
        )
        XCTAssertTrue(
            StateValueResolver(state: UiState(objectCount: 1, exportFrame: custom))
                .isEnabled("exportFrame.custom")
        )
        let dialog = ExportPresenter.dialogNode(
            state: UiState(objectCount: 1, exportFrame: custom)
        )
        let resetNode = try XCTUnwrap(allNodes(dialog).first { $0.id == "export.dialog.frame.reset" })
        guard case .leaf(let resetLeaf) = resetNode.content else {
            return XCTFail("frame.reset is a leaf")
        }
        XCTAssertEqual(resetLeaf.command, .exportFrameReset)
        XCTAssertEqual(resetLeaf.enabled, "exportFrame.custom")
        let editNode = try XCTUnwrap(allNodes(dialog).first { $0.id == "export.dialog.frame.edit" })
        guard case .leaf(let editLeaf) = editNode.content else {
            return XCTFail("frame.edit is a leaf")
        }
        XCTAssertEqual(editLeaf.command, .exportFrameEdit)
    }

    func testUiActionSetControlValueRoutesByRef() throws {
        final class TestReader: StrokeStyleReading {
            func readStrokeStyle(_ ids: [ObjIdRef]) throws -> StrokeStyleReadResult {
                .single(StrokeStyleInfo(size: 4, opacity: 1, color: 0xFF1C_1815))
            }
        }
        final class TestDrafting: BrushParamsDrafting {
            var drafted: [String: ControlValue] = [:]
            func draftExtra(brush: BrushRef, fields: [String: ControlValue]) throws -> Data {
                drafted = fields
                return Data([0xA0])
            }
            func decodeExtra(brush: BrushRef, extra: Data) throws -> [String: ControlValue] {
                [:]
            }
        }
        final class TestControlProcessor: HostControlSink {
            let exporter = ExportPresenter(
                source: nil,
                documentRef: "control-route",
                defaults: UserDefaults(suiteName: "control-route-\(UUID().uuidString)")!
            )
            let drafting = TestDrafting()
            let inspector: InspectorPresenter
            var committedIntents: [EditIntent] = []

            init() {
                inspector = InspectorPresenter(reader: TestReader(), drafting: drafting)
            }

            func seed() throws {
                let ids = [ObjIdRef(actor: 1, counter: 2)]
                _ = try inspector.updateSelection(
                    ids: ids,
                    tool: .brush,
                    brush: BrushRef(id: "com.fastform.brush.pencil", version: "0.1.0")
                )
            }

            func perform(_ event: ControlEvent) -> SlotError? {
                switch event {
                case .setControlValue(let ref, let value):
                    switch ControlRefRoute.route(for: ref) {
                    case .exportArea, .exportFormat, .exportScale, .exportBackground:
                        _ = exporter.applyControl(ref: ref, value: value)
                    case .inspectorStyle:
                        _ = inspector.applyControl(ref: ref, value: value)
                    default:
                        break
                    }
                case .controlEnded(let ref):
                    if case .inspectorControlEnded = ControlRefRoute.route(for: ref, ended: true),
                       let intent = inspector.commitDraft() {
                        committedIntents.append(intent)
                    }
                }
                return nil
            }
        }

        let processor = TestControlProcessor()
        let dispatcher = CommandDispatcher()
        let host = RecordingHostSink()
        try processor.seed()
        _ = try dispatcher.dispatch(
            UiAction.setControlValue(ref: "export.format", value: .string("pdf")),
            host: host,
            controlSink: processor
        )
        XCTAssertEqual(processor.exporter.request.format, .pdf)
        _ = try dispatcher.dispatch(
            UiAction.setControlValue(ref: "export.scale", value: .integer(3)),
            host: host,
            controlSink: processor
        )
        XCTAssertEqual(processor.exporter.request.scale, .three)
        _ = try dispatcher.dispatch(
            UiAction.setControlValue(ref: "inspector.style.size", value: .number(9)),
            host: host,
            controlSink: processor
        )
        XCTAssertEqual(processor.inspector.draft?.style.size, 9)
        XCTAssertTrue(processor.committedIntents.isEmpty, "value change only drafts")
        _ = try dispatcher.dispatch(
            UiAction.controlEnded(ref: "inspector.style.size"),
            host: host,
            controlSink: processor
        )
        XCTAssertEqual(processor.committedIntents.count, 1, "controlEnded commits one intent")
        guard case .restyle(let ids, let style) = try XCTUnwrap(processor.committedIntents.first) else {
            return XCTFail("inspector control ended must yield a restyle intent")
        }
        XCTAssertEqual(ids, [ObjIdRef(actor: 1, counter: 2)])
        XCTAssertEqual(style.size, 9)
        XCTAssertEqual(style.extra, .preserve)
    }
}
