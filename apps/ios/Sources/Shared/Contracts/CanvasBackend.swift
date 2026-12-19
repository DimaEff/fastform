import Foundation

/// A neutral view size in points (`design/48 §2.9`, `§4.9`).
struct CanvasSize: Equatable, Hashable, Sendable {
    var width: Float
    var height: Float

    static let zero = CanvasSize(width: 0, height: 0)

    init(width: Float = 0, height: Float = 0) {
        self.width = width
        self.height = height
    }
}

/// The host chrome insets subtracted from Fit and camera layout
/// (`design/48 §2.8–2.9`).
struct CanvasInsets: Equatable, Hashable, Sendable {
    var top: Float
    var left: Float
    var bottom: Float
    var right: Float

    static let zero = CanvasInsets(top: 0, left: 0, bottom: 0, right: 0)

    init(top: Float = 0, left: Float = 0, bottom: Float = 0, right: Float = 0) {
        self.top = top
        self.left = left
        self.bottom = bottom
        self.right = right
    }
}

/// The canvas viewport handed to camera Fit and the GPU backend.
struct CanvasViewport: Equatable, Hashable, Sendable {
    var size: CanvasSize
    var contentInsets: CanvasInsets

    init(size: CanvasSize = .zero, contentInsets: CanvasInsets = .zero) {
        self.size = size
        self.contentInsets = contentInsets
    }
}

/// One vertex in the frozen 24-byte `FfVertex` layout: `(x, y)`, width,
/// `(u, v)`, RGBA8 color (`design/46 §6.1`).
///
/// The `x, y, width, u, v, color` order is the GPU vertex descriptor layout;
/// no Metal type crosses into `Shared/Contracts`.
struct CanvasVertex: Equatable, Sendable {
    var x: Float
    var y: Float
    var width: Float
    var u: Float
    var v: Float
    var color: UInt32
}

/// One contiguous draw call in a neutral scene frame.
struct CanvasDrawBatch: Equatable, Sendable {
    var indexStart: UInt32
    var indexCount: UInt32
    var z: UInt32
    var pipeline: UInt32
}

/// One per-object scene item (`FfSceneItem`, `design/48 §1.8`).
struct CanvasItem: Equatable, Sendable {
    var objectId: ObjIdRef
    var kind: UInt32
    var pipeline: UInt32
    var textureIndex: UInt32
    var z: UInt32
    var vertexStart: UInt32
    var vertexCount: UInt32
    var indexStart: UInt32
    var indexCount: UInt32
    var boundsWorld: RectRef
}

/// One texture reference of a scene frame (`FfResourceRef`).
struct CanvasTextureRef: Equatable, Sendable {
    var id: [UInt8]
    var mediaType: String
    var width: UInt32
    var height: UInt32
}

/// A neutral, GPU-ready scene frame copied from `FfSceneView` or a stroke
/// geometry view.
struct CanvasFrame: Equatable, Sendable {
    var vertices: [CanvasVertex]
    var indices: [UInt32]
    var batches: [CanvasDrawBatch]
    var items: [CanvasItem]
    var textures: [CanvasTextureRef]
    var bounds: RectRef
    var generation: UInt64
    var fullRebuild: Bool

    static let empty = CanvasFrame(
        vertices: [],
        indices: [],
        batches: [],
        items: [],
        textures: [],
        bounds: RectRef(x: 0, y: 0, w: 0, h: 0),
        generation: 0,
        fullRebuild: true
    )
}

/// One committed-scene update: the full frame plus the items the host
/// actually needs to re-upload (`design/48 §1.8`).
struct CanvasSceneUpdate: Equatable, Sendable {
    var frame: CanvasFrame
    var updatedObjectIDs: [ObjIdRef]
    var fullRebuild: Bool
    var rebuilt: Bool
}

/// The platform-neutral GPU backend contract (`design/48 §4.9/D6`).
///
/// The protocol lives in `Shared/Contracts` and carries no Metal, Vulkan or
/// DOM type; `MetalCanvasBackend` in `Features/Drawing/Platform` implements
/// it natively.
protocol CanvasBackend: AnyObject {
    /// True while the GPU pipeline is ready to accept frames.
    var isReady: Bool { get }

    /// Updates the drawable viewport and pixel scale.
    func configure(viewport: CanvasViewport, pixelScale: Float)

    /// Replaces the committed scene, updating only dirty items when
    /// `fullRebuild` is false.
    func applyCommitted(_ update: CanvasSceneUpdate)

    /// Replaces the active stroke preview frame (`nil` clears it).
    func applyActiveStroke(_ frame: CanvasFrame?)

    /// Encodes and presents one frame for `camera`.
    func draw(camera: CameraState)

    /// Drops cached GPU state after a document switch or surface reset.
    func invalidate()
}
