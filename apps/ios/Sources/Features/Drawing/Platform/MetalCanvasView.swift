import QuartzCore
import UIKit
import os

/// The Metal canvas: a `CAMetalLayer` view plus touch handling
/// (`design/46 §6.1–6.3`).
///
/// Touches feed the T0 stroke path; the display link redraws the committed
/// scene and the active stroke. All document calls stay on the main thread.
final class MetalCanvasView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    private var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

    private let bridge: FastForm?
    private var renderer: Renderer?
    private let displayDriver = DisplayDriver()
    private var displayLink: CAMetalDisplayLink?

    private let pushLog = PushLog()
    private let signpostLog = OSLog(subsystem: "dev.fastform.spike", category: .pointsOfInterest)

    /// The stroke count shown by the SwiftUI toolbar.
    var onCountChange: ((Int) -> Void)?

    /// What the renderer's scene snapshot was built for.
    private var builtGeneration: UInt64 = .max
    private var builtViewSize: CGSize = .zero

    private var activeStroke: OpaquePointer?
    private var activeTouch: UITouch?
    private var strokeOrigin: TimeInterval = 0
    private var lastMicros: UInt64 = 0
    private var pushCounter = 0
    private var seed: UInt64 = 7

    private let brushParams = FfBrushParams(size: 4.0, opacity: 1.0, color: 0xFF1C1815, reserved: 0)

    override init(frame: CGRect) {
        bridge = try? FastForm()
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        isOpaque = true
        backgroundColor = .white
        metalLayer.pixelFormat = .bgra8Unorm
        renderer = Renderer(metalLayer: metalLayer)
        displayDriver.canvas = self
        if bridge == nil {
            print("canvas: ff_doc_new failed; drawing is disabled")
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) is not supported")
    }

    deinit {
        displayLink?.invalidate()
        cancelActiveStroke()
    }

    // MARK: - Lifecycle

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            displayLink?.isPaused = true
        } else {
            displayLink?.isPaused = false
            if displayLink == nil {
                let link = CAMetalDisplayLink(metalLayer: metalLayer)
                link.delegate = displayDriver
                link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
                link.add(to: .main, forMode: .common)
                displayLink = link
            }
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let scale = contentScaleFactor
        metalLayer.contentsScale = scale
        metalLayer.drawableSize = CGSize(width: bounds.width * scale, height: bounds.height * scale)
    }

    /// Publishes the current object count to the toolbar.
    func publishCount() {
        onCountChange?(bridge?.objectCount ?? 0)
    }

    // MARK: - Toolbar actions

    func clearDocument() {
        cancelActiveStroke()
        do {
            try bridge?.reset()
        } catch {
            print("canvas: clear failed: \(error)")
        }
        builtGeneration = .max
        renderer?.updateActive(nil)
        publishCount()
    }

    func undoDocument() {
        cancelActiveStroke()
        do {
            try bridge?.undo()
        } catch {
            print("canvas: undo failed: \(error)")
        }
        builtGeneration = .max
        publishCount()
    }

    func redoDocument() {
        cancelActiveStroke()
        do {
            try bridge?.redo()
        } catch {
            print("canvas: redo failed: \(error)")
        }
        builtGeneration = .max
        publishCount()
    }

    // MARK: - Frame

    fileprivate func renderFrame(drawable: CAMetalDrawable) {
        guard let bridge, let renderer, bounds.width > 0, bounds.height > 0 else { return }
        let camera = CanvasCamera(viewSize: bounds.size)
        let generation = bridge.generation

        if generation != builtGeneration || bounds.size != builtViewSize {
            do {
                let geometry = try bridge.scene(viewport: camera.documentRect)
                renderer.updateScene(geometry)
                builtGeneration = generation
                builtViewSize = bounds.size
            } catch {
                print("canvas: scene build failed: \(error)")
            }
        }

        if let stroke = activeStroke {
            do {
                renderer.updateActive(try bridge.strokeGeometry(stroke))
            } catch {
                print("canvas: active geometry failed: \(error)")
            }
        } else {
            renderer.updateActive(nil)
        }

        renderer.draw(uniforms: camera.ndcTransform, drawable: drawable)
    }

    // MARK: - Touch input

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard activeTouch == nil, let bridge else { return }
        let candidates = preferredTouches(from: touches)
        guard let touch = candidates.first else { return }

        activeTouch = touch
        strokeOrigin = touch.timestamp
        lastMicros = 0
        pushCounter = 0
        seed &+= 1
        pushLog?.beginStroke()

        do {
            let stroke = try bridge.beginStroke(params: brushParams, seed: seed)
            activeStroke = stroke
            let samples = samples(for: touch, event: event)
            try push(samples, into: stroke)
        } catch {
            print("canvas: stroke begin failed: \(error)")
            cancelActiveStroke()
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let stroke = activeStroke, let activeTouch,
              touches.contains(where: { $0 === activeTouch }) else {
            return
        }
        let samples = samples(for: activeTouch, event: event)
        do {
            try push(samples, into: stroke)
        } catch {
            print("canvas: stroke push failed: \(error)")
            cancelActiveStroke()
        }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let bridge, let stroke = activeStroke, let activeTouch,
              touches.contains(where: { $0 === activeTouch }) else {
            return
        }
        let samples = samples(for: activeTouch, event: event)

        do {
            try push(samples, into: stroke)
            try bridge.flush(stroke)
            let changeSet = try bridge.finish(stroke)
            try bridge.apply(changeSet)
        } catch {
            print("canvas: stroke finish failed: \(error)")
        }

        bridge.free(stroke)
        activeStroke = nil
        self.activeTouch = nil
        builtGeneration = .max
        renderer?.updateActive(nil)
        publishCount()
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let activeTouch, touches.contains(where: { $0 === activeTouch }) else { return }
        cancelActiveStroke()
        publishCount()
    }

    // MARK: - Stroke helpers

    /// Pencil is preferred over a finger when both arrive in one event.
    private func preferredTouches(from touches: Set<UITouch>) -> [UITouch] {
        let pencil = touches.filter { $0.type == .pencil }
        return pencil.isEmpty ? Array(touches) : Array(pencil)
    }

    /// Coalesced touches of one event, mapped to document-space samples.
    private func samples(for touch: UITouch, event: UIEvent?) -> [FfSample] {
        let camera = CanvasCamera(viewSize: bounds.size)
        let coalesced = event?.coalescedTouches(for: touch) ?? [touch]
        return coalesced.map { coalescedTouch in
            SampleMapping.sample(
                touch: coalescedTouch,
                camera: camera,
                view: self,
                origin: strokeOrigin,
                previousMicros: &lastMicros
            )
        }
    }

    private func push(_ samples: [FfSample], into stroke: OpaquePointer) throws {
        guard let bridge, !samples.isEmpty else { return }
        pushCounter += 1
        os_signpost(
            .begin,
            log: signpostLog,
            name: "ff_stroke_push",
            "stroke=%d push=%d samples=%d",
            pushLog?.strokeIndex ?? 0,
            pushCounter,
            samples.count
        )
        try bridge.push(samples, into: stroke)
        os_signpost(.end, log: signpostLog, name: "ff_stroke_push")
        pushLog?.record(samples: samples.count, durationNs: ff_stroke_last_push_ns(stroke))
    }

    private func cancelActiveStroke() {
        guard let bridge, let stroke = activeStroke else { return }
        bridge.abort(stroke)
        bridge.free(stroke)
        activeStroke = nil
        activeTouch = nil
    }
}

/// Bridges `CAMetalDisplayLink` to the canvas (a weak reference avoids the
/// display link retaining the view).
private final class DisplayDriver: NSObject, CAMetalDisplayLinkDelegate {
    weak var canvas: MetalCanvasView?

    func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update) {
        canvas?.renderFrame(drawable: update.drawable)
    }
}
