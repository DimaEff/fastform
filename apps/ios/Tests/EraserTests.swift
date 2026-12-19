import XCTest
@testable import FastFormDemo

/// Shared fixture for the Task 16 eraser tests: one real `FfDoc` through
/// `FastForm`, the production `CFFEraserSession` over `ff_tool_*`, the
/// `EraserPresenter` and the `CanvasPresenter` that mirrors the session.
final class EraserTestSupport {
    let bridge: FastForm
    let session: CFFEraserSession
    let presenter: EraserPresenter
    let canvas: CanvasPresenter
    private var nextSeed: UInt64 = 1

    init(actor: UInt64 = 1) throws {
        bridge = try FastForm(actor: actor, nextSeq: 1, nextOp: 2)
        session = CFFEraserSession(bridge: bridge)
        presenter = EraserPresenter(tool: session)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "eraser.tests.\(UUID().uuidString)"))
        canvas = CanvasPresenter(bridge: bridge, cameraStore: defaults)
        canvas.configureEraser(presenter)
    }

    static func sample(
        x: Float,
        y: Float,
        t: UInt64 = 1,
        pressure: Float = 1
    ) -> SlotSample {
        SlotSample(
            x: x,
            y: y,
            pressure: pressure,
            tiltX: 0,
            tiltY: 0,
            tMicros: t
        )
    }

    /// Creates one committed stroke from `from` to `to` and returns its new
    /// object id.
    @discardableResult
    func addStroke(
        from: (Float, Float),
        to: (Float, Float),
        seed: UInt64? = nil
    ) throws -> ObjIdRef {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let strokeSeed = seed ?? nextSeed
        nextSeed = max(nextSeed, strokeSeed) + 1
        let stroke = try bridge.beginStroke(params: params, seed: strokeSeed)
        var first = FfSample()
        first.x = from.0
        first.y = from.1
        first.pressure = 0.5
        first.tilt_x = 0
        first.tilt_y = 0
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = to.0
        second.y = to.1
        second.pressure = 0.5
        second.tilt_x = 0
        second.tilt_y = 0
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
        let children = try bridge.children(of: .root)
        return try XCTUnwrap(children.last)
    }

    func children() throws -> [ObjIdRef] {
        try bridge.children(of: .root)
    }

    func history() throws -> HistorySnapshot {
        try bridge.historyView()
    }
}

/// A tool session whose begin fails with an FFI status, for the error-dialog
/// mapping assertion.
private final class FailingEraserSession: EraserToolSession {
    var sessionActive: Bool { false }

    func begin(eraserMode: UInt32, tolerance: Float) throws {
        XCTAssertEqual(eraserMode, EraserMode.object.wireValue)
        throw FastFormError(operation: "ff_tool_begin", status: 13)
    }

    func update(samples: [SlotSample]) throws -> [ObjIdRef] { [] }

    func end() throws -> (applied: Bool, generation: UInt64) { (false, 0) }

    func cancel() {}
}

private final class EraserRecordingHostSink: HostCommandSink {
    var commands: [CommandId] = []

    func perform(_ command: CommandId) -> SlotError? {
        commands.append(command)
        return nil
    }
}

/// T0 eraser over the `ff_tool_*` session protocol (`plan/59` Task 16,
/// `design/48 §4.3`, `§2.10`, `§2.12`, `§4.4`).
final class EraserTests: XCTestCase {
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

    private func assertProtocolError(
        _ error: Error,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        guard let ffi = error as? FastFormError else {
            return XCTFail("expected FastFormError, got \(error)", file: file, line: line)
        }
        XCTAssertEqual(ffi.status, 13, "Protocol status", file: file, line: line)
        XCTAssertEqual(ffi.key, "error.protocol", file: file, line: line)
    }

    func testEraserPreviewHighlightsHits() throws {
        let harness = try EraserTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))
        let generation = harness.bridge.generation
        let undoDepth = try harness.history().undoDepth

        harness.canvas.setActiveTool(.eraser)
        harness.canvas.beginEraser(at: PointRef(x: 20, y: 10), inputKind: .pencil)
        XCTAssertEqual(harness.canvas.eraserPreview.hitIDs, [first])
        XCTAssertEqual(harness.presenter.preview.hitIDs, [first])
        XCTAssertEqual(harness.canvas.eraserHighlightBounds.count, 1)
        XCTAssertTrue(harness.canvas.toolSessionActive)
        XCTAssertFalse(EraserPreviewOverlay.allowsHitTesting)
        XCTAssertEqual(try harness.children(), [first, second])
        XCTAssertEqual(
            harness.bridge.generation,
            generation,
            "preview highlights hit ids without mutating the document"
        )
        XCTAssertEqual(try harness.history().undoDepth, undoDepth)

        let updated = harness.canvas.updateEraser(samples: [
            EraserTestSupport.sample(x: 70, y: 10, t: 2),
        ])
        XCTAssertEqual(updated.hitIDs, [first, second], "a sweep highlights every crossed object")
        XCTAssertEqual(harness.canvas.eraserPreview.hitIDs, [first, second])
        XCTAssertEqual(harness.canvas.eraserHighlightBounds.count, 2)
        XCTAssertEqual(try harness.children(), [first, second])
        XCTAssertEqual(harness.bridge.generation, generation)

        harness.canvas.cancelEraser()
        XCTAssertTrue(harness.canvas.eraserPreview.isEmpty)
        XCTAssertEqual(harness.canvas.eraserHighlightBounds.count, 0)
        XCTAssertEqual(try harness.children(), [first, second])
        XCTAssertEqual(harness.bridge.generation, generation)
    }

    func testEraserCommitDeletesOnEnd() throws {
        let harness = try EraserTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))
        let generation = harness.bridge.generation
        let undoDepth = try harness.history().undoDepth

        harness.canvas.beginEraser(at: PointRef(x: 20, y: 10), inputKind: .pencil)
        XCTAssertEqual(harness.canvas.eraserPreview.hitIDs, [first])

        let commit = try XCTUnwrap(harness.canvas.endEraser())
        XCTAssertTrue(commit.applied)
        XCTAssertEqual(commit.hitIDs, [first])
        XCTAssertEqual(commit.generation, generation + 1)
        XCTAssertEqual(
            try harness.children(),
            [second],
            "end commits EraseOp::Delete for hit objects only"
        )
        XCTAssertEqual(harness.bridge.generation, generation + 1)
        XCTAssertEqual(try harness.history().undoDepth, undoDepth + 1)
        XCTAssertFalse(harness.presenter.isSessionActive)
        XCTAssertFalse(harness.canvas.toolSessionActive)
        XCTAssertTrue(harness.canvas.eraserPreview.isEmpty)
    }

    func testEraserCancelKeepsDocument() throws {
        let harness = try EraserTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))
        let generation = harness.bridge.generation
        let undoDepth = try harness.history().undoDepth
        let objectCount = harness.bridge.objectCount

        harness.canvas.beginEraser(at: PointRef(x: 20, y: 10), inputKind: .pencil)
        XCTAssertEqual(harness.canvas.eraserPreview.hitIDs, [first])
        XCTAssertTrue(harness.canvas.toolSessionActive)

        harness.canvas.cancelEraser()
        harness.canvas.cancelEraser()
        XCTAssertFalse(harness.presenter.isSessionActive)
        XCTAssertFalse(harness.canvas.toolSessionActive)
        XCTAssertTrue(harness.canvas.eraserPreview.isEmpty)
        XCTAssertEqual(try harness.children(), [first, second])
        XCTAssertEqual(harness.bridge.objectCount, objectCount)
        XCTAssertEqual(harness.bridge.generation, generation)
        XCTAssertEqual(try harness.history().undoDepth, undoDepth)
    }

    func testEraserModeIsObjectOnly() throws {
        XCTAssertEqual(EraserMode.allCases, [.object])
        XCTAssertEqual(EraserMode.object.rawValue, 0)
        XCTAssertEqual(EraserMode.object.wireValue, 0)
        XCTAssertTrue(EraserMode.object.isObjectLevel)
        XCTAssertNil(EraserMode(rawValue: 1), "pixel Mask is M5 and is not selectable in M4")
        XCTAssertNil(EraserMode(rawValue: 2), "pixel Split is M5 and is not selectable in M4")
        XCTAssertFalse(EraserMode.supportsPixelMask)
        XCTAssertFalse(EraserMode.supportsSplit)
        XCTAssertFalse(EraserMode.pixelModesAvailable)
        XCTAssertEqual(EraserPresenter.defaultMode, .object)

        XCTAssertEqual(EraserMode.gesture(kind: .pencil, isLongPress: false), .erase)
        XCTAssertEqual(EraserMode.gesture(kind: .finger, isLongPress: true), .contextMenu)
        XCTAssertEqual(EraserMode.gesture(kind: .finger, isLongPress: false), .navigate)

        var toolState = ToolState()
        toolState.select(.eraser)
        XCTAssertEqual(toolState.activeTool, .eraser)
        XCTAssertEqual(toolState.eraserMode, .object)
        XCTAssertFalse(ToolState.eraserPixelControlsAvailable)
        toolState.setEraserMode(.object)
        XCTAssertEqual(toolState.eraserMode, .object)

        // Finger long press opens the context menu without a hidden mutation;
        // finger contact never starts an erasing session.
        let harness = try EraserTestSupport()
        let stroke = try harness.addStroke(from: (10, 10), to: (30, 10))
        let generation = harness.bridge.generation
        let menu = harness.canvas.fingerLongPress(at: PointRef(x: 20, y: 10))
        XCTAssertNotNil(menu)
        XCTAssertFalse(harness.presenter.isSessionActive)
        XCTAssertFalse(harness.canvas.toolSessionActive)
        XCTAssertEqual(try harness.children(), [stroke])
        XCTAssertEqual(harness.bridge.generation, generation)
        try harness.presenter.begin(at: PointRef(x: 20, y: 10), inputKind: .finger)
        XCTAssertFalse(harness.presenter.isSessionActive)
        XCTAssertEqual(try harness.children(), [stroke])
        XCTAssertEqual(harness.bridge.generation, generation)
    }

    func testEraserHasNoPixelMaskUi() throws {
        let state = UiState(tool: .eraser)
        let toolState = ToolState(activeTool: .eraser)
        let node = ToolOptionsPresenter.present(state, toolState: toolState)
        try UiNodeValidator.validate(node)
        let nodes = collectNodes(node)

        XCTAssertTrue(nodes.contains { $0.id == "tool-options.title" })
        XCTAssertFalse(nodes.contains { $0.id == "tool-options.selection-mode" })
        for item in nodes {
            let id = item.id.lowercased()
            XCTAssertFalse(id.contains("mask"), item.id)
            XCTAssertFalse(id.contains("split"), item.id)
            guard case .leaf(let leaf) = item.content else { continue }
            XCTAssertNotEqual(leaf.kind, .segmented, "no mode segmented control in M4 eraser UI")
            switch leaf.fields {
            case .text(let key, _):
                let value = (key ?? "").lowercased()
                XCTAssertFalse(value.contains("mask"))
                XCTAssertFalse(value.contains("split"))
            case .button(let key, _, _):
                let value = key.lowercased()
                XCTAssertFalse(value.contains("mask"))
                XCTAssertFalse(value.contains("split"))
            case .segmented(let options, _):
                for option in options {
                    let key = option.labelKey.lowercased()
                    XCTAssertFalse(key.contains("mask"))
                    XCTAssertFalse(key.contains("split"))
                }
            default:
                break
            }
        }
        XCTAssertFalse(ToolState.eraserPixelControlsAvailable)
        XCTAssertFalse(EraserMode.pixelModesAvailable)
        XCTAssertFalse(EraserMode.supportsPixelMask)
        XCTAssertFalse(EraserMode.supportsSplit)
    }

    func testEraserUndoRestoresStroke() throws {
        let harness = try EraserTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))
        let originalBounds = try harness.bridge.objectInfo(id: first).boundsWorld
        let generation = harness.bridge.generation

        harness.canvas.beginEraser(at: PointRef(x: 20, y: 10), inputKind: .pencil)
        _ = try XCTUnwrap(harness.canvas.endEraser())
        XCTAssertEqual(try harness.children(), [second])
        XCTAssertEqual(harness.bridge.generation, generation + 1)
        XCTAssertTrue(harness.canvas.undoEnabled)

        harness.canvas.undo()
        XCTAssertEqual(
            try harness.children(),
            [first, second],
            "undo after erase restores the stroke"
        )
        XCTAssertEqual(try harness.bridge.objectInfo(id: first).boundsWorld, originalBounds)
        XCTAssertEqual(harness.bridge.generation, generation + 2)
        XCTAssertTrue(harness.canvas.redoEnabled)

        harness.canvas.redo()
        XCTAssertEqual(try harness.children(), [second])
    }

    func testEraserIsReachableFromPalette() throws {
        XCTAssertEqual(ToolId.paletteOrder, [.brush, .eraser, .select, .insert])
        XCTAssertEqual(ToolId.paletteOrder.count, 4)
        XCTAssertEqual(ToolId.eraser.labelKey, "tool.eraser")
        XCTAssertEqual(ToolId.eraser.iconId, "icon.eraser")
        XCTAssertEqual(ToolId.eraser.command, .toolEraser)
        XCTAssertEqual(ToolId(command: .toolEraser), .eraser)
        XCTAssertEqual(CommandId(rawValue: "tool.eraser"), .toolEraser)

        let node = ToolPalettePresenter.present(
            UiState(tool: .eraser),
            toolState: ToolState(activeTool: .eraser)
        )
        try UiNodeValidator.validate(node)
        let nodes = collectNodes(node)
        let eraserNode = try XCTUnwrap(nodes.first { $0.id == "tool-palette.tool.eraser" })
        let eraserLeaf = try XCTUnwrap(leaf(of: eraserNode))
        XCTAssertEqual(eraserLeaf.kind, .button)
        XCTAssertEqual(eraserLeaf.command, .toolEraser)
        XCTAssertEqual(eraserLeaf.style.color, .colorAccent)
        XCTAssertEqual(eraserLeaf.selected, "tool.active")
        guard case .button(let labelKey, let iconId, _) = eraserLeaf.fields else {
            return XCTFail("eraser palette entry is not a button leaf")
        }
        XCTAssertEqual(labelKey, "tool.eraser")
        XCTAssertEqual(iconId, "icon.eraser")

        let sink = EraserRecordingHostSink()
        let dispatcher = CommandDispatcher()
        _ = try dispatcher.dispatch(.selectTool(.eraser), host: sink)
        XCTAssertEqual(sink.commands, [.toolEraser])
    }

    func testEraserRespectsToolSessionProtocol() throws {
        let harness = try EraserTestSupport()
        let stroke = try harness.addStroke(from: (10, 10), to: (30, 10))
        let generation = harness.bridge.generation
        let objectCount = harness.bridge.objectCount
        let undoDepth = try harness.history().undoDepth
        let editing = DocumentEditingAdapter(bridge: harness.bridge)

        harness.canvas.beginEraser(at: PointRef(x: 20, y: 10), inputKind: .pencil)
        XCTAssertTrue(harness.presenter.isSessionActive)
        XCTAssertTrue(harness.canvas.toolSessionActive)
        XCTAssertTrue(harness.presenter.isUndoRedoDisabled)
        XCTAssertFalse(harness.canvas.undoEnabled, "undo is disabled during the active tool session")
        XCTAssertFalse(harness.canvas.redoEnabled)

        // No document mutation is allowed during the session except ff_tool_end.
        XCTAssertThrowsError(try harness.bridge.undo()) { self.assertProtocolError($0) }
        XCTAssertThrowsError(try harness.bridge.redo()) { self.assertProtocolError($0) }
        XCTAssertThrowsError(try harness.bridge.apply([0])) { self.assertProtocolError($0) }
        let sessionStroke = try harness.bridge.beginStroke(
            params: FfBrushParams(size: 4, opacity: 1, color: 0xFF1C1815, reserved: 0),
            seed: 99
        )
        var sessionSample = FfSample()
        sessionSample.x = 15
        sessionSample.y = 10
        sessionSample.pressure = 1
        try harness.bridge.push([sessionSample], into: sessionStroke)
        XCTAssertThrowsError(try harness.bridge.finish(sessionStroke)) {
            self.assertProtocolError($0)
        }
        harness.bridge.abort(sessionStroke)
        harness.bridge.free(sessionStroke)
        XCTAssertThrowsError(try editing.apply(.delete([stroke]))) {
            self.assertProtocolError($0)
        }
        harness.canvas.undo()
        XCTAssertEqual(harness.bridge.generation, generation)
        XCTAssertEqual(harness.bridge.objectCount, objectCount)
        XCTAssertEqual(try harness.children(), [stroke])
        XCTAssertEqual(try harness.history().undoDepth, undoDepth)

        // `ff_tool_end` commits once and releases the borrow guard.
        let commit = try XCTUnwrap(harness.canvas.endEraser())
        XCTAssertTrue(commit.applied)
        XCTAssertFalse(harness.canvas.toolSessionActive)
        XCTAssertFalse(harness.presenter.isSessionActive)
        XCTAssertEqual(try harness.children(), [])
        XCTAssertEqual(harness.bridge.generation, generation + 1)
        XCTAssertTrue(harness.canvas.undoEnabled)
        harness.canvas.undo()
        XCTAssertEqual(try harness.children(), [stroke])

        // Errors map their ff_status_key to the error dialog.
        let failure = EraserPresenter.failure(
            from: FastFormError(operation: "ff_tool_update", status: 13)
        )
        XCTAssertEqual(failure.status, 13)
        XCTAssertEqual(failure.key, "error.protocol")
        XCTAssertEqual(failure.dialog, .error)

        let failingPresenter = EraserPresenter(tool: FailingEraserSession())
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "eraser.failing.\(UUID().uuidString)"))
        let failingCanvas = CanvasPresenter(bridge: harness.bridge, cameraStore: defaults)
        failingCanvas.configureEraser(failingPresenter)
        failingCanvas.beginEraser(at: PointRef(x: 1, y: 1), inputKind: .pencil)
        XCTAssertEqual(failingCanvas.pendingDialog, .error)
        XCTAssertEqual(failingCanvas.lastDialogKey, "error.protocol")
    }
}
