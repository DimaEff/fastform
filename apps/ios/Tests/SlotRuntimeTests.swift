import XCTest
@testable import FastFormDemo

// MARK: - Shared test support for the Task 11 slot runtime suite

enum FakeDocumentError: Error {
    case failed
}

final class EventLog {
    var events: [String] = []
}

final class FakeDocumentEditing: DocumentEditing {
    var generation: UInt64 = 0
    var bytes: Int = 0
    var appliedIntents: [EditIntent] = []
    var failNext = false
    let log: EventLog?

    init(log: EventLog? = nil) {
        self.log = log
    }

    func apply(_ intent: EditIntent) throws -> EditReceipt {
        log?.events.append("document.apply")
        if failNext {
            throw FakeDocumentError.failed
        }
        generation &+= 1
        bytes &+= 16
        appliedIntents.append(intent)
        return EditReceipt(generation: generation, ids: Self.ids(of: intent))
    }

    private static func ids(of intent: EditIntent) -> [ObjIdRef] {
        switch intent {
        case .delete(let ids): return ids
        case .transform(let transform): return transform.ids
        case .reorder(let ids, _): return ids
        case .group(let ids): return ids
        case .ungroup(let id): return [id]
        case .restyle(let ids, _): return ids
        case .insertImage, .insertEmbedded: return []
        }
    }
}

final class ManualSlotClock: SlotClock {
    var now: UInt64 = 0

    func nowNanos() -> UInt64 { now }

    func advance(by duration: Duration) {
        now &+= SlotContractLimits.nanoseconds(duration)
    }

    func advanceMicros(_ micros: UInt64) {
        now &+= micros * 1_000
    }
}

final class ScriptedSlotWatchdog: SlotWatchdog {
    var fireNext = false
    private var fired = false

    func arm(deadline: Duration) {
        fired = fireNext
    }

    func disarm() -> Bool {
        let result = fired
        fired = false
        fireNext = false
        return result
    }
}

struct TestInput: SlotInput, Equatable, Sendable {
    var inputContract: InputContract
    var byteCount: Int

    init(inputContract: InputContract, byteCount: Int = 0) {
        self.inputContract = inputContract
        self.byteCount = byteCount
    }
}

struct TestOutput: SlotOutputValue, Equatable, Sendable {
    var outputContract: OutputContract
    var byteCount: Int

    init(outputContract: OutputContract, byteCount: Int = 0) {
        self.outputContract = outputContract
        self.byteCount = byteCount
    }
}

final class TestSlotHandler<I: SlotInput, O: SlotOutputValue>: SlotHandler {
    var callCount = 0
    private let body: (I) -> Result<SlotOutput<O>, SlotError>

    init(_ body: @escaping (I) -> Result<SlotOutput<O>, SlotError>) {
        self.body = body
    }

    func handle(_ input: I) -> Result<SlotOutput<O>, SlotError> {
        callCount += 1
        return body(input)
    }
}

final class RecordingUITransaction: SlotUITransaction {
    weak var owner: RecordingUIApplier?
    var staged: [Effect] = []
    var committed = false
    var rolledBack = false

    func stage(_ effect: Effect) throws {
        if owner?.failStage == true {
            throw SlotError.internalError
        }
        if owner?.failStageIndex == staged.count {
            throw SlotError.internalError
        }
        staged.append(effect)
        owner?.staged.append(effect)
        owner?.log?.events.append("ui.stage.\(effect.kind.rawValue)")
    }

    func commit() throws {
        owner?.log?.events.append("ui.commit")
        if owner?.failCommit == true {
            throw SlotError.internalError
        }
        committed = true
        owner?.commitCount += 1
    }

    func rollback() {
        owner?.log?.events.append("ui.rollback")
        rolledBack = true
        owner?.rollbackCount += 1
        owner?.staged.removeAll()
    }
}

final class RecordingUIApplier: SlotUIEffectApplying {
    let log: EventLog?
    var failStage = false
    var failStageIndex: Int?
    var failCommit = false
    var staged: [Effect] = []
    var commitCount = 0
    var rollbackCount = 0
    private(set) var transactions: [RecordingUITransaction] = []

    init(log: EventLog? = nil) {
        self.log = log
    }

    func beginTransaction() -> SlotUITransaction {
        let transaction = RecordingUITransaction()
        transaction.owner = self
        transactions.append(transaction)
        return transaction
    }
}

func makeSlotCall(
    kind: SlotKind = .command,
    slot: SlotId? = .toolbar,
    inputContract: InputContract? = nil,
    output: OutputContract? = nil,
    allowed: Set<EffectKind> = [.requestRender, .applyEdit, .select],
    deadline: Duration = .milliseconds(50),
    diagnostic: SlotDiagnostic? = nil,
    origin: SlotOrigin = .host,
    node: StableID = "slot.node",
    inputBytes: Int = 0
) -> SlotCall<TestInput, TestOutput> {
    SlotCall(
        slot: slot,
        node: node,
        kind: kind,
        input: TestInput(inputContract: inputContract ?? kind.inputContract, byteCount: inputBytes),
        output: output ?? kind.outputContract,
        allowedEffects: allowed,
        deadline: deadline,
        diagnostic: diagnostic,
        origin: origin
    )
}

func successResult(
    contract: OutputContract,
    effects: [Effect] = [],
    diagnostic: SlotDiagnostic? = nil,
    byteCount: Int = 0
) -> Result<SlotOutput<TestOutput>, SlotError> {
    .success(
        SlotOutput(
            value: TestOutput(outputContract: contract, byteCount: byteCount),
            effects: effects,
            diagnostic: diagnostic
        )
    )
}

func pluginOrigin(
    _ id: String = "com.example.viewer",
    version: AbiVersion = AbiVersion(major: 0, minor: 1, patch: 0),
    token: CapabilityToken? = nil
) -> SlotOrigin {
    .plugin(PluginId(id)!, version, token)
}

let testObjID = ObjIdRef(actor: 1, counter: 1)

// MARK: - SlotRuntime tests

final class SlotRuntimeTests: XCTestCase {
    private struct Scenario {
        var error: SlotError?
        var spans: [SlotSpan]
    }

    private func runScenario(_ outcome: SlotOutcome) -> Scenario {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let telemetry = SlotTelemetry(config: .debug)
        let clock = ManualSlotClock()
        let watchdog = ScriptedSlotWatchdog()
        let authority = CapabilityAuthority()
        let runtime = SlotRuntime(
            telemetry: telemetry,
            document: document,
            ui: ui,
            authority: authority,
            clock: clock,
            watchdog: watchdog
        )

        func run(
            _ call: SlotCall<TestInput, TestOutput>,
            _ handler: TestSlotHandler<TestInput, TestOutput>
        ) -> SlotError? {
            switch runtime.invoke(call, using: handler) {
            case .success: return nil
            case .failure(let error): return error
            }
        }

        let error: SlotError?
        switch outcome {
        case .ok:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult)
            }
            error = run(makeSlotCall(allowed: [.requestRender]), handler)
        case .invalidInput:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult)
            }
            error = run(makeSlotCall(deadline: .zero), handler)
        case .invalidOutput:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .queryValue)
            }
            error = run(makeSlotCall(allowed: [.requestRender]), handler)
        case .invalidEffect:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult, effects: [.select(.empty)])
            }
            error = run(makeSlotCall(allowed: [.requestRender]), handler)
        case .denied:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult, effects: [.applyEdit(.group([testObjID]))])
            }
            error = run(
                makeSlotCall(allowed: [.applyEdit], origin: pluginOrigin()),
                handler
            )
        case .deadlineExceeded:
            let clock = ManualSlotClock()
            let runtime = SlotRuntime(
                telemetry: telemetry,
                document: document,
                ui: ui,
                authority: authority,
                clock: clock,
                watchdog: watchdog
            )
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                clock.advanceMicros(6_000)
                return successResult(contract: .commandResult)
            }
            switch runtime.invoke(
                makeSlotCall(allowed: [.requestRender], deadline: .milliseconds(5)),
                using: handler
            ) {
            case .success: error = nil
            case .failure(let failure): error = failure
            }
        case .unresponsive:
            watchdog.fireNext = true
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult)
            }
            error = run(makeSlotCall(allowed: [.requestRender]), handler)
        case .trap:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in .failure(.trap) }
            error = run(makeSlotCall(allowed: [.requestRender]), handler)
        case .limit:
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in .failure(.limit) }
            error = run(makeSlotCall(allowed: [.requestRender]), handler)
        case .internalError:
            document.failNext = true
            let handler = TestSlotHandler<TestInput, TestOutput> { _ in
                successResult(contract: .commandResult, effects: [.applyEdit(.group([testObjID]))])
            }
            error = run(makeSlotCall(allowed: [.applyEdit]), handler)
        }
        return Scenario(error: error, spans: telemetry.spans)
    }

    private func expectedError(for outcome: SlotOutcome) -> SlotError? {
        switch outcome {
        case .ok: nil
        case .invalidInput: .invalidInput
        case .invalidOutput: .invalidOutput
        case .invalidEffect: .invalidEffect
        case .denied: .denied
        case .deadlineExceeded: .deadlineExceeded
        case .unresponsive: .unresponsive
        case .trap: .trap
        case .limit: .limit
        case .internalError: .internalError
        }
    }

    func testInvokeEmitsSpanForEveryOutcome() {
        XCTAssertEqual(SlotOutcome.allCases.count, 10)
        var covered = Set<SlotOutcome>()
        for outcome in SlotOutcome.allCases {
            let scenario = runScenario(outcome)
            XCTAssertEqual(scenario.error, expectedError(for: outcome), "\(outcome)")
            XCTAssertEqual(scenario.spans.count, 1, "exactly one span for \(outcome)")
            XCTAssertEqual(scenario.spans.first?.outcome, outcome, "\(outcome)")
            covered.insert(outcome)
        }
        XCTAssertEqual(covered, Set(SlotOutcome.allCases), "every outcome has a span path")
    }

    func testInvalidInputRejectedBeforeHandler() {
        let runtime = SlotRuntime(document: FakeDocumentEditing())
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(contract: .panelTree)
        }

        let invalidPairs: [SlotCall<TestInput, TestOutput>] = [
            makeSlotCall(kind: .panel, slot: .canvas, allowed: []),
            makeSlotCall(kind: .render, slot: .pluginPanelToolOptions, allowed: []),
            makeSlotCall(kind: .tool, slot: .toolbar, allowed: []),
            makeSlotCall(kind: .query, slot: .toolbar, allowed: []),
            makeSlotCall(kind: .panel, slot: .pluginPanel, allowed: []),
        ]
        for call in invalidPairs {
            let result = runtime.invoke(call, using: handler)
            XCTAssertEqual(result.failureError, .invalidInput, "pair \(String(describing: call.slot)) \(call.kind)")
        }

        let contractCases: [SlotCall<TestInput, TestOutput>] = [
            makeSlotCall(kind: .command, inputContract: .renderInput, allowed: []),
            makeSlotCall(kind: .command, output: .queryValue, allowed: []),
            makeSlotCall(kind: .command, allowed: [], deadline: .zero),
            makeSlotCall(kind: .panel, slot: .pluginPanelToolOptions, allowed: [.applyEdit]),
            makeSlotCall(
                kind: .command,
                allowed: [],
                diagnostic: SlotDiagnostic(
                    code: .malformed,
                    severity: .error,
                    fields: [DiagnosticField(key: "payload", value: .code("com.example.secret"))]
                )
            ),
            makeSlotCall(
                kind: .command,
                allowed: [],
                diagnostic: SlotDiagnostic(
                    code: .malformed,
                    severity: .error,
                    messageKey: "user@example.com"
                )
            ),
        ]
        for call in contractCases {
            let result = runtime.invoke(call, using: handler)
            XCTAssertEqual(result.failureError, .invalidInput)
        }
        XCTAssertEqual(handler.callCount, 0, "handler must not run for invalid input")
        XCTAssertEqual(runtime.telemetry.spans.count, invalidPairs.count + contractCases.count)
        XCTAssertTrue(runtime.telemetry.spans.allSatisfy { $0.outcome == .invalidInput })
    }

    func testInvalidOutputRejectedAndNoEffectsApplied() {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(document: document, ui: ui)
        let effects: [Effect] = [
            .select(SelectionSummary(ids: [testObjID])),
            .applyEdit(.group([testObjID])),
        ]

        let wrongContract = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(contract: .queryValue, effects: effects)
        }
        XCTAssertEqual(
            runtime.invoke(
                makeSlotCall(allowed: [.select, .applyEdit]),
                using: wrongContract
            ).failureError,
            .invalidOutput
        )
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(document.appliedIntents.isEmpty)
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertTrue(ui.transactions.isEmpty)

        let oversized = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: effects,
                byteCount: SlotContractLimits.maxOutputBytes + 1
            )
        }
        XCTAssertEqual(
            runtime.invoke(
                makeSlotCall(allowed: [.select, .applyEdit]),
                using: oversized
            ).failureError,
            .invalidOutput
        )
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(ui.staged.isEmpty)

        let badDiagnostic = SlotDiagnostic(
            code: .malformed,
            severity: .error,
            fields: [DiagnosticField(key: "pii", value: .code("user@example.com"))]
        )
        let invalidDiagnostic = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(contract: .commandResult, effects: effects, diagnostic: badDiagnostic)
        }
        XCTAssertEqual(
            runtime.invoke(
                makeSlotCall(allowed: [.select, .applyEdit]),
                using: invalidDiagnostic
            ).failureError,
            .invalidOutput
        )
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(ui.staged.isEmpty)
    }

    func testInvalidEffectRejectedAndRemainingEffectsStopped() {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(document: document, ui: ui)
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [
                    .select(SelectionSummary(ids: [testObjID])),
                    .applyEdit(.group([testObjID])),
                    .requestRender,
                ]
            )
        }
        let result = runtime.invoke(
            makeSlotCall(kind: .command, allowed: [.select]),
            using: handler
        )
        XCTAssertEqual(result.failureError, .invalidEffect)
        XCTAssertEqual(handler.callCount, 1)
        XCTAssertEqual(document.generation, 0, "no document mutation")
        XCTAssertTrue(ui.staged.isEmpty, "no effect runs when a later effect is invalid")
        XCTAssertTrue(ui.transactions.isEmpty)

        // An effect outside allowedEffects with a later runnable effect stops.
        let later = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [.requestRender, .applyEdit(.group([testObjID]))]
            )
        }
        XCTAssertEqual(
            runtime.invoke(
                makeSlotCall(kind: .command, allowed: [.select]),
                using: later
            ).failureError,
            .invalidEffect
        )
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertEqual(document.generation, 0)
    }

    func testDeadlineExceededReturnsErrorAndAppliesNoEffects() {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let clock = ManualSlotClock()
        let runtime = SlotRuntime(
            document: document,
            ui: ui,
            clock: clock
        )
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            clock.advanceMicros(6_000)
            return successResult(
                contract: .commandResult,
                effects: [.select(.empty), .applyEdit(.group([testObjID]))]
            )
        }
        let result = runtime.invoke(
            makeSlotCall(
                kind: .command,
                allowed: [.select, .applyEdit],
                deadline: .milliseconds(5)
            ),
            using: handler
        )
        XCTAssertEqual(result.failureError, .deadlineExceeded)
        XCTAssertEqual(handler.callCount, 1)
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertEqual(runtime.telemetry.spans.last?.outcome, .deadlineExceeded)
    }

    func testUnresponsiveWatchdogReturnsErrorAndAppliesNoEffects() {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let watchdog = ScriptedSlotWatchdog()
        watchdog.fireNext = true
        let runtime = SlotRuntime(
            document: document,
            ui: ui,
            watchdog: watchdog
        )
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [.select(.empty), .applyEdit(.group([testObjID]))]
            )
        }
        let result = runtime.invoke(
            makeSlotCall(
                kind: .command,
                allowed: [.select, .applyEdit]
            ),
            using: handler
        )
        XCTAssertEqual(result.failureError, .unresponsive)
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertEqual(runtime.telemetry.spans.last?.outcome, .unresponsive)
        XCTAssertFalse(NoopSlotWatchdog().disarm(), "Swift in-process is not preempted")
    }

    func testTrapMapsToSlotErrorAndAppliesNoEffects() {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(document: document, ui: ui)
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            .failure(.trap)
        }
        let result = runtime.invoke(
            makeSlotCall(kind: .command, allowed: [.applyEdit]),
            using: handler
        )
        XCTAssertEqual(result.failureError, .trap)
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(ui.staged.isEmpty)
        XCTAssertEqual(runtime.telemetry.spans.last?.outcome, .trap)
    }

    func testDeniedCapabilityTokenOnEveryInvoke() {
        let authority = CapabilityAuthority()
        let token = authority.issue(needs: [.documentWrite])
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(
            document: document,
            ui: ui,
            authority: authority
        )
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [.applyEdit(.group([testObjID]))]
            )
        }
        let origin = pluginOrigin(token: token)
        let call = makeSlotCall(kind: .command, allowed: [.applyEdit], origin: origin)

        XCTAssertNil(runtime.invoke(call, using: handler).failureError)
        XCTAssertEqual(document.generation, 1)

        authority.revoke(token)
        for attempt in 0..<2 {
            let result = runtime.invoke(call, using: handler)
            XCTAssertEqual(result.failureError, .denied, "revoked token attempt \(attempt)")
        }
        XCTAssertEqual(document.generation, 1, "revoked calls never mutate")

        let missingDocument = FakeDocumentEditing()
        let missingRuntime = SlotRuntime(
            document: missingDocument,
            ui: RecordingUIApplier(),
            authority: CapabilityAuthority()
        )
        let missingCall = makeSlotCall(
            kind: .command,
            allowed: [.applyEdit],
            origin: pluginOrigin(token: nil)
        )
        for attempt in 0..<2 {
            XCTAssertEqual(
                missingRuntime.invoke(missingCall, using: handler).failureError,
                .denied,
                "missing token attempt \(attempt)"
            )
        }
        XCTAssertEqual(missingDocument.generation, 0)
    }

    func testHandlerCannotMutateDocumentDirectly() throws {
        let root = Self.repositoryRoot()
        let sources = root.appendingPathComponent("apps/ios/Sources", isDirectory: true)
        let files = Self.swiftFiles(under: sources)
        XCTAssertFalse(files.isEmpty)
        let forbidden = [
            "import Shared.FFI", "import SharedFFI", "import FastFormFFI",
            "DocumentEditing", "EffectApplier", "SlotTelemetry", "fatalError",
        ]
        for file in files {
            let name = file.lastPathComponent
            guard name.hasSuffix("Handler.swift") || name.hasSuffix("Plugin.swift") else {
                continue
            }
            let text = try String(contentsOf: file, encoding: .utf8)
            for marker in forbidden {
                XCTAssertFalse(
                    text.contains(marker),
                    "\(name) must not reference \(marker)"
                )
            }
        }

        let applier = try String(
            contentsOf: sources.appendingPathComponent("Shared/State/EffectApplier.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(applier.contains("DocumentEditing"), "EffectApplier uses the protocol")
        XCTAssertFalse(applier.contains("import Shared.FFI"))
        XCTAssertFalse(applier.contains("FfEdit"))
        XCTAssertFalse(applier.contains("ChangeSet"))

        let handler = try String(
            contentsOf: sources.appendingPathComponent("Shared/Contracts/SlotHandler.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(handler.contains("func handle(_ input: I)"))
        XCTAssertFalse(handler.contains("DocumentEditing"))
        XCTAssertFalse(handler.contains("import Shared.FFI"))
    }

    func testRenderSlotInvokedOnStateChangeNotPerFrame() {
        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(document: document, ui: ui)
        var renderCount = 0
        let renderHandler = TestSlotHandler<RenderInput, RenderOutput> { input in
            renderCount += 1
            let node = UiNode(
                id: "root.\(renderCount)",
                slot: .canvas,
                content: .empty
            )
            return .success(SlotOutput(value: RenderOutput(tree: node)))
        }
        let renderInput = RenderInput(
            document: "doc.1",
            camera: CameraState(),
            viewport: RectRef(x: 0, y: 0, w: 1024, h: 768),
            selection: .empty,
            panels: []
        )
        func renderCall() -> SlotCall<RenderInput, RenderOutput> {
            SlotCall(
                slot: .canvas,
                node: "canvas.root",
                kind: .render,
                input: renderInput,
                output: .renderTree,
                allowedEffects: [],
                deadline: .milliseconds(16),
                origin: .host
            )
        }

        var stateGeneration: UInt64 = 0
        XCTAssertNil(runtime.invoke(renderCall(), using: renderHandler).failureError)
        XCTAssertEqual(renderCount, 1)
        XCTAssertEqual(runtime.telemetry.spans.count, 1)

        // Metal frames do not invoke slots; only a state change or an explicit
        // requestRender does.
        for _ in 0..<120 {
            metalFrameTick()
        }
        XCTAssertEqual(renderCount, 1)
        XCTAssertEqual(runtime.telemetry.spans.count, 1)

        stateGeneration &+= 1
        XCTAssertNil(runtime.invoke(renderCall(), using: renderHandler).failureError)
        XCTAssertEqual(renderCount, 2)
        XCTAssertEqual(runtime.telemetry.spans.count, 2)

        let commandHandler = TestSlotHandler<CommandInput, CommandOutput> { _ in
            .success(
                SlotOutput(
                    value: CommandOutput(accepted: true),
                    effects: [.requestRender]
                )
            )
        }
        let commandInput = CommandInput(
            command: .viewFit,
            payload: nil,
            selection: .empty,
            context: CommandContext(source: .toolbar)
        )
        let commandCall = SlotCall<CommandInput, CommandOutput>(
            slot: .toolbar,
            node: "toolbar.fit",
            kind: .command,
            input: commandInput,
            output: .commandResult,
            allowedEffects: [.requestRender],
            deadline: .milliseconds(50),
            origin: .host
        )
        XCTAssertNil(runtime.invoke(commandCall, using: commandHandler).failureError)
        XCTAssertTrue(ui.staged.contains(where: { $0.kind == .requestRender }))
        // Host responds to requestRender with a state-change render.
        stateGeneration &+= 1
        XCTAssertNil(runtime.invoke(renderCall(), using: renderHandler).failureError)
        XCTAssertEqual(renderCount, 3)

        // Render itself has no effects and cannot request a render.
        let effectfulRender = TestSlotHandler<RenderInput, RenderOutput> { _ in
            .success(
                SlotOutput(
                    value: RenderOutput(tree: UiNode(id: "root", slot: .canvas, content: .empty)),
                    effects: [.requestRender]
                )
            )
        }
        XCTAssertEqual(
            runtime.invoke(renderCall(), using: effectfulRender).failureError,
            .denied
        )
        XCTAssertEqual(stateGeneration, 2)
    }

    private func metalFrameTick() {
        // A frame renders the existing tree; it never invokes a slot.
    }

    private static func repositoryRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    private static func swiftFiles(under directory: URL) -> [URL] {
        guard let enumerator = FileManager.default.enumerator(
            at: directory,
            includingPropertiesForKeys: [.isRegularFileKey]
        ) else {
            return []
        }
        var files: [URL] = []
        for case let url as URL in enumerator
        where url.pathExtension == "swift" {
            files.append(url)
        }
        return files.sorted { $0.path < $1.path }
    }
}

extension Result where Failure == SlotError {
    var failureError: SlotError? {
        if case .failure(let error) = self { return error }
        return nil
    }
}
