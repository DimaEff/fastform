import XCTest

/// Device-only acceptance runs driven through the real app UI
/// (`design/50 §12.2`, `reports/ios/README.md`).
///
/// XCUITest can only synthesize direct (finger) touches, never Apple Pencil
/// hardware. Physical iPads default `Draw with finger` to off, so these tests
/// pass the user's manual override through the UserDefaults argument domain
/// as launch arguments. The acceptance harness writes the `target=device`
/// rows; simulator runs skip rather than producing proxy rows.
final class DeviceAcceptanceUITests: XCTestCase {
    private static let w1aStrokes = 30
    private static let w8Launches = 10

    private func requireDevice(_ name: String) throws {
        #if os(iOS) && !targetEnvironment(simulator)
        _ = name
        #else
        throw XCTSkip(
            "\(name) is a physical iPad acceptance run; simulator results are proxy only"
        )
        #endif
    }

    private func configuredApp(scope: String?) -> XCUIApplication {
        let app = XCUIApplication()
        // Automation input is a finger; choose the manual draw-with-finger
        // override without touching the default off persisted setting.
        // Suppress the one-time onboarding card so the first stroke is not
        // gated behind a modal confirmation tap.
        app.launchArguments += [
            "-canvas.input.drawWithFinger", "YES",
            "-canvas.input.manualOverride", "YES",
            "-canvas.onboarding.dismissed", "(palette, undo, insert)",
        ]
        if let scope {
            app.launchEnvironment["FASTFORM_ACCEPTANCE"] = "1"
            app.launchEnvironment["FASTFORM_W1A_SCOPE"] = scope
        }
        return app
    }

    private func canvas(in app: XCUIApplication) -> XCUIElement {
        // The SwiftUI accessibility bridge exposes the canvas container as
        // `canvas-surface` on device; accept the documented dotted a11y id
        // too so the query tracks either spelling.
        app.descendants(matching: .any)
            .matching(
                NSPredicate(
                    format: "identifier == %@ OR identifier == %@",
                    "canvas.surface",
                    "canvas-surface"
                )
            )
            .firstMatch
    }

    private func clearDocument(in app: XCUIApplication) {
        let label = app.staticTexts["canvas.stroke-count"]
        XCTAssertTrue(label.waitForExistence(timeout: 5), "stroke count is visible")
        let clear = app.buttons["toolbar.clear"]
        XCTAssertTrue(clear.waitForExistence(timeout: 5), "Clear button is visible")
        clear.tap()
        let empty = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "0 strokes"),
            object: label
        )
        XCTAssertEqual(
            XCTWaiter.wait(for: [empty], timeout: 10),
            .completed,
            "Clear starts an empty document; label is \(label.label)"
        )
    }

    private func drawStroke(
        on canvas: XCUIElement,
        from start: CGVector,
        to end: CGVector
    ) {
        let origin = canvas.coordinate(withNormalizedOffset: start)
        let destination = canvas.coordinate(withNormalizedOffset: end)
        origin.press(
            forDuration: 0.15,
            thenDragTo: destination,
            withVelocity: .slow,
            thenHoldForDuration: 0.05
        )
    }

    private func drawStrokes(_ count: Int, on canvas: XCUIElement, app: XCUIApplication) {
        for index in 0..<count {
            let row = CGFloat(index % 6)
            let column = CGFloat(index / 6)
            let start = CGVector(
                dx: 0.06 + column * 0.045,
                dy: 0.24 + row * 0.09
            )
            let end = CGVector(dx: start.dx + 0.035, dy: start.dy + 0.04)
            drawStroke(on: canvas, from: start, to: end)
        }
        let label = app.staticTexts["canvas.stroke-count"]
        let expectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "\(count) strokes"),
            object: label
        )
        XCTAssertEqual(
            XCTWaiter.wait(for: [expectation], timeout: 15),
            .completed,
            "\(count) strokes are committed; label is \(label.label)"
        )
    }

    /// Optional hold so a trace time limit can finish while the test is still
    /// running (default 0: normal acceptance runs do not wait).
    private func holdForTraceIfRequested() {
        let seconds = ProcessInfo.processInfo.environment[
            "FASTFORM_UI_TRACE_HOLD_S"
        ].flatMap { Double($0) } ?? 0
        if seconds > 0 {
            Thread.sleep(forTimeInterval: seconds)
        }
    }

    /// W1-A cold cell: 30 strokes immediately after a cold launch, recorded
    /// from delivered touch timestamp to `CAMetalLayer.presentedTime`.
    func testW1ACold30StrokesOnDevice() throws {
        try requireDevice("testW1ACold30StrokesOnDevice")
        let app = configuredApp(scope: "w1a.cold")
        app.launch()
        let surface = canvas(in: app)
        XCTAssertTrue(surface.waitForExistence(timeout: 15), "canvas appears")
        clearDocument(in: app)
        drawStrokes(Self.w1aStrokes, on: surface, app: app)
        holdForTraceIfRequested()
    }

    /// W1-A warm cell: 30 strokes after the renderer has settled.
    func testW1AWarm30StrokesOnDevice() throws {
        try requireDevice("testW1AWarm30StrokesOnDevice")
        let app = configuredApp(scope: "w1a.warm")
        app.launch()
        let surface = canvas(in: app)
        XCTAssertTrue(surface.waitForExistence(timeout: 15), "canvas appears")
        clearDocument(in: app)
        // Warm the display link/renderer before measuring the warm cell.
        Thread.sleep(forTimeInterval: 3.0)
        drawStrokes(Self.w1aStrokes, on: surface, app: app)
        holdForTraceIfRequested()
    }

    /// W8: 10 cold launches, each drawing the first stroke through the real
    /// canvas so launch/activation/first-ink rows are recorded on device.
    func testW8TenColdLaunchesWithFirstStrokeOnDevice() throws {
        try requireDevice("testW8TenColdLaunchesWithFirstStrokeOnDevice")
        let app = configuredApp(scope: "w1a.cold")
        for launch in 0..<Self.w8Launches {
            app.launch()
            let surface = canvas(in: app)
            XCTAssertTrue(
                surface.waitForExistence(timeout: 15),
                "canvas appears on cold launch \(launch + 1)"
            )
            clearDocument(in: app)
            drawStroke(
                on: surface,
                from: CGVector(dx: 0.08, dy: 0.32),
                to: CGVector(dx: 0.18, dy: 0.36)
            )
            let label = app.staticTexts["canvas.stroke-count"]
            let expectation = XCTNSPredicateExpectation(
                predicate: NSPredicate(format: "label == %@", "1 strokes"),
                object: label
            )
            XCTAssertEqual(
                XCTWaiter.wait(for: [expectation], timeout: 10),
                .completed,
                "first stroke commits on cold launch \(launch + 1)"
            )
            app.terminate()
        }
        holdForTraceIfRequested()
    }
}
