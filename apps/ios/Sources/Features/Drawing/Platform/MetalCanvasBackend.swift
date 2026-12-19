import Metal
import QuartzCore

/// The Metal implementation of the shared `CanvasBackend` contract
/// (`design/48 §4.9/D6`, `plan/59` Task 13).
///
/// All Metal types stay in `Features/Drawing/Platform`; `Shared/Contracts`
/// never sees `MTLTexture`, `CAMetalLayer` or `MTLBuffer`.
final class MetalCanvasBackend: CanvasBackend {
    private let metalLayer: CAMetalLayer
    private let renderer: MetalRenderer

    private var viewport = CanvasViewport()
    private var pendingDrawable: CAMetalDrawable?

    private(set) var isReady: Bool

    init?(metalLayer: CAMetalLayer) {
        guard let renderer = MetalRenderer(metalLayer: metalLayer) else {
            return nil
        }
        self.metalLayer = metalLayer
        self.renderer = renderer
        self.isReady = true
        metalLayer.pixelFormat = .bgra8Unorm
        metalLayer.framebufferOnly = true
        metalLayer.maximumDrawableCount = 3
    }

    func configure(viewport: CanvasViewport, pixelScale: Float) {
        self.viewport = viewport
        metalLayer.contentsScale = CGFloat(pixelScale)
        metalLayer.drawableSize = CGSize(
            width: CGFloat(viewport.size.width) * CGFloat(pixelScale),
            height: CGFloat(viewport.size.height) * CGFloat(pixelScale)
        )
    }

    func applyCommitted(_ update: CanvasSceneUpdate) {
        renderer.updateScene(update)
    }

    func applyActiveStroke(_ frame: CanvasFrame?) {
        renderer.updateActive(frame)
    }

    func setDrawable(_ drawable: CAMetalDrawable?) {
        pendingDrawable = drawable
    }

    func draw(camera: CameraState) {
        guard let drawable = pendingDrawable else { return }
        pendingDrawable = nil
        let value = Camera(
            center: Vec2(x: camera.center.x, y: camera.center.y),
            zoom: camera.zoom
        )
        renderer.draw(
            uniforms: value.ndcTransform(viewSize: viewport.size),
            drawable: drawable
        )
    }

    func invalidate() {
        pendingDrawable = nil
        renderer.invalidate()
    }
}
