import QuartzCore
import UIKit

// R0–R2: оболочка, которая умеет ровно две вещи — рисовать штрих, посчитанный в Rust,
// и записывать ввод (coalesced-сэмплы пера и пальца) в дамп. Документа, undo и жестов
// камеры здесь нет и не будет (plan/51 §3).

protocol CanvasTouchDelegate: AnyObject {
    func canvasTouchBegan(_ touch: UITouch, event: UIEvent?)
    func canvasTouchMoved(_ touch: UITouch, event: UIEvent?)
    func canvasTouchEnded(_ touch: UITouch, event: UIEvent?)
}

final class CanvasView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

    weak var touchDelegate: CanvasTouchDelegate?

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches { touchDelegate?.canvasTouchBegan(touch, event: event) }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches { touchDelegate?.canvasTouchMoved(touch, event: event) }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches { touchDelegate?.canvasTouchEnded(touch, event: event) }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches { touchDelegate?.canvasTouchEnded(touch, event: event) }
    }
}

final class ViewController: UIViewController, CanvasTouchDelegate {
    private let canvas = CanvasView()
    private var device: MTLDevice!
    private var queue: MTLCommandQueue!
    private var pipeline: MTLRenderPipelineState!
    private var link: CADisplayLink?

    /// По буферу на штрих: штрихи не соединяются между собой.
    private var strokeBuffers: [(buffer: MTLBuffer, count: Int)] = []
    private var geometryViewSize: CGSize = .zero

    private var strokes: [Stroke] = []
    private var current: Stroke?
    private var currentTouch: ObjectIdentifier?
    private var showedDemo = false
    private var loadedFromDump = false
    private var loggedReplay = false

    private static let placeholderColor = MTLClearColor(red: 0.07, green: 0.07, blue: 0.09, alpha: 1.0)
    private static let strokeWidth: Float = 0.06

    override func loadView() {
        view = canvas
    }

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }

    override func viewDidLoad() {
        super.viewDidLoad()
        canvas.isOpaque = true
        canvas.isMultipleTouchEnabled = false
        canvas.touchDelegate = self
        setUpMetal()
        loadDumpIfPresent()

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
        // Геометрия считается в точках вида, поэтому при смене размера её нужно пересчитать.
        if view.bounds.size != geometryViewSize {
            rebuildBuffers()
        }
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

    // MARK: - Ввод (R2)

    func canvasTouchBegan(_ touch: UITouch, event: UIEvent?) {
        guard current == nil else { return }
        currentTouch = ObjectIdentifier(touch)
        current = Stroke(kind: touch.type == .pencil ? Dump.kindPencil : Dump.kindFinger,
                         samples: [],
                         delivered: 0,
                         predicted: 0)
        appendSamples(from: touch, event: event)
    }

    func canvasTouchMoved(_ touch: UITouch, event: UIEvent?) {
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        appendSamples(from: touch, event: event)
    }

    func canvasTouchEnded(_ touch: UITouch, event: UIEvent?) {
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        appendSamples(from: touch, event: event)
        finishCurrentStroke()
    }

    /// `coalescedTouches` — то, что реально дошло; `predictedTouches` считаются, но в геометрию
    /// не идут: это догадка системы, а не ввод (plan/52 §4, решение по ним — развилка F3).
    private func appendSamples(from touch: UITouch, event: UIEvent?) {
        guard var stroke = current else { return }
        let coalesced = event?.coalescedTouches(for: touch) ?? [touch]
        let predicted = event?.predictedTouches(for: touch) ?? []

        stroke.delivered += 1
        stroke.predicted += UInt32(predicted.count)
        for sample in coalesced {
            let point = sample.preciseLocation(in: canvas)
            let maxForce = sample.maximumPossibleForce
            let pressure = maxForce > 0 ? Float(sample.force / maxForce) : 0
            stroke.samples.append(TouchSample(x: Float(point.x),
                                              y: Float(point.y),
                                              pressure: pressure,
                                              t: sample.timestamp))
        }
        current = stroke
    }

    private func finishCurrentStroke() {
        guard let stroke = current else { return }
        current = nil
        currentTouch = nil

        guard stroke.samples.count >= 2 else {
            NSLog("R2: штрих из %d сэмплов отброшен (нужно ≥ 2)", stroke.samples.count)
            return
        }

        strokes.append(stroke)
        rebuildBuffers()

        let first = stroke.samples.first!.t
        let last = stroke.samples.last!.t
        let duration = last - first
        let rate = duration > 0 ? Double(stroke.samples.count) / duration : 0
        NSLog("R2: штрих %d (%@), сэмплов %d, событий %d, predicted %d, %.2f с, %.1f сэмпл/с",
              strokes.count,
              stroke.kind == Dump.kindPencil ? "перо" : "палец",
              stroke.samples.count, stroke.delivered, stroke.predicted, duration, rate)

        saveDump()
    }

    private func saveDump() {
        let total = strokes.reduce(0) { $0 + $1.samples.count }
        do {
            try Dump.write(strokes, viewSize: canvas.bounds.size, to: Dump.defaultURL)
            NSLog("R2: дамп записан: штрихов %d, сэмплов %d, путь %@",
                  strokes.count, total, Dump.defaultURL.path)
        } catch {
            NSLog("R2: дамп НЕ записан: %@", String(describing: error))
        }
    }

    private func loadDumpIfPresent() {
        let url = Dump.defaultURL
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        do {
            let (loaded, viewSize) = try Dump.load(from: url)
            strokes = loaded
            loadedFromDump = true
            geometryViewSize = .zero // заставит пересчитать буферы на ближайшем layout
            NSLog("R2: найден дамп %@: штрихов %d, сэмплов %d, вид %.0f×%.0f",
                  url.path, loaded.count, loaded.reduce(0) { $0 + $1.samples.count },
                  viewSize.width, viewSize.height)
        } catch {
            NSLog("R2: дамп не прочитан: %@", String(describing: error))
        }
    }

    // MARK: - Геометрия из Rust

    private func rebuildBuffers() {
        geometryViewSize = canvas.bounds.size

        if strokes.isEmpty {
            buildDemoStroke()
            return
        }

        var built: [(buffer: MTLBuffer, count: Int)] = []
        for stroke in strokes {
            if let entry = geometryBuffer(for: stroke) { built.append(entry) }
        }
        strokeBuffers = built

        // Строка «реплей» — только про загрузку из дампа; живое рисование не должно называться
        // реплеем (в первой сессии R2 лог именно так и врал).
        if loadedFromDump, !loggedReplay {
            loggedReplay = true
            NSLog("R2: реплей %d штрихов, %d сэмплов из дампа %@",
                  strokes.count, strokes.reduce(0) { $0 + $1.samples.count },
                  Dump.defaultURL.path)
        }
    }

    private func geometryBuffer(for stroke: Stroke) -> (buffer: MTLBuffer, count: Int)? {
        let n = stroke.samples.count
        let size = canvas.bounds.size
        guard n >= 2, size.width > 1, size.height > 1 else { return nil }

        var samples = [FFSample](repeating: FFSample(), count: n)
        for (i, s) in stroke.samples.enumerated() {
            // Точки вида → NDC. Ширина штриха живёт в NDC, как в R1.
            samples[i].x = Float(Double(s.x) / Double(size.width) * 2 - 1)
            samples[i].y = Float(1 - Double(s.y) / Double(size.height) * 2)
            samples[i].pressure = s.pressure
            samples[i].phase = Float(i) / Float(n - 1)
            samples[i].t = s.t
        }

        let capacity = max(ff_vertex_capacity(n), 1)
        var vertices = [FFVertex](repeating: FFVertex(), count: capacity)
        let written = samples.withUnsafeBufferPointer { input -> Int in
            guard let base = input.baseAddress else { return 0 }
            return vertices.withUnsafeMutableBufferPointer { output -> Int in
                guard let out = output.baseAddress else { return 0 }
                return Int(ff_stroke_vertices(base, n, Self.strokeWidth, out, output.count))
            }
        }
        guard written > 0,
              let buffer = device.makeBuffer(bytes: vertices,
                                             length: written * MemoryLayout<FFVertex>.stride,
                                             options: .storageModeShared) else { return nil }
        return (buffer, written)
    }

    /// Штрих R1: доказательство, что путь Rust жив, когда дампа ещё нет.
    private func buildDemoStroke() {
        let count = 512
        let capacity = max(ff_vertex_capacity(count), 1)
        var vertices = [FFVertex](repeating: FFVertex(), count: capacity)
        let written = vertices.withUnsafeMutableBufferPointer { buffer -> Int in
            guard let base = buffer.baseAddress else { return 0 }
            return Int(ff_demo_vertices(count, Self.strokeWidth, base, buffer.count))
        }
        guard written > 0,
              let buffer = device.makeBuffer(bytes: vertices,
                                             length: written * MemoryLayout<FFVertex>.stride,
                                             options: .storageModeShared) else {
            NSLog("R1: Rust вернул 0 вершин — штриха не будет")
            return
        }
        strokeBuffers = [(buffer, written)]
        if !showedDemo {
            showedDemo = true
            NSLog("R1: демо-штрих из Rust: %d вершин, api_version=%u", written, ff_api_version())
        }
    }

    // MARK: - Кадр

    @objc private func onFrame() {
        render()
    }

    private func render() {
        let layer = canvas.metalLayer
        guard let drawable = layer.nextDrawable(),
              let commandBuffer = queue.makeCommandBuffer() else { return }

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = Self.placeholderColor

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.setRenderPipelineState(pipeline)
        for entry in strokeBuffers {
            encoder.setVertexBuffer(entry.buffer, offset: 0, index: 0)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: entry.count)
        }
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
