import QuartzCore
import UIKit
import os

/// The Metal canvas: the single `UIView` surface, gesture routing, stroke
/// input and the display link (`design/46 §6.1–6.3`, `design/48 §3.5`,
/// `§2.10–2.11`, `plan/59` Task 13).
///
/// Touches are routed through the single `GestureRouter` owned by this view;
/// coalesced samples go through `StrokeInput` into `ff_stroke_*`; committed
/// frames come from `SceneSync` over `ff_scene_build_v2`/`ff_scene_dirty` and
/// are drawn beside the active stroke by `MetalCanvasBackend`.
final class MetalCanvasView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    private var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

    private weak var presenter: CanvasPresenter?
    private var backend: MetalCanvasBackend?
    private let displayDriver = DisplayDriver()
    private var displayLink: CAMetalDisplayLink?
    private let pushLog = PushLog()
    private let signpostLog = OSLog(
        subsystem: "dev.fastform.spike",
        category: .pointsOfInterest
    )

    private let gestureRouter = GestureRouter(policy: InputPolicy())
    private var pencilAdapter: PencilInteractionAdapter?
    private var contentInsets: CanvasInsets = .zero

    private var activeStroke: OpaquePointer?
    private var activeTouch: UITouch?
    private var activeTouchID: Int?
    private var activeKind: TouchKind?
    private var strokeInput: StrokeInput?
    private let predictionController = PencilPredictionController()
    private var activeBrushParams: BuiltBrushParams?
    private var activeSeed: UInt64?
    private var previewFrame: CanvasFrame?
    private let w1aLock = NSLock()
    private var currentStrokeToken: UInt64 = 0
    private var reportedStrokeToken: UInt64 = 0
    private var pendingStrokeTouchNs: UInt64?

    /// One single-touch selection gesture (`plan/59` Task 15): either a tool
    /// session (Tap/Marquee/Lasso), a handle transform or a move drag.
    private enum PointerGesture {
        case selection(touchID: Int)
        case handleDrag(handle: Handle, start: PointRef, current: PointRef)
        case moveSelection(start: PointRef, current: PointRef)
    }

    private var pointerGesture: PointerGesture?
    private var activePointerTouchID: Int?
    private var selectionSampleCursor: UInt64 = 0

    /// Pencil eraser gesture (`plan/59` Task 16). Only a Pencil contact opens
    /// an eraser session; direct touches navigate or open the context menu.
    private var activeEraserTouchID: Int?
    private var eraserSampleCursor: UInt64 = 0

    private var touchIDs: [ObjectIdentifier: Int] = [:]
    private var touchesByID: [Int: UITouch] = [:]
    private var nextTouchID = 1

    private var seed: UInt64 = 7

    override init(frame: CGRect) {
        super.init(frame: frame)
        displayDriver.canvas = self
        isMultipleTouchEnabled = true
        isOpaque = true
        backgroundColor = .white
        metalLayer.pixelFormat = .bgra8Unorm
        backend = MetalCanvasBackend(metalLayer: metalLayer)
        if backend == nil {
            print("canvas: Metal backend unavailable; drawing is disabled")
        }
        isAccessibilityElement = false
        accessibilityContainerType = .semanticGroup
        accessibilityIdentifier = CanvasAccessibilityContainer.identifier?.rawValue
            ?? "canvas.surface"
        accessibilityLabel = Strings.text(CanvasAccessibilityContainer.labelKey, locale: .en)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) is not supported")
    }

    deinit {
        displayLink?.invalidate()
        if let bridge = presenter?.bridge, let stroke = activeStroke {
            bridge.abort(stroke)
            bridge.free(stroke)
        }
        gestureRouter.detachRecognizers()
    }

    // MARK: - Configuration

    func configure(presenter: CanvasPresenter, contentInsets: CanvasInsets) {
        self.presenter = presenter
        self.contentInsets = contentInsets
        presenter.updateContentInsets(contentInsets)
        presenter.setRequestRender { [weak self] in
            self?.setNeedsDisplay()
        }
        gestureRouter.policy = presenter.inputPolicy
        gestureRouter.onToolChange = { [weak presenter] tool in
            presenter?.setActiveTool(tool)
        }
        if pencilAdapter == nil {
            let adapter = PencilInteractionAdapter(router: gestureRouter)
            adapter.attach(to: self)
            pencilAdapter = adapter
        }
        gestureRouter.onPolicyChange = { [weak presenter] state in
            presenter?.applyInputPolicyState(state)
        }
        presenter.onInputPolicyChanged = { [weak self] policy in
            self?.gestureRouter.policy = policy
        }
        backend?.onPresented = { [weak self] drawable, touchNs, token in
            self?.handlePresented(
                drawable: drawable,
                strokeTouchNs: touchNs,
                strokeToken: token
            )
        }
        gestureRouter.onAsyncEvent = { [weak self] event in
            self?.handleAsync(event)
        }
        updateSlotHitRegions()
        gestureRouter.attachRecognizers(to: self)
        refreshAccessibilityElements()
    }

    /// Exposes the canvas as an accessibility container whose elements are
    /// the selected objects (`design/48 §2.14`).
    private func refreshAccessibilityElements() {
        let selection = presenter?.selectionModel.summary ?? .empty
        let model = CanvasAccessibilityContainer(selection: selection, locale: .en)
        accessibilityLabel = model.label
        accessibilityElements = model.items.map { item in
            let element = UIAccessibilityElement(accessibilityContainer: self)
            element.accessibilityLabel = item.label
            element.accessibilityIdentifier = item.a11yID.rawValue
            element.accessibilityTraits = Self.accessibilityTraits(for: item.role)
            element.accessibilityFrameInContainerSpace = bounds
            return element
        }
    }

    private static func accessibilityTraits(for role: A11yRole) -> UIAccessibilityTraits {
        switch role {
        case .button, .switchButton:
            return .button
        case .image:
            return .image
        case .staticText:
            return .staticText
        case .header:
            return .header
        case .link:
            return .link
        case .adjustable, .slider:
            return .adjustable
        case .list, .grid, .textField, .none:
            return []
        }
    }

    func updateContentInsets(_ insets: CanvasInsets) {
        contentInsets = insets
        presenter?.updateContentInsets(insets)
        updateSlotHitRegions()
        if bounds.width > 0, bounds.height > 0 {
            presenter?.updateViewport(
                size: CanvasSize(width: Float(bounds.width), height: Float(bounds.height)),
                insets: insets
            )
        }
    }

    private func updateSlotHitRegions() {
        gestureRouter.slotHitRegions = [
            SlotHitRegion(
                slot: .canvasSurface,
                rect: RectRef(
                    x: 0,
                    y: 0,
                    w: Float(bounds.width),
                    h: Float(bounds.height)
                ),
                allowsHitTesting: true
            )
        ]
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
                link.preferredFrameRateRange = CAFrameRateRange(
                    minimum: 60,
                    maximum: 120,
                    preferred: 120
                )
                link.add(to: .main, forMode: .common)
                displayLink = link
            }
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let viewport = CanvasViewport(
            size: CanvasSize(
                width: Float(bounds.width),
                height: Float(bounds.height)
            ),
            contentInsets: contentInsets
        )
        backend?.configure(viewport: viewport, pixelScale: Float(contentScaleFactor))
        updateSlotHitRegions()
        presenter?.updateContentInsets(contentInsets)
        presenter?.updateViewport(size: viewport.size, insets: contentInsets)
        refreshAccessibilityElements()
    }

    // MARK: - Frame

    fileprivate func renderFrame(drawable: CAMetalDrawable) {
        os_signpost(.begin, log: signpostLog, name: "canvas.frame")
        defer { os_signpost(.end, log: signpostLog, name: "canvas.frame") }

        guard let presenter, let backend, bounds.width > 0, bounds.height > 0 else {
            return
        }
        let viewSize = CanvasSize(
            width: Float(bounds.width),
            height: Float(bounds.height)
        )
        let camera = presenter.camera
        let viewportRect = camera.documentRect(for: viewSize)

        if let update = presenter.syncScene(viewport: viewportRect) {
            backend.applyCommitted(update)
        }
        if let stroke = activeStroke, let bridge = presenter.bridge {
            do {
                let frame: CanvasFrame
                if let previewFrame {
                    frame = previewFrame
                } else {
                    frame = try bridge.strokeGeometry(stroke)
                }
                backend.applyActiveStroke(frame)
            } catch {
                print("canvas: active geometry failed: \(error)")
                backend.applyActiveStroke(nil)
            }
        } else {
            backend.applyActiveStroke(nil)
        }

        backend.setStrokeTouch(activeStrokeTouchForPresentation())
        backend.setDrawable(drawable)
        backend.draw(camera: camera.cameraState)
        refreshAccessibilityElements()
    }

    private func activeStrokeTouchForPresentation() -> (ns: UInt64, token: UInt64)? {
        w1aLock.lock()
        defer { w1aLock.unlock() }
        guard activeStroke != nil,
              currentStrokeToken != 0,
              currentStrokeToken != reportedStrokeToken,
              let touchNs = pendingStrokeTouchNs
        else {
            return nil
        }
        return (ns: touchNs, token: currentStrokeToken)
    }

    private func handlePresented(
        drawable: CAMetalDrawable,
        strokeTouchNs: UInt64?,
        strokeToken: UInt64
    ) {
        let acceptance = presenter?.acceptance
        acceptance?.markFirstFrame()
        guard let acceptance, let strokeTouchNs, strokeToken != 0 else { return }
        #if targetEnvironment(simulator)
        _ = drawable
        _ = acceptance
        _ = strokeToken
        #else
        w1aLock.lock()
        let alreadyReported = reportedStrokeToken == strokeToken
        w1aLock.unlock()
        guard !alreadyReported else { return }
        let presentedTime = drawable.presentedTime
        guard presentedTime > 0 else { return }
        w1aLock.lock()
        if reportedStrokeToken == strokeToken {
            w1aLock.unlock()
            return
        }
        reportedStrokeToken = strokeToken
        w1aLock.unlock()
        let presentedNs = UInt64((presentedTime * 1_000_000_000).rounded())
        acceptance.markFirstInk()
        acceptance.recordW1ALatency(
            deliveredTouchNs: strokeTouchNs,
            presentedNs: presentedNs
        )
        #endif
    }

    // MARK: - Touch input

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        gestureRouter.activeTool = presenter?.activeTool ?? .brush
        for touch in ordered(touches) {
            let id = id(for: touch)
            pencilAdapter?.handleRoll(for: touch)
            let events = gestureRouter.process(gesture(for: touch, id: id, phase: .began))
            handle(events, event: event)
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        gestureRouter.activeTool = presenter?.activeTool ?? .brush
        for touch in touches {
            guard let id = touchIDs[ObjectIdentifier(touch)] else { continue }
            pencilAdapter?.handleRoll(for: touch)
            let events = gestureRouter.process(gesture(for: touch, id: id, phase: .moved))
            handle(events, event: event)
        }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        gestureRouter.activeTool = presenter?.activeTool ?? .brush
        for touch in touches {
            guard let id = touchIDs[ObjectIdentifier(touch)] else { continue }
            let events = gestureRouter.process(gesture(for: touch, id: id, phase: .ended))
            handle(events, event: event)
            forget(touch, id: id)
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        gestureRouter.activeTool = presenter?.activeTool ?? .brush
        for touch in touches {
            guard let id = touchIDs[ObjectIdentifier(touch)] else { continue }
            let events = gestureRouter.process(gesture(for: touch, id: id, phase: .cancelled))
            handle(events, event: event)
            forget(touch, id: id)
        }
    }

    /// Pencil is routed before a finger when both arrive in one event.
    private func ordered(_ touches: Set<UITouch>) -> [UITouch] {
        touches.sorted { left, right in
            left.type == .pencil && right.type != .pencil
        }
    }

    private func id(for touch: UITouch) -> Int {
        let key = ObjectIdentifier(touch)
        if let existing = touchIDs[key] {
            return existing
        }
        let id = nextTouchID
        nextTouchID += 1
        touchIDs[key] = id
        touchesByID[id] = touch
        return id
    }

    private func forget(_ touch: UITouch, id: Int) {
        touchIDs.removeValue(forKey: ObjectIdentifier(touch))
        touchesByID.removeValue(forKey: id)
    }

    private func gesture(
        for touch: UITouch,
        id: Int,
        phase: TouchPhase
    ) -> GestureTouch {
        let location = touch.location(in: self)
        return GestureTouch(
            id: id,
            kind: touch.type == .pencil ? .pencil : .direct,
            phase: phase,
            location: Vec2(x: Float(location.x), y: Float(location.y)),
            timestamp: touch.timestamp
        )
    }

    private func handle(_ events: [GestureEvent], event: UIEvent?) {
        for gestureEvent in events {
            switch gestureEvent {
            case .strokeBegan(let touchID, let kind, _):
                guard let touch = touchesByID[touchID] else { continue }
                if presenter?.activeTool == .select {
                    startPointerGesture(touch: touch, touchID: touchID, kind: kind, event: event)
                } else if presenter?.activeTool == .eraser {
                    if kind == .pencil {
                        startEraserStroke(touch: touch, touchID: touchID, kind: kind)
                    }
                } else {
                    startStroke(touch: touch, touchID: touchID, kind: kind, event: event)
                }

            case .strokeMoved(let touchID, let kind, _):
                if activePointerTouchID == touchID {
                    guard let touch = touchesByID[touchID] else { continue }
                    updatePointerGesture(touch: touch, touchID: touchID, kind: kind, event: event)
                    continue
                }
                if activeEraserTouchID == touchID {
                    guard let touch = touchesByID[touchID] else { continue }
                    appendEraserSamples(for: touch, event: event)
                    continue
                }
                guard activeTouchID == touchID, activeKind == kind,
                      let touch = touchesByID[touchID] else { continue }
                appendSamples(for: touch, event: event)

            case .strokeEnded(let touchID, let kind):
                if activePointerTouchID == touchID {
                    guard let touch = touchesByID[touchID] else { continue }
                    finishPointerGesture(touch: touch, touchID: touchID, kind: kind, event: event)
                    continue
                }
                if activeEraserTouchID == touchID {
                    guard let touch = touchesByID[touchID] else { continue }
                    finishEraserStroke(touch: touch, event: event)
                    continue
                }
                guard activeTouchID == touchID, activeKind == kind,
                      let touch = touchesByID[touchID] else { continue }
                finishStroke(touch: touch, event: event)

            case .strokeCancelled(let touchID, _):
                if activePointerTouchID == touchID {
                    cancelPointerGesture()
                } else if activeEraserTouchID == touchID {
                    cancelEraserStroke()
                } else if activeTouchID == touchID {
                    cancelActiveStroke()
                    presenter?.documentDidMutate()
                }

            case .pan(let dx, let dy):
                presenter?.pan(by: Vec2(x: dx, y: dy))

            case .zoom(let factor, let anchor):
                presenter?.zoom(by: factor, anchor: anchor)

            case .palmRejected:
                break

            case .contextMenu(let location):
                guard presenter?.activeTool == .eraser else { break }
                let camera = presenter?.camera ?? Camera()
                let world = camera.documentPoint(
                    forScreen: Vec2(x: location.x, y: location.y),
                    viewSize: viewSize()
                )
                _ = presenter?.fingerLongPress(at: PointRef(x: world.x, y: world.y))
            }
        }
    }

    private func handleAsync(_ event: GestureEvent) {
        switch event {
        case .pan(let dx, let dy):
            presenter?.pan(by: Vec2(x: dx, y: dy))
        case .zoom(let factor, let anchor):
            presenter?.zoom(by: factor, anchor: anchor)
        case .contextMenu(let location):
            guard presenter?.activeTool == .eraser else { break }
            let camera = presenter?.camera ?? Camera()
            let point = camera.documentPoint(
                forScreen: Vec2(x: location.x, y: location.y),
                viewSize: viewSize()
            )
            _ = presenter?.fingerLongPress(at: PointRef(x: point.x, y: point.y))
        default:
            break
        }
    }


    // MARK: - Selection input (`plan/59` Task 15)

    private func viewSize() -> CanvasSize {
        CanvasSize(width: Float(bounds.width), height: Float(bounds.height))
    }

    private func worldPoint(for touch: UITouch) -> PointRef {
        let location = touch.location(in: self)
        let camera = presenter?.camera ?? Camera()
        let point = camera.documentPoint(
            forScreen: Vec2(x: Float(location.x), y: Float(location.y)),
            viewSize: viewSize()
        )
        return PointRef(x: point.x, y: point.y)
    }

    private func selectionSamples(for touch: UITouch, event: UIEvent?) -> [SlotSample] {
        let camera = presenter?.camera ?? Camera()
        let size = viewSize()
        let touches = event?.coalescedTouches(for: touch) ?? [touch]
        return touches.map { sampleTouch in
            selectionSampleCursor &+= 1
            let location = sampleTouch.location(in: self)
            let point = camera.documentPoint(
                forScreen: Vec2(x: Float(location.x), y: Float(location.y)),
                viewSize: size
            )
            return SlotSample(
                x: point.x,
                y: point.y,
                pressure: Float(sampleTouch.force),
                tiltX: 0,
                tiltY: 0,
                tMicros: selectionSampleCursor
            )
        }
    }

    private func startPointerGesture(
        touch: UITouch,
        touchID: Int,
        kind: TouchKind,
        event: UIEvent?
    ) {
        guard let presenter else { return }
        selectionSampleCursor = 0
        activePointerTouchID = touchID
        let point = worldPoint(for: touch)
        let inputKind: SelectionInputKind = kind == .pencil ? .pencil : .finger
        presenter.updateSelectionInput(inputKind)
        if let handle = presenter.selectionHandle(at: point) {
            pointerGesture = .handleDrag(handle: handle, start: point, current: point)
            return
        }
        if let bounds = presenter.selectionModel.bounds, self.contains(bounds, point) {
            pointerGesture = .moveSelection(start: point, current: point)
            return
        }
        presenter.beginSelection(at: point, inputKind: inputKind)
        pointerGesture = .selection(touchID: touchID)
    }

    private func updatePointerGesture(
        touch: UITouch,
        touchID: Int,
        kind: TouchKind,
        event: UIEvent?
    ) {
        guard let presenter else { return }
        switch pointerGesture {
        case .selection:
            let samples = selectionSamples(for: touch, event: event)
            if !samples.isEmpty {
                presenter.updateSelection(samples: samples)
            }
        case .handleDrag(let handle, let start, _):
            pointerGesture = .handleDrag(
                handle: handle,
                start: start,
                current: worldPoint(for: touch)
            )
        case .moveSelection(let start, _):
            pointerGesture = .moveSelection(
                start: start,
                current: worldPoint(for: touch)
            )
        case .none:
            break
        }
    }

    private func finishPointerGesture(
        touch: UITouch,
        touchID: Int,
        kind: TouchKind,
        event: UIEvent?
    ) {
        guard let presenter else {
            clearPointerGesture()
            return
        }
        switch pointerGesture {
        case .selection:
            let samples = selectionSamples(for: touch, event: event)
            if !samples.isEmpty {
                presenter.updateSelection(samples: samples)
            }
            presenter.endSelection()
        case .handleDrag(_, let start, _):
            let end = worldPoint(for: touch)
            let selection = presenter.selectionModel
            let pivotPoint = selection.bounds.map {
                PointRef(x: $0.x + $0.w / 2, y: $0.y + $0.h / 2)
            } ?? start
            let drag = PointRef(x: end.x - start.x, y: end.y - start.y)
            let size = (
                width: selection.bounds?.w ?? 1,
                height: selection.bounds?.h ?? 1
            )
            let factors = TransformDelta.scaleFactors(
                drag: drag,
                selectionSize: size,
                axes: selection.scaleAxes
            )
            let delta = TransformDelta.scale(
                sx: factors.sx,
                sy: factors.sy,
                pivot: pivotPoint
            )
            if !delta.isIdentity {
                presenter.commitTransform(delta, for: selection)
            }
        case .moveSelection(let start, _):
            let end = worldPoint(for: touch)
            let delta = TransformDelta.translation(
                dx: end.x - start.x,
                dy: end.y - start.y,
                pivot: start
            )
            if !delta.isIdentity {
                presenter.commitTransform(delta, for: presenter.selectionModel)
            }
        case .none:
            break
        }
        clearPointerGesture()
    }

    private func cancelPointerGesture() {
        if case .selection = pointerGesture {
            presenter?.cancelSelection()
        }
        clearPointerGesture()
    }

    private func clearPointerGesture() {
        pointerGesture = nil
        activePointerTouchID = nil
        selectionSampleCursor = 0
    }

    private func contains(_ rect: RectRef, _ point: PointRef) -> Bool {
        point.x >= rect.x && point.x <= rect.x + rect.w
            && point.y >= rect.y && point.y <= rect.y + rect.h
    }

    // MARK: - Eraser input (`plan/59` Task 16)

    private func eraserSamples(for touch: UITouch, event: UIEvent?) -> [SlotSample] {
        let camera = presenter?.camera ?? Camera()
        let size = viewSize()
        let touches = event?.coalescedTouches(for: touch) ?? [touch]
        return touches.map { sampleTouch in
            eraserSampleCursor &+= 1
            let location = sampleTouch.location(in: self)
            let point = camera.documentPoint(
                forScreen: Vec2(x: Float(location.x), y: Float(location.y)),
                viewSize: size
            )
            return SlotSample(
                x: point.x,
                y: point.y,
                pressure: Float(sampleTouch.force),
                tiltX: 0,
                tiltY: 0,
                tMicros: eraserSampleCursor
            )
        }
    }

    private func startEraserStroke(touch: UITouch, touchID: Int, kind: TouchKind) {
        guard let presenter, kind == .pencil, !presenter.isReadOnly else { return }
        activeEraserTouchID = touchID
        eraserSampleCursor = 0
        presenter.beginEraser(at: worldPoint(for: touch), inputKind: .pencil)
    }

    private func appendEraserSamples(for touch: UITouch, event: UIEvent?) {
        guard activeEraserTouchID != nil, let presenter else { return }
        let samples = eraserSamples(for: touch, event: event)
        if !samples.isEmpty {
            presenter.updateEraser(samples: samples)
        }
    }

    private func finishEraserStroke(touch: UITouch, event: UIEvent?) {
        guard activeEraserTouchID != nil, let presenter else { return }
        let samples = eraserSamples(for: touch, event: event)
        if !samples.isEmpty {
            presenter.updateEraser(samples: samples)
        }
        presenter.endEraser()
        activeEraserTouchID = nil
        eraserSampleCursor = 0
    }

    private func cancelEraserStroke() {
        guard activeEraserTouchID != nil else { return }
        presenter?.cancelEraser()
        activeEraserTouchID = nil
        eraserSampleCursor = 0
    }

    // MARK: - Stroke helpers

    private func startStroke(
        touch: UITouch,
        touchID: Int,
        kind: TouchKind,
        event: UIEvent?
    ) {
        guard let bridge = presenter?.bridge, presenter?.isReadOnly != true else { return }
        if activeStroke != nil {
            cancelActiveStroke()
        }
        // The active brush params come from the data-driven panel presenter;
        // a missing/unknown brush yields a host placeholder, never a crash,
        // and the committed frame stays alive.
        let start = presenter?.brushStrokeStart
            ?? .placeholder(reasonKey: PanelPlaceholderKey.missingBrush)
        let common: BuiltBrushParams
        switch start {
        case .ready(let built):
            common = built
        case .placeholder(let reasonKey):
            presenter?.noteStrokePlaceholder(reasonKey)
            return
        }
        do {
            let stroke = try bridge.beginStroke(common: common, seed: seed)
            let strokeSeed = seed
            seed &+= 1
            activeStroke = stroke
            activeTouch = touch
            activeTouchID = touchID
            activeKind = kind
            activeBrushParams = common
            activeSeed = strokeSeed
            previewFrame = nil
            w1aLock.lock()
            currentStrokeToken &+= 1
            if currentStrokeToken == 0 { currentStrokeToken = 1 }
            pendingStrokeTouchNs = UInt64(
                (max(0, touch.timestamp) * 1_000_000_000).rounded()
            )
            w1aLock.unlock()
            predictionController.begin(kind: kind)
            pushLog?.beginStroke()

            let viewSize = CanvasSize(
                width: Float(bounds.width),
                height: Float(bounds.height)
            )
            var input = StrokeInput(
                camera: presenter?.camera ?? Camera(),
                viewSize: viewSize,
                origin: touch.timestamp
            )
            let samples = input.samples(for: touch, event: event, in: self)
            strokeInput = input
            try push(samples, into: stroke, bridge: bridge)
            updatePrediction(input: input, touch: touch, event: event, samples: samples)
        } catch {
            print("canvas: stroke begin failed: \(error)")
            cancelActiveStroke()
        }
    }

    /// Rebuilds the scratch preview with delivered samples + sanitized
    /// predicted tail; the live stroke receives delivered samples only.
    private func updatePrediction(
        input: StrokeInput,
        touch: UITouch,
        event: UIEvent?,
        samples: [FfSample]
    ) {
        let delivered = samples.map { sample in
            SlotSample(
                x: sample.x,
                y: sample.y,
                pressure: sample.pressure,
                tiltX: sample.tilt_x,
                tiltY: sample.tilt_y,
                tMicros: sample.t_micros
            )
        }
        let predicted = input.predictedSamples(for: touch, event: event, in: self)
        let tail = predictionController.append(delivered: delivered, predicted: predicted)
        guard activeKind == .pencil,
              let presenter,
              presenter.predictionEnabled,
              let common = activeBrushParams,
              let seed = activeSeed
        else {
            previewFrame = nil
            return
        }
        previewFrame = presenter.previewFrame(
            common: common,
            seed: seed,
            delivered: predictionController.delivered,
            tail: tail
        )
    }

    private func appendSamples(for touch: UITouch, event: UIEvent?) {
        guard let bridge = presenter?.bridge,
              let stroke = activeStroke,
              var input = strokeInput else {
            return
        }
        let samples = input.samples(for: touch, event: event, in: self)
        strokeInput = input
        do {
            try push(samples, into: stroke, bridge: bridge)
            updatePrediction(input: input, touch: touch, event: event, samples: samples)
        } catch {
            print("canvas: stroke push failed: \(error)")
            cancelActiveStroke()
        }
    }

    private func finishStroke(touch: UITouch, event: UIEvent?) {
        guard presenter?.isReadOnly != true else {
            cancelActiveStroke()
            return
        }
        guard let bridge = presenter?.bridge, let stroke = activeStroke else {
            return
        }
        appendSamples(for: touch, event: event)
        do {
            try bridge.flush(stroke)
            let bytes = try bridge.finish(stroke)
            try bridge.apply(bytes)
        } catch {
            print("canvas: stroke finish failed: \(error)")
        }
        bridge.free(stroke)
        _ = predictionController.end()
        previewFrame = nil
        activeBrushParams = nil
        activeSeed = nil
        clearActiveStroke()
        presenter?.documentDidMutate()
    }

    private func push(
        _ samples: [FfSample],
        into stroke: OpaquePointer,
        bridge: FastForm
    ) throws {
        guard !samples.isEmpty else { return }
        os_signpost(
            .begin,
            log: signpostLog,
            name: "ff_stroke_push",
            "samples=%d",
            samples.count
        )
        try bridge.push(samples, into: stroke)
        os_signpost(.end, log: signpostLog, name: "ff_stroke_push")
        pushLog?.record(samples: samples.count, durationNs: ff_stroke_last_push_ns(stroke))
    }

    private func cancelActiveStroke() {
        if let bridge = presenter?.bridge, let stroke = activeStroke {
            bridge.abort(stroke)
            bridge.free(stroke)
        }
        _ = predictionController.end()
        previewFrame = nil
        activeBrushParams = nil
        activeSeed = nil
        clearActiveStroke()
    }

    private func clearActiveStroke() {
        activeStroke = nil
        activeTouch = nil
        activeTouchID = nil
        activeKind = nil
        strokeInput = nil
        w1aLock.lock()
        pendingStrokeTouchNs = nil
        w1aLock.unlock()
    }
}

/// Bridges `CAMetalDisplayLink` to the canvas (a weak reference avoids the
/// display link retaining the view).
private final class DisplayDriver: NSObject, CAMetalDisplayLinkDelegate {
    weak var canvas: MetalCanvasView?

    func metalDisplayLink(
        _ link: CAMetalDisplayLink,
        needsUpdate update: CAMetalDisplayLink.Update
    ) {
        canvas?.renderFrame(drawable: update.drawable)
    }
}
