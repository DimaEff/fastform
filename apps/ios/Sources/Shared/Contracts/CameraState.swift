/// A neutral camera snapshot for `UiState` and slot effects (`design/48 §2.9`).
///
/// The screen mapping is `(documentPoint - center) * zoom + viewCenter`; the
/// zoom is clamped to `0.1...8` by the owning camera.
struct CameraState: Equatable, Hashable, Sendable {
    static let minZoom: Float = 0.1
    static let maxZoom: Float = 8

    var center: PointRef
    var zoom: Float

    init(center: PointRef = PointRef(x: 0, y: 0), zoom: Float = 1) {
        self.center = center
        self.zoom = min(max(zoom, Self.minZoom), Self.maxZoom)
    }

    var clamped: CameraState {
        CameraState(center: center, zoom: zoom)
    }
}
