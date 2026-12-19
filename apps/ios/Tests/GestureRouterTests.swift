import XCTest
@testable import FastFormDemo

/// Single-owner gesture routing, Pencil/direct separation, two-finger pan
/// during a Pencil stroke and palm rejection (`plan/59` Task 13,
/// `design/48 §2.10–2.11`).
final class GestureRouterTests: XCTestCase {
    private func touch(
        _ id: Int,
        _ kind: TouchKind,
        _ phase: TouchPhase,
        x: Float,
        y: Float,
        t: TimeInterval
    ) -> GestureTouch {
        GestureTouch(
            id: id,
            kind: kind,
            phase: phase,
            location: Vec2(x: x, y: y),
            timestamp: t
        )
    }

    private func hasDirectStroke(_ events: [GestureEvent]) -> Bool {
        events.contains { event in
            switch event {
            case .strokeBegan(_, .direct, _), .strokeMoved(_, .direct, _),
                 .strokeEnded(_, .direct), .strokeCancelled(_, .direct):
                return true
            default:
                return false
            }
        }
    }

    private func panDeltas(_ events: [GestureEvent]) -> [(Float, Float)] {
        events.compactMap { event in
            if case .pan(let dx, let dy) = event {
                return (dx, dy)
            }
            return nil
        }
    }

    func testGestureRouterIsSingleOwner() {
        let first = GestureRouter(policy: InputPolicy(target: .pad))
        let second = GestureRouter(policy: InputPolicy(target: .pad))

        XCTAssertNotEqual(first.ownerID, second.ownerID)
        XCTAssertTrue(first.ownsRecognizers)
        XCTAssertTrue(second.ownsRecognizers)
        XCTAssertEqual(Set(first.recognizerKinds), Set(GestureRecognizerKind.allCases))
        XCTAssertFalse(first.recognizerKinds.isEmpty)
        XCTAssertEqual(Set(second.recognizerKinds), Set(GestureRecognizerKind.allCases))

        first.slotHitRegions = [
            SlotHitRegion(
                slot: .canvasSurface,
                rect: RectRef(x: 0, y: 0, w: 200, h: 200),
                allowsHitTesting: true
            ),
            SlotHitRegion(
                slot: .overlay,
                rect: RectRef(x: 50, y: 50, w: 50, h: 50),
                allowsHitTesting: false
            ),
        ]
        XCTAssertTrue(first.allowsHitTesting(at: Vec2(x: 10, y: 10)))
        XCTAssertFalse(
            first.allowsHitTesting(at: Vec2(x: 60, y: 60)),
            "a non-hit-testable slot region must reject touches"
        )
        XCTAssertFalse(first.allowsHitTesting(at: Vec2(x: 300, y: 300)))
    }

    func testPencilTouchDoesNotStartFingerStroke() {
        let policy = InputPolicy(
            target: .simulator,
            state: InputPolicyState(manualOverride: true, drawWithFinger: true)
        )
        let router = GestureRouter(policy: policy)

        let began = router.process(touch(1, .pencil, .began, x: 10, y: 10, t: 1.0))
        XCTAssertTrue(began.contains(.strokeBegan(touchID: 1, kind: .pencil, location: Vec2(x: 10, y: 10))))
        XCTAssertFalse(hasDirectStroke(began))

        let moved = router.process(touch(1, .pencil, .moved, x: 20, y: 10, t: 1.01))
        XCTAssertTrue(moved.contains(.strokeMoved(touchID: 1, kind: .pencil, location: Vec2(x: 20, y: 10))))
        XCTAssertFalse(hasDirectStroke(moved))

        let direct = router.process(touch(2, .direct, .began, x: 15, y: 15, t: 1.02))
        XCTAssertFalse(hasDirectStroke(direct))
        XCTAssertTrue(direct.contains(.palmRejected(touchID: 2)))

        let ended = router.process(touch(1, .pencil, .ended, x: 20, y: 10, t: 1.03))
        XCTAssertTrue(ended.contains(.strokeEnded(touchID: 1, kind: .pencil)))
        XCTAssertFalse(hasDirectStroke(ended))
    }

    func testTwoFingerPanWorksDuringPencil() {
        let router = GestureRouter(policy: InputPolicy(target: .pad))
        var events: [GestureEvent] = []

        events += router.process(touch(1, .pencil, .began, x: 0, y: 0, t: 1.0))
        events += router.process(touch(2, .direct, .began, x: 100, y: 100, t: 1.01))
        events += router.process(touch(3, .direct, .began, x: 200, y: 100, t: 1.02))
        events += router.process(touch(2, .direct, .moved, x: 110, y: 100, t: 1.03))
        events += router.process(touch(3, .direct, .moved, x: 210, y: 100, t: 1.03))

        let deltas = panDeltas(events)
        XCTAssertFalse(deltas.isEmpty, "two fingers must pan while Pencil is down")
        XCTAssertEqual(deltas.reduce(Float(0)) { $0 + $1.0 }, 10, accuracy: 0.01)
        XCTAssertEqual(deltas.reduce(Float(0)) { $0 + $1.1 }, 0, accuracy: 0.01)
        XCTAssertFalse(hasDirectStroke(events))

        let pencilMove = router.process(touch(1, .pencil, .moved, x: 5, y: 5, t: 1.04))
        XCTAssertTrue(pencilMove.contains(.strokeMoved(touchID: 1, kind: .pencil, location: Vec2(x: 5, y: 5))))

        let ended = router.process(touch(1, .pencil, .ended, x: 5, y: 5, t: 1.05))
        XCTAssertTrue(ended.contains(.strokeEnded(touchID: 1, kind: .pencil)))
    }

    func testPalmTouchesDoNotDraw() {
        let policy = InputPolicy(
            target: .simulator,
            state: InputPolicyState(manualOverride: true, drawWithFinger: true)
        )
        let router = GestureRouter(policy: policy)
        var events: [GestureEvent] = []

        events += router.process(touch(1, .pencil, .began, x: 0, y: 0, t: 1.0))
        events += router.process(touch(2, .direct, .began, x: 100, y: 100, t: 1.05))
        XCTAssertTrue(events.contains(.palmRejected(touchID: 2)))
        XCTAssertFalse(hasDirectStroke(events))

        _ = router.process(touch(2, .direct, .ended, x: 100, y: 100, t: 1.06))
        _ = router.process(touch(1, .pencil, .ended, x: 0, y: 0, t: 1.08))

        // 120 ms after the Pencil lifted: still inside the 150 ms window.
        let insideWindow = router.process(touch(3, .direct, .began, x: 10, y: 10, t: 1.20))
        XCTAssertFalse(hasDirectStroke(insideWindow))
        _ = router.process(touch(3, .direct, .ended, x: 10, y: 10, t: 1.21))

        // 160 ms after the Pencil lifted: finger drawing is allowed again.
        let afterWindow = router.process(touch(4, .direct, .began, x: 20, y: 20, t: 1.24))
        XCTAssertTrue(afterWindow.contains {
            if case .strokeBegan(_, .direct, _) = $0 { return true }
            return false
        })
        _ = router.process(touch(4, .direct, .ended, x: 20, y: 20, t: 1.25))
    }
}
