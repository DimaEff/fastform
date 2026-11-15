import os
import QuartzCore
import UIKit

// R5: оболочка для измерения задержки. Рисует штрих, посчитанный двумя путями (Rust staticlib и
// wasm под wasmi), и меряет время от `UITouch.timestamp` до `presentedTime`.
// Документа, undo и жестов камеры здесь нет и не будет (plan/51 §3).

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

    /// Буферы параллельны `strokes`: пересчитывается только растущий штрих, а не весь документ.
    private var strokeBuffers: [MTLBuffer?] = []
    private var strokeVertexCounts: [Int] = []

    private var strokes: [Stroke] = []
    private var current: Stroke?
    private var currentTouch: ObjectIdentifier?
    private var rebuildCount = 0

    /// События, которые ждут своего кадра: t0 и момент входа в обработчик.
    private var pendingEvents: [PendingEvent] = []
    private var frameIndex = 0
    private var framesInFlight = 0

    // Ячейки R5
    private enum Target { case live, replay, warmup }
    private var target: Target?
    private var path: GeometryPath = .native
    private var cellStartedAt: Double = 0
    private var closingCell = false
    private var closingSince: Double = 0
    private var warmUntil: Double = 0
    private let launchAt = CACurrentMediaTime()
    private var loggedFirstFrame = false
    /// Сколько событий в ячейке. Переопределяется аргументом `-r5-events N` (только для проверок).
    private var cellEventsTarget = 1000
    /// Живая ячейка закрывается по 1000 событий, а таймаут — только страховка. 20 с не хватало:
    /// перо поднимается, доставка идёт лишь при контакте, и две ячейки закрылись на 940 и 782.
    private static let liveSeconds = 40.0
    private var warmSeconds = 180.0
    private static let coldWindow = 180.0

    /// Автоматическая часть: `-r5-replay-suite` прогоняет 4 replay-ячейки без человека.
    private enum AutoStep {
        /// Автоматическая ячейка: события выдаёт реплей.
        case replayCell(GeometryPath)
        /// Живая ячейка: приложение показывает подсказку и ждёт первого касания пером,
        /// отсчёт начинается с него. Нажимать ничего не нужно.
        case liveCell(GeometryPath)
        case warm(Double)
    }
    private var autoSteps: [AutoStep] = []
    private var autoIndex = 0
    /// `-r5-delay S` — сколько секунд просто рендерить до первой ячейки. Нужно, чтобы отделить
    /// «время в приложении» от «объёма ячейки», когда ищем причину ожидания буфера.
    private var suiteStartAt: Double = 0
    /// Путь живой ячейки, которая ждёт первого касания. Не `nil` — шаг уже начат, но отсчёт
    /// ещё не пошёл; следующий шаг в это время брать нельзя.
    private var pendingLivePath: GeometryPath?

    private var replay: ReplaySource?
    /// Флаг «прогрев выполнен» — с этого момента ячейки называются `warm`.
    private var warmReached = false
    private var lastStatusRefresh: Double = 0

    // Панель управления: тапы по ней не попадают в канву, поэтому не портят замер.
    private let statusLabel = UILabel()
    private let hintLabel = UILabel()
    private var panel: UIStackView?
    private let pathControl = UISegmentedControl(items: ["Static", "WASM"])
    private let liveButton = UIButton(type: .system)
    private let replayButton = UIButton(type: .system)
    private let warmButton = UIButton(type: .system)
    private let resetButton = UIButton(type: .system)

    private static let signposter = OSSignposter(subsystem: "dev.fastform.spike", category: "latency")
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
        setUpPanel()
        parseLaunchArguments()
        loadReplaySource()

        R5Log.write("R5: запуск, %.0f мс до первого кадра", (CACurrentMediaTime() - launchAt) * 1000)
        if let error = Geometry.loadWasmModule() {
            R5Log.write("R5: wasm-путь НЕ поднялся: %@", error)
        } else {
            R5Log.write("R5: wasm-путь поднят, принимает до %zu сэмплов", ff_wasm_max_samples())
            R5Log.write("%@", Geometry.selfCheck())
        }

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

    // MARK: - Панель R5

    private func setUpPanel() {
        statusLabel.text = "ячейка: —"
        statusLabel.textColor = .white
        statusLabel.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
        statusLabel.numberOfLines = 3

        pathControl.selectedSegmentIndex = 0
        pathControl.addTarget(self, action: #selector(onPathChanged), for: .valueChanged)

        configure(liveButton, title: "Живой 20 с", action: #selector(onLive))
        configure(replayButton, title: "Реплей 1000", action: #selector(onReplay))
        configure(warmButton, title: "Прогрев 180 с", action: #selector(onWarm))
        configure(resetButton, title: "Сброс CSV", action: #selector(onResetCSV))

        let row = UIStackView(arrangedSubviews: [pathControl, liveButton, replayButton, warmButton])
        row.axis = .horizontal
        row.spacing = 8
        row.distribution = .fillEqually

        let stack = UIStackView(arrangedSubviews: [statusLabel, row, resetButton])
        stack.axis = .vertical
        stack.spacing = 6
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.backgroundColor = UIColor(white: 0.1, alpha: 0.9)
        stack.isLayoutMarginsRelativeArrangement = true
        stack.layoutMargins = UIEdgeInsets(top: 8, left: 8, bottom: 8, right: 8)
        panel = stack

        // Подсказка для человека: крупно, по центру, над канвой. В скриптовой сессии кнопки
        // не нужны — только рисовать по этой надписи.
        hintLabel.textAlignment = .center
        hintLabel.textColor = .white
        hintLabel.font = .systemFont(ofSize: 30, weight: .bold)
        hintLabel.numberOfLines = 0
        hintLabel.backgroundColor = UIColor(white: 0, alpha: 0.55)
        hintLabel.layer.cornerRadius = 16
        hintLabel.clipsToBounds = true
        hintLabel.isHidden = true
        hintLabel.translatesAutoresizingMaskIntoConstraints = false
        canvas.addSubview(hintLabel)
        NSLayoutConstraint.activate([
            hintLabel.centerXAnchor.constraint(equalTo: canvas.centerXAnchor),
            hintLabel.centerYAnchor.constraint(equalTo: canvas.centerYAnchor),
            hintLabel.widthAnchor.constraint(lessThanOrEqualTo: canvas.widthAnchor, multiplier: 0.85),
        ])

        canvas.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: canvas.safeAreaLayoutGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: canvas.safeAreaLayoutGuide.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: canvas.safeAreaLayoutGuide.bottomAnchor),
        ])
    }

    /// Аргументы запуска — только для автоматических частей и для самопроверок агента.
    /// Человек в сессии ничего не передаёт: он нажимает кнопки.
    private func parseLaunchArguments() {
        let args = ProcessInfo.processInfo.arguments
        func value(after flag: String) -> String? {
            guard let index = args.firstIndex(of: flag), index + 1 < args.count else { return nil }
            return args[index + 1]
        }
        if let raw = value(after: "-r5-events"), let n = Int(raw), n > 0 {
            cellEventsTarget = n
        }
        if let raw = value(after: "-r5-warm"), let n = Double(raw), n >= 0 {
            warmSeconds = n
        }
        if args.contains("-r5-reset") {
            LatencyLog.resetFile()
            R5Log.reset()
        }
        if let raw = value(after: "-r5-delay"), let n = Double(raw), n >= 0 {
            suiteStartAt = CACurrentMediaTime() + n
        }
        if args.contains("-r5-replay-suite") {
            autoSteps = [
                .replayCell(.native), .replayCell(.wasm),
                .warm(warmSeconds),
                .replayCell(.native), .replayCell(.wasm),
            ]
        }
        // Полная сессия R5: 8 ячеек подряд. Человек только рисует в двух окнах (по два подхода),
        // всё остальное — переключения путей, реплеи, прогрев — приложение делает само.
        // Порядок подобран так, чтобы холодные ячейки уложились в 180 с после запуска.
        if args.contains("-r5-session") {
            autoSteps = [
                .replayCell(.native), .replayCell(.wasm),
                .liveCell(.native), .liveCell(.wasm),
                .warm(warmSeconds),
                .replayCell(.native), .replayCell(.wasm),
                .liveCell(.native), .liveCell(.wasm),
            ]
        }
        if !autoSteps.isEmpty {
            // Кнопки в скриптовой сессии не нужны: их нажатие только испортило бы порядок.
            panel?.isHidden = true
            R5Log.write("R5: автоматическая часть на %d шагов, событий в ячейке %d",
                        autoSteps.count, cellEventsTarget)
        }
    }

    private func startNextAutoStep() {
        guard autoIndex < autoSteps.count, target == nil, pendingLivePath == nil else { return }
        switch autoSteps[autoIndex] {
        case .liveCell:
            // Перо ещё опущено — шаг не начинается: иначе кадр переключения попадёт в замер.
            guard current == nil else { return }
        default:
            break
        }
        let step = autoSteps[autoIndex]
        autoIndex += 1
        switch step {
        case .replayCell(let stepPath):
            guard replay != nil else {
                R5Log.write("R5: автоматическая часть остановлена — нет дампа, шаг %d", autoIndex)
                autoSteps = []
                return
            }
            selectPath(stepPath)
            showHint("Ячейка \(autoIndex) из \(autoSteps.count)\n\nничего не делать — идёт реплей")
            replay?.restart()
            beginCell(source: .replay)
            target = .replay
            cellStartedAt = CACurrentMediaTime()
        case .liveCell(let stepPath):
            selectPath(stepPath)
            pendingLivePath = stepPath
            showHint("Ячейка \(autoIndex) из \(autoSteps.count)\n\nРисуйте пером, пока ячейка не "
                     + "закроется (≈\(cellEventsTarget) событий):\n\(stepPath.rawValue), живой")
            R5Log.write("R5: жду первого касания пером, шаг %d из %d, путь %@",
                        autoIndex, autoSteps.count, stepPath.rawValue)
        case .warm(let seconds):
            target = .warmup
            warmUntil = CACurrentMediaTime() + seconds
            showHint("Прогрев \(Int(seconds)) с\n\nперо можно отложить")
            R5Log.write("R5: автоматический прогрев %.0f с", seconds)
        }
    }

    private func selectPath(_ stepPath: GeometryPath) {
        path = stepPath
        pathControl.selectedSegmentIndex = stepPath == .native ? 0 : 1
    }

    private func showHint(_ text: String?) {
        hintLabel.text = text
        hintLabel.isHidden = text == nil
    }

    private func configure(_ button: UIButton, title: String, action: Selector) {
        var config = UIButton.Configuration.filled()
        config.title = title
        config.baseBackgroundColor = UIColor(white: 0.25, alpha: 1)
        config.cornerStyle = .small
        button.configuration = config
        button.addTarget(self, action: action, for: .touchUpInside)
    }

    @objc private func onPathChanged() {
        path = pathControl.selectedSegmentIndex == 0 ? .native : .wasm
        R5Log.write("R5: путь %@", path.rawValue)
        refreshStatus()
    }

    @objc private func onResetCSV() {
        guard target == nil else { return }
        LatencyLog.resetFile()
        R5Log.reset()
        R5Log.write("R5: CSV и журнал очищены")
        refreshStatus()
    }

    /// `cold` — до шага прогрева; `warm` — после него. Время с запуска — запасной признак:
    /// если сессия затянулась, ячейка после 180 с не может называться холодной.
    private var stateName: String {
        warmReached || CACurrentMediaTime() - launchAt >= Self.coldWindow ? "warm" : "cold"
    }

    @objc private func onLive() {
        guard autoSteps.isEmpty, target == nil, current == nil else { return }
        beginCell(source: .live)
        target = .live
        cellStartedAt = CACurrentMediaTime()
    }

    @objc private func onReplay() {
        guard autoSteps.isEmpty, target == nil, current == nil, let replay = replay else {
            R5Log.write("R5: реплей недоступен — нет дампа в контейнере")
            return
        }
        replay.restart()
        beginCell(source: .replay)
        target = .replay
        cellStartedAt = CACurrentMediaTime()
    }

    @objc private func onWarm() {
        guard autoSteps.isEmpty, target == nil else { return }
        target = .warmup
        warmUntil = CACurrentMediaTime() + warmSeconds
        R5Log.write("R5: прогрев %.0f с начат", warmSeconds)
    }

    private func beginCell(source: Cell.Source) {
        // Холст очищается: иначе каждая следующая ячейка рисует больше геометрии, и ячейки
        // становятся несравнимыми — разница путей утонула бы в разнице объёма.
        strokes.removeAll()
        strokeBuffers.removeAll()
        strokeVertexCounts.removeAll()
        pendingEvents.removeAll()
        rebuildCount = 0
        let cell = Cell(source: source, path: path, state: stateName)
        LatencyLog.shared.begin(cell)
        closingCell = false
        frameIndex = 0
        R5Log.write("R5: ячейка %@ начата", cell.name)
        refreshStatus()
    }

    private func endCell() {
        guard let summary = LatencyLog.shared.end() else { return }
        target = nil
        closingCell = false
        R5Log.write("R5: ячейка %@: событий %d, кадров %d, presented %d, потеряно %d, "
                    + "p50=%.1f p95=%.1f p99=%.1f max=%.1f мс; работа p95=%.2f мс, "
                    + "ожидание буфера p95=%.2f мс, CPU p95=%.2f мс, GPU p95=%.2f мс",
                    summary.cell.name, summary.events, summary.frames, summary.presented,
                    summary.dropped, summary.p50, summary.p95, summary.p99, summary.max,
                    summary.workP95, summary.waitP95, summary.cpuP95, summary.gpuP95)
        if !autoSteps.isEmpty, autoIndex >= autoSteps.count {
            R5Log.write("R5: автоматическая часть закончена")
            autoSteps = []
            showHint("Сессия закончена\n\nспасибо")
        }
        refreshStatus()
    }

    private func refreshStatus() {
        let cellName = target == nil ? "—" : "\(targetText)_\(path.rawValue)_\(stateName)"
        let events = LatencyLog.shared.currentEvents
        let tail: String
        if target == .warmup {
            let left = max(0, warmUntil - CACurrentMediaTime())
            tail = String(format: "прогрев: %.0f с", left)
        } else if target == nil {
            tail = "готово. путь \(path.rawValue), состояние \(stateName)"
        } else {
            tail = "события: \(events) / \(cellEventsTarget)"
        }
        statusLabel.text = "ячейка: \(cellName)\n\(tail)\nпересчётов геометрии: \(rebuildCount)"
    }

    private var targetText: String {
        switch target {
        case .live: return "live"
        case .replay: return "replay"
        case .warmup: return "warmup"
        case nil: return "—"
        }
    }

    // MARK: - Ввод (R2, R5)

    func canvasTouchBegan(_ touch: UITouch, event: UIEvent?) {
        guard current == nil else { return }
        // Живая ячейка скриптовой сессии начинается с первого касания: до него отсчёт не идёт,
        // иначе в замер попадёт время, пока человек искал перо.
        if let waitingPath = pendingLivePath {
            pendingLivePath = nil
            selectPath(waitingPath)
            beginCell(source: .live)
            target = .live
            cellStartedAt = CACurrentMediaTime()
            showHint(nil)
        }
        currentTouch = ObjectIdentifier(touch)
        current = Stroke(kind: touch.type == .pencil ? Dump.kindPencil : Dump.kindFinger,
                         samples: [],
                         delivered: 0,
                         predicted: 0)
        strokes.append(current!)
        strokeBuffers.append(nil)
        strokeVertexCounts.append(0)
        appendSamples(from: touch, event: event)
    }

    func canvasTouchMoved(_ touch: UITouch, event: UIEvent?) {
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        appendSamples(from: touch, event: event)
    }

    func canvasTouchEnded(_ touch: UITouch, event: UIEvent?) {
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        appendSamples(from: touch, event: event)
        current = nil
        currentTouch = nil
    }

    /// `coalescedTouches` — то, что реально дошло; `predictedTouches` в геометрию не идут:
    /// это догадка системы, а не ввод (plan/52 §4, решение по ним — развилка F3).
    private func appendSamples(from touch: UITouch, event: UIEvent?) {
        guard var stroke = current else { return }
        let coalesced = event?.coalescedTouches(for: touch) ?? [touch]
        let predicted = event?.predictedTouches(for: touch)?.count ?? 0

        stroke.delivered += 1
        stroke.predicted += UInt32(predicted)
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
        strokes[strokes.count - 1] = stroke

        if target != nil, !closingCell, LatencyLog.shared.currentCell != nil {
            let t0 = touch.timestamp
            let tProc = CACurrentMediaTime()
            pendingEvents.append(PendingEvent(t0: t0, tProc: tProc,
                                              samples: coalesced.count, stroke: strokes.count))
            Self.signposter.emitEvent("input")
        }
        rebuildLastStroke()
    }

    // MARK: - Реплей дампа (R5)

    private func loadReplaySource() {
        let url = Dump.defaultURL
        guard FileManager.default.fileExists(atPath: url.path) else {
            R5Log.write("R5: дампа нет в контейнере: %@", url.path)
            return
        }
        do {
            let (loaded, viewSize) = try Dump.load(from: url)
            replay = ReplaySource(strokes: loaded, viewSize: viewSize)
            R5Log.write("R5: реплей готов: штрихов %d, сэмплов %d, вид %.0f×%.0f",
                  loaded.count, loaded.reduce(0) { $0 + $1.samples.count },
                  viewSize.width, viewSize.height)
        } catch {
            R5Log.write("R5: дамп не прочитан: %@", String(describing: error))
        }
    }

    private func pumpReplay() {
        guard target == .replay, let replay = replay else { return }
        guard let event = replay.nextEvent(for: canvas.bounds.size) else { return }

        if event.beginsStroke {
            strokes.append(Stroke(kind: Dump.kindPencil, samples: [], delivered: 0, predicted: 0))
            strokeBuffers.append(nil)
            strokeVertexCounts.append(0)
        }
        var stroke = strokes[strokes.count - 1]
        for point in event.points {
            stroke.samples.append(TouchSample(x: point.x, y: point.y,
                                              pressure: point.pressure, t: CACurrentMediaTime()))
        }
        stroke.delivered += 1
        strokes[strokes.count - 1] = stroke

        if !closingCell, LatencyLog.shared.currentCell != nil {
            let t0 = CACurrentMediaTime()
            pendingEvents.append(PendingEvent(t0: t0, tProc: t0,
                                              samples: event.points.count, stroke: strokes.count))
            Self.signposter.emitEvent("input")
        }
        rebuildLastStroke()
    }

    // MARK: - Геометрия

    /// Пересчёт только последнего штриха: документ из 48 штрихов не должен оплачиваться в каждом
    /// кадре, иначе меряется наивность спайка, а не путь геометрии.
    private func rebuildLastStroke() {
        let index = strokes.count - 1
        guard index >= 0 else { return }
        guard let entry = geometryBuffer(for: strokes[index]) else { return }
        strokeBuffers[index] = entry.buffer
        strokeVertexCounts[index] = entry.count
        rebuildCount += 1
    }

    private func geometryBuffer(for stroke: Stroke) -> (buffer: MTLBuffer, count: Int)? {
        let n = stroke.samples.count
        let size = canvas.bounds.size
        guard n >= 2, size.width > 1, size.height > 1 else { return nil }

        var samples = [FFSample](repeating: FFSample(), count: n)
        for (i, s) in stroke.samples.enumerated() {
            samples[i].x = Float(Double(s.x) / Double(size.width) * 2 - 1)
            samples[i].y = Float(1 - Double(s.y) / Double(size.height) * 2)
            samples[i].pressure = s.pressure
            samples[i].phase = Float(i) / Float(n - 1)
            samples[i].t = s.t
        }

        let capacity = max(ff_vertex_capacity(n), 1)
        var vertices = [FFVertex](repeating: FFVertex(), count: capacity)
        let signpostID = Self.signposter.makeSignpostID()
        let interval = Self.signposter.beginInterval("geometry", id: signpostID)
        let written = samples.withUnsafeBufferPointer { input -> Int in
            guard let base = input.baseAddress else { return 0 }
            return vertices.withUnsafeMutableBufferPointer { output -> Int in
                guard let out = output.baseAddress else { return 0 }
                return Geometry.vertices(path: path, samples: base, count: n,
                                         width: Self.strokeWidth, out: out, cap: output.count)
            }
        }
        Self.signposter.endInterval("geometry", interval)
        guard written > 0,
              let buffer = device.makeBuffer(bytes: vertices,
                                             length: written * MemoryLayout<FFVertex>.stride,
                                             options: .storageModeShared) else { return nil }
        return (buffer, written)
    }

    // MARK: - Кадр

    @objc private func onFrame() {
        let now = CACurrentMediaTime()

        if autoIndex < autoSteps.count, target == nil, now >= suiteStartAt {
            startNextAutoStep()
        }

        switch target {
        case .live:
            if now - cellStartedAt > Self.liveSeconds || LatencyLog.shared.currentEvents >= cellEventsTarget {
                closingCell = true
            }
        case .replay:
            pumpReplay()
            if LatencyLog.shared.currentEvents >= cellEventsTarget {
                closingCell = true
            }
        case .warmup:
            if now > warmUntil {
                target = nil
                warmReached = true
                R5Log.write("R5: прогрев закончен, состояние %@", stateName)
            }
        case nil:
            break
        }

        if closingCell {
            if closingSince == 0 { closingSince = now }
            if framesInFlight == 0 || now - closingSince > 2.0 {
                if framesInFlight > 0 {
                    R5Log.write("R5: ячейка закрыта принудительно, кадров в полёте %d", framesInFlight)
                    framesInFlight = 0
                }
                closingSince = 0
                endCell()
            }
        }

        render()
        // Панель обновляется 4 раза в секунду, а не каждый кадр: иначе обновление текста само
        // попадает в измеряемый путь и портит числа.
        if now - lastStatusRefresh > 0.25 {
            lastStatusRefresh = now
            refreshStatus()
        }
    }

    private func render() {
        let layer = canvas.metalLayer
        // Два времени стадии: до `nextDrawable` и сразу после. Разница — ожидание свободного
        // буфера презентации; она зависит от глубины конвейера системы, а не от нашего кода.
        let tFrame = CACurrentMediaTime()
        guard let drawable = layer.nextDrawable(),
              let commandBuffer = queue.makeCommandBuffer() else { return }
        let tDrawable = CACurrentMediaTime()

        let signpostID = Self.signposter.makeSignpostID()
        let encodeInterval = Self.signposter.beginInterval("encode", id: signpostID)

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = Self.placeholderColor

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.setRenderPipelineState(pipeline)
        for (index, buffer) in strokeBuffers.enumerated() {
            guard let buffer = buffer else { continue }
            encoder.setVertexBuffer(buffer, offset: 0, index: 0)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                   vertexCount: strokeVertexCounts[index])
        }
        encoder.endEncoding()

        let events = pendingEvents
        pendingEvents.removeAll(keepingCapacity: true)
        var record: FrameRecord?
        if !events.isEmpty, let cell = LatencyLog.shared.currentCell {
            let inFlight = FrameRecord(events: events, cell: cell, frameIndex: frameIndex,
                                       frameAt: tFrame, drawableAt: tDrawable)
            inFlight.onEmit = { [weak self] in
                self?.framesInFlight = max(0, (self?.framesInFlight ?? 1) - 1)
            }
            inFlight.attach(drawable: drawable, commandBuffer: commandBuffer)
            record = inFlight
            frameIndex += 1
            framesInFlight += 1
            LatencyLog.shared.frameSubmitted()
        }

        Self.signposter.endInterval("encode", encodeInterval)
        commandBuffer.present(drawable)
        commandBuffer.commit()
        Self.signposter.emitEvent("submitted", id: signpostID)
        record?.submitted(at: CACurrentMediaTime())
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
