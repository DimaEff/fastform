import XCTest
@testable import FastFormDemo

/// Camera model, Fit, zoom clamping and open/rotation behaviour
/// (`plan/59` Task 13, `design/48 §2.9`).
final class CameraTests: XCTestCase {
    private let viewport = CanvasViewport(
        size: CanvasSize(width: 1000, height: 800),
        contentInsets: CanvasInsets(top: 80, left: 40, bottom: 120, right: 60)
    )

    func testCameraFitUsesBoundsAndContentInsets() {
        let bounds = RectRef(x: -50, y: 20, w: 200, h: 100)
        let camera = Camera.fit(bounds: bounds, viewport: viewport)

        // Available width is 1000 - 40 - 60 = 900; with 24 pt padding per
        // side the 200 pt bound width fits at zoom 852 / 200 = 4.26.
        XCTAssertEqual(camera.zoom, 4.26, accuracy: 0.001)

        let topLeft = camera.screenPoint(
            forDocument: Vec2(x: bounds.x, y: bounds.y),
            viewSize: viewport.size
        )
        let bottomRight = camera.screenPoint(
            forDocument: Vec2(x: bounds.x + bounds.w, y: bounds.y + bounds.h),
            viewSize: viewport.size
        )

        XCTAssertGreaterThanOrEqual(
            topLeft.x,
            viewport.contentInsets.left + Camera.fitPadding - 0.01
        )
        XCTAssertGreaterThanOrEqual(
            topLeft.y,
            viewport.contentInsets.top + Camera.fitPadding - 0.01
        )
        XCTAssertLessThanOrEqual(
            bottomRight.x,
            viewport.size.width - viewport.contentInsets.right - Camera.fitPadding + 0.01
        )
        XCTAssertLessThanOrEqual(
            bottomRight.y,
            viewport.size.height - viewport.contentInsets.bottom - Camera.fitPadding + 0.01
        )
        XCTAssertEqual(
            topLeft.x,
            viewport.contentInsets.left + Camera.fitPadding,
            accuracy: 0.1
        )
        XCTAssertEqual(
            bottomRight.x,
            viewport.size.width - viewport.contentInsets.right - Camera.fitPadding,
            accuracy: 0.1
        )

        let availableWidth = viewport.size.width
            - viewport.contentInsets.left
            - viewport.contentInsets.right
        let availableHeight = viewport.size.height
            - viewport.contentInsets.top
            - viewport.contentInsets.bottom
        let availableCenterX = viewport.contentInsets.left + availableWidth / 2
        let availableCenterY = viewport.contentInsets.top + availableHeight / 2
        XCTAssertEqual((topLeft.x + bottomRight.x) / 2, availableCenterX, accuracy: 0.1)

        // The screen mapping is (doc - center) * zoom + viewCenter.
        let center = camera.screenPoint(
            forDocument: Vec2(x: bounds.x + bounds.w / 2, y: bounds.y + bounds.h / 2),
            viewSize: viewport.size
        )
        XCTAssertEqual(center.x, availableCenterX, accuracy: 0.1)
        XCTAssertEqual(center.y, availableCenterY, accuracy: 0.1)

        // Empty documents default to zoom 1 and the world origin.
        XCTAssertEqual(
            Camera.fit(bounds: nil, viewport: viewport),
            Camera(center: Vec2(x: 0, y: 0), zoom: 1)
        )
        let zeroBounds = Camera.fit(
            bounds: RectRef(x: 0, y: 0, w: 0, h: 0),
            viewport: viewport
        )
        XCTAssertEqual(zeroBounds.zoom, 1)
        XCTAssertEqual(zeroBounds.center, Vec2(x: 0, y: 0))
    }

    func testCameraZoomIsClamped() {
        XCTAssertEqual(Camera(center: .zero, zoom: 0.01).zoom, 0.1)
        XCTAssertEqual(Camera(center: .zero, zoom: 100).zoom, 8)

        var camera = Camera(center: Vec2(x: 4, y: 5), zoom: 1)
        camera.setZoom(0.0001)
        XCTAssertEqual(camera.zoom, Camera.minZoom)
        XCTAssertEqual(camera.zoom, 0.1)
        camera.setZoom(64)
        XCTAssertEqual(camera.zoom, Camera.maxZoom)
        XCTAssertEqual(camera.zoom, 8)
    }

    func testFitOnOpenOnlyWithoutSavedCamera() {
        let bounds = RectRef(x: 100, y: 100, w: 200, h: 100)
        let fitted = Camera.fit(bounds: bounds, viewport: viewport)

        XCTAssertEqual(
            Camera.onOpen(saved: nil, bounds: bounds, viewport: viewport),
            fitted,
            "first open without a saved camera must run Fit"
        )

        let saved = Camera(center: Vec2(x: 123, y: -45), zoom: 2)
        let restored = Camera.onOpen(saved: saved, bounds: bounds, viewport: viewport)
        XCTAssertEqual(restored, saved, "a saved camera must be restored, not re-fit")
        XCTAssertNotEqual(restored, fitted)
    }

    func testRotationPreservesCenterAndClampsZoom() {
        let persisted = Camera(persistedCenter: Vec2(x: 12, y: 34), persistedZoom: 99)
        let high = persisted.rotated(to: CanvasSize(width: 800, height: 600))
        XCTAssertEqual(high.center, Vec2(x: 12, y: 34))
        XCTAssertEqual(high.zoom, Camera.maxZoom)

        let tiny = Camera(persistedCenter: Vec2(x: -5, y: 6), persistedZoom: 0.001)
            .rotated(to: CanvasSize(width: 600, height: 800))
        XCTAssertEqual(tiny.center, Vec2(x: -5, y: 6))
        XCTAssertEqual(tiny.zoom, Camera.minZoom)

        let normal = Camera(center: Vec2(x: 1, y: 2), zoom: 1.5)
            .rotated(to: CanvasSize(width: 1024, height: 768))
        XCTAssertEqual(normal.center, Vec2(x: 1, y: 2))
        XCTAssertEqual(normal.zoom, 1.5)
    }
}
