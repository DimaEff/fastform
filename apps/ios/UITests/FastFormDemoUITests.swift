import XCTest

/// Task 9 creates the UI-test target and the scheme `testTargets` entry;
/// Task 21 fills the target with the end-to-end XCUITest scenario.
final class FastFormDemoUITests: XCTestCase {
    func testUITestTargetIsConfigured() {
        let bundle = Bundle(for: Self.self)
        XCTAssertFalse(bundle.bundleIdentifier?.isEmpty ?? true)
    }

    /// Full e2e path (`plan/59` Task 21, `design/48 §7.3` item 8):
    /// draw -> select -> move -> group -> arrange -> undo/redo -> save ->
    /// reopen -> export PNG/PDF.
    func testXcuitestDrawSelectMoveGroupArrangeUndoRedoSaveReopenExport() throws {
        let app = XCUIApplication()
        app.launch()

        let canvas = app.descendants(matching: .any)
            .matching(identifier: "canvas.surface")
            .firstMatch
        XCTAssertTrue(canvas.waitForExistence(timeout: 15), "canvas surface is present")

        let start = app.buttons["empty.start_drawing"]
        if start.waitForExistence(timeout: 3) {
            start.tap()
        }

        // Draw two strokes on the empty canvas.
        drawStroke(on: canvas, from: CGVector(dx: 0.22, dy: 0.34), to: CGVector(dx: 0.42, dy: 0.38))
        drawStroke(on: canvas, from: CGVector(dx: 0.24, dy: 0.46), to: CGVector(dx: 0.44, dy: 0.50))
        let strokeCount = app.staticTexts["canvas.stroke-count"]
        XCTAssertTrue(strokeCount.waitForExistence(timeout: 5))
        XCTAssertTrue(
            strokeCount.label.contains("2"),
            "two strokes create two objects: \(strokeCount.label)"
        )

        // Select tool, switch to marquee, select both strokes, then move.
        let selectTool = app.buttons["tool.select"]
        XCTAssertTrue(selectTool.waitForExistence(timeout: 5))
        selectTool.tap()
        let marquee = app.buttons["selection.mode.marquee"]
        if marquee.waitForExistence(timeout: 3) {
            marquee.tap()
        }
        drawStroke(on: canvas, from: CGVector(dx: 0.16, dy: 0.28), to: CGVector(dx: 0.50, dy: 0.56))
        drawStroke(on: canvas, from: CGVector(dx: 0.28, dy: 0.40), to: CGVector(dx: 0.36, dy: 0.44))

        // Group, arrange, undo and redo through host commands.
        let group = app.buttons["edit.group"]
        XCTAssertTrue(group.waitForExistence(timeout: 5), "group action is exposed")
        group.tap()
        let arrangeFront = app.buttons["edit.arrange.front"]
        XCTAssertTrue(arrangeFront.waitForExistence(timeout: 5), "arrange action is exposed")
        arrangeFront.tap()
        let undo = app.buttons["toolbar.undo"]
        let redo = app.buttons["toolbar.redo"]
        XCTAssertTrue(undo.waitForExistence(timeout: 5))
        if undo.isEnabled {
            undo.tap()
        }
        if redo.waitForExistence(timeout: 5), redo.isEnabled {
            redo.tap()
        }

        // Save, then reopen the saved document from the library.
        let save = app.buttons["toolbar.save"]
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        save.tap()
        let library = app.buttons["toolbar.library"]
        XCTAssertTrue(library.waitForExistence(timeout: 5))
        library.tap()
        let document = app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'library.document.'")
        ).firstMatch
        XCTAssertTrue(document.waitForExistence(timeout: 10), "saved document is in the library")
        document.tap()
        XCTAssertTrue(canvas.waitForExistence(timeout: 10), "document reopens on the canvas")
        XCTAssertTrue(save.waitForExistence(timeout: 5))

        // Export PNG and PDF through the dialog's explicit controls.
        let export = app.buttons["toolbar.export"]
        XCTAssertTrue(export.waitForExistence(timeout: 5))
        XCTAssertTrue(export.isEnabled, "non-empty document enables export")
        export.tap()
        let confirm = app.buttons["export.dialog.confirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        dismissShareSheetIfPresent(app)

        XCTAssertTrue(export.waitForExistence(timeout: 5))
        export.tap()
        let pdf = app.buttons["PDF"]
        if pdf.waitForExistence(timeout: 3) {
            pdf.tap()
        }
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        dismissShareSheetIfPresent(app)
    }

    private func drawStroke(
        on canvas: XCUIElement,
        from start: CGVector,
        to end: CGVector
    ) {
        let origin = canvas.coordinate(withNormalizedOffset: CGVector(dx: start.dx, dy: start.dy))
        let destination = canvas.coordinate(withNormalizedOffset: CGVector(dx: end.dx, dy: end.dy))
        origin.press(forDuration: 0.05, thenDragTo: destination)
    }

    private func dismissShareSheetIfPresent(_ app: XCUIApplication) {
        let sheet = app.otherElements["ActivityListView"]
        if sheet.waitForExistence(timeout: 3) {
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.05, dy: 0.05)).tap()
        }
    }
}
