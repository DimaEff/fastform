import UIKit
import XCTest
@testable import FastFormDemo

/// Regression coverage for the Metal display-link wiring: the driver must
/// keep a weak reference to the canvas, otherwise `CAMetalDisplayLink` never
/// calls `renderFrame` and no frame (or first-ink/W1-A event) is ever
/// presented on device.
final class MetalCanvasDisplayLinkTests: XCTestCase {
    @MainActor
    func testDisplayLinkDriverIsWiredToMetalCanvasView() throws {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let canvas = MetalCanvasView(frame: window.bounds)
        window.addSubview(canvas)
        window.isHidden = false
        defer { window.isHidden = true }

        let viewMirror = Mirror(reflecting: canvas)
        let driver = try XCTUnwrap(
            viewMirror.children.first { $0.label == "displayDriver" }?.value,
            "MetalCanvasView owns a display driver"
        )
        let driverMirror = Mirror(reflecting: driver)
        let wired = try XCTUnwrap(
            driverMirror.children.first { $0.label == "canvas" }?.value as? MetalCanvasView,
            "the display driver must point back at its canvas"
        )
        XCTAssertTrue(
            wired === canvas,
            "CAMetalDisplayLink delegate must render into the owning canvas"
        )
    }
}
