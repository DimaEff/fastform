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

    // R5b: схема кадра.
    /// `tick` — кадр на каждый колбэк дисплея (как в R5, включая пустые кадры);
    /// `demand` — кадр начинается событием ввода, пустые кадры не коммитятся;
    /// `paced` — то же плюс кадр после того, как предыдущий показан: буфер к этому моменту
    /// освобождён, и `nextDrawable` не ждёт (гипотеза R5b «дело в фазе кадра»);
    /// `guarded` — как `demand`, но кадр не запрашивается, пока в полёте все буферы: вместо
    /// блокировки на `nextDrawable` кадр начинается, когда буфер освободится.
    private enum FrameMode: String { case tick, demand, paced, guarded }
    // Решение R5b: кадр по требованию без блокировки и не больше двух кадров в полёте.
    // `-r5-frame tick` воспроизводит схему R5 (кадр на каждый тик).
    private var frameMode: FrameMode = .guarded
    /// Пауза без рендера между автоматическими шагами: проверка, «отлипает» ли конвейер
    /// презентации после простоя.
    private var idleBetweenSteps: Double = 0
    private var stepGateUntil: Double = 0
    /// Кадр нужен без ввода: смена сцены (начало ячейки, новый холст).
    private var needsFrame = true
    /// Частота, которую просит `CADisplayLink`; 60 — верхняя граница панели этого iPad.
    private var requestedHz: Double = 120
    /// `maximumDrawableCount`; 0 — не трогать системное значение. Больше 3 система не принимает:
    /// попытка поставить 4 валит приложение в `viewDidLoad` (R5b).
    private var drawablePool = 0
    /// Сколько буферов у слоя на самом деле — от этого зависит, когда кадр запрашивать нельзя.
    private var drawableLimit = 3
    /// Предел наших кадров в полёте: остальные буферы — запас на то, что компоновщик держит
    /// их дольше, чем мы их отдали (R5b: без запаса пул исчерпывается и кадр ждёт 16 мс).
    private var maxFramesInFlight = 2
    /// Блокировка на `nextDrawable` переводит конвейер в «плохую фазу», и она держится: 16 мс
    /// ожидания повторяются на каждом следующем кадре (R5b: в `demand` после одной блокировки
    /// ждали 1003 кадра из 1004). Поэтому после блокировки кадры 2,5 интервала не отдаются
    /// вовсе — за это время компоновщик освобождает буфер, и фаза сбрасывается.
    private var blackoutUntil: Double = 0
    /// Сколько ждал буфер предыдущий кадр — по этому и решается, нужен ли простой.
    private var lastWait: Double = 0
    /// Диагностика кадров текущей ячейки — пишется в `session.log` при её закрытии.
    private var frameTrace: [String] = []
    /// R5c: ритм реплея. `steady` — событие каждый тик (R5, R5b), `recorded` — по временам дампа,
    /// с паузами между штрихами, как у живой руки.
    private var replayRhythm: ReplaySource.Rhythm = .steady

    // R6: проверка пути до экрана камерой. Прибор — не `presentedTime` (в транзакционном режиме он
    // слеп, R5), а съёмка: зазор между кончиком пера и концом чернил. Ячеек R5 в этом режиме нет,
    // CSV не пишется — экран превращается в мишень, а режим презентации задаётся аргументом.
    private var cameraMode = false
    /// `presentsWithTransaction` — текущий режим презентации.
    private var txMode = false
    /// Чего просили аргументом: `-r6-tx on|off`.
    private var txWanted = false
    /// Счётчик и статистика транзакционных кадров: `waitUntilScheduled` — единственная наша цена
    /// этого режима, её видно только в журнале.
    private var txFrames = 0
    private var txWaitSum: Double = 0
    private var txWaitMax: Double = 0
    private var txPresentSum: Double = 0
    private let cameraTitle = UILabel()
    private let cameraHint = UILabel()
    /// Точка-цель: человек касается её пером и держит. Одна, а не три: рисовать больше нечего —
    /// событие замера это касание, а не отрезок, и повторять движение человека не нужно.
    private let cameraDot = UIView()
    /// Кольцо-стоянка: сюда человек уводит перо между касаниями. Без этого перо висит над точкой,
    /// и момент касания в кадре не виден — первый живой заход на стимул-вспышку провалился именно так.
    private let cameraPark = UIView()
    /// Вспышка: полоса в верхней части экрана зажигается в том кадре, который приложение
    /// выпустило по касанию. Рисуется в том же проходе Metal, что и чернила: вопрос прогона — про
    /// содержимое `CAMetalLayer`, и отдельный слой `UIView` отвечал бы не на него.
    private var cameraFlash = false
    private var flashQuad: MTLBuffer?
    /// `-r6-flash-demo`: мигать полосой без человека (самопроверка агента).
    private var cameraFlashDemo = false
    /// Самая верхняя полоса экрана в NDC (Metal: +1 сверху). Инструмент ищет вспышку здесь.
    private static let flashQuadCorners: [SIMD4<Float>] = [
        SIMD4<Float>(-0.95, 0.60, 1, 1), SIMD4<Float>(-0.95, 0.98, 1, 1),
        SIMD4<Float>( 0.95, 0.60, 1, 1), SIMD4<Float>( 0.95, 0.98, 1, 1),
    ]
    /// Всё, что показывается только в режиме съёмки.
    private var cameraViews: [UIView] = []
    /// Цвет чернил. Для камеры — бирюзовый: его нет ни у белого пера, ни у серого рельса, ни у
    /// пурпурной рамки, поэтому маска по цвету отделяет чернила однозначно.
    private static let defaultTint = SIMD4<Float>(0.92, 0.92, 0.98, 1)
    private static let cameraTint = SIMD4<Float>(0.0, 0.85, 1.0, 1)
    private static let cameraMagenta = UIColor(red: 0.85, green: 0.15, blue: 0.85, alpha: 1)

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
    /// В режиме съёмки линия была толще (0,10): по её концу мерился зазор. Стимул-вспышка чернила
    /// не меряет, и толстая линия только мешала — человеку она закрывала точки и конец линии, и в
    /// кадре от палочек оставались кляксы. Вернули обычную.
    private static let cameraStrokeWidth: Float = 0.06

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
        setUpCameraScreen()
        parseLaunchArguments()
        loadReplaySource()
        if cameraMode { enterCameraMode() }
        // Самопроверка агента: `-r6-flash-demo` мигает полосой без человека — по стоп-кадру видно,
        // что вспышка вообще рисуется и где она на экране. В протоколе человека не участвует.
        if cameraMode, cameraFlashDemo {
            Timer.scheduledTimer(withTimeInterval: 1.2, repeats: true) { [weak self] _ in
                guard let self else { return }
                self.cameraFlash.toggle()
                self.requestFrame()
            }
        }

        R5Log.write("R5: запуск, %.0f мс до первого кадра", (CACurrentMediaTime() - launchAt) * 1000)
        if let error = Geometry.loadWasmModule() {
            R5Log.write("R5: wasm-путь НЕ поднялся: %@", error)
        } else {
            R5Log.write("R5: wasm-путь поднят, принимает до %zu сэмплов", ff_wasm_max_samples())
            R5Log.write("%@", Geometry.selfCheck())
        }

        if drawablePool > 0 {
            canvas.metalLayer.maximumDrawableCount = drawablePool
        }
        drawableLimit = Int(canvas.metalLayer.maximumDrawableCount)
        R5Log.write("R5: кадров в полёте не больше %d из %d буферов", maxFramesInFlight, drawableLimit)
        R5Log.write("R5: кадр: режим %@, просим %.0f Гц, буферов %d, пауза между шагами %.0f с, "
                    + "allowsNextDrawableTimeout %@",
                    frameMode.rawValue, requestedHz, Int(canvas.metalLayer.maximumDrawableCount),
                    idleBetweenSteps, canvas.metalLayer.allowsNextDrawableTimeout ? "да" : "нет")

        let link = CADisplayLink(target: self, selector: #selector(onFrame))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: Float(requestedHz),
                                                       preferred: Float(requestedHz))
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
        // Вспышка — четыре вершины в NDC, тот же конвейер, что у чернил: цвет и фаза те же, поэтому
        // полоса обязана попасть на экран ровно тем же путём, что и штрих.
        flashQuad = device.makeBuffer(bytes: Self.flashQuadCorners,
                                      length: MemoryLayout<SIMD4<Float>>.stride * 4,
                                      options: .storageModeShared)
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

    // MARK: - R6: экран-мишень для камеры

    /// Раскладка мишени: пурпурная рамка по краю экрана (по ней инструмент находит экран в кадре),
    /// зелёная точка-цель на 62 % высоты, подпись режима и подсказка под вспышкой. Всё это — обычные
    /// UIView поверх канвы, нажатий не перехватывают (иначе перо не дойдёт до холста).
    private func setUpCameraScreen() {
        let border = UIView()
        border.isUserInteractionEnabled = false
        border.layer.borderWidth = 8
        border.layer.borderColor = Self.cameraMagenta.cgColor
        border.translatesAutoresizingMaskIntoConstraints = false

        cameraDot.isUserInteractionEnabled = false
        cameraDot.backgroundColor = UIColor(red: 0.2, green: 0.9, blue: 0.3, alpha: 1)
        cameraDot.layer.cornerRadius = 24
        cameraDot.translatesAutoresizingMaskIntoConstraints = false

        cameraTitle.isUserInteractionEnabled = false
        cameraTitle.textColor = .white
        cameraTitle.font = .monospacedSystemFont(ofSize: 34, weight: .bold)
        cameraTitle.textAlignment = .center
        cameraTitle.translatesAutoresizingMaskIntoConstraints = false

        cameraHint.isUserInteractionEnabled = false
        cameraHint.textColor = UIColor(white: 0.85, alpha: 1)
        cameraHint.font = .systemFont(ofSize: 24, weight: .regular)
        cameraHint.textAlignment = .center
        cameraHint.numberOfLines = 0
        cameraHint.translatesAutoresizingMaskIntoConstraints = false

        cameraPark.isUserInteractionEnabled = false
        cameraPark.layer.borderWidth = 4
        cameraPark.layer.borderColor = UIColor(white: 0.85, alpha: 1).cgColor
        cameraPark.layer.cornerRadius = 34
        cameraPark.translatesAutoresizingMaskIntoConstraints = false

        cameraViews = [border, cameraTitle, cameraHint, cameraDot, cameraPark]
        for subview in cameraViews {
            canvas.addSubview(subview)
            subview.isHidden = true
        }
        // Подписи ниже вспышки (её полоса — верхние 20 % экрана): белый текст на бирюзовой полосе
        // не читался бы, а инструмент искал бы вспышку вместе с текстом.
        NSLayoutConstraint.activate([
            border.leadingAnchor.constraint(equalTo: canvas.leadingAnchor),
            border.trailingAnchor.constraint(equalTo: canvas.trailingAnchor),
            border.topAnchor.constraint(equalTo: canvas.topAnchor),
            border.bottomAnchor.constraint(equalTo: canvas.bottomAnchor),
            cameraTitle.centerXAnchor.constraint(equalTo: canvas.centerXAnchor),
            NSLayoutConstraint(item: cameraTitle, attribute: .centerY, relatedBy: .equal,
                               toItem: canvas, attribute: .bottom, multiplier: 0.28, constant: 0),
            cameraHint.leadingAnchor.constraint(equalTo: canvas.leadingAnchor, constant: 80),
            cameraHint.trailingAnchor.constraint(equalTo: canvas.trailingAnchor, constant: -80),
            NSLayoutConstraint(item: cameraHint, attribute: .centerY, relatedBy: .equal,
                               toItem: canvas, attribute: .bottom, multiplier: 0.38, constant: 0),
            cameraDot.centerXAnchor.constraint(equalTo: canvas.leadingAnchor, constant: 84),
            NSLayoutConstraint(item: cameraDot, attribute: .centerY, relatedBy: .equal,
                               toItem: canvas, attribute: .bottom, multiplier: 0.62, constant: 0),
            cameraDot.widthAnchor.constraint(equalToConstant: 48),
            cameraDot.heightAnchor.constraint(equalToConstant: 48),
            // Стоянка — в правом нижнем углу, далеко от точки и ниже полосы пера: перо в ней не
            // мешает ни поиску точки, ни счёту вспышки.
            cameraPark.centerXAnchor.constraint(equalTo: canvas.trailingAnchor, constant: -84),
            NSLayoutConstraint(item: cameraPark, attribute: .centerY, relatedBy: .equal,
                               toItem: canvas, attribute: .bottom, multiplier: 0.86, constant: 0),
            cameraPark.widthAnchor.constraint(equalToConstant: 68),
            cameraPark.heightAnchor.constraint(equalToConstant: 68),
        ])
    }

    /// Вход в режим съёмки: панель и подсказки R5 убираются, включается мишень, схема кадра —
    /// `demand` (кадр по вводу, без учёта кадров в полёте: в транзакционном режиме `presentedTime`
    /// не приходит, и счётчик в полёте не вернулся бы к нулю). Ячеек и CSV здесь нет.
    private func enterCameraMode() {
        panel?.isHidden = true
        hintLabel.isHidden = true
        frameMode = .demand
        for subview in cameraViews { subview.isHidden = false }
        applyTransaction(txWanted)
        R5Log.write("R6: режим камеры, стимул-вспышка: чернила (%.2f %.2f %.2f), рамка пурпурная, "
                    + "точка на 62 %%, вспышка в NDC y=0.60…0.98",
                    Double(Self.cameraTint.x), Double(Self.cameraTint.y), Double(Self.cameraTint.z))
        R5Log.write("R6: presentedTime в этом режиме не используется (%@), прибор — камера",
                    txMode ? "транзакция" : "обычная презентация")
    }

    /// Включает или выключает транзакционную презентацию. Вызывается только до первого кадра:
    /// свойство рассчитано на установку перед работой слоя, и переключение на живом слое само
    /// внесло бы в замер неизвестную цену.
    private func applyTransaction(_ enabled: Bool) {
        txMode = enabled
        canvas.metalLayer.presentsWithTransaction = enabled
        let name = enabled ? "транзакция" : "обычная презентация"
        cameraTitle.text = "R6 · \(name)"
        // Съёмка сбоку: касание видно по тому, что перо останавливается на стекле, поэтому
        // между касаниями перо просто поднимают. Кольцо-стоянка остаётся ориентиром для съёмки
        // сверху и в этом протоколе не нужно.
        cameraHint.text = "Тапни зелёную точку пером и держи на ней ~0,5 с, потом подними.\n"
            + "Между касаниями перо в воздухе ~0,5 с, над стеклом 1–2 см.\n"
            + "Всего 12 раз, последний — тоже с подъёмом пера"
        R5Log.write("R6: presentsWithTransaction = %@", enabled ? "да" : "нет")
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
        // R5b: схема кадра. По умолчанию `guarded` (решение R5b); `-r5-frame tick` воспроизводит
        // схему R5 на той же сборке.
        if let raw = value(after: "-r5-frame"), let mode = FrameMode(rawValue: raw) {
            frameMode = mode
        }
        if let raw = value(after: "-r5-hz"), let n = Double(raw), n >= 30, n <= 240 {
            requestedHz = n
        }
        if let raw = value(after: "-r5-pool"), let n = Int(raw), n >= 1, n <= 3 {
            drawablePool = n
        }
        if let raw = value(after: "-r5-idle"), let n = Double(raw), n >= 0 {
            idleBetweenSteps = n
        }
        if let raw = value(after: "-r5-guard"), let n = Int(raw), n >= 1, n <= 3 {
            maxFramesInFlight = n
        }
        // R5c: ритм реплея.
        if let raw = value(after: "-r5-rhythm"), let rhythm = ReplaySource.Rhythm(rawValue: raw) {
            replayRhythm = rhythm
        }
        // R6: экран-мишень для съёмки и режим презентации.
        if args.contains("-r6-flash-demo") {
            cameraFlashDemo = true
        }
        if args.contains("-r6-camera") {
            cameraMode = true
        }
        if let raw = value(after: "-r6-tx") {
            txWanted = raw == "on"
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
        frameTrace.removeAll(keepingCapacity: true)
        needsFrame = true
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
        // Диагностика по кадрам — в файл, минуя консоль: строк на ячейку порядка тысячи.
        R5Log.dump(["R5: кадры ячейки \(summary.cell.name): frame wait_ms work_ms present_ms "
                    + "events gpu_ms"] + frameTrace)
        frameTrace.removeAll(keepingCapacity: true)
        // Пауза без рендера перед следующим шагом: проверка R5b «отлипает ли конвейер».
        if idleBetweenSteps > 0, !autoSteps.isEmpty, autoIndex < autoSteps.count {
            stepGateUntil = CACurrentMediaTime() + idleBetweenSteps
            R5Log.write("R5: пауза без рендера %.0f с перед шагом %d", idleBetweenSteps, autoIndex + 1)
        }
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

    /// Реакция мишени на касание: полоса зажигается и гаснет в том кадре, который приложение
    /// выпускает по событию. Флаг ставится до `appendSamples` — тот и просит кадр.
    private func setCameraFlash(_ on: Bool) {
        guard cameraMode, cameraFlash != on else { return }
        cameraFlash = on
    }

    func canvasTouchBegan(_ touch: UITouch, event: UIEvent?) {
        guard current == nil else { return }
        setCameraFlash(true)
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
        setCameraFlash(false)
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

        // R5b: кадр по событию — коммит прямо здесь, а не на ближайшем тике дисплея. Так система
        // получает кадр раньше, а пустые кадры не занимают буферы презентации.
        // `guarded`: кадр только если буферы свободны — иначе событие подождёт освобождения
        // (его кадр начнётся из `onFramePresented`), а поток не встанет на `nextDrawable`.
        if frameMode == .guarded {
            if framesInFlight < drawableLimit { requestFrame() }
        } else if frameMode != .tick {
            requestFrame()
        }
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
            replay = ReplaySource(strokes: loaded, viewSize: viewSize, rhythm: replayRhythm)
            R5Log.write("R5: реплей готов: штрихов %d, сэмплов %d, вид %.0f×%.0f, ритм %@",
                  loaded.count, loaded.reduce(0) { $0 + $1.samples.count },
                  viewSize.width, viewSize.height, replayRhythm.rawValue)
        } catch {
            R5Log.write("R5: дамп не прочитан: %@", String(describing: error))
        }
    }

    /// Возвращает `true`, если в этом тике пришло событие — тогда кадру есть что показать.
    private func pumpReplay() -> Bool {
        guard target == .replay, let replay = replay else { return false }
        guard let event = replay.nextEvent(for: canvas.bounds.size, at: CACurrentMediaTime())
        else { return false }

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
            // В `recorded`-ритме `t0` — запланированный момент события, а не момент выдачи:
            // так задержка учитывает квантование доставки, как `UITouch.timestamp` на живой руке.
            let t0 = event.scheduled
            pendingEvents.append(PendingEvent(t0: t0, tProc: CACurrentMediaTime(),
                                              samples: event.points.count, stroke: strokes.count))
            Self.signposter.emitEvent("input")
        }
        rebuildLastStroke()
        return true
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
                                         width: cameraMode ? Self.cameraStrokeWidth
                                                           : Self.strokeWidth,
                                         out: out, cap: output.count)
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

        if autoIndex < autoSteps.count, target == nil, now >= suiteStartAt, now >= stepGateUntil {
            startNextAutoStep()
        }

        var pumped = false
        switch target {
        case .live:
            if now - cellStartedAt > Self.liveSeconds || LatencyLog.shared.currentEvents >= cellEventsTarget {
                closingCell = true
            }
        case .replay:
            pumped = pumpReplay()
            // R5c: в ритме дампа поток конечен. Когда он кончился, ячейка закрывается даже
            // с недобором: иначе она ждала бы событий, которых больше не будет (потерянные
            // кадры уносят и свои события).
            let exhausted = replay?.isExhausted ?? false
            if LatencyLog.shared.currentEvents >= cellEventsTarget
                || (exhausted && pendingEvents.isEmpty && framesInFlight == 0) {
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

        // R5b. `tick` — кадр на каждый колбэк, как в R5 (пустые кадры тоже). `demand` — только
        // когда есть что показать: ввод отдаёт свой кадр прямо из обработчика, здесь остаются
        // реплей, смена сцены и прогрев (прогрев обязан греть, поэтому рендерит непрерывно).
        let idle = now < stepGateUntil
        let wantsOnTick: Bool
        switch frameMode {
        case .tick: wantsOnTick = true
        case .demand: wantsOnTick = pumped
        // `paced`: кадр начнётся из «предыдущий показан», а не здесь — иначе теряется смысл.
        // Но если в полёте ничего нет, буферы свободны, и ждать нечего: кадр здесь.
        case .paced: wantsOnTick = framesInFlight == 0 && (!pendingEvents.isEmpty || needsFrame)
        // `guarded`: как `demand`, плюс страховка — если буферов в полёте не осталось, кадр
        // ждёт освобождения, а не блокирует поток.
        case .guarded: wantsOnTick = pumped && framesInFlight < drawableLimit
        }
        let wantsFrame = !idle && (wantsOnTick || needsFrame || target == .warmup)
        if wantsFrame {
            if render() { needsFrame = false }
        }
        // Панель обновляется 4 раза в секунду, а не каждый кадр: иначе обновление текста само
        // попадает в измеряемый путь и портит числа.
        if now - lastStatusRefresh > 0.25 {
            lastStatusRefresh = now
            refreshStatus()
        }
    }

    /// Кадр по требованию: из обработчика ввода или из «предыдущий кадр показан». В простое между
    /// шагами кадры не рисуются — это и есть проверка «отлипает ли конвейер после простоя».
    private func requestFrame(fromPresentation: Bool = false) {
        guard CACurrentMediaTime() >= stepGateUntil else { return }
        if frameMode == .guarded, !fromPresentation, framesInFlight >= maxFramesInFlight { return }
        render()
    }

    /// Предыдущий кадр показан: буфер к этому моменту свободен. Если с прошлого кадра пришёл
    /// ввод — самое время начать следующий: `nextDrawable` не будет ждать.
    private func onFramePresented() {
        // Показ кадра — это и есть момент, когда буфер освободился: `nextDrawable` не будет ждать.
        guard frameMode == .paced || frameMode == .guarded else { return }
        guard needsFrame || !pendingEvents.isEmpty else { return }
        requestFrame(fromPresentation: true)
    }

    @discardableResult
    private func render() -> Bool {
        // Простой после блокировки: кадр не отдаётся, события копятся до следующего.
        guard CACurrentMediaTime() >= blackoutUntil else { return false }
        let layer = canvas.metalLayer
        // R6: в транзакционном режиме содержимое слоя уходит на экран вместе с `CATransaction`,
        // а не следующим тиком компоновщика (CAMetalLayer.h). Транзакция обязана закрыться на
        // каждом выходе, иначе слой останется без изменений.
        var transactionOpen = txMode
        if txMode {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
        }
        defer { if transactionOpen { CATransaction.commit() } }
        // Два времени стадии: до `nextDrawable` и сразу после. Разница — ожидание свободного
        // буфера презентации; она зависит от глубины конвейера системы, а не от нашего кода.
        let tFrame = CACurrentMediaTime()
        guard let drawable = layer.nextDrawable(),
              let commandBuffer = queue.makeCommandBuffer() else { return false }
        let tDrawable = CACurrentMediaTime()
        lastWait = (tDrawable - tFrame) * 1000
        if !cameraMode, frameMode != .tick, lastWait > 8 {
            blackoutUntil = tDrawable + 2.5 / 60.0
            R5Log.write("R5: кадр %d ждал буфер %.1f мс — простой 2,5 интервала", frameIndex, lastWait)
        }

        let signpostID = Self.signposter.makeSignpostID()
        let encodeInterval = Self.signposter.beginInterval("encode", id: signpostID)

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = Self.placeholderColor

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else { return false }
        encoder.setRenderPipelineState(pipeline)
        var tint = cameraMode ? Self.cameraTint : Self.defaultTint
        encoder.setFragmentBytes(&tint, length: MemoryLayout<SIMD4<Float>>.stride, index: 0)
        for (index, buffer) in strokeBuffers.enumerated() {
            guard let buffer = buffer else { continue }
            encoder.setVertexBuffer(buffer, offset: 0, index: 0)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                   vertexCount: strokeVertexCounts[index])
        }
        // R6: вспышка живёт ровно столько, сколько длится касание, и едет в том же командном
        // буфере: аппарат замера — «в каком кадре приложение выпустило реакцию на касание».
        if cameraMode, cameraFlash, let quad = flashQuad {
            encoder.setVertexBuffer(quad, offset: 0, index: 0)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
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
            inFlight.onDiagnostics = { [weak self] diag in
                self?.frameTrace.append(diag.line)
            }
            inFlight.onPresented = { [weak self] in
                self?.onFramePresented()
            }
            inFlight.attach(drawable: drawable, commandBuffer: commandBuffer)
            record = inFlight
            frameIndex += 1
            framesInFlight += 1
            LatencyLog.shared.frameSubmitted()
        }

        Self.signposter.endInterval("encode", encodeInterval)
        if txMode {
            // Порядок из документации: буфер отдаётся слою внутри транзакции, а `present()` —
            // только после того, как буфер запланирован. Цена режима — ожидание здесь, на главной
            // очереди; она видна в журнале и в задержке доставки следующего события.
            commandBuffer.commit()
            commandBuffer.waitUntilScheduled()
            let scheduled = CACurrentMediaTime()
            drawable.present()
            let presented = CACurrentMediaTime()
            CATransaction.commit()
            transactionOpen = false
            txFrames += 1
            txWaitSum += (scheduled - tDrawable) * 1000
            txWaitMax = max(txWaitMax, (scheduled - tDrawable) * 1000)
            txPresentSum += (presented - scheduled) * 1000
            if txFrames % 120 == 0 {
                R5Log.write("R6: транзакционных кадров %d, ждали scheduled в среднем %.2f мс "
                            + "(худший %.2f), present() в среднем %.2f мс",
                            txFrames, txWaitSum / Double(txFrames), txWaitMax,
                            txPresentSum / Double(txFrames))
            }
        } else {
            commandBuffer.present(drawable)
            commandBuffer.commit()
        }
        Self.signposter.emitEvent("submitted", id: signpostID)
        record?.submitted(at: CACurrentMediaTime())
        return true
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
