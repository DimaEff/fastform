import Foundation
import XCTest
@testable import FastFormDemo

final class RecordingControlEventSink: ControlEventSink {
    private(set) var events: [ControlEvent] = []

    func send(_ event: ControlEvent) {
        events.append(event)
    }

    func clear() {
        events.removeAll()
    }
}

struct MapValueResolver: ValueResolving {
    var values: [ValueRef: ControlValue]
    var selections: [ValueRef: SegmentedValue] = [:]

    init(values: [ValueRef: ControlValue] = [:], selections: [ValueRef: SegmentedValue] = [:]) {
        self.values = values
        self.selections = selections
    }

    func value(for ref: ValueRef) -> ControlValue? {
        values[ref]
    }

    func isEnabled(_ ref: ValueRef) -> Bool {
        if case .bool(let enabled)? = values[ref] {
            return enabled
        }
        return false
    }

    func isSelected(_ option: SegmentedValue, for ref: ValueRef) -> Bool {
        if let selected = selections[ref] {
            return selected == option
        }
        guard let current = values[ref] else { return false }
        switch (current, option) {
        case (.string(let left), .string(let right)): return left == right
        case (.integer(let left), .integer(let right)): return left == right
        case (.number(let left), .number(let right)): return left == right
        case (.bool(let left), .boolean(let right)): return left == right
        default: return false
        }
    }
}

/// Interactive leaf binding tests (`design/50 §10.2`, `§10.6`).
final class UiBindingTests: XCTestCase {
    private func leaf(_ node: UiNode) -> Leaf? {
        if case .leaf(let leaf) = node.content { return leaf }
        return nil
    }

    private func collectNodes(_ node: UiNode) -> [UiNode] {
        var result = [node]
        switch node.content {
        case .stack(_, _, let children):
            for child in children { result.append(contentsOf: collectNodes(child)) }
        case .keyed(let child), .slot(_, let child):
            result.append(contentsOf: collectNodes(child))
        case .list(let items, _):
            for item in items { result.append(contentsOf: collectNodes(item)) }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: collectNodes(then))
            if let otherwise { result.append(contentsOf: collectNodes(otherwise)) }
        case .empty, .leaf, .pluginPanel:
            break
        }
        return result
    }

    private func sourceText(_ relative: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent(relative), encoding: .utf8)
    }

    func testLeafSliderToggleUseBoundValuesNotConstants() throws {
        let slider = Leaf(
            kind: .slider,
            fields: .slider(
                labelKey: "inspector.style.size",
                valueRef: "inspector.style.size",
                min: 1,
                max: 64,
                step: 0.5
            )
        )
        let toggle = Leaf(
            kind: .toggle,
            fields: .toggle(
                labelKey: "settings.pencil_prediction",
                valueRef: "settings.pencil_prediction"
            )
        )
        let resolver = MapValueResolver(values: [
            "inspector.style.size": .number(12.5),
            "settings.pencil_prediction": .bool(true),
        ])
        let sink = RecordingControlEventSink()

        XCTAssertEqual(DescriptorRenderer.binding(for: slider)?.valueRef, "inspector.style.size")
        XCTAssertEqual(DescriptorRenderer.binding(for: toggle)?.valueRef, "settings.pencil_prediction")
        XCTAssertEqual(LeafControl.sliderValue(slider, values: resolver), 12.5)
        XCTAssertEqual(LeafControl.sliderRange(slider).min, 1)
        XCTAssertTrue(LeafControl.toggleIsOn(toggle, values: resolver))
        XCTAssertTrue(LeafControl.isEnabled(slider, values: resolver))

        LeafControl.setSlider(slider, value: 20, values: resolver, events: sink)
        LeafControl.endEditing(slider, values: resolver, events: sink)
        LeafControl.setToggle(toggle, isOn: false, values: resolver, events: sink)
        XCTAssertEqual(sink.events, [
            .setControlValue(ref: "inspector.style.size", value: .number(20)),
            .controlEnded(ref: "inspector.style.size"),
            .setControlValue(ref: "settings.pencil_prediction", value: .bool(false)),
        ])

        // Disabled (fail-closed) leaves never emit events.
        sink.clear()
        let disabled = Leaf(
            kind: .slider,
            fields: .slider(
                labelKey: "inspector.style.size",
                valueRef: "inspector.style.size",
                min: 1,
                max: 64,
                step: 0.5
            ),
            enabled: "inspector.style.editable"
        )
        let disabledResolver = MapValueResolver(values: [
            "inspector.style.size": .number(12.5),
            "inspector.style.editable": .bool(false),
        ])
        LeafControl.setSlider(disabled, value: 30, values: disabledResolver, events: sink)
        XCTAssertTrue(sink.events.isEmpty)
        XCTAssertFalse(LeafControl.isEnabled(disabled, values: disabledResolver))

        // The renderer source must not fall back to SwiftUI `.constant`.
        let leafViews = try sourceText("apps/ios/Sources/Shared/UI/Render/LeafViews.swift")
        XCTAssertFalse(leafViews.contains(".constant"), "LeafViews must use bound values, not .constant")
        // Closed LeafKind vocabulary is unchanged by M5 bindings.
        XCTAssertEqual(LeafKind.allCases.count, 16)
    }

    func testLeafSegmentedEmitsControlValueOrCommand() {
        let modeLeaf = Leaf(
            kind: .segmented,
            fields: .segmented(
                options: [
                    SegmentedOption(
                        id: "selection.mode.tap",
                        labelKey: "selection.mode.tap",
                        value: .string("selection.mode.tap")
                    ),
                    SegmentedOption(
                        id: "selection.mode.lasso",
                        labelKey: "selection.mode.lasso",
                        value: .string("selection.mode.lasso")
                    ),
                ],
                valueRef: "selection.mode"
            )
        )
        let modeResolver = MapValueResolver(
            values: ["selection.mode": .string("selection.mode.tap")],
            selections: ["selection.mode": .string("selection.mode.tap")]
        )
        let sink = RecordingControlEventSink()
        var dispatched: [CommandId] = []
        let lasso = modeLeaf.fields
        guard case .segmented(let modeOptions, _) = lasso else {
            return XCTFail("mode leaf is segmented")
        }
        XCTAssertTrue(LeafControl.isSelected(modeOptions[0], leaf: modeLeaf, values: modeResolver))
        XCTAssertFalse(LeafControl.isSelected(modeOptions[1], leaf: modeLeaf, values: modeResolver))
        XCTAssertEqual(LeafControl.optionCommand(modeOptions[1]), .selectionModeLasso)
        XCTAssertTrue(LeafControl.activate(
            option: modeOptions[1],
            leaf: modeLeaf,
            values: modeResolver,
            events: sink,
            dispatch: { dispatched.append($0) }
        ))
        XCTAssertEqual(dispatched, [.selectionModeLasso], "option naming a CommandId takes the M4 path")
        XCTAssertTrue(sink.events.isEmpty)

        dispatched.removeAll()
        let formatLeaf = Leaf(
            kind: .segmented,
            fields: .segmented(
                options: [
                    SegmentedOption(
                        id: "export.format.png",
                        labelKey: "export.format.png",
                        value: .string("png")
                    ),
                    SegmentedOption(
                        id: "export.format.pdf",
                        labelKey: "export.format.pdf",
                        value: .string("pdf")
                    ),
                ],
                valueRef: "export.format"
            )
        )
        let formatResolver = MapValueResolver(values: ["export.format": .string("png")])
        guard case .segmented(let formatOptions, _) = formatLeaf.fields else {
            return XCTFail("format leaf is segmented")
        }
        XCTAssertTrue(LeafControl.isSelected(formatOptions[0], leaf: formatLeaf, values: formatResolver))
        XCTAssertNil(LeafControl.optionCommand(formatOptions[1]))
        XCTAssertTrue(LeafControl.activate(
            option: formatOptions[1],
            leaf: formatLeaf,
            values: formatResolver,
            events: sink,
            dispatch: { dispatched.append($0) }
        ))
        XCTAssertTrue(dispatched.isEmpty, "value options never dispatch a command")
        XCTAssertEqual(sink.events, [
            .setControlValue(ref: "export.format", value: .string("pdf")),
        ])

        // Disabled segmented leaves are a no-op.
        sink.clear()
        let disabledLeaf = Leaf(
            kind: .segmented,
            fields: formatLeaf.fields,
            enabled: "inspector.style.editable"
        )
        let disabledResolver = MapValueResolver(values: [
            "export.format": .string("png"),
            "inspector.style.editable": .bool(false),
        ])
        XCTAssertFalse(LeafControl.activate(
            option: formatOptions[1],
            leaf: disabledLeaf,
            values: disabledResolver,
            events: sink,
            dispatch: { dispatched.append($0) }
        ))
        XCTAssertTrue(sink.events.isEmpty)
        XCTAssertTrue(dispatched.isEmpty)
    }

    func testExportDialogValuesBindFromUiState() throws {
        let dialogState = ExportDialogState(
            format: "pdf",
            scale: 3,
            background: "white",
            area: .custom,
            hasCustomFrame: true,
            enabled: true
        )
        let state = UiState(
            objectCount: 1,
            exportFrame: ExportFrameState(
                mode: .custom,
                frame: RectRef(x: 0, y: 0, w: 120, h: 80)
            ),
            exportDialog: dialogState
        )
        let resolver = StateValueResolver(state: state)
        XCTAssertEqual(resolver.value(for: "export.format"), .string("pdf"))
        XCTAssertEqual(resolver.value(for: "export.scale"), .integer(3))
        XCTAssertEqual(resolver.value(for: "export.background"), .string("white"))
        XCTAssertEqual(resolver.value(for: "export.area"), .string("custom"))
        XCTAssertTrue(resolver.isSelected(.string("pdf"), for: "export.format"))
        XCTAssertFalse(resolver.isSelected(.string("png"), for: "export.format"))
        XCTAssertTrue(resolver.isSelected(.integer(3), for: "export.scale"))
        XCTAssertTrue(resolver.isSelected(.string("white"), for: "export.background"))
        XCTAssertTrue(resolver.isSelected(.string("custom"), for: "export.area"))

        let dialog = ExportPresenter.dialogNode(state: state)
        try UiNodeValidator.validate(dialog)
        let nodes = collectNodes(dialog)
        let sinks = RecordingControlEventSink()

        func checkSegmented(_ id: String, optionID: String, expectedRef: String, expectedValue: ControlValue) throws {
            let node = try XCTUnwrap(nodes.first { $0.id == id }, id)
            let leaf = try XCTUnwrap(self.leaf(node), id)
            guard case .segmented(let options, let valueRef) = leaf.fields else {
                return XCTFail("\(id) is segmented")
            }
            XCTAssertEqual(valueRef, expectedRef)
            let option = try XCTUnwrap(options.first { $0.id == optionID }, optionID)
            XCTAssertTrue(LeafControl.isSelected(option, leaf: leaf, values: resolver), "selected from UiState")
            XCTAssertTrue(LeafControl.activate(
                option: option,
                leaf: leaf,
                values: resolver,
                events: sinks,
                dispatch: { _ in }
            ))
            XCTAssertEqual(
                sinks.events.last,
                .setControlValue(ref: expectedRef, value: expectedValue)
            )
        }

        try checkSegmented("export.dialog.format", optionID: "export.format.pdf", expectedRef: "export.format", expectedValue: .string("pdf"))
        try checkSegmented("export.dialog.scale", optionID: "export.scale.3x", expectedRef: "export.scale", expectedValue: .integer(3))
        try checkSegmented("export.dialog.background", optionID: "export.background.white", expectedRef: "export.background", expectedValue: .string("white"))
        try checkSegmented("export.dialog.area", optionID: "export.area.custom", expectedRef: "export.area", expectedValue: .string("custom"))
    }

    func testValueResolverResolvesExportFrameInspectorAndDocumentRefs() {
        let draft = RestyleDraftState(
            style: StrokeStyleDraft(
                size: 7,
                opacity: 0.4,
                color: 0xFF11_2233,
                extra: ["w_min_ratio": .number(0.3)],
                enabled: true
            ),
            targetIds: [ObjIdRef(actor: 1, counter: 2)]
        )
        let customFrame = ExportFrameState(
            mode: .custom,
            frame: RectRef(x: 0, y: 0, w: 100, h: 80)
        )
        let state = UiState(
            tool: .eraser,
            selection: SelectionSummary(
                ids: [ObjIdRef(actor: 1, counter: 2)],
                bounds: RectRef(x: 0, y: 0, w: 10, h: 10)
            ),
            saveState: .failed,
            history: HistoryState(canUndo: true, canRedo: false, undoDepth: 1, redoDepth: 0),
            objectCount: 2,
            exportFrame: customFrame,
            exportDialog: ExportDialogState(
                format: "png",
                scale: 2,
                background: "canvas",
                area: .custom
            ),
            restyleDraft: draft
        )
        let resolver = StateValueResolver(state: state)
        XCTAssertEqual(resolver.value(for: "document.empty"), .bool(false))
        XCTAssertEqual(resolver.value(for: "document.hasObjects"), .bool(true))
        XCTAssertEqual(resolver.value(for: "exportFrame.custom"), .bool(true))
        XCTAssertEqual(resolver.value(for: "export.format"), .string("png"))
        XCTAssertEqual(resolver.value(for: "export.scale"), .integer(2))
        XCTAssertEqual(resolver.value(for: "export.background"), .string("canvas"))
        XCTAssertEqual(resolver.value(for: "export.area"), .string("custom"))
        XCTAssertEqual(resolver.value(for: "inspector.style.size"), .number(7))
        XCTAssertEqual(resolver.value(for: "inspector.style.opacity"), .number(40))
        XCTAssertEqual(resolver.value(for: "inspector.style.color"), .integer(0xFF11_2233))
        XCTAssertEqual(resolver.value(for: "inspector.style.extra.w_min_ratio"), .number(0.3))
        XCTAssertEqual(resolver.value(for: "inspector.style.editable"), .bool(true))
        XCTAssertEqual(resolver.value(for: "inspector.restyle.mixed"), .bool(true))
        XCTAssertEqual(resolver.value(for: "inspector.restyle.readonly"), .bool(true))
        XCTAssertEqual(resolver.value(for: "inspector.restyle.nonstroke"), .bool(true))
        XCTAssertEqual(resolver.value(for: "inspector.restyle.missing_brush"), .bool(true))
        XCTAssertEqual(resolver.value(for: "selection.nonempty"), .bool(true))
        XCTAssertEqual(resolver.value(for: "selection.single"), .bool(true))
        XCTAssertEqual(resolver.value(for: "selection.multi"), .bool(false))
        XCTAssertEqual(resolver.value(for: "tool.eraser"), .bool(true))
        XCTAssertEqual(resolver.value(for: "tool.brush"), .bool(false))
        XCTAssertEqual(resolver.value(for: "history.can_undo"), .bool(true))
        XCTAssertEqual(resolver.value(for: "document.save_failed"), .bool(true))
        XCTAssertEqual(resolver.value(for: "library.empty"), .bool(false))
        XCTAssertEqual(resolver.value(for: "recovery.active"), .bool(false))

        // Unknown refs fail closed; enabled checks require a bool value.
        XCTAssertNil(resolver.value(for: "unknown.ref"))
        XCTAssertFalse(resolver.isEnabled("unknown.ref"))
        XCTAssertFalse(resolver.isEnabled("inspector.style.size"))
        XCTAssertTrue(resolver.isEnabled("document.hasObjects"))
        XCTAssertTrue(resolver.isEnabled("exportFrame.custom"))
        XCTAssertTrue(resolver.isEnabled("inspector.style.editable"))

        // Empty document and invalid custom frame fail closed.
        let empty = StateValueResolver(state: UiState(
            objectCount: 0,
            exportFrame: ExportFrameState(mode: .custom, frame: nil),
            restyleDraft: RestyleDraftState(
                style: StrokeStyleDraft(enabled: false, disabledReasonKey: "inspector.restyle.mixed"),
                targetIds: []
            )
        ))
        XCTAssertEqual(empty.value(for: "document.empty"), .bool(true))
        XCTAssertEqual(empty.value(for: "document.hasObjects"), .bool(false))
        XCTAssertFalse(empty.isEnabled("document.hasObjects"))
        XCTAssertEqual(empty.value(for: "exportFrame.custom"), .bool(false))
        XCTAssertFalse(empty.isEnabled("exportFrame.custom"))
        XCTAssertFalse(empty.isEnabled("inspector.style.editable"))
    }

    func testDocumentEmptyTracksLiveObjectCountAfterDeleteAllAndUndo() throws {
        let harness = try SelectionTestSupport()
        let stroke = try harness.addStroke(from: (10, 10), to: (30, 10))
        let bridge = harness.bridge
        XCTAssertEqual(bridge.objectCount, 1)

        // Generation and selection never decide emptiness.
        var state = UiState(
            generation: 5,
            selection: SelectionSummary(
                ids: [stroke],
                bounds: RectRef(x: 0, y: 0, w: 20, h: 2)
            ),
            objectCount: bridge.objectCount
        )
        XCTAssertFalse(state.documentEmpty)
        var resolver = StateValueResolver(state: state)
        XCTAssertTrue(resolver.isEnabled("document.hasObjects"))
        let confirm = collectNodes(ExportPresenter.dialogNode(state: state))
            .first { $0.id == "export.dialog.confirm" }
        guard case .leaf(let confirmLeaf) = confirm?.content else {
            return XCTFail("confirm leaf missing")
        }
        XCTAssertEqual(confirmLeaf.enabled, "document.hasObjects")
        XCTAssertTrue(resolver.isEnabled(try XCTUnwrap(confirmLeaf.enabled)))

        // Delete all objects: objectCount becomes 0 even with non-empty
        // selection/generation in the stale snapshot field.
        _ = try harness.editing.apply(.delete([stroke]))
        XCTAssertEqual(bridge.objectCount, 0)
        state.generation = 6
        state.objectCount = bridge.objectCount
        XCTAssertTrue(state.documentEmpty)
        resolver = StateValueResolver(state: state)
        XCTAssertFalse(resolver.isEnabled("document.hasObjects"))
        XCTAssertTrue(resolver.isEnabled("document.empty"))

        // Undo restores the object: documentEmpty flips back.
        try bridge.undo()
        XCTAssertEqual(bridge.objectCount, 1)
        state.generation = 7
        state.selection = .empty
        state.objectCount = bridge.objectCount
        XCTAssertFalse(state.documentEmpty)
        resolver = StateValueResolver(state: state)
        XCTAssertTrue(resolver.isEnabled("document.hasObjects"))

        // UiStateStore actions update objectCount.
        let store = UiStateStore()
        var initial = UiState(generation: 1, objectCount: 3)
        _ = store.apply(.replaceState(initial))
        XCTAssertEqual(store.state.objectCount, 3)
        _ = store.apply(.updateObjectCount(0))
        XCTAssertEqual(store.state.objectCount, 0)
        XCTAssertTrue(store.state.documentEmpty)
        initial.objectCount = 4
        XCTAssertFalse(initial.documentEmpty)
    }

    func testStrokeStyleAdapterReadsAndDraftsExtra() throws {
        let harness = try SelectionTestSupport()
        let stroke = try harness.addStroke(from: (10, 10), to: (40, 12))
        let adapter = StrokeStyleAdapter(bridge: harness.bridge)

        let result = try adapter.readStrokeStyle([stroke])
        guard case .single(let info) = result else {
            return XCTFail("single stroke must read as .single, got \(result)")
        }
        XCTAssertEqual(info.size, 4, accuracy: 0.001)
        XCTAssertEqual(info.opacity, 1, accuracy: 0.001)
        XCTAssertEqual(info.color, 0xFF1C_1815)
        XCTAssertFalse(info.extraPresent)
        XCTAssertTrue(info.enabled)
        XCTAssertNil(info.disabledReasonKey)

        // Two different styles read as mixed; a non-stroke/missing id is
        // unsupported.
        let secondHarnessBridge = harness.bridge
        var params = FfBrushParams()
        params.size = 9
        params.opacity = 0.5
        params.color = 0xFF00_0000
        params.reserved = 0
        let second = try secondHarnessBridge.beginStroke(params: params, seed: 11)
        var a = FfSample()
        a.x = 60
        a.y = 10
        a.pressure = 0.5
        a._reserved = 0
        a.t_micros = 1
        var b = FfSample()
        b.x = 90
        b.y = 12
        b.pressure = 0.5
        b._reserved = 0
        b.t_micros = 2
        try secondHarnessBridge.push([a, b], into: second)
        try secondHarnessBridge.flush(second)
        let bytes = try secondHarnessBridge.finish(second)
        secondHarnessBridge.free(second)
        try secondHarnessBridge.apply(bytes)
        let secondID = try XCTUnwrap(try harness.bridge.children(of: .root).last)
        XCTAssertEqual(try adapter.readStrokeStyle([stroke, secondID]), .mixed)
        XCTAssertEqual(
            try adapter.readStrokeStyle([ObjIdRef(actor: 99, counter: 99)]),
            .unsupported
        )
        XCTAssertEqual(try adapter.readStrokeStyle([]), .unsupported)

        // The typed extra builder validates/encodes CBOR on the Rust side.
        let brush = BrushRef(id: "com.fastform.brush.pencil", version: "0.1.0")
        let fields: [String: ControlValue] = [
            "w_min_ratio": .number(0.4),
            "cap_segments": .integer(6),
        ]
        let extra = try adapter.draftExtra(brush: brush, fields: fields)
        XCTAssertFalse(extra.isEmpty)
        let decoded = try adapter.decodeExtra(brush: brush, extra: extra)
        XCTAssertEqual(decoded["cap_segments"], .integer(6))
        guard case .number(let ratio)? = decoded["w_min_ratio"] else {
            return XCTFail("w_min_ratio decodes as a number")
        }
        XCTAssertEqual(ratio, 0.4, accuracy: 0.001)
        XCTAssertThrowsError(
            try adapter.decodeExtra(brush: brush, extra: Data([0xFF, 0xFF]))
        )

        // Features/Inspector stays FFI-free: it only sees the neutral
        // protocols. A physical device cannot read the macOS checkout, so
        // the source scan runs on the simulator where #filePath is local.
        #if targetEnvironment(simulator)
        let inspectorURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inspector", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(
            at: inspectorURL,
            includingPropertiesForKeys: nil
        )
        for file in files where file.pathExtension == "swift" {
            let text = try String(contentsOf: file, encoding: .utf8)
            XCTAssertFalse(text.contains("import Shared.FFI"))
            XCTAssertFalse(text.contains("ff_doc_stroke_style"))
            XCTAssertFalse(text.contains("ff_brush_params"))
            XCTAssertFalse(text.contains("FastForm"))
        }
        #endif
    }
}
