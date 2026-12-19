import XCTest
@testable import FastFormDemo

/// Semantic transform gestures, group/ungroup, arrange and destructive
/// delete over `DocumentEditingAdapter` (`plan/59` Task 15,
/// `design/48 §2.4`, `§4.4`).
final class TransformTests: XCTestCase {
    private func assertRectEqual(
        _ lhs: RectRef,
        _ rhs: RectRef,
        accuracy: Float = 0.01,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        XCTAssertEqual(lhs.x, rhs.x, accuracy: accuracy, "x", file: file, line: line)
        XCTAssertEqual(lhs.y, rhs.y, accuracy: accuracy, "y", file: file, line: line)
        XCTAssertEqual(lhs.w, rhs.w, accuracy: accuracy, "w", file: file, line: line)
        XCTAssertEqual(lhs.h, rhs.h, accuracy: accuracy, "h", file: file, line: line)
    }

    func testMoveScaleRotateIsOneUndo() throws {
        let harness = try SelectionTestSupport()
        let stroke = try harness.addStroke(from: (20, 20), to: (40, 20))
        let initial = try harness.bridge.objectInfo(id: stroke)
        let initialBounds = initial.boundsWorld
        let initialGeneration = harness.bridge.generation
        let initialDepth = try harness.undoDepth()
        let pivot = PointRef(
            x: initialBounds.x + initialBounds.w / 2,
            y: initialBounds.y + initialBounds.h / 2
        )

        // One gesture accumulates move, scale and rotate; nothing is
        // committed while the gesture is in progress.
        var delta = TransformDelta.gesture(pivot: pivot)
        delta.translate(by: PointRef(x: 10, y: 5))
        delta.scale(by: 2)
        delta.rotate(by: 37 * Float.pi / 180)
        XCTAssertEqual(harness.bridge.generation, initialGeneration)
        XCTAssertEqual(try harness.undoDepth(), initialDepth)
        XCTAssertEqual(
            try harness.bridge.objectInfo(id: stroke).transformParent,
            initial.transformParent
        )
        XCTAssertEqual(harness.presenter.selection.ids, [])

        let intent = delta.intent(ids: [stroke])
        XCTAssertEqual(intent.kind, .similarity)
        XCTAssertEqual(delta.angleRadians, 30 * Float.pi / 180, accuracy: 0.001)
        XCTAssertEqual(intent.dx, 10)
        XCTAssertEqual(intent.dy, 5)
        XCTAssertEqual(intent.scale, 2)

        let outcome = harness.presenter.commitTransform(
            delta,
            for: SelectionModel(
                ids: [stroke],
                bounds: initialBounds,
                handles: [],
                transform: initial.transformParent
            )
        )
        guard case .applied(let receipt) = outcome else {
            return XCTFail("transform gesture must apply: \(outcome)")
        }
        XCTAssertEqual(receipt.generation, harness.bridge.generation)
        XCTAssertEqual(
            try harness.undoDepth(),
            initialDepth + 1,
            "move+scale+rotate in one gesture is exactly one undo step"
        )

        let degree = Float.pi / 180
        let after = try harness.bridge.objectInfo(id: stroke)
        XCTAssertEqual(after.transformParent[0], 2 * cos(30 * degree), accuracy: 0.05)
        XCTAssertEqual(after.transformParent[1], -2 * sin(30 * degree), accuracy: 0.05)
        XCTAssertEqual(after.transformParent[3], 2 * sin(30 * degree), accuracy: 0.05)
        XCTAssertEqual(after.transformParent[4], 2 * cos(30 * degree), accuracy: 0.05)
        XCTAssertGreaterThan(
            abs(after.boundsWorld.x - initialBounds.x)
                + abs(after.boundsWorld.y - initialBounds.y),
            1
        )

        // One undo restores the whole gesture.
        try harness.bridge.undo()
        let restored = try harness.bridge.objectInfo(id: stroke)
        assertRectEqual(restored.boundsWorld, initialBounds)
        XCTAssertEqual(restored.transformParent, initial.transformParent)
        XCTAssertEqual(try harness.undoDepth(), initialDepth)
    }

    func testGroupAndUngroupPreserveWorldGeometry() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let second = try harness.addStroke(from: (60, 20), to: (80, 20))
        let firstBounds = try harness.bounds(first)
        let secondBounds = try harness.bounds(second)
        let depth = try harness.undoDepth()

        let groupOutcome = harness.presenter.group([second, first])
        guard case .applied(let grouped) = groupOutcome,
              let group = grouped.ids.first else {
            return XCTFail("group must apply: \(groupOutcome)")
        }
        XCTAssertEqual(try harness.undoDepth(), depth + 1)
        XCTAssertEqual(try harness.bridge.objectInfo(id: group).parent, .root)
        XCTAssertEqual(try harness.bridge.objectInfo(id: group).kind, 2)
        XCTAssertEqual(try harness.bridge.objectInfo(id: first).parent, group)
        XCTAssertEqual(try harness.bridge.objectInfo(id: second).parent, group)
        assertRectEqual(try harness.bounds(first), firstBounds)
        assertRectEqual(try harness.bounds(second), secondBounds)
        XCTAssertEqual(harness.presenter.selection.ids, [group])

        let ungroupOutcome = harness.presenter.ungroup(group)
        guard case .applied = ungroupOutcome else {
            return XCTFail("ungroup must apply: \(ungroupOutcome)")
        }
        XCTAssertEqual(try harness.undoDepth(), depth + 2)
        XCTAssertEqual(harness.bridge.objectCount, 2, "the group object is removed")
        XCTAssertEqual(try harness.bridge.objectInfo(id: first).parent, .root)
        XCTAssertEqual(try harness.bridge.objectInfo(id: second).parent, .root)
        assertRectEqual(try harness.bounds(first), firstBounds)
        assertRectEqual(try harness.bounds(second), secondBounds)
        XCTAssertTrue(harness.presenter.selection.isEmpty)
    }

    func testArrangeForwardBackwardFrontBack() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (20, 10))
        let second = try harness.addStroke(from: (40, 10), to: (50, 10))
        let third = try harness.addStroke(from: (70, 10), to: (80, 10))
        XCTAssertEqual(try harness.bridge.children(of: .root), [first, second, third])
        var depth = try harness.undoDepth()

        guard case .applied = harness.presenter.arrange(.front, ids: [first]) else {
            return XCTFail("front must apply")
        }
        XCTAssertEqual(try harness.bridge.children(of: .root), [second, third, first])
        depth += 1
        XCTAssertEqual(try harness.undoDepth(), depth)

        guard case .applied = harness.presenter.arrange(.back, ids: [first]) else {
            return XCTFail("back must apply")
        }
        XCTAssertEqual(try harness.bridge.children(of: .root), [first, second, third])
        depth += 1
        XCTAssertEqual(try harness.undoDepth(), depth)

        guard case .applied = harness.presenter.arrange(.forward, ids: [first]) else {
            return XCTFail("forward must apply")
        }
        XCTAssertEqual(try harness.bridge.children(of: .root), [second, first, third])
        depth += 1
        XCTAssertEqual(try harness.undoDepth(), depth)

        guard case .applied = harness.presenter.arrange(.backward, ids: [first]) else {
            return XCTFail("backward must apply")
        }
        XCTAssertEqual(try harness.bridge.children(of: .root), [first, second, third])
        depth += 1
        XCTAssertEqual(try harness.undoDepth(), depth)

        // Every op stayed inside one parent and produced one undo entry.
        XCTAssertEqual(try harness.undoDepth(), depth)
    }

    func testDeleteSelectedAsksConfirmation() throws {
        let harness = try SelectionTestSupport()
        let first = try harness.addStroke(from: (10, 10), to: (30, 10))
        let keep = try harness.addStroke(from: (60, 10), to: (80, 10))
        let generation = harness.bridge.generation
        let depth = try harness.undoDepth()

        let request = harness.presenter.requestDelete(ids: [first])
        XCTAssertEqual(request, .confirmationRequired(.confirm))
        XCTAssertEqual(harness.bridge.objectCount, 2, "delete must not apply before confirmation")
        XCTAssertEqual(harness.bridge.generation, generation)
        XCTAssertEqual(try harness.undoDepth(), depth)
        XCTAssertEqual(harness.presenter.pendingDelete, [first])

        harness.presenter.cancelDelete()
        XCTAssertNil(harness.presenter.pendingDelete)
        XCTAssertEqual(harness.bridge.objectCount, 2, "cancelling keeps the objects")
        XCTAssertNoThrow(try harness.bridge.objectInfo(id: first))
        XCTAssertEqual(harness.bridge.generation, generation)

        XCTAssertEqual(
            harness.presenter.requestDelete(ids: [first]),
            .confirmationRequired(.confirm)
        )
        guard case .applied = harness.presenter.confirmDelete() else {
            return XCTFail("confirmed delete must apply")
        }
        XCTAssertNil(harness.presenter.pendingDelete)
        XCTAssertEqual(harness.bridge.objectCount, 1)
        XCTAssertNoThrow(try harness.bridge.objectInfo(id: keep))
        XCTAssertThrowsError(try harness.bridge.objectInfo(id: first))
        XCTAssertEqual(try harness.undoDepth(), depth + 1)
        XCTAssertTrue(harness.presenter.selection.isEmpty)

        // A missing id maps the FFI status key to an error dialog and leaves
        // the document untouched.
        let missing = ObjIdRef(actor: 1, counter: 9_999)
        XCTAssertEqual(
            harness.presenter.requestDelete(ids: [missing]),
            .confirmationRequired(.confirm)
        )
        guard case .failed(let failure) = harness.presenter.confirmDelete() else {
            return XCTFail("deleting a missing id must fail")
        }
        XCTAssertEqual(failure.status, 8)
        XCTAssertEqual(failure.key, "error.not_found")
        XCTAssertEqual(failure.dialog, .error)
        XCTAssertEqual(harness.bridge.objectCount, 1)
    }
}
