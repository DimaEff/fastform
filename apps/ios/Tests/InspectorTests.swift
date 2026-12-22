import XCTest
@testable import FastFormDemo

/// Fake neutral style reader; each call returns the configured result.
private final class FakeStrokeStyleReader: StrokeStyleReading {
    var result: StrokeStyleReadResult
    private(set) var readIDs: [[ObjIdRef]] = []

    init(_ result: StrokeStyleReadResult) {
        self.result = result
    }

    func readStrokeStyle(_ ids: [ObjIdRef]) throws -> StrokeStyleReadResult {
        readIDs.append(ids)
        return result
    }
}

/// Records `extra` drafting calls so tests prove size-only restyles never
/// build CBOR in Swift.
private final class RecordingBrushParamsDrafting: BrushParamsDrafting {
    private(set) var draftExtraCalls = 0
    private(set) var draftedFields: [[String: ControlValue]] = []
    var encoded = Data([0xA0])

    func draftExtra(brush: BrushRef, fields: [String: ControlValue]) throws -> Data {
        _ = brush
        draftExtraCalls += 1
        draftedFields.append(fields)
        return encoded
    }

    func decodeExtra(brush: BrushRef, extra: Data) throws -> [String: ControlValue] {
        _ = (brush, extra)
        return [:]
    }
}

/// Inspector adaptivity and the interactive selected-stroke restyle section
/// (`plan/59` Task 14, `plan/60` Task 7, `design/48 §2.4`, `§2.8`,
/// `design/50 §6.5`, `§10.3`).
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

    private func leaf(of node: UiNode) -> Leaf? {
        if case .leaf(let leaf) = node.content {
            return leaf
        }
        return nil
    }

    private func addStroke(
        to bridge: FastForm,
        size: Float = 4,
        color: UInt32 = 0xFF1C1815
    ) throws -> ObjIdRef {
        var params = FfBrushParams()
        params.size = size
        params.opacity = 1
        params.color = color
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: 17)
        var first = FfSample()
        first.x = 10
        first.y = 10
        first.pressure = 0.5
        first.tilt_x = 0
        first.tilt_y = 0
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 30
        second.y = 10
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
        return try XCTUnwrap(try bridge.children(of: .root).last)
    }

    private func assertDisabledDraft(
        _ draft: RestyleDraftState?,
        reason: I18nKey,
        ids: [ObjIdRef],
        file: StaticString = #filePath,
        line: UInt = #line
    ) throws {
        let draft = try XCTUnwrap(draft, file: file, line: line)
        XCTAssertEqual(draft.targetIds, ids, file: file, line: line)
        XCTAssertFalse(draft.style.enabled, file: file, line: line)
        XCTAssertEqual(draft.style.disabledReasonKey, reason, file: file, line: line)

        let state = UiState(
            selection: SelectionSummary(ids: ids),
            restyleDraft: draft
        )
        let node = InspectorPresenter.present(state)
        try UiNodeValidator.validate(node)
        let nodes = collectNodes(node)
        let reasonNode = try XCTUnwrap(
            nodes.first { $0.id == "inspector.style.reason" },
            file: file,
            line: line
        )
        let reasonLeaf = try XCTUnwrap(leaf(of: reasonNode), file: file, line: line)
        guard case .text(let key, _) = reasonLeaf.fields else {
            return XCTFail("restyle reason must be a text leaf", file: file, line: line)
        }
        XCTAssertEqual(key, reason, file: file, line: line)
        let resolver = StateValueResolver(state: state)
        XCTAssertFalse(
            resolver.isEnabled("inspector.style.editable"),
            file: file,
            line: line
        )
        XCTAssertEqual(
            resolver.value(for: reason),
            .bool(true),
            file: file,
            line: line
        )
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

    func testInspectorStrokeRestyleControlsAreInteractive() throws {
        let objectID = ObjIdRef(actor: 1, counter: 7)
        let info = StrokeStyleInfo(
            size: 6,
            opacity: 0.5,
            color: 0xFF112233,
            extraPresent: true,
            extraFields: ["w_min_ratio": .number(0.25)],
            enabled: true,
            disabledReasonKey: nil
        )
        let reader = FakeStrokeStyleReader(.single(info))
        let presenter = InspectorPresenter(reader: reader)
        let draft = try XCTUnwrap(
            presenter.updateSelection(
                ids: [objectID],
                tool: .brush,
                brush: BrushRef(id: "com.fastform.brush.pencil", version: "0.1.0")
            )
        )
        XCTAssertEqual(reader.readIDs, [[objectID]])
        XCTAssertEqual(draft.targetIds, [objectID])
        XCTAssertEqual(draft.style.size, 6)
        XCTAssertEqual(draft.style.opacity, 0.5)
        XCTAssertEqual(draft.style.color, 0xFF112233)
        XCTAssertEqual(draft.style.extra, ["w_min_ratio": .number(0.25)])
        XCTAssertTrue(InspectorPresenter.strokeRestyleEnabled)
        XCTAssertTrue(draft.style.enabled)
        XCTAssertNil(draft.style.disabledReasonKey)

        let selection = SelectionSummary(
            ids: [objectID],
            bounds: RectRef(x: 0, y: 0, w: 10, h: 10)
        )
        let state = UiState(
            tool: .brush,
            selection: selection,
            restyleDraft: draft
        )
        let node = InspectorPresenter.present(state)
        XCTAssertEqual(node.slot, .inspectorProperties)
        try UiNodeValidator.validate(node)
        let nodes = collectNodes(node)

        XCTAssertNil(nodes.first { $0.id == "inspector.stroke" }, "M4 read-only rows are replaced")
        XCTAssertNil(nodes.first { $0.id == "inspector.style.reason" })
        XCTAssertNotNil(nodes.first { $0.id == "inspector.style" })

        let sizeLeaf = try XCTUnwrap(
            nodes.first { $0.id == "inspector.style.size" }.flatMap(leaf(of:))
        )
        XCTAssertEqual(sizeLeaf.kind, .slider)
        XCTAssertNil(sizeLeaf.command)
        XCTAssertEqual(sizeLeaf.enabled, "inspector.style.editable")
        guard case .slider(
            let sizeKey,
            let sizeRef,
            let sizeMin,
            let sizeMax,
            let sizeStep
        ) = sizeLeaf.fields else {
            return XCTFail("size must be an interactive slider")
        }
        XCTAssertEqual(sizeKey, "inspector.style.size")
        XCTAssertEqual(sizeRef, "inspector.style.size")
        XCTAssertEqual(sizeMin, 1)
        XCTAssertEqual(sizeMax, 64)
        XCTAssertEqual(sizeStep, 0.5)

        let opacityLeaf = try XCTUnwrap(
            nodes.first { $0.id == "inspector.style.opacity" }.flatMap(leaf(of:))
        )
        XCTAssertEqual(opacityLeaf.kind, .slider)
        XCTAssertNil(opacityLeaf.command)
        XCTAssertEqual(opacityLeaf.enabled, "inspector.style.editable")
        guard case .slider(
            let opacityKey,
            let opacityRef,
            let opacityMin,
            let opacityMax,
            let opacityStep
        ) = opacityLeaf.fields else {
            return XCTFail("opacity must be an interactive slider")
        }
        XCTAssertEqual(opacityKey, "inspector.style.opacity")
        XCTAssertEqual(opacityRef, "inspector.style.opacity")
        XCTAssertEqual(opacityMin, 0)
        XCTAssertEqual(opacityMax, 100)
        XCTAssertEqual(opacityStep, 1)

        let colorLeaf = try XCTUnwrap(
            nodes.first { $0.id == "inspector.style.color" }.flatMap(leaf(of:))
        )
        XCTAssertEqual(colorLeaf.kind, .colorSwatch)
        XCTAssertNil(colorLeaf.command)
        XCTAssertEqual(colorLeaf.enabled, "inspector.style.editable")
        guard case .colorSwatch(let colorKey, let colorRef) = colorLeaf.fields else {
            return XCTFail("color must be an interactive swatch")
        }
        XCTAssertEqual(colorKey, "inspector.style.color")
        XCTAssertEqual(colorRef, "inspector.style.color")

        let extraLeaf = try XCTUnwrap(
            nodes.first { $0.id == "inspector.style.extra.w_min_ratio" }.flatMap(leaf(of:))
        )
        XCTAssertEqual(extraLeaf.kind, .slider)
        XCTAssertNil(extraLeaf.command)
        XCTAssertEqual(extraLeaf.enabled, "inspector.style.editable")
        guard case .slider(
            let extraKey,
            let extraRef,
            let extraMin,
            let extraMax,
            let extraStep
        ) = extraLeaf.fields else {
            return XCTFail("extra field must render as an interactive control")
        }
        XCTAssertEqual(extraKey, "inspector.style.extra.w_min_ratio")
        XCTAssertEqual(extraRef, "inspector.style.extra.w_min_ratio")
        XCTAssertEqual(extraMin, 0)
        XCTAssertEqual(extraMax, 1)
        XCTAssertEqual(extraStep, 0.01)

        let interactive: Set<LeafKind> = [.slider, .colorSwatch, .toggle, .segmented]
        let controls = collectLeaves(node).filter { interactive.contains($0.kind) }
        XCTAssertEqual(controls.count, 4, "size, opacity, color and extra are interactive")

        let resolver = StateValueResolver(state: state)
        XCTAssertEqual(resolver.value(for: "inspector.style.size"), .number(6))
        XCTAssertEqual(resolver.value(for: "inspector.style.opacity"), .number(50))
        XCTAssertEqual(
            resolver.value(for: "inspector.style.color"),
            .integer(Int(info.color))
        )
        XCTAssertEqual(
            resolver.value(for: "inspector.style.extra.w_min_ratio"),
            .number(0.25)
        )
        XCTAssertTrue(resolver.isEnabled("inspector.style.editable"))

        // M4 default preserved: no selected stroke means no style section.
        let empty = InspectorPresenter.present(UiState(selection: .empty))
        XCTAssertNil(collectNodes(empty).first { $0.id == "inspector.style" })
        let noStroke = InspectorPresenter.present(UiState(selection: selection))
        XCTAssertNil(collectNodes(noStroke).first { $0.id == "inspector.style" })
        XCTAssertFalse(
            collectLeaves(noStroke).contains { leaf in
                if case .text(_, let ref) = leaf.fields {
                    return ref?.hasPrefix("inspector.style.") == true
                }
                return false
            }
        )
    }

    func testInspectorRestyleDisabledForMixedSelection() throws {
        let brush = BrushRef(id: "com.fastform.brush.pencil", version: "0.1.0")
        let mixedID = ObjIdRef(actor: 1, counter: 8)
        let nonStrokeID = ObjIdRef(actor: 1, counter: 9)
        let readOnlyID = ObjIdRef(actor: 1, counter: 10)
        let missingBrushID = ObjIdRef(actor: 1, counter: 11)
        let reader = FakeStrokeStyleReader(.mixed)
        let presenter = InspectorPresenter(reader: reader)

        let mixed = try XCTUnwrap(
            presenter.updateSelection(ids: [mixedID], tool: .brush, brush: brush)
        )
        try assertDisabledDraft(mixed, reason: "inspector.restyle.mixed", ids: [mixedID])
        XCTAssertFalse(presenter.applyControl(ref: "inspector.style.size", value: .number(8)))
        XCTAssertNil(presenter.commitDraft(), "a disabled draft never commits")
        XCTAssertEqual(presenter.draft, mixed)

        reader.result = .unsupported
        let nonStroke = try XCTUnwrap(
            presenter.updateSelection(ids: [nonStrokeID], tool: .brush, brush: nil)
        )
        try assertDisabledDraft(
            nonStroke,
            reason: "inspector.restyle.nonstroke",
            ids: [nonStrokeID]
        )
        XCTAssertFalse(presenter.applyControl(ref: "inspector.style.opacity", value: .number(20)))
        XCTAssertNil(presenter.commitDraft())

        reader.result = .single(StrokeStyleInfo(
            size: 4,
            opacity: 1,
            color: 0xFF1C1815,
            extraPresent: false,
            extraFields: [:],
            enabled: true,
            disabledReasonKey: nil
        ))
        let readOnly = try XCTUnwrap(
            presenter.updateSelection(
                ids: [readOnlyID],
                tool: .brush,
                brush: brush,
                readOnly: true
            )
        )
        try assertDisabledDraft(
            readOnly,
            reason: "inspector.restyle.readonly",
            ids: [readOnlyID]
        )
        XCTAssertFalse(presenter.applyControl(ref: "inspector.style.color", value: .integer(0xFF00_0000)))
        XCTAssertNil(presenter.commitDraft())

        reader.result = .single(StrokeStyleInfo(
            size: 4,
            opacity: 1,
            color: 0xFF1C1815,
            extraPresent: false,
            extraFields: [:],
            enabled: false,
            disabledReasonKey: "inspector.restyle.missing_brush"
        ))
        let missingBrush = try XCTUnwrap(
            presenter.updateSelection(ids: [missingBrushID], tool: .brush, brush: nil)
        )
        try assertDisabledDraft(
            missingBrush,
            reason: "inspector.restyle.missing_brush",
            ids: [missingBrushID]
        )
        XCTAssertFalse(presenter.applyControl(ref: "inspector.style.size", value: .number(10)))
        XCTAssertNil(presenter.commitDraft())
    }

    func testInspectorRestyleCommitsOnRelease() throws {
        let bridge = try FastForm(actor: 1, nextSeq: 1, nextOp: 2)
        let strokeID = try addStroke(to: bridge)
        let brush = BrushRef(id: "com.fastform.brush.pencil", version: "0.1.0")
        let reader = FakeStrokeStyleReader(.single(StrokeStyleInfo(
            size: 4,
            opacity: 1,
            color: 0xFF1C1815,
            extraPresent: false,
            extraFields: [:],
            enabled: true,
            disabledReasonKey: nil
        )))
        let drafting = RecordingBrushParamsDrafting()
        let presenter = InspectorPresenter(reader: reader, drafting: drafting)
        _ = try XCTUnwrap(
            presenter.updateSelection(ids: [strokeID], tool: .brush, brush: brush)
        )

        let bytes = try bridge.saveDocument()
        let generation = bridge.generation
        let history = try bridge.historyView()

        XCTAssertTrue(presenter.applyControl(ref: "inspector.style.size", value: .number(8)))
        XCTAssertTrue(presenter.applyControl(ref: "inspector.style.opacity", value: .number(50)))
        XCTAssertTrue(
            presenter.applyControl(ref: "inspector.style.color", value: .string("#336699"))
        )
        XCTAssertEqual(presenter.draft?.style.size, 8)
        XCTAssertEqual(presenter.draft?.style.opacity, 0.5)
        XCTAssertEqual(presenter.draft?.style.color, 0xFF336699)
        XCTAssertEqual(drafting.draftExtraCalls, 0, "Swift does not build CBOR")

        // Staging controls never touches the document bytes, history or
        // generation before the release commit.
        XCTAssertEqual(try bridge.saveDocument(), bytes)
        XCTAssertEqual(bridge.generation, generation)
        XCTAssertEqual(try bridge.historyView(), history)
        XCTAssertEqual(
            ControlRefRoute.route(for: "inspector.style.size", ended: false),
            .inspectorStyle("inspector.style.size")
        )
        XCTAssertEqual(
            ControlRefRoute.route(for: "inspector.style.size", ended: true),
            .inspectorControlEnded("inspector.style.size")
        )

        let intent = try XCTUnwrap(presenter.commitDraft())
        XCTAssertEqual(
            intent,
            .restyle(
                ids: [strokeID],
                style: StrokeStylePatch(
                    size: 8,
                    opacity: 0.5,
                    color: 0xFF336699,
                    extra: .preserve
                )
            )
        )
        XCTAssertEqual(drafting.draftExtraCalls, 0)
        XCTAssertEqual(try bridge.saveDocument(), bytes, "building the intent alone does not mutate")

        let adapter = DocumentEditingAdapter(bridge: bridge)
        let receipt = try adapter.apply(intent)
        XCTAssertEqual(receipt.generation, generation + 1)
        XCTAssertEqual(receipt.ids, [strokeID])
        XCTAssertEqual(try bridge.historyView().undoDepth, history.undoDepth + 1)

        try bridge.undo()
        XCTAssertEqual(try bridge.saveDocument(), bytes, "one undo restores the pre-restyle bytes")
    }

    func testInspectorRestyleSizeOnlyPreservesExtraAppearance() throws {
        let objectID = ObjIdRef(actor: 1, counter: 12)
        let extra: [String: ControlValue] = [
            "w_min_ratio": .number(0.5),
            "jitter_scale": .number(0.25),
        ]
        let info = StrokeStyleInfo(
            size: 4,
            opacity: 1,
            color: 0xFF1C1815,
            extraPresent: true,
            extraFields: extra,
            enabled: true,
            disabledReasonKey: nil
        )
        let reader = FakeStrokeStyleReader(.single(info))
        let drafting = RecordingBrushParamsDrafting()
        let presenter = InspectorPresenter(reader: reader, drafting: drafting)
        let draft = try XCTUnwrap(
            presenter.updateSelection(
                ids: [objectID],
                tool: .brush,
                brush: BrushRef(id: "com.fastform.brush.pencil", version: "0.1.0")
            )
        )
        XCTAssertEqual(draft.style.extra, extra)

        XCTAssertTrue(presenter.applyControl(ref: "inspector.style.size", value: .number(12)))
        XCTAssertEqual(presenter.draft?.style.extra, extra, "staged extra stays visible")

        let intent = try XCTUnwrap(presenter.commitDraft())
        guard case .restyle(let ids, let patch) = intent else {
            return XCTFail("restyle commit must produce one EditIntent.restyle")
        }
        XCTAssertEqual(ids, [objectID])
        XCTAssertEqual(patch.size, 12)
        XCTAssertEqual(patch.opacity, 1)
        XCTAssertEqual(patch.color, 0xFF1C1815)
        XCTAssertEqual(
            patch.extra,
            .preserve,
            "size-only restyle preserves existing extra bytes"
        )
        XCTAssertEqual(drafting.draftExtraCalls, 0, "no CBOR is built in Swift")
    }

    func testInspectorRestyleSeedsStyleFromFFI() throws {
        let bridge = try FastForm(actor: 1, nextSeq: 1, nextOp: 2)
        let strokeID = try addStroke(to: bridge)
        let object = try bridge.objectInfo(id: strokeID)
        let adapter = StrokeStyleAdapter(bridge: bridge)

        let read = try adapter.readStrokeStyle([strokeID])
        guard case .single(let ffiInfo) = read else {
            return XCTFail("ff_doc_stroke_style must return the committed stroke style")
        }
        XCTAssertEqual(Float(ffiInfo.size), 4, accuracy: 0.001)
        XCTAssertEqual(Float(ffiInfo.opacity), 1, accuracy: 0.001)
        XCTAssertEqual(ffiInfo.color, 0xFF1C1815)
        XCTAssertTrue(ffiInfo.enabled)
        XCTAssertNil(ffiInfo.disabledReasonKey)

        let presenter = InspectorPresenter(reader: adapter)
        let draft = try XCTUnwrap(
            presenter.updateSelection(
                ids: [strokeID],
                tool: .brush,
                brush: BrushRef(id: object.brushId, version: object.brushVersion)
            )
        )
        XCTAssertEqual(draft.targetIds, [strokeID])
        XCTAssertEqual(draft.style.size, ffiInfo.size)
        XCTAssertEqual(draft.style.opacity, ffiInfo.opacity)
        XCTAssertEqual(draft.style.color, ffiInfo.color)
        XCTAssertEqual(draft.style.extra, ffiInfo.extraFields)
        XCTAssertEqual(draft.style.enabled, ffiInfo.enabled)
        XCTAssertEqual(draft.style.disabledReasonKey, ffiInfo.disabledReasonKey)
        XCTAssertEqual(presenter.draft, draft, "the seeded draft is the published draft")

        let state = UiState(
            tool: .brush,
            selection: SelectionSummary(ids: [strokeID]),
            restyleDraft: draft
        )
        let node = InspectorPresenter.present(state)
        try UiNodeValidator.validate(node)
        let resolver = StateValueResolver(state: state)
        XCTAssertEqual(resolver.value(for: "inspector.style.size"), .number(Double(draft.style.size)))
        XCTAssertEqual(resolver.value(for: "inspector.style.color"), .integer(Int(draft.style.color)))
        XCTAssertTrue(resolver.isEnabled("inspector.style.editable"))
    }
}
