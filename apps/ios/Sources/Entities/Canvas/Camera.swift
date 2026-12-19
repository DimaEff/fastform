import Foundation

/// A 2D point or vector in document or view space (`design/48 §2.9`).
struct Vec2: Equatable, Hashable, Sendable {
    var x: Float
    var y: Float

    static let zero = Vec2(x: 0, y: 0)
}

/// The infinite-canvas camera (`design/48 §2.9`).
///
/// The screen mapping is `screen = (doc - center) * zoom + viewCenter`.
/// Zoom is clamped to `0.1...8`; Fit places `ff_doc_bounds` inside the
/// `contentInsets` with 24 pt padding per side. An empty document defaults to
/// zoom 1 at the world origin.
struct Camera: Equatable, Sendable {
    static let minZoom: Float = 0.1
    static let maxZoom: Float = 8
    static let fitPadding: Float = 24

    private(set) var center: Vec2
    private(set) var zoom: Float

    init(center: Vec2 = .zero, zoom: Float = 1) {
        self.center = center
        self.zoom = Self.clampedZoom(zoom)
    }

    /// Restores persisted values without trusting them; `rotated(to:)` (and
    /// `onOpen`) clamps the zoom before the camera enters use.
    init(persistedCenter center: Vec2, persistedZoom: Float) {
        self.center = center
        self.zoom = persistedZoom
    }

    init(state: CameraState) {
        self.init(
            center: Vec2(x: state.center.x, y: state.center.y),
            zoom: state.zoom
        )
    }

    var cameraState: CameraState {
        CameraState(
            center: PointRef(x: center.x, y: center.y),
            zoom: zoom
        )
    }

    static func clampedZoom(_ value: Float) -> Float {
        guard value.isFinite else { return 1 }
        return min(max(value, minZoom), maxZoom)
    }

    mutating func setZoom(_ value: Float) {
        zoom = Self.clampedZoom(value)
    }

    /// Pans the camera by a view-space drag delta (the content follows the
    /// finger, so the camera center moves the opposite way).
    mutating func pan(byViewDelta delta: Vec2) {
        guard zoom > 0 else { return }
        center.x -= delta.x / zoom
        center.y -= delta.y / zoom
    }

    mutating func setCenter(_ value: Vec2) {
        center = value
    }

    /// Zooms by `factor` while keeping the document point under
    /// `screenPoint` fixed.
    mutating func zoom(by factor: Float, around screenPoint: Vec2, viewSize: CanvasSize) {
        guard factor.isFinite, factor > 0 else { return }
        let newZoom = Self.clampedZoom(zoom * factor)
        guard newZoom != zoom else { return }
        let anchor = documentPoint(forScreen: screenPoint, viewSize: viewSize)
        zoom = newZoom
        let viewCenter = Vec2(x: viewSize.width / 2, y: viewSize.height / 2)
        center = Vec2(
            x: anchor.x - (screenPoint.x - viewCenter.x) / newZoom,
            y: anchor.y - (screenPoint.y - viewCenter.y) / newZoom
        )
    }

    /// `(doc - center) * zoom + viewCenter`.
    func screenPoint(forDocument point: Vec2, viewSize: CanvasSize) -> Vec2 {
        let viewCenter = Vec2(x: viewSize.width / 2, y: viewSize.height / 2)
        return Vec2(
            x: (point.x - center.x) * zoom + viewCenter.x,
            y: (point.y - center.y) * zoom + viewCenter.y
        )
    }

    /// Inverse of `screenPoint`.
    func documentPoint(forScreen point: Vec2, viewSize: CanvasSize) -> Vec2 {
        let viewCenter = Vec2(x: viewSize.width / 2, y: viewSize.height / 2)
        guard zoom > 0 else { return .zero }
        return Vec2(
            x: (point.x - viewCenter.x) / zoom + center.x,
            y: (point.y - viewCenter.y) / zoom + center.y
        )
    }

    /// The document-space rectangle currently covered by the view.
    func documentRect(for viewSize: CanvasSize) -> RectRef {
        let topLeft = documentPoint(forScreen: .zero, viewSize: viewSize)
        let bottomRight = documentPoint(
            forScreen: Vec2(x: viewSize.width, y: viewSize.height),
            viewSize: viewSize
        )
        return RectRef(
            x: topLeft.x,
            y: topLeft.y,
            w: max(bottomRight.x - topLeft.x, 0),
            h: max(bottomRight.y - topLeft.y, 0)
        )
    }

    /// `(sx, sy, tx, ty)` for the Metal vertex shader: document point → NDC.
    func ndcTransform(viewSize: CanvasSize) -> SIMD4<Float> {
        guard viewSize.width > 0, viewSize.height > 0 else {
            return SIMD4<Float>(1, -1, 0, 0)
        }
        let sx = 2 * zoom / viewSize.width
        let sy = -2 * zoom / viewSize.height
        return SIMD4<Float>(sx, sy, -sx * center.x, -sy * center.y)
    }

    /// Fit `bounds` with 24 pt padding inside the viewport after subtracting
    /// `contentInsets`. An empty/zero bounds yields zoom 1 at the origin.
    static func fit(bounds: RectRef?, viewport: CanvasViewport) -> Camera {
        guard let bounds, bounds.w > 0, bounds.h > 0,
              viewport.size.width > 0, viewport.size.height > 0
        else {
            return Camera(center: .zero, zoom: 1)
        }
        let insets = viewport.contentInsets
        let availableWidth = viewport.size.width - insets.left - insets.right - 2 * fitPadding
        let availableHeight = viewport.size.height - insets.top - insets.bottom - 2 * fitPadding
        guard availableWidth > 0, availableHeight > 0 else {
            let insetOffsetX = (insets.left - insets.right) / 2
            let insetOffsetY = (insets.top - insets.bottom) / 2
            return Camera(
                center: Vec2(
                    x: bounds.x + bounds.w / 2 - insetOffsetX / minZoom,
                    y: bounds.y + bounds.h / 2 - insetOffsetY / minZoom
                ),
                zoom: minZoom
            )
        }
        let fittedZoom = min(availableWidth / bounds.w, availableHeight / bounds.h)
        let zoom = Self.clampedZoom(fittedZoom)
        // `screen = (doc - center) * zoom + viewCenter`. To centre the
        // bounds inside the inset region, shift the camera centre by the
        // inset-region offset divided by zoom.
        let insetOffsetX = (insets.left - insets.right) / 2
        let insetOffsetY = (insets.top - insets.bottom) / 2
        return Camera(
            center: Vec2(
                x: bounds.x + bounds.w / 2 - insetOffsetX / zoom,
                y: bounds.y + bounds.h / 2 - insetOffsetY / zoom
            ),
            zoom: zoom
        )
    }

    /// Open-time camera decision: restore a saved camera if one exists;
    /// otherwise Fit runs.
    static func onOpen(
        saved: Camera?,
        bounds: RectRef?,
        viewport: CanvasViewport
    ) -> Camera {
        if let saved {
            return saved.rotated(to: viewport.size)
        }
        return fit(bounds: bounds, viewport: viewport)
    }

    /// Restores a saved `CameraState` when present, otherwise Fit.
    static func onOpen(
        savedState: CameraState?,
        bounds: RectRef?,
        viewport: CanvasViewport
    ) -> Camera {
        guard let savedState else {
            return fit(bounds: bounds, viewport: viewport)
        }
        let saved = Camera(
            persistedCenter: Vec2(x: savedState.center.x, y: savedState.center.y),
            persistedZoom: savedState.zoom
        )
        return onOpen(saved: saved, bounds: bounds, viewport: viewport)
    }

    /// Rotation keeps `center` and clamps `zoom` to the allowed range.
    func rotated(to viewSize: CanvasSize) -> Camera {
        _ = viewSize
        return Camera(center: center, zoom: zoom)
    }
}
