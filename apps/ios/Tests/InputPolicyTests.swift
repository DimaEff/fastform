import XCTest
@testable import FastFormDemo

/// Draw-with-finger defaults, target split, first-Pencil latch and the
/// system `prefersPencilOnlyDrawing` override (`plan/59` Task 13,
/// `design/48 §2.11`).
final class InputPolicyTests: XCTestCase {
    func testDrawWithFingerDefaultDependsOnTarget() {
        XCTAssertFalse(InputPolicy.defaultDrawWithFinger(for: .pad))
        XCTAssertFalse(InputPolicy(target: .pad).effectiveDrawWithFinger)

        XCTAssertTrue(InputPolicy.defaultDrawWithFinger(for: .simulator))
        XCTAssertTrue(InputPolicy(target: .simulator).effectiveDrawWithFinger)

        // The system setting always wins over both target defaults and a
        // manual application override.
        let pencilOnly = InputPolicy(
            target: .simulator,
            state: InputPolicyState(manualOverride: true, drawWithFinger: true),
            prefersPencilOnlyDrawing: true
        )
        XCTAssertFalse(pencilOnly.effectiveDrawWithFinger)
        XCTAssertFalse(
            InputPolicy(target: .simulator, prefersPencilOnlyDrawing: true)
                .effectiveDrawWithFinger
        )
    }

    func testFirstPencilTouchLatchesFingerDrawingOff() {
        var policy = InputPolicy(target: .simulator)
        XCTAssertTrue(policy.effectiveDrawWithFinger)

        policy.observePencilTouch()
        XCTAssertTrue(policy.state.pencilSeen)
        XCTAssertFalse(policy.effectiveDrawWithFinger)

        // The persisted latch survives a new launch.
        let restored = InputPolicy(target: .simulator, state: policy.state)
        XCTAssertFalse(restored.effectiveDrawWithFinger)

        // A manual user choice overrides the latch and also persists.
        var overridden = restored
        overridden.setDrawWithFinger(true)
        XCTAssertTrue(overridden.state.manualOverride)
        XCTAssertTrue(overridden.effectiveDrawWithFinger)

        let restoredOverride = InputPolicy(target: .simulator, state: overridden.state)
        XCTAssertTrue(restoredOverride.effectiveDrawWithFinger)

        let pencilOnly = InputPolicy(
            target: .simulator,
            state: overridden.state,
            prefersPencilOnlyDrawing: true
        )
        XCTAssertFalse(pencilOnly.effectiveDrawWithFinger)
    }
}
