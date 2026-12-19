import XCTest
@testable import FastFormDemo

/// OBB/AABB handles, 44 pt hit targets and 15° rotation snap
/// (`plan/59` Task 15, `design/48 §2.4`, `§4.4`).
final class HandlesTests: XCTestCase {
    private func point(_ x: Float, _ y: Float) -> PointRef {
        PointRef(x: x, y: y)
    }

    private func distance(_ lhs: PointRef, _ rhs: PointRef) -> Float {
        let dx = lhs.x - rhs.x
        let dy = lhs.y - rhs.y
        return (dx * dx + dy * dy).squareRoot()
    }

    func testSingleSelectionUsesObbHandles() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (80, 10), to: (100, 10))

        let groupOutcome = harness.presenter.group([first, second])
        guard case .applied(let grouped) = groupOutcome,
              let group = grouped.ids.first else {
            return XCTFail("group must apply: \(groupOutcome)")
        }

        // Rotate the group by 30° around its world centre. A child selection
        // then gets a rotated OBB from the parent world transform.
        let groupBounds = try harness.bounds(group)
        let pivot = point(
            groupBounds.x + groupBounds.w / 2,
            groupBounds.y + groupBounds.h / 2
        )
        let rotation = TransformDelta.rotation(
            angleRadians: 30 * Float.pi / 180,
            pivot: pivot
        )
        let receipt = try harness.editing.apply(.transform(rotation.intent(ids: [group])))
        XCTAssertGreaterThan(receipt.generation, 0)

        let firstBounds = try harness.bounds(first)
        let centre = point(
            firstBounds.x + firstBounds.w / 2,
            firstBounds.y + firstBounds.h / 2
        )
        try harness.presenter.begin(at: centre)
        let model = try harness.presenter.end()

        XCTAssertEqual(model.ids, [first])
        XCTAssertTrue(model.isSingle)
        XCTAssertEqual(model.handles.count, 8, "single selection has all eight OBB handles")
        XCTAssertEqual(Set(model.handles.map(\.kind)), Set(HandleKind.allCases))
        XCTAssertEqual(model.transform.count, 6)

        let cosine = cos(30 * Float.pi / 180)
        let sine = sin(30 * Float.pi / 180)
        XCTAssertEqual(model.transform[0], cosine, accuracy: 0.02)
        XCTAssertEqual(model.transform[1], -sine, accuracy: 0.02)
        XCTAssertEqual(model.transform[3], sine, accuracy: 0.02)
        XCTAssertEqual(model.transform[4], cosine, accuracy: 0.02)

        // The OBB corners are not the axis-aligned bounds corners.
        let bounds = try XCTUnwrap(model.bounds)
        let aabb = SelectionModel.aabbHandles(bounds: bounds)
        let aabbNE = try XCTUnwrap(aabb.first { $0.kind == .northEast })
        let obbNE = try XCTUnwrap(model.handles.first { $0.kind == .northEast })
        XCTAssertGreaterThan(
            distance(obbNE.position, aabbNE.position),
            1,
            "rotated single selection must use OBB corners, not AABB corners"
        )

        // Scale axes follow the OBB for single selection.
        let axes = model.scaleAxes
        XCTAssertEqual(axes.x.x, cosine, accuracy: 0.02)
        XCTAssertEqual(axes.x.y, sine, accuracy: 0.02)
        let factors = TransformDelta.scaleFactors(
            drag: point(10, 0),
            selectionSize: (width: 100, height: 50),
            axes: axes
        )
        XCTAssertEqual(factors.sx, 1 + (10 * cosine) / 100, accuracy: 0.01)
        XCTAssertEqual(factors.sy, 1 + (-10 * sine) / 50, accuracy: 0.01)
    }

    func testMultiSelectionUsesAabbHandles() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 10), to: (80, 10))

        harness.presenter.selectMode(.marquee)
        try harness.presenter.begin(at: point(5, 5))
        _ = try harness.presenter.update(samples: [
            SelectionTestSupport.sample(x: 85, y: 15, t: 2),
        ])
        let model = try harness.presenter.end()

        XCTAssertEqual(model.ids, [first, second])
        XCTAssertEqual(model.handles.count, 4, "multi selection uses four AABB corners")
        XCTAssertEqual(
            model.handles.map(\.kind),
            [.northEast, .southEast, .southWest, .northWest]
        )
        let bounds = try XCTUnwrap(model.bounds)
        let expected = SelectionModel.aabbHandles(bounds: bounds)
        for (actual, reference) in zip(model.handles, expected) {
            XCTAssertEqual(actual.kind, reference.kind)
            XCTAssertEqual(actual.position.x, reference.position.x, accuracy: 0.001)
            XCTAssertEqual(actual.position.y, reference.position.y, accuracy: 0.001)
        }

        // Multi selection scales along world axes.
        let axes = model.scaleAxes
        XCTAssertEqual(axes.x, point(1, 0))
        XCTAssertEqual(axes.y, point(0, 1))
        let factors = TransformDelta.scaleFactors(
            drag: point(10, 5),
            selectionSize: (width: 100, height: 50),
            axes: axes
        )
        XCTAssertEqual(factors.sx, 1.1, accuracy: 0.001)
        XCTAssertEqual(factors.sy, 1.1, accuracy: 0.001)
    }

    func testHandlesMeetMinHitTarget() throws {
        let model = SelectionModel(
            ids: [ObjIdRef(actor: 1, counter: 2)],
            bounds: RectRef(x: 0, y: 0, w: 100, h: 100),
            handles: [],
            transform: [1, 0, 0, 0, 1, 0]
        )
        XCTAssertFalse(model.handles.isEmpty)
        XCTAssertEqual(Handle.minimumHitTarget, 44)
        XCTAssertEqual(SelectionOverlayPolicy.minimumHandleHitTarget, 44)

        for handle in model.handles {
            XCTAssertGreaterThanOrEqual(handle.hitRect.w, 44, "\(handle.kind)")
            XCTAssertGreaterThanOrEqual(handle.hitRect.h, 44, "\(handle.kind)")
            XCTAssertEqual(handle.hitRect.w, 44, accuracy: 0.001)
            XCTAssertEqual(handle.hitRect.h, 44, accuracy: 0.001)
            XCTAssertEqual(
                handle.hitRect.x + handle.hitRect.w / 2,
                handle.position.x,
                accuracy: 0.001
            )
            XCTAssertEqual(
                handle.hitRect.y + handle.hitRect.h / 2,
                handle.position.y,
                accuracy: 0.001
            )
            XCTAssertTrue(handle.contains(handle.position))
            XCTAssertEqual(
                SelectionOverlayPolicy.hitHandle(at: handle.position, in: model)?.kind,
                handle.kind
            )
        }

        let metrics = SlotMetrics()
        XCTAssertGreaterThanOrEqual(metrics.handleSize.width ?? 0, 44)
        XCTAssertGreaterThanOrEqual(metrics.handleSize.height ?? 0, 44)

        let northEast = try XCTUnwrap(model.handles.first { $0.kind == .northEast })
        XCTAssertEqual(
            SelectionOverlayPolicy.hitHandle(
                at: point(northEast.position.x + 21.9, northEast.position.y),
                in: model
            )?.kind,
            .northEast
        )
        XCTAssertNil(
            SelectionOverlayPolicy.hitHandle(
                at: point(northEast.position.x + 22.1, northEast.position.y),
                in: model
            )
        )
    }

    func testRotationSnapsToFifteenDegrees() throws {
        let degree = Float.pi / 180
        XCTAssertEqual(TransformDelta.rotationSnapDegrees, 15)
        let cases: [(Float, Float)] = [
            (0, 0),
            (7, 0),
            (8, 15),
            (22, 15),
            (23, 30),
            (37, 30),
            (44, 45),
            (-8, -15),
            (-23, -30),
            (89, 90),
            (173, 180),
        ]
        for (raw, expected) in cases {
            XCTAssertEqual(
                TransformDelta.snapRotation(raw * degree),
                expected * degree,
                accuracy: 0.001,
                "\(raw)° must snap to \(expected)°"
            )
        }

        let delta = TransformDelta.rotation(
            angleRadians: 37 * degree,
            pivot: PointRef(x: 10, y: 20)
        )
        XCTAssertEqual(delta.angleRadians, 30 * degree, accuracy: 0.001)
        let intent = delta.intent(ids: [ObjIdRef(actor: 1, counter: 2)])
        XCTAssertEqual(intent.kind, .rotate)
        XCTAssertEqual(intent.angle, 30 * degree, accuracy: 0.001)
        XCTAssertEqual(intent.pivot, PointRef(x: 10, y: 20))

        // Through the real edit ABI the committed transform rotates by the
        // snapped 30°, not the raw 37°.
        let harness = try SelectionTestSupport()
        let stroke = try harness.addStroke(from: (10, 10), to: (30, 10))
        let bounds = try harness.bounds(stroke)
        let centre = PointRef(x: bounds.x + bounds.w / 2, y: bounds.y + bounds.h / 2)
        let outcome = harness.presenter.commitTransform(
            TransformDelta.rotation(angleRadians: 37 * degree, pivot: centre),
            for: SelectionModel(ids: [stroke], bounds: bounds, handles: [], transform: [])
        )
        guard case .applied = outcome else {
            return XCTFail("rotate commit must apply: \(outcome)")
        }
        let transform = try harness.bridge.objectInfo(id: stroke).transformParent
        let committedAngle = atan2(transform[3], transform[0])
        XCTAssertEqual(committedAngle, 30 * degree, accuracy: 0.01)
    }
}
