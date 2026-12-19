import XCTest
@testable import FastFormDemo

/// Shared fixture for the Task 15 selection tests: one real `FfDoc` through
/// `FastForm`, the production `DocumentEditingAdapter` and the production
/// `CFFSelectionSession` over `ff_tool_*`.
final class SelectionTestSupport {
    let bridge: FastForm
    let editing: DocumentEditingAdapter
    let session: CFFSelectionSession
    let presenter: SelectionPresenter
    private var nextSeed: UInt64 = 1

    init(actor: UInt64 = 1) throws {
        bridge = try FastForm(actor: actor, nextSeq: 1, nextOp: 2)
        editing = DocumentEditingAdapter(bridge: bridge)
        session = CFFSelectionSession(doc: try XCTUnwrap(bridge.doc))
        let bridgeRef = bridge
        presenter = SelectionPresenter(
            tool: session,
            editing: editing,
            inputKind: .finger,
            parentLookup: { id in
                (try? bridgeRef.objectInfo(id: id))?.parent
            }
        )
    }

    static func sample(
        x: Float,
        y: Float,
        t: UInt64 = 1,
        pressure: Float = 1
    ) -> SlotSample {
        SlotSample(x: x, y: y, pressure: pressure, tiltX: 0, tiltY: 0, tMicros: t)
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

    func bounds(_ id: ObjIdRef) throws -> RectRef {
        try bridge.objectInfo(id: id).boundsWorld
    }

    func undoDepth() throws -> UInt64 {
        try bridge.historyView().undoDepth
    }

    func parentLookup(_ id: ObjIdRef) -> ObjIdRef? {
        (try? bridge.objectInfo(id: id))?.parent
    }
}

/// Tap/Marquee/Lasso selection, nested-selection normalization and the
/// selector that the host drives through `ff_tool_*`/`ff_edit_*`
/// (`plan/59` Task 15, `design/48 §2.4`, `§2.10`, `§4.4`).
final class SelectionTests: XCTestCase {
    func testTapSelectsTopmostObject() throws {
        let harness = try SelectionTestSupport()
        let lower = try harness.addStroke(from: (10, 10), to: (30, 10))
        let upper = try harness.addStroke(from: (15, 5), to: (25, 15))
        XCTAssertEqual(try harness.bridge.children(of: .root), [lower, upper])
        XCTAssertEqual(harness.presenter.mode, .tap, "finger defaults to Tap")

        let generation = harness.bridge.generation
        let undoDepth = try harness.undoDepth()

        try harness.presenter.begin(at: PointRef(x: 20, y: 10))
        XCTAssertEqual(
            harness.presenter.preview.hits,
            [upper],
            "the tap preview borrows the topmost hit id"
        )
        let model = try harness.presenter.end()
        XCTAssertEqual(model.ids, [upper], "tap selects the topmost object")
        XCTAssertEqual(
            harness.bridge.generation,
            generation,
            "selecting never mutates the document"
        )
        XCTAssertEqual(try harness.undoDepth(), undoDepth)

        // 7 pt above the upper stroke's top edge is still within the 8 pt
        // hit tolerance; 9 pt is outside it.
        let upperBounds = try harness.bounds(upper)
        let withinTolerance = PointRef(x: 20, y: upperBounds.y - 7)
        try harness.presenter.begin(at: withinTolerance)
        XCTAssertEqual(try harness.presenter.end().ids, [upper])
        let tooFar = PointRef(x: 20, y: upperBounds.y - 9)
        try harness.presenter.begin(at: tooFar)
        XCTAssertTrue(try harness.presenter.end().isEmpty)
        XCTAssertEqual(harness.bridge.generation, generation)
    }

    func testMarqueeSelectsIntersectingObjects() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))
        let third = try harness.addStroke(from: (120, 10), to: (140, 10))

        harness.presenter.selectMode(.marquee)
        XCTAssertEqual(harness.presenter.mode, .marquee)
        let generation = harness.bridge.generation

        try harness.presenter.begin(at: PointRef(x: 5, y: 5))
        let preview = try harness.presenter.update(
            samples: [SelectionTestSupport.sample(x: 85, y: 15, t: 2)]
        )
        XCTAssertEqual(preview.path.count, 2)
        XCTAssertEqual(preview.hits, [first, second])
        XCTAssertEqual(
            harness.bridge.generation,
            generation,
            "marquee preview never mutates the document"
        )

        let model = try harness.presenter.end()
        XCTAssertEqual(model.ids, [first, second])
        XCTAssertFalse(model.ids.contains(third))
        XCTAssertNotNil(model.bounds)
    }

    func testLassoSelectsPolygon() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (20, 20), to: (40, 20))
        let second = try harness.addStroke(from: (70, 20), to: (90, 20))
        let third = try harness.addStroke(from: (120, 20), to: (140, 20))

        XCTAssertEqual(SelectionPresenter.defaultMode(for: .pencil), .lasso)
        XCTAssertEqual(SelectionPresenter.defaultMode(for: .finger), .tap)
        harness.presenter.updateInputKind(.pencil)
        XCTAssertEqual(harness.presenter.mode, .lasso, "Pencil defaults to Lasso")

        let generation = harness.bridge.generation
        try harness.presenter.begin(at: PointRef(x: 10, y: 10), inputKind: .pencil)
        let preview = try harness.presenter.update(samples: [
            SelectionTestSupport.sample(x: 100, y: 10, t: 2),
            SelectionTestSupport.sample(x: 100, y: 40, t: 3),
            SelectionTestSupport.sample(x: 10, y: 40, t: 4),
        ])
        XCTAssertEqual(preview.path.count, 4)
        XCTAssertEqual(preview.hits, [first, second])
        XCTAssertEqual(harness.bridge.generation, generation)

        let model = try harness.presenter.end()
        XCTAssertEqual(model.ids, [first, second])
        XCTAssertFalse(model.ids.contains(third))
        XCTAssertEqual(harness.bridge.generation, generation)
    }

    func testNestedSelectionDedupesParentAndChild() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))
        let third = try harness.addStroke(from: (110, 10), to: (130, 10))

        let groupOutcome = harness.presenter.group([first, second])
        guard case .applied(let receipt) = groupOutcome, let group = receipt.ids.first else {
            return XCTFail("group must apply: \(groupOutcome)")
        }
        XCTAssertEqual(try harness.bridge.objectInfo(id: group).kind, 2)
        XCTAssertEqual(try harness.bridge.objectInfo(id: first).parent, group)
        XCTAssertEqual(try harness.bridge.objectInfo(id: third).parent, .root)

        let parentLookup = harness.parentLookup
        XCTAssertEqual(
            SelectionModel.normalize(
                ids: [group, first, first, second],
                parentOf: parentLookup
            ),
            [group],
            "parent + child normalizes to the parent"
        )
        let model = SelectionModel(
            ids: [group, first],
            bounds: nil,
            handles: [],
            transform: []
        ).normalized(parentOf: parentLookup)
        XCTAssertEqual(model.ids, [group])
        XCTAssertEqual(harness.presenter.normalize([group, first]), [group])

        // Grouping a nested selection normalizes first: the new group wraps
        // the non-nested parent only, it does not duplicate the child.
        let nestedOutcome = harness.presenter.group([group, first])
        guard case .applied(let nested) = nestedOutcome,
              let outer = nested.ids.first else {
            return XCTFail("nested group must apply: \(nestedOutcome)")
        }
        XCTAssertNotEqual(outer, group)
        XCTAssertEqual(try harness.bridge.children(of: outer), [group])
        XCTAssertEqual(try harness.bridge.children(of: group), [first, second])
    }

    func testSelectionOverlayIsNotHitTestable() throws {
        let objectID = ObjIdRef(actor: 1, counter: 2)
        let model = SelectionModel(
            ids: [objectID],
            bounds: RectRef(x: 0, y: 0, w: 100, h: 100),
            handles: [],
            transform: [1, 0, 0, 0, 1, 0]
        )
        XCTAssertEqual(model.handles.count, 8)
        let northEast = try XCTUnwrap(model.handles.first { $0.kind == .northEast })
        XCTAssertEqual(northEast.position, PointRef(x: 100, y: 0))

        XCTAssertFalse(SelectionOverlayPolicy.outlineAllowsHitTesting)
        XCTAssertFalse(SelectionOverlay.allowsHitTesting)
        XCTAssertNil(
            SelectionOverlayPolicy.hitHandle(at: PointRef(x: 50, y: 50), in: model),
            "the selection outline/body never intercepts canvas input"
        )
        XCTAssertFalse(
            SelectionOverlayPolicy.allowsHitTesting(at: PointRef(x: 50, y: 50), in: model)
        )
        XCTAssertEqual(
            SelectionOverlayPolicy.hitHandle(at: northEast.position, in: model)?.kind,
            .northEast
        )
        XCTAssertTrue(
            SelectionOverlayPolicy.allowsHitTesting(at: northEast.position, in: model)
        )
        XCTAssertNil(
            SelectionOverlayPolicy.hitHandle(
                at: PointRef(x: northEast.position.x + 23, y: northEast.position.y),
                in: model
            ),
            "outside the 44 pt hit target the overlay lets input through"
        )

        // Only the handle region is hit-testable; the rest of the screen
        // still reaches the canvas slot.
        let router = GestureRouter(policy: InputPolicy(target: .pad))
        router.slotHitRegions = [
            SlotHitRegion(
                slot: .canvasSurface,
                rect: RectRef(x: 0, y: 0, w: 300, h: 300),
                allowsHitTesting: true
            ),
            SlotHitRegion(
                slot: .overlayHandles,
                rect: northEast.hitRect,
                allowsHitTesting: true
            ),
        ]
        XCTAssertTrue(router.allowsHitTesting(at: Vec2(x: 50, y: 50)))
        XCTAssertTrue(router.allowsHitTesting(at: Vec2(x: 100, y: 0)))
        XCTAssertFalse(router.allowsHitTesting(at: Vec2(x: 400, y: 400)))
    }
}
