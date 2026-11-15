import QuartzCore
import UIKit

// R0/R1: пустая оболочка, которая умеет ровно одно — показать штрих, посчитанный в Rust.
// Документа, ввода и undo здесь нет и не будет (plan/51 §3).

final class CanvasView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }
}

final class ViewController: UIViewController {
    private let canvas = CanvasView()
    private var device: MTLDevice!
    private var queue: MTLCommandQueue!
    private var pipeline: MTLRenderPipelineState!
    private var vertexBuffer: MTLBuffer?
    private var vertexCount = 0
    private var link: CADisplayLink?

    private static let placeholderColor = MTLClearColor(red: 0.07, green: 0.07, blue: 0.09, alpha: 1.0)

    override func loadView() {
        view = canvas
    }

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }

    override func viewDidLoad() {
        super.viewDidLoad()
        canvas.isOpaque = true
        setUpMetal()
        buildStroke()

        let link = CADisplayLink(target: self, selector: #selector(onFrame))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let scale = UIScreen.main.scale
        canvas.metalLayer.drawableSize = CGSize(
            width: view.bounds.width * scale,
            height: view.bounds.height * scale
        )
    }

    deinit {
        link?.invalidate()
    }

    // MARK: - Metal

    private func setUpMetal() {
        guard let device = MTLCreateSystemDefaultDevice() else {
            fatalError("Metal недоступен: это не то устройство, на котором можно мерить")
        }
        self.device = device

        let layer = canvas.metalLayer
        layer.device = device
        layer.pixelFormat = .bgra8Unorm
        layer.framebufferOnly = true
        layer.presentsWithTransaction = false
        layer.isOpaque = true

        queue = device.makeCommandQueue()

        guard let library = device.makeDefaultLibrary(),
              let vs = library.makeFunction(name: "ff_vs"),
              let fs = library.makeFunction(name: "ff_fs") else {
            fatalError("нет функций ff_vs/ff_fs: Shaders.metal не собрался в default library")
        }

        let descriptor = MTLRenderPipelineDescriptor()
        descriptor.vertexFunction = vs
        descriptor.fragmentFunction = fs
        descriptor.colorAttachments[0].pixelFormat = layer.pixelFormat

        do {
            pipeline = try device.makeRenderPipelineState(descriptor: descriptor)
        } catch {
            fatalError("pipeline: \(error)")
        }
    }

    // MARK: - Геометрия из Rust

    private func buildStroke() {
        let samples = 512
        let width: Float = 0.06
        let capacity = ff_vertex_capacity(samples)
        var vertices = [FFVertex](repeating: FFVertex(), count: capacity)

        let written = vertices.withUnsafeMutableBufferPointer { buffer -> Int in
            guard let base = buffer.baseAddress else { return 0 }
            return Int(ff_demo_vertices(samples, width, base, buffer.count))
        }
        guard written > 0, let buffer = device.makeBuffer(
            bytes: vertices,
            length: written * MemoryLayout<FFVertex>.stride,
            options: .storageModeShared
        ) else {
            NSLog("R1: Rust вернул 0 вершин — штриха не будет")
            return
        }

        vertexBuffer = buffer
        vertexCount = written
        NSLog("R1: %d вершин из Rust, api_version=%u", written, ff_api_version())
    }

    // MARK: - Кадр

    @objc private func onFrame() {
        render()
    }

    private func render() {
        let layer = canvas.metalLayer
        guard vertexCount > 0,
              let vertexBuffer,
              let drawable = layer.nextDrawable(),
              let commandBuffer = queue.makeCommandBuffer() else { return }

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = Self.placeholderColor

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.setRenderPipelineState(pipeline)
        encoder.setVertexBuffer(vertexBuffer, offset: 0, index: 0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: vertexCount)
        encoder.endEncoding()

        commandBuffer.present(drawable)
        commandBuffer.commit()
    }
}

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    var window: UIWindow?

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = ViewController()
        window.makeKeyAndVisible()
        self.window = window
        return true
    }
}
