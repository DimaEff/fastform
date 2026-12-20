import Foundation
import XCTest
@testable import FastFormDemo

/// Recording clipboard: captures exactly what "Copy diagnostics" hands to
/// the system pasteboard (`design/48 §1.7`, `§2.7`, D5(a)).
private final class RecordingRecoveryClipboard: RecoveryClipboard {
    private(set) var copies: [String] = []

    func copy(_ text: String) {
        copies.append(text)
    }
}

/// Document editing fake that counts calls; a read-only wrapper must never
/// reach it.
private final class CountingDocumentEditing: DocumentEditing {
    private(set) var calls = 0

    func apply(_ intent: EditIntent) throws -> EditReceipt {
        calls += 1
        return EditReceipt(generation: 999, ids: [])
    }
}

/// UI applier fake recording transaction starts so `EffectApplier` denial
/// can be shown to happen before any UI staging.
private final class CountingUIApplier: SlotUIEffectApplying {
    private(set) var transactions = 0

    func beginTransaction() -> SlotUITransaction {
        transactions += 1
        return NoopSlotUITransaction()
    }
}

/// Eraser controlling fake for the read-only gate.
private final class CountingEraserControl: EraserControlling {
    let mode: EraserMode = .object
    let isSessionActive = false
    let preview: EraserPreview = .empty
    let isUndoRedoDisabled = false
    let lastFailure: EraserFailure? = nil
    private(set) var beginCalls = 0
    private(set) var updateCalls = 0
    private(set) var endCalls = 0

    func begin(at point: PointRef, inputKind: EraserInputKind) throws {
        beginCalls += 1
    }

    @discardableResult
    func update(samples: [SlotSample]) throws -> EraserPreview {
        updateCalls += 1
        return .empty
    }

    @discardableResult
    func end() throws -> EraserCommit {
        endCalls += 1
        return .empty
    }

    func cancel() {}

    func fingerLongPress(at point: PointRef) -> ContextMenuRequest? { nil }

    func failure(from error: Error, operation: String) -> EraserFailure {
        EraserFailure(operation: operation, status: nil, key: "error.internal", dialog: .error)
    }
}

/// Selection controlling fake for the read-only gate.
private final class CountingSelectionControl: SelectionControlling {
    let selection: SelectionModel = .empty
    let mode: SelectionMode = .tap
    let preview: SelectionPreview = .empty
    let pendingDelete: [ObjIdRef]? = nil
    private(set) var beginCalls = 0
    private(set) var updateCalls = 0
    private(set) var endCalls = 0
    private(set) var transformCalls = 0
    private(set) var groupCalls = 0

    func selectMode(_ mode: SelectionMode) {}
    func updateInputKind(_ kind: SelectionInputKind) {}

    func begin(at point: PointRef, inputKind: SelectionInputKind?) throws {
        beginCalls += 1
    }

    @discardableResult
    func update(samples: [SlotSample]) throws -> SelectionPreview {
        updateCalls += 1
        return .empty
    }

    @discardableResult
    func end() throws -> SelectionModel {
        endCalls += 1
        return .empty
    }

    func cancel() {}

    func commitTransform(
        _ delta: TransformDelta,
        for model: SelectionModel?
    ) -> SelectionEditOutcome {
        transformCalls += 1
        return .ignored
    }

    func group(_ ids: [ObjIdRef]?) -> SelectionEditOutcome {
        groupCalls += 1
        return .ignored
    }

    func ungroup(_ id: ObjIdRef?) -> SelectionEditOutcome { .ignored }
    func arrange(_ op: ArrangeIntent, ids: [ObjIdRef]?) -> SelectionEditOutcome { .ignored }
    func requestDelete(ids: [ObjIdRef]?) -> SelectionEditOutcome { .ignored }
    func confirmDelete() -> SelectionEditOutcome { .ignored }
    func cancelDelete() {}
}

/// Recovery read-only rendering, D5(a) no actions, P7a pinned fixture,
/// diagnostics copy, settings persistence and draw-with-finger override
/// (`plan/59` Task 19, `design/48 §1.7`, `§2.7`, `§2.11`, `§2.14`, D5(a),
/// ADR-0003).
final class RecoveryTests: XCTestCase {
    private static let fixtureURL: URL = {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // ios
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent() // repository root
        return root.appendingPathComponent("contracts/fixtures/boot_report_v1.json")
    }()

    private func addStroke(to bridge: FastForm, seed: UInt64 = 7) throws -> ObjIdRef {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: seed)
        var first = FfSample()
        first.x = 20
        first.y = 20
        first.pressure = 0.5
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 60
        second.y = 20
        second.pressure = 0.5
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
        return try XCTUnwrap(try bridge.children(of: .root).last)
    }

    private func document(from json: String) throws -> BootReportDocument {
        let data = Data(json.utf8)
        let report = try BootReport.decode(data)
        return BootReportDocument(report: report, rawJSON: json)
    }

    // MARK: - Boot report shape

    func testBootReportSchema1Decodes() throws {
        XCTAssertEqual(ff_boot_report_schema(), 1)
        XCTAssertEqual(BootReport.schemaVersion, "fastform.boot-report/1")
        XCTAssertEqual(BootReport.schemaNumber, 1)

        let data = try Data(contentsOf: Self.fixtureURL)
        let report = try BootReport.decode(data)
        XCTAssertEqual(report.schema, "fastform.boot-report/1")
        XCTAssertEqual(report.outcome, .safeMode)
        XCTAssertEqual(report.reason, "crash_loop")
        XCTAssertEqual(report.failed.count, 2)

        let first = report.failed[0]
        XCTAssertEqual(first.id, "com.example.brush.pencil-texture")
        XCTAssertEqual(first.version, "1.3.0")
        XCTAssertEqual(first.code, "store.activation.health")
        XCTAssertEqual(first.detail, "health check failed")
        XCTAssertEqual(first.attempts, 2)
        XCTAssertEqual(first.generation, 7)
        XCTAssertEqual(first.at, "2026-09-21T00:00:00Z")

        let second = report.failed[1]
        XCTAssertEqual(second.id, "com.example.brush.pencil-texture")
        XCTAssertEqual(second.version, "1.3.0")
        XCTAssertEqual(second.code, "quarantined.health_failed")
        XCTAssertEqual(second.detail, "")
        XCTAssertEqual(second.attempts, 2)
        XCTAssertNil(second.generation)
        XCTAssertNil(second.at)

        XCTAssertTrue(report.pending.isEmpty)
        XCTAssertTrue(report.skipped.isEmpty)
        XCTAssertTrue(report.warnings.isEmpty)
        XCTAssertEqual(
            report.actions.map(\.action),
            [.disableThirdParty, .rollbackLastGood, .exportDiagnostics]
        )
        XCTAssertFalse(report.actions[0].available)
        XCTAssertEqual(report.actions[0].unavailableReason, "no_third_party")
        XCTAssertTrue(report.actions[1].available)
        XCTAssertNil(report.actions[1].unavailableReason)
        XCTAssertTrue(report.actions[2].available)
        XCTAssertNil(report.actions[2].unavailableReason)
        XCTAssertFalse(report.truncated)
        XCTAssertEqual(report.generation, 7)
        XCTAssertEqual(report.current, 7)
        XCTAssertEqual(report.lastGood, 6)
        XCTAssertNil(report.diagnosticsPath)

        let wrongSchema = String(decoding: data, as: UTF8.self)
            .replacingOccurrences(of: "fastform.boot-report/1", with: "fastform.boot-report/2")
        XCTAssertThrowsError(try BootReport.decode(Data(wrongSchema.utf8)))
    }

    // MARK: - Recovery UI state

    func testRecoveryShowsOutcomeAndReason() {
        let presenter = RecoveryPresenter()
        XCTAssertEqual(presenter.outcome, .safeMode)
        XCTAssertEqual(presenter.reason, "crash_loop")

        let english = presenter.content(locale: .en)
        XCTAssertEqual(english.titleKey, "recovery.title")
        XCTAssertEqual(english.outcomeToken, "safe_mode")
        XCTAssertEqual(
            english.outcomeText,
            Strings.text("recovery.outcome.safe_mode", locale: .en)
        )
        XCTAssertEqual(english.reasonLabelKey, "recovery.reason.label")
        XCTAssertEqual(english.reasonToken, "crash_loop")
        XCTAssertEqual(
            english.reasonText,
            Strings.text("recovery.reason.crash_loop", locale: .en)
        )
        XCTAssertEqual(english.readOnlyKey, "recovery.read_only")
        XCTAssertTrue(
            english.detailRows.contains { $0.text.contains("store.activation.health") },
            "details show the store-reported failure"
        )

        let russian = presenter.content(locale: .ru)
        XCTAssertEqual(
            russian.outcomeText,
            Strings.text("recovery.outcome.safe_mode", locale: .ru)
        )
        XCTAssertEqual(
            russian.reasonText,
            Strings.text("recovery.reason.crash_loop", locale: .ru)
        )
        XCTAssertNotEqual(english.outcomeText, russian.outcomeText)
        XCTAssertNotEqual(english.reasonText, russian.reasonText)
    }

    func testRecoveryHasNoActionButtonsUnderD5a() {
        let presenter = RecoveryPresenter()
        let content = presenter.content(locale: .en)
        let forbidden = ["retry", "rollback", "disable", "disable_third_party", "rollback_last_good"]
        let controls = content.controlKeys + content.actionKeys

        XCTAssertEqual(
            content.controlKeys,
            ["recovery.details", "recovery.copy_diagnostics"],
            "D5(a) renders only details and copy diagnostics"
        )
        XCTAssertTrue(content.actionKeys.isEmpty, "D5(a) has no action controls")
        for name in forbidden {
            XCTAssertFalse(
                controls.contains { $0.lowercased().contains(name) },
                "no \(name) control may be rendered under D5(a)"
            )
        }
        XCTAssertEqual(presenter.report?.actions.count, 3)
        XCTAssertNotNil(presenter.report?.actions.first { $0.action == .disableThirdParty })
        XCTAssertNotNil(presenter.report?.actions.first { $0.action == .rollbackLastGood })
        XCTAssertNil(presenter.actionControls.first, "store actions never become UI controls")
        XCTAssertTrue(presenter.actionControls.isEmpty)
    }

    func testCopyDiagnosticsCopiesStoreJson() throws {
        let clipboard = RecordingRecoveryClipboard()
        let presenter = RecoveryPresenter(clipboard: clipboard)
        presenter.copyDiagnostics()

        let fixture = try String(contentsOf: Self.fixtureURL, encoding: .utf8)
        XCTAssertEqual(clipboard.copies.count, 1)
        XCTAssertEqual(clipboard.copies.first, fixture)
        XCTAssertEqual(clipboard.copies.first, BootReport.pinnedFixtureJSON)
        XCTAssertTrue(presenter.didCopyDiagnostics)

        let copied = try XCTUnwrap(clipboard.copies.first)
        XCTAssertFalse(copied.contains("diagnostics_path"))
        XCTAssertFalse(copied.contains("/Users"))
        XCTAssertFalse(copied.contains("/private"))
        XCTAssertFalse(copied.contains("file://"))
        XCTAssertFalse(copied.contains("secret"))
        XCTAssertFalse(copied.contains("token"))

        // Absolute diagnostics paths and secret-bearing unknown fields are
        // rejected at decode time, so they cannot reach the clipboard.
        let withAbsolutePath = """
        {"schema":"fastform.boot-report/1","outcome":"safe_mode","reason":"crash_loop","failed":[],"pending":[],"skipped":[],"warnings":[],"actions":[],"truncated":false,"diagnostics_path":"/Users/alice/store/boot.json"}
        """
        XCTAssertThrowsError(try BootReport.decode(Data(withAbsolutePath.utf8)))

        let withSecret = """
        {"schema":"fastform.boot-report/1","outcome":"safe_mode","reason":"crash_loop","failed":[],"pending":[],"skipped":[],"warnings":[],"actions":[],"truncated":false,"secret":"hunter2"}
        """
        XCTAssertThrowsError(try BootReport.decode(Data(withSecret.utf8)))

        let withSafeRelativePath = """
        {"schema":"fastform.boot-report/1","outcome":"safe_mode","reason":"crash_loop","failed":[],"pending":[],"skipped":[],"warnings":[],"actions":[],"truncated":false,"diagnostics_path":"diagnostics.json"}
        """
        let decoded = try BootReport.decode(Data(withSafeRelativePath.utf8))
        XCTAssertEqual(decoded.diagnosticsPath, "diagnostics.json")
    }

    func testReadOnlyDocumentBlocksMutations() throws {
        let bridge = try FastForm(actor: 1, nextSeq: 1, nextOp: 2)
        let objectID = try addStroke(to: bridge)
        let generation = bridge.generation
        let children = try bridge.children(of: .root)

        let adapter = DocumentEditingAdapter(bridge: bridge, readOnly: true)
        XCTAssertTrue(adapter.isReadOnly)
        XCTAssertThrowsError(try adapter.apply(.delete([objectID]))) { error in
            XCTAssertEqual(error as? DocumentEditingError, .readOnly)
        }
        XCTAssertEqual(bridge.generation, generation)
        XCTAssertEqual(try bridge.children(of: .root), children)

        let counting = CountingDocumentEditing()
        let readOnly = ReadOnlyDocumentEditing(wrapping: counting)
        XCTAssertTrue(readOnly.isReadOnly)
        XCTAssertThrowsError(try readOnly.apply(.delete([objectID]))) { error in
            XCTAssertEqual(error as? DocumentEditingError, .readOnly)
        }
        XCTAssertEqual(counting.calls, 0, "read-only wrapper never forwards an edit")

        let ui = CountingUIApplier()
        let applier = EffectApplier(document: readOnly, ui: ui)
        let result = applier.apply(
            [.select(.empty), .applyEdit(.delete([objectID]))],
            allowedEffects: [.select, .applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        guard case .failure(let slotError) = result else {
            return XCTFail("read-only edit must be rejected")
        }
        XCTAssertEqual(slotError, .denied)
        XCTAssertEqual(counting.calls, 0)
        XCTAssertEqual(ui.transactions, 0, "denied before staging UI effects")

        let presenter = CanvasPresenter(bridge: bridge, target: .pad)
        let document = try BootReport.pinnedFixtureDocument()
        presenter.enterReadOnly(document: document)
        XCTAssertTrue(presenter.isReadOnly)
        XCTAssertEqual(presenter.recoveryDocument, document)
        XCTAssertTrue(presenter.editing?.isReadOnly == true)
        XCTAssertNil(presenter.applyEdit(.delete([objectID])))

        let eraser = CountingEraserControl()
        presenter.configureEraser(eraser)
        presenter.beginEraser(at: PointRef(x: 0, y: 0))
        presenter.updateEraser(samples: [])
        _ = presenter.endEraser()
        XCTAssertEqual(eraser.beginCalls, 0)
        XCTAssertEqual(eraser.updateCalls, 0)
        XCTAssertEqual(eraser.endCalls, 0)

        let selection = CountingSelectionControl()
        presenter.configureSelection(selection)
        presenter.beginSelection(at: PointRef(x: 0, y: 0))
        _ = presenter.updateSelection(samples: [])
        _ = presenter.endSelection()
        presenter.commitTransform(
            TransformDelta(kind: .translate, translation: PointRef(x: 5, y: 0)),
            for: SelectionModel(ids: [objectID])
        )
        presenter.groupSelection()
        XCTAssertEqual(selection.beginCalls, 0)
        XCTAssertEqual(selection.updateCalls, 0)
        XCTAssertEqual(selection.endCalls, 0)
        XCTAssertEqual(selection.transformCalls, 0)
        XCTAssertEqual(selection.groupCalls, 0)

        presenter.undo()
        presenter.redo()
        presenter.clear()
        XCTAssertEqual(bridge.generation, generation)
        XCTAssertEqual(try bridge.children(of: .root), children)
    }

    // MARK: - P7a gate and policy ownership

    func testP7aUsesPinnedFixtureBeforeM3Gate() throws {
        XCTAssertEqual(P7aGate.current, .m3Review)
        XCTAssertFalse(P7aGate.current.acceptsLiveStore)
        XCTAssertFalse(P7aGate.m3Review.acceptsLiveStore)
        XCTAssertTrue(P7aGate.m3Accepted.acceptsLiveStore)

        var liveCalls = 0
        let liveJSON = """
        {"schema":"fastform.boot-report/1","outcome":"normal","reason":"ok","failed":[],"pending":[],"skipped":[],"warnings":[],"actions":[],"truncated":false}
        """
        let liveDocument = try document(from: liveJSON)
        let preGate = RecoveryPresenter(
            gate: .m3Review,
            liveLoader: {
                liveCalls += 1
                return liveDocument
            }
        )
        XCTAssertEqual(liveCalls, 0, "pre-gate recovery must not open the live store")
        XCTAssertEqual(preGate.document?.rawJSON, BootReport.pinnedFixtureJSON)
        XCTAssertEqual(preGate.outcome, .safeMode)
        XCTAssertEqual(preGate.reason, "crash_loop")

        let fixture = try Data(contentsOf: Self.fixtureURL)
        XCTAssertEqual(
            Data(BootReport.pinnedFixtureJSON.utf8),
            fixture,
            "embedded fixture is byte-for-byte pinned to the committed ADR fixture"
        )
        let pinned = try BootReport.pinnedFixtureDocument()
        XCTAssertEqual(pinned.rawJSON, BootReport.pinnedFixtureJSON)
        XCTAssertEqual(pinned.report, try BootReport.decode(fixture))

        // The gate switch is wired: once M3 is accepted the live store is
        // the source (the M3 package itself stays `status: review`).
        let accepted = RecoveryPresenter(
            gate: .m3Accepted,
            liveLoader: {
                liveCalls += 1
                return liveDocument
            }
        )
        XCTAssertEqual(liveCalls, 1)
        XCTAssertEqual(accepted.outcome, .normal)
        XCTAssertEqual(accepted.reason, "ok")
    }

    func testRecoveryDoesNotDuplicateStorePolicy() throws {
        // A report whose outcome/reason do not match what a local policy
        // heuristic would derive: the UI must render the store decision.
        let inconsistentSafeMode = """
        {"schema":"fastform.boot-report/1","outcome":"safe_mode","reason":"unexpected_token","failed":[],"pending":[],"skipped":[],"warnings":[],"actions":[{"action":"rollback_last_good","available":true,"unavailable_reason":null}],"truncated":false}
        """
        let safeModePresenter = RecoveryPresenter(
            document: try document(from: inconsistentSafeMode)
        )
        XCTAssertEqual(safeModePresenter.outcome, .safeMode)
        XCTAssertEqual(safeModePresenter.reason, "unexpected_token")
        XCTAssertEqual(
            safeModePresenter.localizedOutcome(locale: .en),
            Strings.text("recovery.outcome.safe_mode", locale: .en)
        )
        XCTAssertEqual(
            safeModePresenter.localizedReason(locale: .en),
            "unexpected_token",
            "unknown tokens are shown as store data, never re-derived"
        )
        XCTAssertEqual(safeModePresenter.document?.rawJSON, inconsistentSafeMode)
        XCTAssertTrue(safeModePresenter.content(locale: .en).actionKeys.isEmpty)

        // A normal outcome with failed[] entries stays normal/ok: the host
        // does not recompute outcome from the failed array.
        let normalWithFailures = """
        {"schema":"fastform.boot-report/1","outcome":"normal","reason":"ok","failed":[{"id":"com.example.x","version":"1.0.0","code":"store.activation.health","detail":"health check failed","attempts":1}],"pending":[],"skipped":[],"warnings":[{"code":"store.warning","detail":"detail"}],"actions":[{"action":"disable_third_party","available":true,"unavailable_reason":null}],"truncated":true,"generation":2,"current":2,"last_good":1}
        """
        let normalPresenter = RecoveryPresenter(
            document: try document(from: normalWithFailures)
        )
        XCTAssertEqual(normalPresenter.outcome, .normal)
        XCTAssertEqual(normalPresenter.reason, "ok")
        XCTAssertEqual(
            normalPresenter.localizedOutcome(locale: .ru),
            Strings.text("recovery.outcome.normal", locale: .ru)
        )
        XCTAssertEqual(
            normalPresenter.localizedReason(locale: .ru),
            Strings.text("recovery.reason.ok", locale: .ru)
        )
        XCTAssertEqual(normalPresenter.document?.rawJSON, normalWithFailures)
        XCTAssertTrue(normalPresenter.detailRows(locale: .en).contains { $0.text.contains("store.activation.health") })
        XCTAssertTrue(normalPresenter.content(locale: .en).actionKeys.isEmpty)
    }

    // MARK: - Localization

    func testRecoveryStringsAreLocalized() {
        let english = Strings.en
        let russian = Strings.ru
        XCTAssertEqual(Set(english.keys), Set(russian.keys), "en/ru catalogs have equal key sets")
        let keys = RecoveryPresenter.localizationKeys + SettingsPresenter.localizationKeys
        XCTAssertFalse(keys.isEmpty)
        for key in keys {
            let en = Strings.text(key, locale: .en)
            let ru = Strings.text(key, locale: .ru)
            XCTAssertNotNil(english[key], "missing en recovery/settings key \(key)")
            XCTAssertNotNil(russian[key], "missing ru recovery/settings key \(key)")
            XCTAssertNotEqual(en, key, "en string missing for \(key)")
            XCTAssertNotEqual(ru, key, "ru string missing for \(key)")
            XCTAssertFalse(en.isEmpty)
            XCTAssertFalse(ru.isEmpty)
            XCTAssertNotEqual(en, ru, "ru string must be localized for \(key)")
        }
        for key in english.keys where key.hasPrefix("recovery.") || key.hasPrefix("settings.") {
            XCTAssertNotNil(russian[key], "missing ru counterpart for \(key)")
            XCTAssertNotEqual(english[key], russian[key], "localized \(key)")
        }

        let presenter = RecoveryPresenter()
        XCTAssertEqual(
            presenter.localizedOutcome(locale: .en),
            Strings.text("recovery.outcome.safe_mode", locale: .en)
        )
        XCTAssertEqual(
            presenter.localizedOutcome(locale: .ru),
            Strings.text("recovery.outcome.safe_mode", locale: .ru)
        )
        XCTAssertNotEqual(presenter.localizedOutcome(locale: .en), "safe_mode")
        XCTAssertEqual(
            presenter.localizedReason(locale: .en),
            Strings.text("recovery.reason.crash_loop", locale: .en)
        )
        XCTAssertEqual(
            presenter.localizedReason(locale: .ru),
            Strings.text("recovery.reason.crash_loop", locale: .ru)
        )
        for key in SettingsPresenter.localizationKeys {
            XCTAssertNotNil(Strings.en[key])
            XCTAssertNotNil(Strings.ru[key])
        }
        XCTAssertEqual(AppearanceSetting.light.labelKey, "settings.appearance.light")
        XCTAssertEqual(AppearanceSetting.dark.labelKey, "settings.appearance.dark")
        XCTAssertEqual(AppearanceSetting.system.labelKey, "settings.appearance.system")
    }

    // MARK: - Settings

    func testSettingsAppearanceLanguageAndFingerDrawing() throws {
        let suite = "dev.fastform.settings.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock {
            defaults.removePersistentDomain(forName: suite)
        }

        let settings = SettingsPresenter(
            defaults: defaults,
            target: .pad,
            prefersPencilOnlyDrawing: false
        )
        XCTAssertEqual(settings.appearance, .system)
        XCTAssertEqual(settings.language, .en)
        XCTAssertFalse(settings.inputPolicy.effectiveDrawWithFinger)

        settings.setAppearance(.dark)
        settings.setLanguage(.ru)

        // First Pencil contact latches finger drawing off.
        settings.observePencilTouch()
        XCTAssertTrue(settings.inputState.pencilSeen)
        XCTAssertFalse(settings.inputPolicy.effectiveDrawWithFinger)

        // The manual override wins over the Pencil latch.
        settings.setDrawWithFinger(true)
        XCTAssertTrue(settings.inputState.manualOverride)
        XCTAssertTrue(settings.inputPolicy.effectiveDrawWithFinger)
        XCTAssertTrue(settings.effectiveDrawWithFinger)

        // Persists across relaunch.
        let relaunched = SettingsPresenter(
            defaults: defaults,
            target: .pad,
            prefersPencilOnlyDrawing: false
        )
        XCTAssertEqual(relaunched.appearance, .dark)
        XCTAssertEqual(relaunched.language, .ru)
        XCTAssertTrue(relaunched.inputState.pencilSeen)
        XCTAssertTrue(relaunched.inputState.manualOverride)
        XCTAssertTrue(relaunched.inputPolicy.effectiveDrawWithFinger)
        XCTAssertEqual(relaunched.appearance.labelKey, "settings.appearance.dark")

        // Wired to canvas/router: a later Pencil latch does not override the
        // manual choice, and settings never make the document read-only.
        let canvas = CanvasPresenter(
            cameraStore: defaults,
            target: .pad,
            prefersPencilOnlyDrawing: false
        )
        canvas.configureSettings(relaunched)
        let router = GestureRouter(policy: canvas.inputPolicy)
        router.onPolicyChange = { canvas.applyInputPolicyState($0) }
        canvas.onInputPolicyChanged = { router.policy = $0 }

        _ = router.process(GestureTouch(
            id: 1, kind: .pencil, phase: .began, location: Vec2(x: 10, y: 10), timestamp: 1.0
        ))
        _ = router.process(GestureTouch(
            id: 1, kind: .pencil, phase: .ended, location: Vec2(x: 10, y: 10), timestamp: 1.02
        ))
        XCTAssertTrue(canvas.inputPolicy.state.pencilSeen)
        XCTAssertTrue(canvas.inputPolicy.effectiveDrawWithFinger, "manual override wins over latch")
        XCTAssertFalse(canvas.isReadOnly, "settings do not block drawing")

        // A direct finger drag starts a stroke with draw-with-finger on.
        let events = router.process(GestureTouch(
            id: 2, kind: .direct, phase: .began, location: Vec2(x: 20, y: 20), timestamp: 1.5
        ))
        XCTAssertTrue(events.contains { event in
            if case .strokeBegan(_, .direct, _) = event { return true }
            return false
        }, "manual draw-with-finger override allows finger drawing")

        // Changing appearance/language does not touch drawing ability.
        relaunched.setAppearance(.light)
        relaunched.setLanguage(.en)
        XCTAssertFalse(canvas.isReadOnly)
        XCTAssertEqual(canvas.inputPolicy.effectiveDrawWithFinger, relaunched.effectiveDrawWithFinger)
    }
}
