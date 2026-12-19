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
        XCTAssertEqual(CommandId.allCases.count, 46)
        XCTAssertEqual(router.routes.count, 46)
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
        XCTAssertEqual(router.routes.count, 47)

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
}
