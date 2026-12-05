import os
import PencilKit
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

final class ViewController: UIViewController, CanvasTouchDelegate, PKCanvasViewDelegate {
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
    // R5d: немедленный показ через UI-обновление (`UIUpdateLink`, iOS 18). Заголовки обещают
    // «presented one frame duration sooner» именно для рисования пером.
    private var immediateMode = false
    private var lowLatencyEvents = false
    /// `-r5-immediate-plain`: не переводить слой на транзакционную презентацию.
    private var plainPresentation = false
    /// `-r5-immediate-continuous`: звено само заказывает обновления.
    private var continuousUpdates = false
    /// `-r5-immediate-scene`: звено создаётся на окне-сцене.
    private var sceneLink = false
    /// `-r5-minimal`: в кадре один маленький прямоугольник — проверка «сложность кадра».
    private var minimalFrame = false
    /// `-r5-no-hud`: подсказка не выводится вовсе — проверка «сложность сцены» (R5f).
    private var noHUD = false
    /// Живое касание уже было: первый раз пишется в журнал, чтобы молчание журнала не
    /// смешивалось с «человек не рисовал».
    private var sawLiveTouch = false

    // R4: PencilKit рядом с нашей канвой. Две полосы — в одной системная канва, в другой наша,
    // человек рисует по очереди, прибор — камера снаружи (PencilKit не отдаёт `presentedTime`).
    // Полосы меняются местами между клипами: смещение ракурса сокращается в разнице клипов.
    private var r4Mode = false
    // R13: выдаёт ли система немедленный показ канве PencilKit. Наша канва на это время
    // останавливается — проба должна видеть сцену без нашего кадра.
    private var r13Mode = false
    private var r13Probe: PencilProbe?
    /// Где стоит `PKCanvasView`. Наша канва всегда занимает другую полосу.
    private enum R4PencilBand: String { case top, bottom }
    private var r4PencilBand: R4PencilBand = .top
    /// Задержка ввода в нашу полосу, мс — контроль прибора (`-r4-delay-ms 16.7`).
    private var r4DelayMs: Double = 0
    /// Клип «из дампа»: верхнюю полосу наполняет реплей, `PKCanvasView` остаётся пустой.
    private var r4Inject = false
    private var r4PencilView: PKCanvasView?
    private var r4GuideView: UIView?
    /// Полоса нашей канвы и полоса PencilKit в точках вида — журнал отдаёт их прибору.
    private var r4OursRect: CGRect = .zero
    private var r4PencilRect: CGRect = .zero
    /// Отложенные события: контроль задержки и обычный путь идут одним кодом.
    private struct R4Event {
        var samples: [TouchSample]
        var t0: Double
        var begins: Bool
        var ends: Bool
        var due: Double
        /// R4d: системная догадка о будущем на момент этого события (`predictedTouches`).
        /// Живёт только в кадре, в `stroke.samples` не попадает — как в основном пути R5i.
        var predicted: [TouchSample] = []
    }
    private var r4Queue: [R4Event] = []
    /// Номер штриха и время последнего сэмпла — для сверки с `presentedTime` кадра.
    private var r4FrameStroke = 0
    private var r4FrameLastT: Double = 0
    private var r4FrameSamples = 0
    private var r4PresentedIndex = 0
    /// R4d: две ячейки в одной сессии. A — предсказание выключено, B — включено; ячейка
    /// закрывается сама на 25-м законченном штрихе, чтобы человеку нечего было нажимать.
    private var r4Cells = false
    /// Штрихов в ячейке R4d — одно число для закрытия ячейки и для номера штриха в строке.
    private static let r4CellSize = 25
    private var r4Cell = "A"
    private var r4CellStrokes = 0
    private var r4InjectStartedAt: Double = 0
    private var r4InjectStrokes = 0
    private var r4InjectStop = false
    /// Кадры нашей полосы в полёте — та же защита от исчерпания пула, что `guarded` в R5b
    /// (без ячейки R5 счётчик `framesInFlight` не ведётся вовсе).
    private var r4FramesInFlight = 0
    /// Самопроверка агента: одна синтетическая дорожка PencilKit без человека.
    private var r4DemoInk = false
    private var r4DemoDrawn = false
    /// Очистка полос между штрихами. Прибор ищет конец чернил по приросту, а штрихи идут по
    /// одной линии: без очистки второй штрих не добавил бы ни пикселя и не измерился бы.
    /// Очищает таймер простоя — по нему же видно, что можно браться за следующий штрих.
    private var r4LastInkAt: Double = 0
    private var r4ClearTimer: Timer?
    // R5i: предсказание как средство. `off` — поведение прежнее (хвоста нет вовсе);
    // `on` — кончик по системному предсказанию во всех штрихах; `alternate` — через штрих.
    // R5j: `own` — своё предсказание с длинным горизонтом; `cycle3` — три вида по кругу
    // (`real → sys → own`), чтобы все три видели одну руку в одной ячейке.
    // R5k: `cycle4` — четыре вида по кругу (`real → sys → own_lin → own_quad`): линейная оценка
    // R5j остаётся контролем, а гипотеза — квадратичная с половинным весом ускорения.
    private enum PredictMode: String { case off, on, alternate, own, cycle3, cycle4 }
    private var predictMode: PredictMode = .off
    /// Хвост предсказанных точек активного штриха. В `stroke.samples` не попадает никогда:
    /// это догадка о будущем, а не ввод (`plan/52 §4`), и итоговый рисунок от неё не зависит.
    private var predictedTail: [TouchSample] = []
    /// Вид кончика для текущего штриха (R5j/R5k): 0 — по доставленному, 1 — по системной
    /// догадке, 2 — по своему линейному предсказанию, 3 — по своему квадратичному. Решается один
    /// раз на штрих: внутри одного движения два разных способа показа смешались бы, и «резинка»
    /// перехода попала бы в замер.
    private var tipKind = 0
    /// Кончик, реально попавший в геометрию последнего пересчёта: точка, время её сэмпла, вид
    /// штриха и был ли у кончика хвост. Без хвоста кончик построен по доставленному сэмплу, но
    /// штрих остаётся штрихом своего вида — по паре (вид, хвост) разбор отличает «кончик без
    /// предсказания» от «штрих с предсказанием, а кадр прошёл без догадки». Последние три поля —
    /// для `tip.csv` (R5k): посчитанный горизонт и оценённые скорость с ускорением; у видов без
    /// хвоста — нули.
    private var drawnTip: (x: Double, y: Double, t: Double, kind: Int, tail: Bool,
                           horizon: Double, speed: Double, accel: Double)?
    /// Номер строки `tip.csv` в ячейке. Отдельный счётчик: кадры без событий не увеличивают
    /// `frameIndex`, и несколько кончиков получили бы один номер кадра.
    private var tipFrame = 0
    /// Фаза, в которой нарисован текущий кадр: по ней видно, какая из фаз успела.
    private var renderedInPhase = "—"
    /// След по фазам: последний записанный набор флагов и число смен.
    private var lastTraceKey = ""
    private var traceCrossings = 0
    private var updateLink: UIUpdateLink?
    private var pendingRender = false
    private var hasUpdateInfo = false
    private var lastDeadline: Double = 0
    private var lastEstimate: Double = 0
    private var lastExpected = false
    private var lastLowLatencyPhase = false
    private var immediateFrame = 0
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
    /// R6, второй метод — двойной кадр (`-r6-order`). Приложение само, по таймеру, выпускает
    /// пару кадров одной и той же полосы разными путями: обычным и транзакционным. Если второй
    /// кадр быстрее на интервал панели, он попадает в тот же тик компоновщика и съедает первый —
    /// на экране виден один цвет вместо двух. Камера различает только «оба цвета или один» и
    /// ширину белого заголовка, в котором приложение пишет настоящую Δ пары. Касание пера
    /// и манера человека в замере не участвуют вовсе: прибору не нужен момент касания.
    private var orderMode = false
    private var orderCycle = 0
    /// Цвет полосы очередного кадра пары и её ширина (доля от полной) — заголовок кодирует Δ.
    private var orderTintOverride: SIMD4<Float>?
    private var orderBarWidth: Float = 1.0
    /// Полоса заголовка занимает не всю высоту полосы пары, а её половину — верхнюю или нижнюю.
    /// Так заголовок сам сообщает, какой путь шёл первым: без этой отметки пропущенный в видео
    /// цикл сдвинул бы чередование, и ошибка порядка попала бы в разницу путей.
    private var orderBarLo: Float = 0.60
    private var orderBarHi: Float = 0.98
    /// Сколько длится выпуск кадра от старта `render()` до `commit`: вычитается из задержки
    /// перед вторым кадром пары, иначе настоящая Δ начинается не с нуля, а с этой цены.
    private var orderRenderCost: Double = 0
    /// Путь очередного кадра пары: `false` — обычный, `true` — транзакционный.
    private var orderTransactional = false
    /// `-r6-order-path normal|tx`: держать слой на одном пути весь клип. Переключение
    /// `presentsWithTransaction` на живом слое — свойство, а не кадр (см. `applyTransaction`),
    /// и чередование путей внутри одной пары этот флаг обходит: один путь на клип, разница
    /// путей считается между клипами.
    private var orderFixedPath: String? = nil
    /// `-r6-order-nobusy`: ждать Δ таймером, а не занятым циклом на главной очереди.
    /// Проверка причины «экран замер, журнал идёт»: занятое ожидание не пускает цикл событий.
    private var orderNoBusy = false
    /// `-r6-pair`: две полосы на двух слоях, у каждого путь фиксирован на весь клип.
    /// Чередование путей внутри одного слоя остановило показ (R6b: экран замерзал на заголовке),
    /// а сравнить пути внутри одного клипа всё равно надо. Поэтому слоёв два: верхняя половина
    /// полосы — транзакционный слой, нижняя — обычный. Прибору не нужна Δ вовсе: он смотрит,
    /// в каком кадре камеры сменилась каждая половина, и считает, как часто смена верхней
    /// опережает нижнюю. δ = интервал панели × эта доля.
    private var pairMode = false
    private var pairTxLayer: CAMetalLayer?
    private var pairCycle = 0
    private var pairRed = false
    /// Контрольный клип: обе половины на обычном пути. Тогда опережения быть не должно,
    /// и всё, что прибор покажет, — его собственная систематика.
    private var pairBothNormal = false
    private var pairLateMs: Double = 0
    private var pairJitter = true
    /// Что это за кадр пары — для журнала: `a`, `b` или `h` (заголовок).
    private var orderFrameTag = "?"
    /// Моменты `commit` двух последних кадров: из них берётся настоящая Δ пары.
    private var orderPreviousCommit: Double = 0
    private var orderLastCommit: Double = 0
    /// В этом цикле первым идёт транзакционный кадр: порядок чередуется, чтобы ошибка детектора
    /// цвета не превращалась в разницу путей.
    private var orderTxFirst = false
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
    /// Двойной кадр: обычный путь — бирюза, транзакционный — красный, заголовок с Δ — белый.
    /// Цвета насыщенные и не пересекаются ни с зелёной точкой, ни с пурпурной рамкой (у красного
    /// зелёный канал почти нулевой, у пурпурной — 0,15), ни с белым пером, если оно попадёт в полосу.
    private static let orderNormal = SIMD4<Float>(0.0, 0.85, 1.0, 1)
    private static let orderTx = SIMD4<Float>(1.0, 0.05, 0.05, 1)
    private static let orderHeader = SIMD4<Float>(1.0, 1.0, 1.0, 1)
    /// Заголовок уже полного кадра: ширина кодирует Δ пары (0,2…0,8 полной).
    private static let orderHeaderMin: Float = 0.20
    private static let orderHeaderMax: Float = 0.80
    /// Потолок Δ в двойном кадре, мс: от нуля до интервала панели и чуть больше.
    private static let orderMaxDeltaMs: Double = 30.0
    /// Середина полосы пары: граница верхней и нижней половин заголовка.
    private static let orderBarMid: Float = 0.79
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
    /// 40 с тоже не всегда: в R5g человек один раз рисовал с паузами и ячейка закрылась на 626.
    /// Теперь 60 с (и `-r5-live N` для проверок): потолок не должен решать за человека.
    private var liveSeconds = 60.0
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
    /// R5g: сторож скриптовой сессии — строка в журнал раз в 10 с.
    private var heartbeat: Timer?
    /// R5h: счётчик колбэков `CADisplayLink` — по разнице с прошлой строкой сторожа видно,
    /// идёт ли тик, когда шаг не двигается.
    private var tickCount = 0
    private var reportedTicks = 0
    /// R5h: предыдущая строка о ходе прогрева — раз в 5 с, не каждый кадр.
    private var lastWarmLog: Double = 0
    /// `-r5-delay S` — сколько секунд просто рендерить до первой ячейки. Нужно, чтобы отделить
    /// «время в приложении» от «объёма ячейки», когда ищем причину ожидания буфера.
    private var suiteStartAt: Double = 0
    /// Путь живой ячейки, которая ждёт первого касания. Не `nil` — шаг уже начат, но отсчёт
    /// ещё не пошёл; следующий шаг в это время брать нельзя.
    private var pendingLivePath: GeometryPath?

    private var replay: ReplaySource?
    /// R10: масштаб документа. `nil` — обычные прогоны; в R10 панель, подсказка и сессии
    /// не работают, кадр рисует тик дисплея и только когда предыдущий кадр завершён.
    private var scaleRunner: ScaleRunner?
    private var r10Wanted = false
    /// R11: планировщик кадров. Расписание событий общее для всех ячеек, схема переключается
    /// вместе с ячейкой (A₁ → B → A₂). `nil` — обычные прогоны.
    private var r11Source: R11Source?
    private var r11Wanted = false
    /// Ячейки прогона: схема и имя состояния, под которым они попадут в `latency.csv`.
    private var r11Cells: [(scheme: R11Scheme, name: String)] = []
    private var r11CellIndex = 0
    /// Номер цикла UI = номер тика дисплея (`tickCount`). «Один коммит на цикл» проверяется
    /// по нему: два коммита между двумя обновлениями экрана — это второй дефект P1, и его надо
    /// видеть числом.
    ///
    /// Первая попытка считала цикл наблюдателем `CFRunLoopObserver` на `.entry` главного
    /// runloop, и он не сработал ни разу за ячейку: 989 коммитов получили ординалы 1…989, то
    /// есть весь прогон попал в один «цикл», а схема B сама себя заблокировала (31 коммит на
    /// 1000 событий, p95 560 мс). Цикл UI — это обновление экрана, и его граница здесь —
    /// колбэк `CADisplayLink`, тот же, что у `UIUpdateLink`.
    private var uiCycle = 0
    /// Цикл, в котором случился последний коммит, и номер коммита внутри него.
    private var lastCommitCycle = -1
    private var cycleCommits = 0
    /// Записи о коммитах текущей ячейки: пишутся в CSV, когда ячейка закроется.
    private var r11Commits: [R11Commit] = []
    /// Почему начался этот кадр: `событие`, `геометрия`, `дожатие`, `показ`, `запрос`, `тик`.
    /// Колонка нужна, чтобы отличить кадр по вводу от кадра, выпущенного повтором после показа, —
    /// ровно этого разбора не хватило проверке V2 в R11.
    private var r11Reason = "тик"
    /// Номер кадра в пределах ячейки — по нему разбор отличает кадры одной ячейки от другой.
    private var r11FrameNo = 0
    /// Прогон запущен. До этого ячейки не начинаются: первая ячейка иначе стартует тиком
    /// дисплея раньше, чем прогон получает оснастку, и её коммиты попадают не туда.
    private var r11Started = false
    /// Сторож прогона: раз в 2 с — строка с ходом. Без неё зависший прогон молчит так же, как
    /// идущий, и различить их можно только по снимку экрана.
    private var r11LastBeat: Double = 0
    /// Время последнего закрытия кадра (коммит или emit) — по нему видно, что кадры встали.
    private var r11LastFrameAt: Double = 0
    /// Кадр не вернулся: сколько раз сторож снимал повисшие кадры. Ненулевое число — дефект
    /// оснастки, и он должен быть виден в отчёте, а не раствориться в тишине.
    private var r11StuckFrames = 0
    /// Последний созданный кадр — сторож печатает его состояние, когда кадры встали.
    private weak var r11LastRecord: FrameRecord?
    /// Переопределение имени состояния для ячейки R11 (`a1`, `b`, `a2`): по нему `r11_stats.py`
    /// делит ячейки, и по нему же видно, какая схема в них была.
    private var cellStateOverride: String?
    /// R7: тест памяти запускается один раз, через секунду после появления вида.
    private var r7MemoryStarted = false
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

    /// Время в строках сторожа: без него не с чем сопоставить снимки экрана, снятые снаружи.
    private static let clock: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateFormat = "HH:mm:ss"
        return formatter
    }()

    private static func stamp() -> String {
        clock.string(from: Date())
    }
    private static let placeholderColor = MTLClearColor(red: 0.07, green: 0.07, blue: 0.09, alpha: 1.0)
    private static let strokeWidth: Float = 0.06
    /// В режиме съёмки линия была толще (0,10): по её концу мерился зазор. Стимул-вспышка чернила
    /// не меряет, и толстая линия только мешала — человеку она закрывала точки и конец линии, и в
    /// кадре от палочек оставались кляксы. Вернули обычную.
    private static let cameraStrokeWidth: Float = 0.06

    override func loadView() {
        view = canvas
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        R7.viewDidAppear()
        // R7: память документа — через секунду после появления вида: первый кадр уже показан,
        // и «до» сравнимо между запусками.
        if R7.memoryStrokes > 0, !r7MemoryStarted {
            r7MemoryStarted = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak self] in
                self?.r7RunMemoryTest()
            }
        }
        // R5d: звено ставится, когда вид уже в окне и у сцены есть дисплей. В `viewDidLoad`
        // окна ещё нет, а `UIUpdateLink(view:)` привязывается к сцене через вид.
        if immediateMode, updateLink == nil { setUpUpdateLink() }
        // R13: проба ставится, когда вид уже в окне — `UIUpdateLink(view:)` привязывается к сцене
        // через вид, как и звено R5d.
        if r13Mode, r13Probe == nil { setUpR13() }
        // R5g: сторож скриптовой сессии. Если приложение приостановят посреди шага (автоблокировка,
        // уход в фон), журнал просто замолчит — как в первой попытке. Сторож пишет строку раз
        // в 10 с; по ней видно, жив ли процесс и на каком шаге он стоит.
        if !autoSteps.isEmpty, heartbeat == nil {
            heartbeat = Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in
                guard let self else { return }
                // R5h: сторож разделяет два факта, которые в R5g слились — «жив процесс» и «идёт
                // тик дисплея». Тик — единственный двигатель сессии: он закрывает ячейки, кончает
                // прогрев и начинает шаги. Если тиков нет, а строки идут, встал не процесс,
                // а дисплей (сцена неактивна, экран погас, ссылка на дисплей встала).
                let ticks = self.tickCount - self.reportedTicks
                self.reportedTicks = self.tickCount
                let scene = self.view.window?.windowScene
                R5Log.write("R5h: %@ жив, шаг %d из %d, цель %@, кадров в полёте %d, "
                            + "тиков за 10 с %d, сцена %@, окно %@, ссылка %@",
                            Self.stamp(), self.autoIndex, self.autoSteps.count, self.targetText,
                            self.framesInFlight, ticks,
                            scene.map { "\($0.activationState.rawValue)" } ?? "нет",
                            self.view.window != nil ? "да" : "нет",
                            self.link.map { $0.isPaused ? "на паузе" : "идёт" } ?? "нет")
            }
        }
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
        if r4Mode { setUpR4() }
        // Самопроверка агента: `-r6-flash-demo` мигает полосой без человека — по стоп-кадру видно,
        // что вспышка вообще рисуется и где она на экране. В протоколе человека не участвует.
        if cameraMode, cameraFlashDemo {
            Timer.scheduledTimer(withTimeInterval: 1.2, repeats: true) { [weak self] _ in
                guard let self else { return }
                self.cameraFlash.toggle()
                self.requestFrame()
            }
        }
        // R6: двойной кадр запускается сам — человеку остаётся только снимать.
        if pairMode { setUpPairLayer() }
        if orderMode {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
                guard let self else { return }
                if self.pairMode { self.pairStep() } else { self.startOrderCycles() }
            }
        }

        R5Log.write("R5: запуск, %.0f мс до первого кадра", (CACurrentMediaTime() - launchAt) * 1000)
        let wasmStarted = CACurrentMediaTime()
        if let error = Geometry.loadWasmModule() {
            R5Log.write("R5: wasm-путь НЕ поднялся: %@", error)
        } else {
            R5Log.write("R5: wasm-путь поднят, принимает до %zu сэмплов", ff_wasm_max_samples())
            R5Log.write("%@", Geometry.selfCheck())
        }
        // R7: `wasm_мс` — загрузка модуля и самопроверка, а не только чтение файла.
        R7.viewDidLoad(wasmMs: (CACurrentMediaTime() - wasmStarted) * 1000)
        if R7.mode {
            // Пока приложение не активно, компоновщик пропускает кадры (`presentedTime` = 0).
            // Один нарисованный кадр в этом окне — не замер: рисуем следующий тиком дисплея.
            R7.onFirstFrameMissing = { [weak self] in self?.needsFrame = true }
        }
        if R7.autoMode {
            R7.onFirstFrame = { [weak self] in self?.r7AddDemoStroke() }
            // Кадр со штрихом не показан (обработчик не позвали или `presentedTime` = 0, то есть
            // кадр пропущен): просим ещё кадр. Рисует его тик `CADisplayLink` — прямой `render()`
            // из главной очереди отдавал кадры мимо цикла компоновщика, и они пропускались пачкой.
            R7.onStrokeFrameMissing = { [weak self] in
                self?.needsFrame = true
            }
        }

        // R10: прогон стартует через секунду после появления вида — первый кадр уже показан,
        // и «открытие» не смешивается с подъёмом приложения.
        if r10Wanted {
            let runner = ScaleRunner(device: device)
            scaleRunner = runner
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak runner] in
                runner?.start()
            }
            R5Log.write("R10: масштаб документа, старт через 1 с, файлы %@",
                        R10Log.framesURL.path)
        }
        // R11: расписание ввода строится из дампа R2 и одинаково для всех ячеек. Старт — через
        // секунду после появления вида: подъём приложения не должен попасть в первую ячейку.
        if r11Wanted {
            loadR11Source()
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak self] in
                self?.startR11Suite()
            }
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
        layoutPairLayer()
        if r4Mode { layoutR4() }
        if r13Mode { r13Probe?.layout() }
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
        if orderMode {
            // Двойной кадр: человеку нажимать нечего, порядок цветов и ширина заголовка несут
            // весь замер. Подсказка про точку осталась бы ложной инструкцией. Экран не должен
            // гаснуть посреди минуты съёмки: тап по нему и был бы «человеческим» вмешательством.
            UIApplication.shared.isIdleTimerDisabled = true
            cameraTitle.text = "R6 · двойной кадр"
            cameraHint.text = "Ничего нажимать не нужно: приложение само выпускает пары кадров.\n"
                + "Снимай полосу у верхнего края экрана ~60 с, телефон лучше положить."
        }
    }

    /// R5d: участие в UI-обновлении с просьбой о немедленном показе. Слой обязан отдавать
    /// содержимое через `CATransaction` (заголовок: показ идёт «after last CATransaction commit»),
    /// поэтому путь транзакционный — но не потому, что он сам по себе что-то ускоряет (R6b: нет).
    private func setUpUpdateLink() {
        // `-r5-immediate-scene`: звено на сцене, а не на виде. Дисплей и его конвейер — свойство
        // сцены; видовое звено могло оказаться просто наблюдателем, которому немедленный показ
        // не предлагается.
        let link: UIUpdateLink
        if sceneLink, let scene = view.window?.windowScene {
            link = UIUpdateLink(windowScene: scene)
        } else {
            link = UIUpdateLink(view: view)
        }
        link.isEnabled = true
        link.wantsImmediatePresentation = true
        link.wantsLowLatencyEventDispatch = lowLatencyEvents
        // Первый заход R5d: кадр рисовался только в `beforeCATransactionCommit`, и коммит
        // приходил на 0,4–1,2 мс ПОЗЖЕ `completionDeadlineTime` — система отказывала в
        // немедленном показе (`expected = 0` во всех 5250 кадрах). Поэтому кадр уходит в самой
        // ранней фазе, где уже есть ввод, — `afterEventDispatch`; поздние фазы остаются
        // страховкой на случай, когда ввода в этой фазе не было.
        link.addAction(to: .afterUpdateScheduled) { [weak self] _, info in
            self?.trace(info, phase: "afterUpdateScheduled")
        }
        link.addAction(to: .afterEventDispatch) { [weak self] _, info in
            self?.trace(info, phase: "afterEventDispatch")
            self?.capture(info)
            self?.renderFromUpdate(phase: "afterEventDispatch")
        }
        link.addAction(to: .afterUpdateComplete) { [weak self] _, info in
            self?.trace(info, phase: "afterUpdateComplete")
        }
        link.addAction(to: .afterLowLatencyEventDispatch) { [weak self] _, info in
            self?.trace(info, phase: "afterLowLatencyEventDispatch")
            self?.capture(info)
            self?.renderFromUpdate(phase: "afterLowLatencyEventDispatch")
        }
        link.addAction(to: .beforeCATransactionCommit) { [weak self] _, info in
            self?.trace(info, phase: "beforeCATransactionCommit")
            self?.capture(info)
            self?.renderFromUpdate(phase: "beforeCATransactionCommit")
        }
        // `-r5-immediate-continuous`: заказывать обновления самому, а не наблюдать чужие.
        // Пассивное звено не просит обновление, и система, возможно, поэтому не предлагает
        // немедленный показ: в заказе нет «нашего» обновления. Свойство ставится только после
        // действий — на звене без фазовых действий UIKit падает с SIGTRAP
        // («UIUpdateLink without associated phase actions can't request continuous updates»).
        link.requiresContinuousUpdates = continuousUpdates
        updateLink = link
        R5Log.write("R5i: continuous=%@", continuousUpdates ? "да" : "нет")
        // `-r5-immediate-plain`: обычная презентация вместо транзакционной. Ожидание
        // `waitUntilScheduled` в транзакционном пути стоит ~1,1 мс — ровно тот запас, которого
        // не хватило до отсечки в первом заходе.
        if !plainPresentation {
            txMode = true
            canvas.metalLayer.presentsWithTransaction = true
        }
        R5Log.write("R5i: немедленный показ включён, низколатентная доставка событий: %@, "
                    + "путь: %@, вид в окне: %@, кадр: %@, HUD: %@", lowLatencyEvents ? "да" : "нет",
                    plainPresentation ? "обычная презентация" : "транзакция",
                    view.window != nil ? "да" : "нет",
                    minimalFrame ? "один прямоугольник, геометрия не пересобирается" : "полный холст",
                    noHUD ? "нет, в окне только слой Metal" : "есть")
    }

    /// Значения UI-обновления читаются здесь и сразу: вне фазы объект недействителен.
    private func capture(_ info: UIUpdateInfo) {
        hasUpdateInfo = true
        lastDeadline = info.completionDeadlineTime
        lastEstimate = info.estimatedPresentationTime
        lastExpected = info.isImmediatePresentationExpected
        lastLowLatencyPhase = info.isPerformingLowLatencyPhases
    }

    /// След по фазам: журнал пишет строку только когда набор флагов сменился, иначе 60 строк
    /// в секунду утопили бы замер. По этому следу видно, в какой фазе система готова к
    /// немедленному показу и меняется ли это значение внутри одного обновления.
    private func trace(_ info: UIUpdateInfo, phase: String) {
        // `isLowLatencyEventDispatchConfirmed` читается только когда низколатентная доставка
        // запрошена: заголовок предупреждает, что само чтение может заставить систему взять на
        // себя низколатентную доставку — это побочный эффект, которого в обычном режиме не надо.
        let confirmed = lowLatencyEvents && info.isLowLatencyEventDispatchConfirmed
        let key = "\(phase) expected=\(info.isImmediatePresentationExpected ? 1 : 0) "
            + "lowlat=\(info.isPerformingLowLatencyPhases ? 1 : 0) "
            + "confirmed=\(confirmed ? 1 : 0)"
        guard key != lastTraceKey else { return }
        lastTraceKey = key
        traceCrossings += 1
        R5Log.write("R5i: фаза %@ expected=%d lowlat=%d confirmed=%d (ключ %d)",
                    phase, info.isImmediatePresentationExpected ? 1 : 0,
                    info.isPerformingLowLatencyPhases ? 1 : 0,
                    confirmed ? 1 : 0, traceCrossings)
    }

    /// Кадр из фазы UI-обновления: последний шанс попасть в это же окно.
    private func renderFromUpdate(phase: String) {
        guard immediateMode, pendingRender else { return }
        pendingRender = false
        renderedInPhase = phase
        if render() { needsFrame = false }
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
        if let raw = value(after: "-r5-live"), let n = Double(raw), n >= 0 {
            liveSeconds = n
        }
        if args.contains("-r5-reset") {
            LatencyLog.resetFile()
            R5Log.reset()
            LiveTraceLog.reset()
            TipLog.reset()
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
        // R5d: немедленный показ. `-r5-immediate-lowlat` добавляет низколатентную доставку
        // событий — она существует только для пера, и без него её просто не будет.
        if args.contains("-r5-immediate") {
            immediateMode = true
        }
        if args.contains("-r5-immediate-lowlat") {
            immediateMode = true
            lowLatencyEvents = true
        }
        if args.contains("-r5-immediate-plain") {
            plainPresentation = true
        }
        if args.contains("-r5-immediate-continuous") {
            continuousUpdates = true
        }
        if args.contains("-r5-immediate-scene") {
            sceneLink = true
        }
        if args.contains("-r5-minimal") {
            minimalFrame = true
        }
        if args.contains("-r5-no-hud") {
            noHUD = true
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
        // R6, второй метод: двойной кадр. Мишень та же, человек не нужен.
        if args.contains("-r6-order") {
            orderMode = true
            cameraMode = true
        }
        // R6b, второй заход: один путь на весь клип. Так слой не переключается на живой работе,
        // а пара кадров и заголовок с Δ остаются те же.
        if let raw = value(after: "-r6-order-path"), raw == "normal" || raw == "tx" {
            orderFixedPath = raw
        }
        if args.contains("-r6-order-nobusy") {
            orderNoBusy = true
        }
        // R6b, третий заход: две половины полосы на двух слоях с разными путями.
        if args.contains("-r6-pair") {
            pairMode = true
            orderMode = true
            cameraMode = true
            orderFixedPath = "normal"
        }
        if args.contains("-r6-pair-both") {
            pairBothNormal = true
        }
        // Положительный контроль прибора: верхняя половина уходит заведомо позже нижней.
        // Если время показа от этого не сдвигается, прибор слеп и нулю в опыте верить нельзя.
        if let raw = value(after: "-r6-pair-late"), let ms = Double(raw), ms > 0 {
            pairLateMs = ms
        }
        if args.contains("-r6-pair-nojitter") { pairJitter = false }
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
        // R5h: только прогрев, без реплеев и живых ячеек. Нужен, чтобы проверить сам прогрев
        // без человека и без живого ввода: в R5g сессия вставала ровно на нём.
        if let raw = value(after: "-r5-warm-only"), let n = Double(raw), n >= 0 {
            autoSteps = [.warm(n)]
        }
        // R5i: короткая сессия предсказания. Реплей — разогрев конвейера и проверка прибора на
        // известном 33,7; затем одна живая ячейка, чтобы человек рисовал всего один раз.
        if args.contains("-r5-session-tip") {
            autoSteps = [.replayCell(.native), .liveCell(.native)]
        }
        // R5i: предсказание кончика. Без флага хвоста нет вовсе — поведение прежнее.
        if let raw = value(after: "-r5-predict"), let mode = PredictMode(rawValue: raw) {
            predictMode = mode
        }
        if predictMode != .off {
            R5Log.write("R5i-pred: предсказание кончика %@, шагов в сессии %d",
                        predictMode.rawValue, autoSteps.count)
        }
        // R4: две полосы, PencilKit против нашей канвы. Полоса PencilKit задаётся аргументом,
        // наша занимает вторую; между клипами полосы меняются местами (`sessions/R4.md`).
        // R10: масштаб документа. Кадр — по тику дисплея (`tick`), по одному в полёте: стоимость
        // кадра без перекрытия, а не пропускная способность (`runs/R10-scale.md`, п. 1).
        if args.contains("-r10-scale") {
            r10Wanted = true
            frameMode = .tick
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        if args.contains("-r10-reset") {
            R10Log.reset()
        }
        // R11: две схемы кадра в одном прогоне. Схема A — текущий код (`guarded`), B — P1:
        // событие без геометрии кадр не просит, и в одном цикле UI выпускается один кадр.
        if args.contains("-r11-suite") {
            r11Wanted = true
            r11Cells = [(.a, "a1"), (.b, "b"), (.a, "a2")]
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        // R11b: две правки P1 по отдельности — ячейка b1 только «нет геометрии — нет кадра»,
        // ячейка b2 только «один коммит на цикл UI»; ячейка b — обе вместе (та же схема, что в R11),
        // контроль сходимости разложения внутри одного прогона. Первая ячейка `warm` —
        // отбрасываемый прогрев: после установки первые ~60 с система нагружена, и её числа
        // в приёмку не входят (причина — в файле прогона).
        if args.contains("-r11b-suite") {
            r11Wanted = true
            r11Cells = [(.a, "warm"), (.a, "a1"), (.noEmpty, "b1"), (.noDouble, "b2"),
                        (.b, "b"), (.a, "a2")]
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        if args.contains("-r11-reset") {
            R11Log.reset()
            LatencyLog.resetFile()
        }
        // R13: проба немедленного показа на канве PencilKit. Человек только рисует пером.
        // `-r13-check` — самопроверка оснастки без человека: вместо штриха свои обновления сцены,
        // отдельный журнал. Человек на этой сборке не нужен и в приёмку она не входит.
        if args.contains("-r13-check") {
            PencilProbe.selfCheck = true
        }
        if args.contains("-r13-reset") {
            PencilProbe.resetFile()
        }
        if args.contains("-r13-probe") {
            r13Mode = true
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        // R13b: то же самое, но звено ставится на сцену (`UIUpdateLink(windowScene:)`) — так его
        // называет ревью P2. Режим задаётся до сброса журнала: от него зависит и имя файла, и шапка.
        if args.contains("-r13b-check") {
            PencilProbe.sceneLink = true
            PencilProbe.selfCheck = true
            PencilProbe.requestInSelfCheck = args.contains("-r13b-check-request")
            r13Mode = true
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        if args.contains("-r13b-reset") {
            PencilProbe.sceneLink = true
            PencilProbe.resetFile()
        }
        if args.contains("-r13b-probe") {
            PencilProbe.sceneLink = true
            r13Mode = true
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        // R13c: то же звено сцены, но заявка пишется состоянием программы, а перечитывание —
        // отдельной колонкой: геттер `wantsImmediatePresentation` на этом iPadOS отдаёт 0 всегда.
        if args.contains("-r13c-check") {
            PencilProbe.sceneLink = true
            PencilProbe.splitRequest = true
            PencilProbe.selfCheck = true
            PencilProbe.requestInSelfCheck = args.contains("-r13c-check-request")
            r13Mode = true
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        if args.contains("-r13c-reset") {
            PencilProbe.sceneLink = true
            PencilProbe.splitRequest = true
            PencilProbe.resetFile()
        }
        if args.contains("-r13c-probe") {
            PencilProbe.sceneLink = true
            PencilProbe.splitRequest = true
            r13Mode = true
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
        }
        if args.contains("-r4-compare") {
            r4Mode = true
            if let raw = value(after: "-r4-pencil-band"), let band = R4PencilBand(rawValue: raw) {
                r4PencilBand = band
            }
            if let raw = value(after: "-r4-delay-ms"), let ms = Double(raw), ms >= 0 {
                r4DelayMs = ms
            }
            if args.contains("-r4-inject") { r4Inject = true }
            if args.contains("-r4-demo-ink") { r4DemoInk = true }
            // R4d: две ячейки живого штриха — без предсказания кончика и с ним.
            if args.contains("-r4d") { r4Cells = true }
            // Схема кадра та же, что в R5g: кадр по вводу, без блокировки на буфере.
            frameMode = .guarded
            immediateMode = false
            predictMode = .off
            panel?.isHidden = true
            hintLabel.isHidden = true
            UIApplication.shared.isIdleTimerDisabled = true
            R5Log.write("R4: полоса PencilKit %@, задержка нашей полосы %.1f мс, из дампа: %@, "
                        + "ячейки A/B: %@",
                        r4PencilBand.rawValue, r4DelayMs, r4Inject ? "да" : "нет",
                        r4Cells ? "да" : "нет")
        }
        if !autoSteps.isEmpty {
            // Кнопки в скриптовой сессии не нужны: их нажатие только испортило бы порядок.
            panel?.isHidden = true
            // Экран не должен гаснуть посреди сессии: в 180-секундном прогреве касаний нет,
            // автоблокировка приостановила бы приложение, и сессия умолкла бы без ошибки (R5g,
            // первая попытка: журнал оборвался на прогреве, краша нет).
            UIApplication.shared.isIdleTimerDisabled = true
            R5Log.write("R5: автоматическая часть на %d шагов, событий в ячейке %d, экран держим",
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
            lastWarmLog = 0
            warmUntil = CACurrentMediaTime() + seconds
            showHint("Прогрев \(Int(seconds)) с\n\nперо можно отложить")
            R5Log.write("R5: автоматический прогрев %.0f с, до %.3f", seconds, warmUntil)
        }
    }

    private func selectPath(_ stepPath: GeometryPath) {
        path = stepPath
        pathControl.selectedSegmentIndex = stepPath == .native ? 0 : 1
    }

    private func showHint(_ text: String?) {
        // R5f: без HUD сцена состоит только из нашего слоя. Текст в этом режиме не выводится
        // вовсе — `isHidden` оставил бы вид в иерархии и его слой в сцене компоновщика.
        guard !noHUD else {
            hintLabel.isHidden = true
            hintLabel.text = nil
            return
        }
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
        predictedTail.removeAll()
        drawnTip = nil
        tipFrame = 0
        let cell = Cell(source: source, path: path, state: cellStateOverride ?? stateName)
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
        if r4Mode { r4TouchBegan(touch, event: event); return }
        guard current == nil else { return }
        if !sawLiveTouch {
            // Первое касание живого человека: без этой строки нельзя отличить «режим не
            // включился» от «человек так и не взял перо» — журнал в обоих случаях молчит.
            sawLiveTouch = true
            R5Log.write("R5i: первое живое касание, тип %@, немедленный режим: %@",
                        touch.type == .pencil ? "перо" : "палец",
                        immediateMode ? "да" : "нет")
        }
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
        // R5i: режим кончика решается один раз на штрих — иначе внутри одного движения
        // смешались бы два разных способа показа и «резинка» перехода между ними.
        predictedTail.removeAll()
        drawnTip = nil
        let wantedKind: Int
        switch predictMode {
        case .off: wantedKind = 0
        case .on: wantedKind = 1
        // Нечётные штрихи ячейки — с предсказанием, чётные — без. `strokes` очищается в начале
        // ячейки, поэтому счёт идёт по штрихам этой ячейки.
        case .alternate: wantedKind = strokes.count % 2 == 1 ? 1 : 0
        case .own: wantedKind = 2
        // R5j: три вида по кругу. Штрих 1 — real, 2 — sys, 3 — own, и так далее.
        case .cycle3: wantedKind = (strokes.count - 1) % 3
        // R5k: четыре вида по кругу. Штрих 1 — real, 2 — sys, 3 — own_lin, 4 — own_quad.
        case .cycle4: wantedKind = (strokes.count - 1) % 4
        }
        // У пальца `predictedTouches` не бывает: «предсказание» у него было бы нулём под видом
        // режима, и ячейка испортила бы сравнение.
        tipKind = touch.type == .pencil ? wantedKind : 0
        if predictMode != .off {
            R5Log.write("R5i-pred: штрих %d, тип %@, кончик %@", strokes.count,
                        touch.type == .pencil ? "перо" : "палец",
                        ["по доставленному", "по предсказанию системы", "по своему",
                         "по своему с ускорением"][tipKind])
        }
        appendSamples(from: touch, event: event)
    }

    func canvasTouchMoved(_ touch: UITouch, event: UIEvent?) {
        if r4Mode { r4TouchMoved(touch, event: event); return }
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        appendSamples(from: touch, event: event)
    }

    func canvasTouchEnded(_ touch: UITouch, event: UIEvent?) {
        if r4Mode { r4TouchEnded(touch, event: event); return }
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        setCameraFlash(false)
        appendSamples(from: touch, event: event)
        // R5i: перо поднято — хвост снимается, и штрих пересобирается из одних доставленных.
        // Это крайний случай «резинки» (кончик возвращается с предсказанной точки на настоящую),
        // и он обязан быть на экране, а не остаться в хвосте: рисунок — это документ.
        predictedTail.removeAll()
        current = nil
        currentTouch = nil
        if !minimalFrame { rebuildLastStroke() }
    }

    /// `coalescedTouches` — то, что реально дошло; `predictedTouches` в геометрию не идут:
    /// это догадка системы, а не ввод (plan/52 §4, решение по ним — развилка F3).
    private func appendSamples(from touch: UITouch, event: UIEvent?) {
        guard var stroke = current else { return }
        let coalesced = event?.coalescedTouches(for: touch) ?? [touch]
        let predicted = event?.predictedTouches(for: touch)?.count ?? 0

        stroke.delivered += 1
        stroke.predicted += UInt32(predicted)
        // R5g: живая трасса с координатами — по ней считается ошибка предсказания (F3).
        // Только в живой ячейке: в реплее предсказанных точек нет, а писать трассу незачем.
        let recordTrace = target == .live
        var traceLines: [String] = []
        let strokeNumber = strokes.count
        let eventNumber = Int(stroke.delivered)
        for (index, sample) in coalesced.enumerated() {
            let point = sample.preciseLocation(in: canvas)
            let maxForce = sample.maximumPossibleForce
            let pressure = maxForce > 0 ? Float(sample.force / maxForce) : 0
            stroke.samples.append(TouchSample(x: Float(point.x),
                                              y: Float(point.y),
                                              pressure: pressure,
                                              t: sample.timestamp))
            if recordTrace {
                traceLines.append(String(format: "a,%d,%d,%d,%.6f,%.3f,%.3f",
                                         strokeNumber, eventNumber, index, sample.timestamp,
                                         point.x, point.y))
            }
        }
        if recordTrace, let guesses = event?.predictedTouches(for: touch) {
            for (index, guess) in guesses.enumerated() {
                let point = guess.preciseLocation(in: canvas)
                traceLines.append(String(format: "p,%d,%d,%d,%.6f,%.3f,%.3f",
                                         strokeNumber, eventNumber, index, guess.timestamp,
                                         point.x, point.y))
            }
        }
        if recordTrace { LiveTraceLog.append(lines: traceLines) }
        // R5i: хвост кончика. Он обновляется на каждом событии и снимается, когда догадок нет:
        // хвост прошлого события не должен пережить своё событие, иначе кончик «зависнет»
        // в точке, к которой перо уже не относится.
        if tipKind == 1, let guesses = event?.predictedTouches(for: touch) {
            predictedTail = guesses.map { guess -> TouchSample in
                let point = guess.preciseLocation(in: canvas)
                let maxForce = guess.maximumPossibleForce
                return TouchSample(x: Float(point.x), y: Float(point.y),
                                   pressure: maxForce > 0 ? Float(guess.force / maxForce) : 0,
                                   t: guess.timestamp)
            }
        } else {
            predictedTail.removeAll()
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
        // R5e: в минимальном режиме геометрия не пересобирается вовсе — меряется кадр, а не штрих.
        if !minimalFrame { rebuildLastStroke() }

        // R5b: кадр по событию — коммит прямо здесь, а не на ближайшем тике дисплея. Так система
        // получает кадр раньше, а пустые кадры не занимают буферы презентации.
        // `guarded`: кадр только если буферы свободны — иначе событие подождёт освобождения
        // (его кадр начнётся из `onFramePresented`), а поток не встанет на `nextDrawable`.
        if immediateMode {
            // Кадр не рисуется прямо в обработчике: он уйдёт из фазы UI-обновления, уже после
            // низколатентной доставки событий, — тогда у него есть шанс попасть в это же окно.
            pendingRender = true
        } else if frameMode == .guarded {
            if framesInFlight < drawableLimit { requestFrame() }
        } else if frameMode != .tick {
            requestFrame()
        }
    }

    // MARK: - R4: PencilKit рядом

    /// Фон, чернила и толщина общие у обеих канв: прибор ищет чернила по цвету и меряет конец
    /// дорожки, и разная толщина сместила бы распознавание края между полосами.
    private static let r4Background = UIColor(red: 0.07, green: 0.07, blue: 0.09, alpha: 1)
    private static let r4InkColor = UIColor(red: 0.0, green: 0.85, blue: 1.0, alpha: 1)
    private static let r4Ink = SIMD4<Float>(0.0, 0.85, 1.0, 1)
    private static let r4GuideColor = UIColor(white: 0.35, alpha: 1)
    /// Метки в полосе: по ним прибор переводит пиксели видео в точки (масштаб своей полосы).
    private static let r4TickLeft: CGFloat = 0.12
    private static let r4TickRight: CGFloat = 0.88

    /// R13: вся сцена — чужая канва. Наш кадр останавливается целиком: проба отвечает на вопрос
    /// «что система выдаёт PencilKit», и наш слой в это время не должен ни рисовать, ни просить
    /// кадров — иначе непонятно, чьей загрузке система отказывает в немедленном показе.
    private func setUpR13() {
        link?.isPaused = true
        strokes.removeAll()
        target = nil
        let probe = PencilProbe(host: view)
        probe.start()
        r13Probe = probe
    }

    /// Полоса PencilKit непрозрачна и закрывает наш слой; наша канва занимает вторую полосу —
    /// касания туда доходят до этого вида, потому что `PKCanvasView` их не перекрывает.
    private func setUpR4() {
        let pk = PKCanvasView(frame: view.bounds)
        pk.backgroundColor = Self.r4Background
        pk.isOpaque = true
        pk.isScrollEnabled = false
        pk.minimumZoomScale = 1
        pk.maximumZoomScale = 1
        pk.drawingPolicy = .pencilOnly
        pk.tool = PKInkingTool(.pen, color: Self.r4InkColor, width: r4StrokeWidthPoints)
        pk.delegate = self
        view.addSubview(pk)
        r4PencilView = pk

        let guide = UIView(frame: view.bounds)
        guide.isUserInteractionEnabled = false
        guide.backgroundColor = .clear
        // Пурпурная рамка по краю, как в R6: по ней прибор находит экран в кадре и делит его
        // на полосы. Цвет тот же, что у рамки R6 — тот же детектор, та же точность.
        guide.layer.borderWidth = 8
        guide.layer.borderColor = Self.cameraMagenta.cgColor
        view.addSubview(guide)
        r4GuideView = guide

        layoutR4()
        if !r4Inject {
            r4ClearTimer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) {
                [weak self] _ in self?.r4IdleClear()
            }
            R5Log.write("R4: полосы очищаются после 0,4 с простоя — иначе конец чернил "
                        + "неотличим от предыдущего штриха")
        }
        R5Log.write("R4: чернила (0.00 0.85 1.00), фон (0.07 0.07 0.09), демо-дорожка: %@",
                    r4DemoInk ? "да" : "нет")
    }

    /// Самопроверка агента: дорожка PencilKit без человека — видно, что системная канва вообще
    /// рисует на этом фоне и что её чернила того же цвета, что наши.
    private func drawR4DemoInk() {
        guard let pk = r4PencilView, r4PencilRect.width > 100 else { return }
        let left = view.bounds.width * Self.r4TickLeft
        let right = view.bounds.width * Self.r4TickRight
        // Координаты штриха — в системе самой `pk`: её начало это верх полосы, а не вида.
        let middle = pk.bounds.midY
        let width = r4StrokeWidthPoints
        let points = stride(from: left, through: right, by: (right - left) / 40).enumerated()
            .map { index, x in
                PKStrokePoint(location: CGPoint(x: x, y: middle), timeOffset: Double(index) * 0.01,
                              size: CGSize(width: width, height: width), opacity: 1,
                              force: 1, azimuth: 0, altitude: .pi / 2)
            }
        let ink = PKInk(.pen, color: Self.r4InkColor)
        let stroke = PKStroke(ink: ink,
                              path: PKStrokePath(controlPoints: points, creationDate: Date()))
        pk.drawing = PKDrawing(strokes: [stroke])
        R5Log.write("R4: демо-дорожка PencilKit %.0f…%.0f pt, %.1f pt толщиной",
                    left, right, width)
    }

    /// Толщина наших чернил в точках: геометрия рисует полосу шириной 0,06 в NDC, а один NDC
    /// по вертикали — это половина высоты вида.
    private var r4StrokeWidthPoints: CGFloat { 0.06 * view.bounds.height / 2 }

    private func layoutR4() {
        guard r4Mode, let guide = r4GuideView, let pk = r4PencilView else { return }
        let bounds = view.bounds
        guard bounds.height > 100 else { return }
        let split = (bounds.height / 2).rounded()
        let top = CGRect(x: 0, y: 0, width: bounds.width, height: split)
        let bottom = CGRect(x: 0, y: split, width: bounds.width, height: bounds.height - split)
        r4PencilRect = r4PencilBand == .top ? top : bottom
        r4OursRect = r4PencilBand == .top ? bottom : top
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        pk.frame = r4PencilRect
        pk.tool = PKInkingTool(.pen, color: Self.r4InkColor, width: r4StrokeWidthPoints)
        guide.frame = bounds
        CATransaction.commit()
        buildR4Guide(bounds: bounds)
        // Демо-дорожка рисуется только здесь: в `viewDidLoad` границы вида ещё нулевые, и
        // дорожка молча не появлялась (`R4: демо` в журнале отсутствовала, полоса была пустой).
        if r4DemoInk && !r4DemoDrawn {
            r4DemoDrawn = true
            drawR4DemoInk()
        }
        R5Log.write("R4: вид %.0f×%.0f pt, наши %.0f…%.0f, PencilKit %.0f…%.0f, метки %.0f и %.0f, "
                    + "толщина %.1f pt", bounds.width, bounds.height,
                    r4OursRect.minY, r4OursRect.maxY, r4PencilRect.minY, r4PencilRect.maxY,
                    bounds.width * Self.r4TickLeft, bounds.width * Self.r4TickRight,
                    Double(r4StrokeWidthPoints))
    }

    /// Серые метки: линия по центру полосы, засечки старта и финиша, подпись полосы. Серый
    /// (0,35) выбран так, чтобы прибор не путал метки ни с чернилами, ни с белым пером.
    private func buildR4Guide(bounds: CGRect) {
        guard let guide = r4GuideView else { return }
        guide.subviews.forEach { $0.removeFromSuperview() }
        let left = bounds.width * Self.r4TickLeft
        let right = bounds.width * Self.r4TickRight
        let bands: [(CGRect, String)] = [(r4PencilRect, "PencilKit"), (r4OursRect, "наши")]
        for (rect, title) in bands {
            let middle = rect.midY
            let line = UIView(frame: CGRect(x: left, y: middle, width: right - left, height: 1))
            line.backgroundColor = Self.r4GuideColor
            guide.addSubview(line)
            for x in [left, right] {
                let tick = UIView(frame: CGRect(x: x, y: middle - 12, width: 1, height: 24))
                tick.backgroundColor = Self.r4GuideColor
                guide.addSubview(tick)
            }
            let label = UILabel(frame: CGRect(x: 16, y: middle - 46, width: 260, height: 22))
            label.text = title
            label.textColor = Self.r4GuideColor
            label.font = .systemFont(ofSize: 17, weight: .semibold)
            guide.addSubview(label)
        }
    }

    private func r4TouchBegan(_ touch: UITouch, event: UIEvent?) {
        // Только перо: у PencilKit `drawingPolicy = .pencilOnly`, и ладонь, лежащая на стекле,
        // не должна давать штрихи в нашей полосе — иначе прибор увидит не тот жест.
        guard touch.type == .pencil else { return }
        guard current == nil else { return }
        currentTouch = ObjectIdentifier(touch)
        current = Stroke(kind: Dump.kindPencil, samples: [], delivered: 0, predicted: 0)
        strokes.append(current!)
        strokeBuffers.append(nil)
        strokeVertexCounts.append(0)
        predictedTail.removeAll()
        drawnTip = nil
        // R4d: вид кончика решается на штрих, как в основном пути (R5i). В обычном режиме
        // сравнения предсказание выключено, поэтому поведение прежнее.
        tipKind = predictMode == .on ? 1 : 0
        r4Enqueue(touch, event: event, begins: true, ends: false)
    }

    private func r4TouchMoved(_ touch: UITouch, event: UIEvent?) {
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        r4Enqueue(touch, event: event, begins: false, ends: false)
    }

    private func r4TouchEnded(_ touch: UITouch, event: UIEvent?) {
        guard let active = currentTouch, active == ObjectIdentifier(touch) else { return }
        r4Enqueue(touch, event: event, begins: false, ends: true)
    }

    /// Сэмплы снимаются в момент прихода (`UITouch` живёт только внутри события), а в штрих
    /// попадают в свой срок: так контроль задержки и обычный путь идут одним кодом.
    private func r4Enqueue(_ touch: UITouch, event: UIEvent?, begins: Bool, ends: Bool) {
        let coalesced = event?.coalescedTouches(for: touch) ?? [touch]
        var samples: [TouchSample] = []
        samples.reserveCapacity(coalesced.count)
        for sample in coalesced {
            let point = sample.preciseLocation(in: canvas)
            let maxForce = sample.maximumPossibleForce
            samples.append(TouchSample(x: Float(point.x), y: Float(point.y),
                                       pressure: maxForce > 0 ? Float(sample.force / maxForce) : 0,
                                       t: sample.timestamp))
        }
        let due = CACurrentMediaTime() + r4DelayMs / 1000
        // Догадки снимаются сейчас, пока `UITouch` жив; в штрих они попадут только в кадр.
        var predicted: [TouchSample] = []
        if tipKind == 1, !ends, let guesses = event?.predictedTouches(for: touch) {
            predicted = guesses.map { guess -> TouchSample in
                let point = guess.preciseLocation(in: canvas)
                let maxForce = guess.maximumPossibleForce
                return TouchSample(x: Float(point.x), y: Float(point.y),
                                   pressure: maxForce > 0 ? Float(guess.force / maxForce) : 0,
                                   t: guess.timestamp)
            }
        }
        r4Queue.append(R4Event(samples: samples, t0: touch.timestamp, begins: begins, ends: ends,
                               due: due, predicted: predicted))
        if r4DelayMs == 0 { r4Drain(force: true) }
    }

    private func r4Drain(force: Bool = false) {
        let now = CACurrentMediaTime()
        while let first = r4Queue.first, force || first.due <= now {
            r4Queue.removeFirst()
            r4Apply(first)
        }
    }

    private func r4Apply(_ event: R4Event) {
        guard var stroke = current else { return }
        // R4d: хвост кончика — только догадки этого события; прошлое событие своего хвоста не
        // переживает (как в R5i). На подъёме пера хвоста нет вовсе: штрих становится документом.
        if event.ends {
            predictedTail.removeAll()
        } else {
            predictedTail = tipKind == 1 ? event.predicted : []
        }
        stroke.samples.append(contentsOf: event.samples)
        stroke.delivered += 1
        current = stroke
        strokes[strokes.count - 1] = stroke
        rebuildLastStroke()
        if let last = stroke.samples.last {
            r4FrameStroke = strokes.count
            r4FrameLastT = last.t
            r4FrameSamples = stroke.samples.count
        }
        if r4FramesInFlight < maxFramesInFlight { requestFrame() } else { needsFrame = true }
        r4LastInkAt = CACurrentMediaTime()
        if event.ends {
            // Подъём пера: штрих стал документом, кадр дорисовывает его без хвоста.
            current = nil
            currentTouch = nil
            rebuildLastStroke()
            if r4FramesInFlight < maxFramesInFlight { requestFrame() } else { needsFrame = true }
            R5Log.write("R4: штрих %d, сэмплов %d, t0 %.6f…%.6f", strokes.count,
                        stroke.samples.count, event.t0, stroke.samples.last?.t ?? 0)
            if r4Cells { r4AdvanceCell() }
        }
    }

    /// R4d: ячейка закрывается на 25-м законченном штрихе. A — предсказание выключено,
    /// B — включено; после B сессия кончается сама.
    private func r4AdvanceCell() {
        r4CellStrokes += 1
        guard r4CellStrokes >= Self.r4CellSize else { return }
        if r4Cell == "A" {
            R5Log.write("R4d: ячейка A — 25 штрихов, предсказание выключено")
            r4Cell = "B"
            r4CellStrokes = 0
            predictMode = .on
            r4ClearBands()
            R5Log.write("R4d: ячейка B — предсказание кончика включено")
        } else {
            R5Log.write("R4d: конец — ячейка B, 25 штрихов, предсказание кончика включено")
            hintLabel.text = "Готово. Можно отложить перо."
            hintLabel.isHidden = false
        }
    }

    /// Штрих PKCanvasView закончен (или изменён) — двигаем отметку простоя.
    func canvasViewDrawingDidChange(_ canvasView: PKCanvasView) {
        r4LastInkAt = CACurrentMediaTime()
    }

    /// Полосы пусты, если простоя больше 0,4 с: следующий штрих должен начаться с чистого листа.
    private func r4IdleClear() {
        // В контрольных режимах стирать нельзя: реплей рисует по расписанию, а демо-дорожка —
        // это и есть образец чернил, по которому проверяют цвет и толщину в кадре.
        guard r4Mode, !r4Inject, !r4DemoInk, current == nil else { return }
        guard CACurrentMediaTime() - r4LastInkAt > 0.4 else { return }
        let oursEmpty = strokes.isEmpty
        let pencilEmpty = r4PencilView?.drawing.strokes.isEmpty ?? true
        guard !oursEmpty || !pencilEmpty else { return }
        r4ClearBands()
    }

    private func r4ClearBands() {
        strokes.removeAll()
        strokeBuffers.removeAll()
        strokeVertexCounts.removeAll()
        predictedTail.removeAll()
        drawnTip = nil
        r4FrameStroke = 0
        r4FrameSamples = 0
        if r4FramesInFlight < maxFramesInFlight { requestFrame() } else { needsFrame = true }
        r4PencilView?.drawing = PKDrawing()
        // Отметка ставится после очистки: очистка меняет рисунок и сама зовёт `didChange`,
        // без этого таймер срабатывал бы ещё раз на пустых полосах.
        r4LastInkAt = CACurrentMediaTime()
        R5Log.write("R4: полосы очищены")
    }

    /// Клип «из дампа»: верхнюю полосу (полосу нашей канвы) наполняет реплей, по одному событию
    /// за тик — как в R5. Человека в этом клипе нет; PencilKit остаётся пустым.
    private func r4PumpInject() {
        guard r4Inject, !r4InjectStop, let replay = replay else { return }
        let now = CACurrentMediaTime()
        if r4InjectStartedAt == 0 {
            r4InjectStartedAt = now + 1.5
            replay.restart()
            R5Log.write("R4: инъекция начнётся через 1,5 с, полоса нашей канвы %.0f…%.0f pt",
                        r4OursRect.minY, r4OursRect.maxY)
            return
        }
        guard now >= r4InjectStartedAt else { return }
        guard let event = replay.nextEvent(for: r4OursRect.size, at: now) else { return }
        if event.beginsStroke {
            strokes.append(Stroke(kind: Dump.kindPencil, samples: [], delivered: 0, predicted: 0))
            strokeBuffers.append(nil)
            strokeVertexCounts.append(0)
        }
        var stroke = strokes[strokes.count - 1]
        for point in event.points {
            stroke.samples.append(TouchSample(x: point.x + Float(r4OursRect.minX),
                                              y: point.y + Float(r4OursRect.minY),
                                              pressure: point.pressure,
                                              t: CACurrentMediaTime()))
        }
        stroke.delivered += 1
        strokes[strokes.count - 1] = stroke
        rebuildLastStroke()
        if let last = stroke.samples.last {
            r4FrameStroke = strokes.count
            r4FrameLastT = last.t
            r4FrameSamples = stroke.samples.count
        }
        if r4FramesInFlight < maxFramesInFlight { requestFrame() } else { needsFrame = true }
        if event.endsStroke {
            r4InjectStrokes += 1
            R5Log.write("R4: инъекция, штрих %d готов, сэмплов %d",
                        r4InjectStrokes, stroke.samples.count)
            if r4InjectStrokes >= 25 {
                r4InjectStop = true
                R5Log.write("R4: инъекция закончена, штрихов %d", r4InjectStrokes)
            }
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
        let stroke = strokes[index]
        // R5i: предсказанный хвост идёт только в кадр, не в документ. На подъёме пера он уже
        // снят, и геометрия пересобирается из одних доставленных: итоговый штрих в обоих
        // режимах один, различается лишь то, что видно во время движения.
        let guess = current != nil ? tipTail(samples: stroke.samples)
                                   : (tail: [TouchSample](), horizon: 0.0, speed: 0.0, accel: 0.0)
        let tail = guess.tail
        guard let entry = geometryBuffer(samples: stroke.samples + tail) else { return }
        strokeBuffers[index] = entry.buffer
        strokeVertexCounts[index] = entry.count
        rebuildCount += 1
        // Кончик кадра — последняя точка, ушедшая в геометрию. Воспринимаемая задержка считается
        // от неё: `t_presented − t_content`. Предсказанный кончик относится к более позднему
        // моменту, и именно это (а не только ошибку догадки) надо назвать числом.
        if let last = tail.last {
            drawnTip = (Double(last.x), Double(last.y), last.t, tipKind, true,
                        guess.horizon * 1000.0, guess.speed, guess.accel)
        } else if let last = stroke.samples.last {
            drawnTip = (Double(last.x), Double(last.y), last.t, tipKind, false, 0, 0, 0)
        }
    }

    /// Хвост кончика для кадра (R5i/R5j/R5k) и его разбор. `sys` — системная догадка события;
    /// `own_lin` — своя линейная экстраполяция R5j; `own_quad` — та же экстраполяция с членом
    /// ускорения (R5k). В `stroke.samples` не попадает ни один из них.
    private func tipTail(samples: [TouchSample])
        -> (tail: [TouchSample], horizon: Double, speed: Double, accel: Double) {
        switch tipKind {
        case 1: return (predictedTail, 0, 0, 0)
        case 2: return ownTail(samples, accelShrink: 0)
        case 3: return ownTail(samples, accelShrink: 0.5)
        default: return ([], 0, 0, 0)
        }
    }

    /// R5j/R5k: предсказание с длинным горизонтом — кончик туда, где перо будет в момент показа
    /// этого кадра. Окно одно и то же: последние не больше 12 сэмплов не старше 48 мс. Скорость —
    /// МНК по времени по этому окну; при `accelShrink > 0` то же окно даёт ещё и ускорение
    /// (квадратичный МНК), и перенос получает член `λ·½·a·h²`. Момент показа оценивается по уже
    /// показанным кадрам (`TipLog.presentationDelta`), горизонт ограничен 55 мс: дальше догадка
    /// уже не про этот кадр. На старте штриха и при остановке пера хвоста нет — кончик остаётся
    /// доставленным, как без предсказания.
    private func ownTail(_ samples: [TouchSample], accelShrink: Double)
        -> (tail: [TouchSample], horizon: Double, speed: Double, accel: Double) {
        guard let last = samples.last else { return ([], 0, 0, 0) }
        var window: [TouchSample] = []
        for sample in samples.suffix(12).reversed() {
            if last.t - sample.t > 0.048 { break }
            window.append(sample)
        }
        // Окно собирается от новых к старым; дальше оно читается как обычный ряд по времени.
        window.reverse()
        let target = CACurrentMediaTime() + TipLog.presentationDelta()
        let horizon = min(max(target - last.t, 0), 0.055)
        guard horizon > 0.0005 else { return ([], 0, 0, 0) }

        var vx = 0.0, vy = 0.0, ax = 0.0, ay = 0.0
        if accelShrink > 0, window.count >= 4,
           let fit = quadraticVelocity(window) {
            (vx, vy, ax, ay) = fit
        } else {
            guard window.count >= 3 else { return ([], 0, 0, 0) }
            var tMean = 0.0, xMean = 0.0, yMean = 0.0
            for s in window {
                tMean += s.t
                xMean += Double(s.x)
                yMean += Double(s.y)
            }
            let n = Double(window.count)
            tMean /= n
            xMean /= n
            yMean /= n
            var stt = 0.0, stx = 0.0, sty = 0.0
            for s in window {
                let dt = s.t - tMean
                stt += dt * dt
                stx += dt * (Double(s.x) - xMean)
                sty += dt * (Double(s.y) - yMean)
            }
            guard stt > 1e-12 else { return ([], 0, 0, 0) }
            vx = stx / stt
            vy = sty / stt
        }
        let h2 = 0.5 * accelShrink * horizon * horizon
        return ([TouchSample(x: Float(Double(last.x) + vx * horizon + ax * h2),
                             y: Float(Double(last.y) + vy * horizon + ay * h2),
                             pressure: last.pressure,
                             t: target)],
                horizon, (vx * vx + vy * vy).squareRoot(),
                (ax * ax + ay * ay).squareRoot())
    }

    /// R5k: скорость в последнем сэмпле и ускорение — квадратичный МНК по времени по окну.
    /// Время отсчитывается от самого нового сэмпла и нормируется на длину окна: без нормировки
    /// суммы четвёртой степени (порядка 1e-9) теряют точность в `Double`. Новый и старый концы
    /// берутся по времени, а не по месту в массиве: первый заход R5k взял `window[count-1]`
    /// за «последний», окно было перевёрнуто, и скорость считалась там, где перо ещё стояло
    /// (на разгоне 0 вместо 880 точ/с — см. `reports/R5k-acceleration.md`). Задача 3×3
    /// решается правилом Крамера; вырожденное окно (все сэмплы в один момент) — `nil`.
    private func quadraticVelocity(_ window: [TouchSample])
        -> (vx: Double, vy: Double, ax: Double, ay: Double)? {
        let n = Double(window.count)
        var tOldest = window[0].t
        var tNewest = window[0].t
        for sample in window {
            tOldest = min(tOldest, sample.t)
            tNewest = max(tNewest, sample.t)
        }
        let t0 = tNewest
        let span = max(tNewest - tOldest, 1e-4)
        var s = [0.0, 0.0, 0.0, 0.0, 0.0]
        for sample in window {
            let t = (sample.t - t0) / span
            s[1] += t
            s[2] += t * t
            s[3] += t * t * t
            s[4] += t * t * t * t
        }
        let m = [[n, s[1], s[2]], [s[1], s[2], s[3]], [s[2], s[3], s[4]]]

        func det(_ m: [[Double]]) -> Double {
            m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        }

        let base = det(m)
        guard abs(base) > 1e-18 else { return nil }

        func coefficients(_ values: [Double]) -> (Double, Double) {
            var b0 = 0.0, b1 = 0.0, b2 = 0.0
            for (sample, value) in zip(window, values) {
                let t = (sample.t - t0) / span
                b0 += value
                b1 += t * value
                b2 += t * t * value
            }
            var c1 = 0.0, c2 = 0.0
            for column in 1...2 {
                var shifted = m
                shifted[0][column] = b0
                shifted[1][column] = b1
                shifted[2][column] = b2
                if column == 1 { c1 = det(shifted) / base } else { c2 = det(shifted) / base }
            }
            return (c1, c2)
        }

        let (c1x, c2x) = coefficients(window.map { Double($0.x) })
        let (c1y, c2y) = coefficients(window.map { Double($0.y) })
        return (c1x / span, c1y / span, 2 * c2x / (span * span), 2 * c2y / (span * span))
    }

    private func geometryBuffer(samples source: [TouchSample]) -> (buffer: MTLBuffer, count: Int)? {
        let n = source.count
        let size = canvas.bounds.size
        guard n >= 2, size.width > 1, size.height > 1 else { return nil }

        var samples = [FFSample](repeating: FFSample(), count: n)
        for (i, s) in source.enumerated() {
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
        tickCount += 1
        // R11: цикл UI — это тик дисплея. Счётчик общий, а не отдельный: второй номер жил бы
        // своей жизнью и разъезжался с кадрами.
        if r11Source != nil { uiCycle = tickCount }
        let now = CACurrentMediaTime()

        // R10: кадры масштаба. Тик решает, начинать ли кадр (камера, фаза, сборка документа),
        // но рисует только когда предыдущий кадр завершён на GPU — это и есть «один в полёте».
        if let runner = scaleRunner {
            if runner.tick(now: now), !runner.frameInFlight {
                _ = render()
            }
            return
        }

        // R11: кадр решает схема, а не тик: события выдаются по расписанию, кадры — по правилам
        // ячейки (`r11Tick`).
        if r11Source != nil {
            r11Tick(now: now)
            return
        }

        // R4: отложенные события контроля и наполнение клипа «из дампа». Всё остальное —
        // та же схема кадра `guarded`, что в R5g.
        if r4Mode {
            r4Drain()
            r4PumpInject()
        }

        if autoIndex < autoSteps.count, target == nil, now >= suiteStartAt, now >= stepGateUntil {
            startNextAutoStep()
        }

        var pumped = false
        switch target {
        case .live:
            if now - cellStartedAt > liveSeconds || LatencyLog.shared.currentEvents >= cellEventsTarget {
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
            // R5h: прогресс прогрева — числом, а не догадкой. В R5g незакончившийся прогрев
            // мог означать и «тик встал», и «условие не выполняется»; эта строка их различает.
            if now - lastWarmLog >= 5 {
                lastWarmLog = now
                R5Log.write("R5h: прогрев идёт, осталось %.1f с (warmUntil=%.3f, now=%.3f)",
                            warmUntil - now, warmUntil, now)
            }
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
            if immediateMode {
                // R5d: кадр не рисуется здесь. Тик дисплея идёт вне фаз UI-обновления, и коммит
                // из него система не увидит как «коммит внутри обновления» — немедленный показ
                // так не включается. Кадр уходит из первой фазы обновления (`afterEventDispatch`).
                pendingRender = true
            } else {
                r11Reason = "тик"
                if render() {
                    needsFrame = false
                }
            }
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
        // R5d: в немедленном режиме все кадры идут из фаз UI-обновления, здесь только заявка.
        if immediateMode {
            pendingRender = true
            return
        }
        if frameMode == .guarded, !fromPresentation, framesInFlight >= maxFramesInFlight { return }
        // R11, схема B: в одном цикле UI — один коммит. Второй здесь не выпускается; событие
        // остаётся в `pendingEvents` и уйдёт следующим кадром (P1: «один кадр на цикл»).
        // R11b: то же правило в схеме `noDouble` — иначе кадр по показу проходил бы мимо него,
        // и b2 мерила бы не одну правку (поймала приёмка первого прогона).
        if r11Source != nil, r11CurrentScheme == .b || r11CurrentScheme == .noDouble,
           lastCommitCycle == uiCycle {
            needsFrame = true
            return
        }
        r11Reason = fromPresentation ? "показ" : "запрос"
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

    // MARK: - R11: планировщик кадров

    /// Схема текущей ячейки. Считается из `r11CellIndex`, а не хранится флагом: схема и ячейка
    /// обязаны меняться вместе, и одно место правды не даёт им разъехаться.
    private var r11CurrentScheme: R11Scheme {
        guard r11CellIndex > 0, r11CellIndex <= r11Cells.count else { return .a }
        return r11Cells[r11CellIndex - 1].scheme
    }

    private func loadR11Source() {
        let url = Dump.defaultURL
        guard FileManager.default.fileExists(atPath: url.path) else {
            R5Log.write("R11: дампа нет в контейнере: %@", url.path)
            return
        }
        do {
            let (loaded, viewSize) = try Dump.load(from: url)
            guard let source = R11Source(strokes: loaded, viewSize: viewSize,
                                         targetEvents: cellEventsTarget) else {
                R5Log.write("R11: расписание не построено — в дампе нет штрихов пера")
                return
            }
            r11Source = source
            R5Log.write("R11: расписание готово: событий %d, штрихов %d, вид %.0f×%.0f",
                        source.eventCount, source.strokeCount, viewSize.width, viewSize.height)
        } catch {
            R5Log.write("R11: дамп не прочитан: %@", String(describing: error))
        }
    }

    private func startR11Suite() {
        r11CellIndex = 0
        r11Started = true
        r11LastBeat = CACurrentMediaTime()
        r11LastFrameAt = r11LastBeat
        R5Log.write("R11: прогон, ячеек %d (%@), событий в ячейке %d, кадры %@",
                    r11Cells.count,
                    r11Cells.map { "\($0.name)=\($0.scheme.rawValue)" }.joined(separator: ","),
                    r11Source?.eventCount ?? 0, R11Log.fileURL.path)
    }

    private func r11Tick(now: Double) {
        // До старта прогона ячейки не начинаются: первая ячейка должна получить оснастку
        // целиком, а не половину.
        guard r11Started else { return }

        // Сторож: раз в 2 с — ход прогона. Здесь же снимается повисший кадр: если событий больше
        // нет, а кадр «в полёте» не закрылся за 1,5 с, ячейка не закроется никогда, и прогон
        // будет молчать, не отличаясь от идущего.
        if now - r11LastBeat > 2 {
            r11LastBeat = now
            R5Log.write("R11: ход — ячейка %d из %d, выдано %d, в очереди %d, кадров в полёте %d, "
                        + "коммитов %d, тиков %d",
                        r11CellIndex, r11Cells.count, r11Source?.emitted ?? 0, pendingEvents.count,
                        framesInFlight, r11Commits.count, tickCount)
            if let record = r11LastRecord {
                R5Log.write("R11: последний кадр — %@", record.state())
            }
        }
        if framesInFlight > 0, now - r11LastFrameAt > 1.5 {
            R5Log.write("R11: кадр не вернулся — в полёте %d, в очереди %d, простой %.1f с; "
                        + "снимаю счётчик, чтобы ячейка закрылась", framesInFlight,
                        pendingEvents.count, now - r11LastFrameAt)
            r11StuckFrames += 1
            framesInFlight = 0
        }

        if target == nil {
            if r11CellIndex < r11Cells.count {
                r11StartCell(now: now)
            } else {
                r11Finish()
            }
            return
        }
        guard let source = r11Source else { return }
        let scheme = r11CurrentScheme
        let due = source.dueEvents(for: canvas.bounds.size, at: now)

        var produced = false
        for event in due {
            r11Apply(event)
            // «Дало геометрию» — в активном штрихе появились вершины. Одного сэмпла для
            // геометрии не хватает: у штриха в этот момент 0 вершин, и схема B кадр не просит.
            let gaveGeometry = (strokeVertexCounts.last ?? 0) > 0
            if gaveGeometry { produced = true }
            // Предел `maxFramesInFlight` (2 из 3 буферов) — как у `requestFrame`: без запаса пул
            // исчерпывается, `nextDrawable` ждёт 16 мс, и схема упирается в буферы вместо того,
            // чтобы показать, сколько кадров она выпускает.
            switch scheme {
            case .a:
                // Текущий путь ввода: кадр по каждому событию, если буферы свободны (как
                // `appendSamples`). Именно отсюда второй коммит в том же цикле UI.
                if framesInFlight < maxFramesInFlight {
                    r11Reason = "событие"
                    _ = render()
                } else {
                    needsFrame = true
                }
            case .noEmpty:
                // R11b, b1: правка «нет геометрии — нет кадра» без правила «один коммит на цикл».
                guard gaveGeometry else { continue }
                if framesInFlight < maxFramesInFlight {
                    r11Reason = "геометрия"
                    _ = render()
                } else {
                    needsFrame = true
                }
            case .noDouble:
                // R11b, b2: правило «один коммит на цикл» без фильтра пустых кадров.
                guard framesInFlight < maxFramesInFlight else {
                    needsFrame = true
                    continue
                }
                if lastCommitCycle == uiCycle {
                    needsFrame = true
                } else {
                    r11Reason = "событие"
                    _ = render()
                }
            case .b:
                break // кадр — ниже, по накопленному `produced`
            }
        }
        // Хвост: событие пришло в простой (кадр не состоялся из-за простоя буфера) — дожать его,
        // иначе ячейка не закроется: она ждёт пустой `pendingEvents` и ноль кадров в полёте.
        // Правило «один коммит на цикл» здесь тоже действует: дожатие ждёт следующего тика, а не
        // выпускает второй кадр в том же цикле.
        let stuck = due.isEmpty && !pendingEvents.isEmpty && framesInFlight == 0
        let idleDrain = stuck && lastCommitCycle != uiCycle
        // R11b, b1: правило «один коммит на цикл» не действует, поэтому дожатие идёт сразу —
        // иначе хвостовое событие без геометрии оставило бы ячейку незакрытой.
        if scheme == .noEmpty, stuck {
            r11Reason = "дожатие"
            _ = render()
        }
        if scheme == .b, produced || idleDrain {
            if idleDrain {
                r11Reason = "дожатие"
                _ = render()
            } else if framesInFlight < maxFramesInFlight, lastCommitCycle != uiCycle {
                r11Reason = "геометрия"
                _ = render()
            } else {
                needsFrame = true
            }
        }
        if source.isExhausted, due.isEmpty, pendingEvents.isEmpty, framesInFlight == 0 {
            r11CloseCell()
        }
    }

    private func r11StartCell(now: Double) {
        guard let source = r11Source, r11CellIndex < r11Cells.count else { return }
        let def = r11Cells[r11CellIndex]
        r11CellIndex += 1
        selectPath(.native)
        cellStateOverride = def.name
        beginCell(source: .replay)
        cellStateOverride = nil
        target = .replay
        cellStartedAt = now
        r11Commits.removeAll(keepingCapacity: true)
        r11FrameNo = 0
        lastCommitCycle = -1
        cycleCommits = 0
        r11LastFrameAt = now
        source.restart(at: now)
        R5Log.write("R11: ячейка %d из %d, схема %@, событий %d, путь native — старт",
                    r11CellIndex, r11Cells.count, def.scheme.rawValue, source.eventCount)
    }

    /// Одно событие синтетического ввода по тому же пути, что живое: сэмплы в активный штрих,
    /// строка `pendingEvents` для замера, пересчёт геометрии последнего штриха.
    private func r11Apply(_ event: R11Event) {
        if event.beginsStroke || strokes.isEmpty {
            strokes.append(Stroke(kind: Dump.kindPencil, samples: [], delivered: 0, predicted: 0))
            strokeBuffers.append(nil)
            strokeVertexCounts.append(0)
        }
        var stroke = strokes[strokes.count - 1]
        for point in event.points {
            stroke.samples.append(TouchSample(x: point.x, y: point.y,
                                              pressure: point.pressure, t: event.scheduled))
        }
        stroke.delivered += 1
        strokes[strokes.count - 1] = stroke
        if !closingCell, LatencyLog.shared.currentCell != nil {
            pendingEvents.append(PendingEvent(t0: event.scheduled, tProc: CACurrentMediaTime(),
                                              samples: event.points.count, stroke: strokes.count))
            Self.signposter.emitEvent("input")
        }
        rebuildLastStroke()
    }

    private func r11CloseCell() {
        guard r11CellIndex > 0, r11CellIndex <= r11Cells.count else { return }
        let def = r11Cells[r11CellIndex - 1]
        // Имя ячейки в `latency.csv` строит `Cell.name`: источник, путь, состояние. Путь
        // в колонке называется `static` (`GeometryPath.native.rawValue`), а не `native`.
        let name = "replay_\(path.rawValue)_\(def.name)"
        endCell()
        var perCycle: [Int: Int] = [:]
        for commit in r11Commits { perCycle[commit.cycle, default: 0] += 1 }
        let multi = perCycle.values.filter { $0 > 1 }.count
        let empty = r11Commits.filter { $0.newVerts == 0 }.count
        let shown = r11Commits.filter { $0.shown }.count
        R11Log.append(r11Commits.map { commit in
            "\(name),\(def.scheme.rawValue),\(commit.frame),\(commit.verts),\(commit.newVerts),"
            + "\(commit.events),\(commit.ordinal),\(commit.reason),\(commit.shown ? 1 : 0)\n"
        })
        R5Log.write("R11: ячейка %@ (%@): коммитов %d, без новой геометрии %d, циклов UI "
                    + "с двумя и более коммитами %d, показано %d",
                    name, def.scheme.rawValue, r11Commits.count, empty, multi, shown)
        r11Commits.removeAll(keepingCapacity: true)
    }

    private func r11Finish() {
        guard r11Source != nil else { return }
        r11Source = nil
        R5Log.write("R11: конец, повисших кадров снято %d", r11StuckFrames)
    }

    private func r11MarkShown(_ index: Int, _ shown: Bool) {
        guard index < r11Commits.count else { return }
        r11Commits[index].shown = shown
    }

    /// Второй слой двойного замера: та же панель, но путь фиксирован на весь клип.
    private func setUpPairLayer() {
        let layer = CAMetalLayer()
        layer.device = device
        layer.pixelFormat = .bgra8Unorm
        layer.framebufferOnly = true
        layer.isOpaque = true
        layer.contentsScale = UIScreen.main.scale
        layer.maximumDrawableCount = 3
        layer.allowsNextDrawableTimeout = true
        // Путь ставится один раз и больше не меняется: переключение этого свойства на живом
        // слое останавливает показ, и экран замирает на последнем кадре (R6b, первый заход).
        layer.presentsWithTransaction = !pairBothNormal
        canvas.layer.addSublayer(layer)
        pairTxLayer = layer
        layoutPairLayer()
        R5Log.write("R6pair: верхняя половина — %@, нижняя — обычный путь; цвет меняется раз "
                    + "в 0,4 с; дрожь %@, опоздание верха %.1f мс",
                    pairBothNormal ? "обычный (контроль)" : "транзакционный",
                    pairJitter ? "вкл" : "выкл", pairLateMs)
    }

    private func layoutPairLayer() {
        guard let layer = pairTxLayer else { return }
        let bounds = view.bounds
        let top = (1 - 0.98) / 2 * bounds.height
        let bottom = (1 - 0.79) / 2 * bounds.height
        let scale = UIScreen.main.scale
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer.frame = CGRect(x: bounds.width * 0.025, y: top,
                             width: bounds.width * 0.95, height: bottom - top)
        layer.drawableSize = CGSize(width: layer.frame.width * scale,
                                    height: layer.frame.height * scale)
        CATransaction.commit()
    }

    /// Шаг двойного замера: обе половины получают новый цвет почти одновременно.
    private func pairStep() {
        guard pairMode else { return }
        pairCycle += 1
        pairRed.toggle()
        let colour = pairRed ? Self.orderTx : Self.orderNormal
        // Нижняя половина — обычный путь на главном слое.
        orderBarLo = 0.60
        orderBarHi = Self.orderBarMid
        orderBarWidth = 1
        orderTintOverride = colour
        orderTransactional = false
        orderFrameTag = "n"
        orderCycle = pairCycle
        // Без флага вспышки полоса не рисуется вовсе: в режиме съёмки она включается касанием,
        // а здесь касания нет — нижнюю половину зажигаем явно.
        cameraFlash = true
        _ = render()
        let normalCommit = orderLastCommit
        let cycle = pairCycle
        let colourName = pairRed ? "red" : "cyan"
        let emitTx = { [weak self] in
            guard let self else { return }
            let txCommit = self.pairTxFrame(colour: colour)
            R5Log.write("R6pair: цикл %d цвет %@ commit normal=%.6f tx=%.6f разница=%.0f мкс",
                        cycle, colourName, normalCommit, txCommit,
                        (txCommit - normalCommit) * 1e6)
        }
        if pairLateMs > 0 {
            DispatchQueue.main.asyncAfter(deadline: .now() + pairLateMs / 1000, execute: emitTx)
        } else {
            emitTx()
        }
        // Период дёргается на случайную долю тика: 0,4 с — ровно 24 тика, и без дрожи кадр
        // каждый раз попадает в одну и ту же точку тика. Тогда разницу путей в один тик нельзя
        // ни увидеть, ни отвергнуть: обе половины всегда внутри одного окна.
        let delay = 0.40 + (pairJitter ? Double.random(in: 0...(1.0 / 60.0)) : 0)
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
            self?.pairStep()
        }
    }

    /// Кадр верхней половины: свой слой, путь задан при создании.
    @discardableResult
    private func pairTxFrame(colour: SIMD4<Float>) -> Double {
        guard let layer = pairTxLayer else { return 0 }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        var transactionOpen = true
        defer { if transactionOpen { CATransaction.commit() } }
        guard let drawable = layer.nextDrawable(), let buffer = queue.makeCommandBuffer() else {
            R5Log.write("R6pair: верхний слой не дал буфер (цикл %d) — половина пропущена", pairCycle)
            return CACurrentMediaTime()
        }
        let cycle = pairCycle
        drawable.addPresentedHandler { presented in
            R5Log.write("R6pair: presented цикл %d %@ t=%.6f",
                        cycle, layer.presentsWithTransaction ? "tx" : "normal",
                        presented.presentedTime)
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(colour.x),
                                                           green: Double(colour.y),
                                                           blue: Double(colour.z), alpha: 1)
        guard let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else {
            return CACurrentMediaTime()
        }
        encoder.endEncoding()
        if layer.presentsWithTransaction {
            buffer.commit()
            buffer.waitUntilScheduled()
            drawable.present()
            let committed = CACurrentMediaTime()
            CATransaction.commit()
            transactionOpen = false
            return committed
        }
        buffer.present(drawable)
        buffer.commit()
        return CACurrentMediaTime()
    }

    /// Двойной кадр: пары уходят непрерывно, пока приложение не закроют. Цикл:
    /// A (один путь) → через Δ B (другой путь) → через 0,2 с белый заголовок, ширина которого
    /// кодирует настоящую Δ этой пары, а половина высоты — какой путь шёл первым → через 0,1 с
    /// следующая пара. Заголовок идёт ПОСЛЕ пары: тогда в нём лежит измеренная по `commit` Δ,
    /// а не заказанная таймеру — таймер врёт на миллисекунды, и эта ошибка иначе попала бы
    /// прямо в ответ.
    private func startOrderCycles() {
        guard orderMode else { return }
        R5Log.write("R6order: старт. Обычный путь — бирюза, транзакционный — красный, заголовок "
                    + "белый; ширина %.2f…%.2f = Δ 0…%.0f мс, верхняя половина полосы — первым "
                    + "шёл транзакционный; путь на клип: %@",
                    Double(Self.orderHeaderMin), Double(Self.orderHeaderMax),
                    Self.orderMaxDeltaMs, orderFixedPath ?? "чередуется")
        orderStep()
    }

    private func orderStep() {
        guard orderMode else { return }
        orderCycle += 1
        orderTxFirst = orderCycle % 2 == 0
        orderBarLo = 0.60
        orderBarHi = 0.98
        orderFrame(colour: orderTxFirst ? Self.orderTx : Self.orderNormal,
                   transactional: orderTxFirst, tag: "a", width: 1)
        let firstCommit = orderLastCommit
        // Δ пары гуляет по всему диапазону 0…30 мс шагом 3,3 мс и повторяется: так на каждое
        // значение приходится одинаковое число пар, а фаза относительно тика компоновщика
        // смещается сама (30 с лишним интервалов панели на цикл). Номер значения идёт шагом 3
        // по кругу из 10, а не подряд: при шаге 1 чётные циклы (транзакционный первым) получали
        // только чётные Δ, нечётные — только нечётные, и два порядка путей никогда не мерялись
        // при одной и той же Δ. Шаг 3 взаимно прост с 10 — за 10 циклов каждая чётность видит
        // все десять значений.
        //
        // Ожидание — занятое, а не `asyncAfter`: таймер главной очереди приходил с опозданием
        // 5–8 мс, и нижняя часть диапазона (0…10 мс) была недоступна вовсе. Цена ожидания —
        // время самого `commit` предыдущего кадра: оно вычитается из заказанной Δ, потому что
        // компоновщик видит кадр в момент `commit`, а не в момент старта `render()`.
        let delta = Self.orderMaxDeltaMs / 1000.0 * Double((orderCycle * 3) % 10) / 9.0
        if orderNoBusy {
            // Проверка причины остановки экрана: занятое ожидание на главной очереди не даёт
            // пройти циклу событий, а смена `presentsWithTransaction` применяется только на
            // коммите транзакции. Таймер врёт на 5–8 мс, но Δ для прибора — измеренная.
            DispatchQueue.main.asyncAfter(deadline: .now() + max(0, delta - orderRenderCost)) {
                [weak self] in self?.orderSecondFrame(firstCommit: firstCommit)
            }
            return
        }
        let target = firstCommit + max(0, delta - orderRenderCost)
        while CACurrentMediaTime() < target {}
        orderSecondFrame(firstCommit: firstCommit)
    }

    /// Второй кадр пары и заголовок: общая часть обоих способов ожидания Δ.
    private func orderSecondFrame(firstCommit: Double) {
        guard orderMode else { return }
        let started = CACurrentMediaTime()
        orderFrame(colour: orderTxFirst ? Self.orderNormal : Self.orderTx,
                   transactional: !orderTxFirst, tag: "b", width: 1)
        orderRenderCost = orderLastCommit - started
        let seenMs = (orderLastCommit - firstCommit) * 1000
        let span = Double(Self.orderHeaderMax - Self.orderHeaderMin)
        let clipped = min(1.0, max(0.0, seenMs / Self.orderMaxDeltaMs))
        let fraction = Double(Self.orderHeaderMin) + span * clipped
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.20) { [weak self] in
            guard let self else { return }
            // Верхняя половина полосы — первым шёл транзакционный кадр, нижняя — обычный.
            if self.orderTxFirst {
                self.orderBarLo = Self.orderBarMid
                self.orderBarHi = 0.98
            } else {
                self.orderBarLo = 0.60
                self.orderBarHi = Self.orderBarMid
            }
            self.orderFrame(colour: Self.orderHeader, transactional: false,
                            tag: "h", width: Float(fraction))
            R5Log.write("R6order: цикл %d заголовок Δ_us_seen=%.0f ширина=%.3f порядок=%@",
                        self.orderCycle, seenMs * 1000, fraction,
                        self.orderTxFirst ? "tx-first" : "tx-second")
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.10) { [weak self] in
                self?.orderStep()
            }
        }
    }

    /// Один кадр двойного замера: цвет, путь и ширина полосы. Между кадрами пары не рисуется
    /// ничего другого — экран не должен мигать лишним, иначе детектор цвета в видео ошибётся.
    private func orderFrame(colour: SIMD4<Float>, transactional: Bool, tag: String, width: Float) {
        guard orderMode else { return }
        orderTintOverride = colour
        orderTransactional = transactional
        orderFrameTag = tag
        orderBarWidth = width
        cameraFlash = true
        _ = render()
    }

    @discardableResult
    private func render() -> Bool {
        // Простой после блокировки: кадр не отдаётся, события копятся до следующего.
        guard CACurrentMediaTime() >= blackoutUntil else {
            if R7.needsStrokeFrame || R7.needsFirstFrame {
                R5Log.write("R7: кадр отложен простоем ещё %.0f мс",
                            (blackoutUntil - CACurrentMediaTime()) * 1000)
            }
            return false
        }
        let layer = canvas.metalLayer
        // R6: в транзакционном режиме содержимое слоя уходит на экран вместе с `CATransaction`,
        // а не следующим тиком компоновщика (CAMetalLayer.h). Транзакция обязана закрыться на
        // каждом выходе, иначе слой останется без изменений.
        //
        // В двойном кадре путь выбирается на каждый кадр пары, а не на всю сессию: оба пути
        // меряются в одном клипе и на одинаковых условиях, поэтому различие клипов и манера
        // человека из замера выпадают. Слой узнаёт о пути до `nextDrawable`.
        let transactional = orderMode ? (orderFixedPath.map { $0 == "tx" } ?? orderTransactional)
                                     : txMode
        if orderMode { layer.presentsWithTransaction = transactional }
        // Каждый кадр двойного замера живёт внутри своей транзакции, даже обычный: смена
        // `presentsWithTransaction` — это изменение свойства слоя, и без явного коммита оно
        // висит в неявной транзакции до конца прохода цикла. В прошлом клипе слой вставал
        // намертво: кадры рисовались и коммитились, а экран не менялся.
        var transactionOpen = transactional || orderMode
        if transactionOpen {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
        }
        defer { if transactionOpen { CATransaction.commit() } }
        // Два времени стадии: до `nextDrawable` и сразу после. Разница — ожидание свободного
        // буфера презентации; она зависит от глубины конвейера системы, а не от нашего кода.
        let tFrame = CACurrentMediaTime()
        guard let drawable = layer.nextDrawable() else {
            // Пустой буфер в двойном кадре — сигнал, что компоновщик перестал забирать кадры:
            // без этой строки экран «замирает», а журнал молчит.
            if orderMode {
                R5Log.write("R6order: буфера нет (цикл %d кадр %@ путь %@) — кадр пропущен",
                            orderCycle, orderFrameTag, transactional ? "tx" : "normal")
            }
            if R7.needsStrokeFrame || R7.needsFirstFrame {
                R5Log.write("R7: буфера нет — nextDrawable пуст")
            }
            return false
        }
        guard let commandBuffer = queue.makeCommandBuffer() else { return false }
        let tDrawable = CACurrentMediaTime()
        // R7: за показом следят только первый кадр и кадр со штрихом; после них обработчики
        // не ставятся вовсе, чтобы не трогать путь кадра в остальных прогонах.
        if R7.needsFirstFrame {
            R7.firstFrameHandlerArmed()
            drawable.addPresentedHandler { presented in R7.framePresented(presented.presentedTime) }
        }
        if R7.needsStrokeFrame {
            R7.strokeHandlerArmed()
            drawable.addPresentedHandler { presented in
                R7.strokePresented(presented.presentedTime, drawableID: presented.drawableID)
            }
        }
        if orderMode {
            // Проверка самого переключения: в обычном пути `presentedTime` приходит, в
            // транзакционном — нет (R5). Если в журнале у кадров `normal` время есть, а у `tx`
            // нет, значит флаг меняется на каждый кадр и оба пути действительно разные.
            let tag = orderFrameTag
            let mode = transactional ? "tx" : "normal"
            let cycle = orderCycle
            drawable.addPresentedHandler { presented in
                R5Log.write("R6order: presented цикл %d %@ %@ t=%.6f",
                            cycle, tag, mode, presented.presentedTime)
            }
        }
        // R4: внутренняя сверка внешнего числа. `presentedTime` нашей полосы — это настоящий
        // механический край, его печатаем против времени последнего сэмпла, ушедшего в кадр.
        if r4Mode {
            r4FramesInFlight += 1
            let strokeNo = r4FrameStroke
            let samples = r4FrameSamples
            let lastT = r4FrameLastT
            // R4d: время кончика, который реально попал в этот кадр. Без хвоста это время
            // последнего доставленного сэмпла, с хвостом — время догадки; воспринимаемая
            // задержка — `t_presented − t_tip`.
            let tipT = drawnTip?.t ?? lastT
            let cellTag = r4Cell
            // Порядковый номер штриха внутри ячейки: номера `strokes.count` после очистки
            // полос начинаются заново, а разбору нужен признак, по которому кадры
            // группируются в штрихи. Потолок — 25: кадр, заказанный после подъёма пера на
            // 25-м штрихе, принадлежит этому штриху, а счётчик закрытых штрихов к этому
            // моменту уже равен 25 (живой прогон 2026-12-05 записал его как штрих 26 и
            // приёмка отказала: штриха 26 не было).
            let strokeOrdinal = min(r4CellStrokes + 1, Self.r4CellSize)
            var index = 0
            if strokeNo > 0 {
                r4PresentedIndex += 1
                index = r4PresentedIndex
            }
            drawable.addPresentedHandler { [weak self] presented in
                self?.r4FramesInFlight = max(0, (self?.r4FramesInFlight ?? 1) - 1)
                guard strokeNo > 0 else { return }
                // Первые кадры после старта приходят без времени (`presentedTime = 0`) —
                // печатать по ним Δ бессмысленно и вредно: получается −81 536 786 мс.
                guard presented.presentedTime > 0 else {
                    R5Log.write("R4: presented кадр %d штрих %d — времени нет", index, strokeNo)
                    return
                }
                R5Log.write("R4: presented кадр %d штрих %d сэмплов %d t_content=%.6f "
                            + "t_presented=%.6f Δ=%.2f ячейка=%@ штрих_ячейки=%d "
                            + "t_tip=%.6f Δ_tip=%.2f",
                            index, strokeNo, samples, lastT, presented.presentedTime,
                            (presented.presentedTime - lastT) * 1000,
                            cellTag, strokeOrdinal, tipT,
                            (presented.presentedTime - tipT) * 1000)
            }
        }
        lastWait = (tDrawable - tFrame) * 1000
        var immediateIndex = 0
        if immediateMode {
            // Время показа нужно на каждый кадр: без него нечем проверить, случается ли
            // «на один интервал раньше». Путь фиксирован, поэтому обработчик не слепнет (R6b).
            immediateFrame += 1
            immediateIndex = immediateFrame
            drawable.addPresentedHandler { presented in
                R5Log.write("R5i: presented кадр %d t=%.6f", immediateIndex, presented.presentedTime)
            }
        }
        // Долгое ожидание буфера — отдельной строкой: по Δ между кадрами не видно, где именно
        // встал цикл, а «экран замер, журнал идёт» надо отличать от «встала главная очередь».
        if orderMode, lastWait > 30 {
            R5Log.write("R6order: nextDrawable ждал %.0f мс (цикл %d кадр %@ путь %@)",
                        lastWait, orderCycle, orderFrameTag, transactional ? "tx" : "normal")
        }
        if !cameraMode, frameMode != .tick, lastWait > 8 {
            blackoutUntil = tDrawable + 2.5 / 60.0
            R5Log.write("R5: кадр %d ждал буфер %.1f мс — простой 2,5 интервала", frameIndex, lastWait)
        }

        let signpostID = Self.signposter.makeSignpostID()
        let encodeInterval = Self.signposter.beginInterval("encode", id: signpostID)

        // R10: что именно ушло в кадр (вызовы, видимые штрихи, вершины) — для строки CSV.
        var r10Stats: R10EncodeStats?
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = Self.placeholderColor

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else { return false }
        encoder.setRenderPipelineState(pipeline)
        // R10: камера — `xy` масштаб, `zw` сдвиг в NDC. Вне R10 передаётся единичная камера:
        // вершины уходят на экран так же, как до R10.
        var camera = SIMD4<Float>(1, 1, 0, 0)
        if let runner = scaleRunner {
            let scale = runner.cameraScale
            camera = SIMD4<Float>(scale, scale, runner.cameraOffset.x, runner.cameraOffset.y)
        }
        encoder.setVertexBytes(&camera, length: MemoryLayout<SIMD4<Float>>.stride, index: 1)
        var tint = orderTintOverride ?? (r4Mode ? Self.r4Ink
                                        : (cameraMode ? Self.cameraTint : Self.defaultTint))
        encoder.setFragmentBytes(&tint, length: MemoryLayout<SIMD4<Float>>.stride, index: 0)
        if minimalFrame {
            // R5e: минимальный кадр. Заголовок `UIUpdateLink.h` называет условием немедленного
            // показа минимальный объём работы в render server, поэтому в этом режиме вместо
            // холста рисуется один маленький прямоугольник и геометрия штриха не пересобирается.
            if let quad = minimalQuad() {
                encoder.setVertexBuffer(quad, offset: 0, index: 0)
                encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
            }
        } else if let runner = scaleRunner {
            // R10: холст не используется — документ, варианты отправки и камера живут в прогоне.
            r10Stats = runner.encode(into: encoder)
        } else {
            for (index, buffer) in strokeBuffers.enumerated() {
                guard let buffer = buffer else { continue }
                encoder.setVertexBuffer(buffer, offset: 0, index: 0)
                encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                       vertexCount: strokeVertexCounts[index])
            }
        }
        // R6: вспышка живёт ровно столько, сколько длится касание, и едет в том же командном
        // буфере: аппарат замера — «в каком кадре приложение выпустило реакцию на касание».
        if cameraMode, cameraFlash, let quad = barQuad() {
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
            if r11Source != nil { r11LastRecord = inFlight }
            frameIndex += 1
            framesInFlight += 1
            LatencyLog.shared.frameSubmitted()
        }
        // R5i: кончик активного штриха живой ячейки. Строка появляется только когда известен
        // `presentedTime` этого буфера: воспринимаемая задержка — это `t_presented − t_content`,
        // и по времени коммита её не получить. Строка пишется на каждый кадр с кончиком, а не
        // только на кадр с новым событием: важно именно то, что видно в каждом показанном кадре.
        var tipRecord: TipRecord?
        if target == .live, current != nil, let tip = drawnTip,
           let cell = LatencyLog.shared.currentCell {
            tipFrame += 1
            let shot = TipRecord(cell: cell.name, stroke: strokes.count,
                                 kind: tip.kind,
                                 mode: tip.tail
                                     ? ["real", "sys", "own", "own_quad"][tip.kind] : "real",
                                 frame: tipFrame, x: tip.x, y: tip.y, tContent: tip.t,
                                 horizon: tip.horizon, speed: tip.speed, accel: tip.accel)
            shot.attach(drawable: drawable)
            tipRecord = shot
        }

        // R10: кадр регистрируется до коммита — обработчики GPU и показа ставятся на этот буфер.
        if let runner = scaleRunner {
            runner.attach(drawable: drawable, commandBuffer: commandBuffer,
                          waitUs: (tDrawable - tFrame) * 1e6)
        }
        // R11: запись о коммите — ДО `present`, иначе обработчик показа на этот буфер не встанет.
        // `новых_вершин` — вершины активного штриха: ноль значит, что кадр не несёт нового
        // содержимого (тот самый кадр, который схема B не выпускает), даже если на экране
        // остаётся геометрия прошлых штрихов.
        if r11Source != nil {
            r11FrameNo += 1
            if lastCommitCycle != uiCycle { cycleCommits = 0 }
            cycleCommits += 1
            lastCommitCycle = uiCycle
            r11LastFrameAt = CACurrentMediaTime()
            r11Commits.append(R11Commit(frame: r11FrameNo,
                                        verts: strokeVertexCounts.reduce(0, +),
                                        newVerts: strokeVertexCounts.last ?? 0,
                                        events: events.count, cycle: uiCycle, ordinal: cycleCommits,
                                        reason: r11Reason, shown: false))
            let index = r11Commits.count - 1
            drawable.addPresentedHandler { [weak self] presented in
                let shown = presented.presentedTime > 0
                DispatchQueue.main.async { self?.r11MarkShown(index, shown) }
            }
            // Причина относится к одному кадру: следующий кадр объявит свою.
            r11Reason = "прочее"
        }
        Self.signposter.endInterval("encode", encodeInterval)
        if transactional {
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
        let committedAt = CACurrentMediaTime()
        // R10: `кодирование` — от `nextDrawable` до `commit()`; `gpu` придёт из обработчика.
        if let runner = scaleRunner, let stats = r10Stats {
            runner.frameCommitted(encodeUs: (committedAt - tDrawable) * 1e6, stats: stats)
        }
        if immediateMode {
            // Отсечка и оценка момента показа — из UI-обновления: по ним видно, попал ли кадр
            // в своё окно или ушёл следующим (R6b: коммит→показ ровно два уровня, 20 и 33 мс).
            R5Log.write("R5i: кадр %d t0=%.6f commit=%.6f deadline=%.6f est=%.6f expected=%d "
                        + "lowlat=%d фаза=%@ запас=%.2f",
                        immediateIndex, events.first?.t0 ?? 0, committedAt,
                        lastDeadline, lastEstimate, lastExpected ? 1 : 0,
                        lastLowLatencyPhase ? 1 : 0, renderedInPhase,
                        (lastDeadline - committedAt) * 1000)
        }
        if orderMode {
            let seen = (committedAt - orderPreviousCommit) * 1e6
            orderPreviousCommit = committedAt
            orderLastCommit = committedAt
            if !pairMode {
                R5Log.write("R6order: цикл %d кадр %@ путь %@ Δ_us_seen=%.0f",
                            orderCycle, orderFrameTag, transactional ? "tx" : "normal", seen)
            }
        }
        Self.signposter.emitEvent("submitted", id: signpostID)
        record?.submitted(at: committedAt)
        tipRecord?.submitted(at: committedAt)
        // Обещанный кадр выпущен — долг снят. Без этой строки `needsFrame`, поднятый «буфер
        // занят» (`requestFrame`, `r11Tick`), оставался поднятым навсегда: `onFramePresented`
        // на каждом показе видел долг и выпускал ещё один кадр без события. Проверка V2 нашла
        // это в R11 (50/52/39 коммитов без события) — чиним в корне, для всех схем сразу.
        needsFrame = false
        return true
    }

    /// Полоса-вспышка нужной ширины: полная — общий буфер, заголовок двойного кадра — свой,
    /// потому что шириной кодируется Δ пары (см. `startOrderCycles`).
    /// R5e: маленький прямоугольник в центре — весь кадр минимального режима.
    private func minimalQuad() -> MTLBuffer? {
        let corners: [SIMD4<Float>] = [
            SIMD4<Float>(-0.03, -0.03, 1, 1), SIMD4<Float>(-0.03, 0.03, 1, 1),
            SIMD4<Float>( 0.03, -0.03, 1, 1), SIMD4<Float>( 0.03, 0.03, 1, 1),
        ]
        return device.makeBuffer(bytes: corners, length: MemoryLayout<SIMD4<Float>>.stride * 4,
                                 options: .storageModeShared)
    }

    private func barQuad() -> MTLBuffer? {
        guard orderMode, orderBarWidth < 0.999 || orderBarLo != 0.60 || orderBarHi != 0.98
        else { return flashQuad }
        let s = 0.95 * orderBarWidth
        let corners: [SIMD4<Float>] = [
            SIMD4<Float>(-s, orderBarLo, 1, 1), SIMD4<Float>(-s, orderBarHi, 1, 1),
            SIMD4<Float>( s, orderBarLo, 1, 1), SIMD4<Float>( s, orderBarHi, 1, 1),
        ]
        return device.makeBuffer(bytes: corners, length: MemoryLayout<SIMD4<Float>>.stride * 4,
                                 options: .storageModeShared)
    }
}

// MARK: - R7: старт и память

extension ViewController {
    /// R7: штрих первого кадра — тот же путь, что живой ввод: `strokes` → `geometryBuffer` → буфер.
    /// Штрих не идёт через `UITouch`: человека в прогоне нет, и число — нижняя граница
    /// «коснулся сразу» (без доставки ввода и реакции человека, оговорено в run-файле).
    fileprivate func r7AddDemoStroke() {
        let size = canvas.bounds.size
        guard size.width > 1, size.height > 1 else { return }
        let samples = (0..<R7.memorySamples).map { index -> TouchSample in
            let p = Double(index) / Double(R7.memorySamples - 1)
            return TouchSample(x: Float(size.width * (0.2 + 0.6 * p)),
                               y: Float(size.height * (0.5 + 0.25 * sin(p * 6))),
                               pressure: 0.5,
                               t: CACurrentMediaTime())
        }
        strokes.append(Stroke(kind: Dump.kindPencil, samples: samples,
                              delivered: UInt32(samples.count), predicted: 0))
        strokeBuffers.append(nil)
        strokeVertexCounts.append(0)
        rebuildLastStroke()
        needsFrame = true
        R7.armStrokeFrame()
        // Кадр рисует тик `CADisplayLink` (`onFrame`), как и первый кадр приложения: кадр,
        // нарисованный прямо из главной очереди, компоновщик пропускал (`presentedTime` = 0).
        R5Log.write("R7: штрих вставлен (%d сэмплов), просим кадр", samples.count)
    }

    /// R7: память документа. Строим пачками по 500 на главной очереди: 50 000 штрихов одним
    /// куском держали бы поток секунды и мешали бы сторожу и снимку экрана.
    fileprivate func r7RunMemoryTest() {
        let target = R7.memoryStrokes
        let samplesPerStroke = R7.memorySamples
        let size = canvas.bounds.size
        guard target > 0, size.width > 1, size.height > 1 else {
            R5Log.write("R7: память — нет размера канвы, тест не запущен")
            return
        }
        let before = R7.footprintKB()
        let started = CACurrentMediaTime()
        var built = 0
        func chunk() {
            let end = min(built + 500, target)
            while built < end {
                let samples = (0..<samplesPerStroke).map { index -> TouchSample in
                    let p = Double(index) / Double(samplesPerStroke - 1)
                    let x = Double(built % 100) / 100.0 * 0.8 + 0.1 + 0.002 * p
                    let y = 0.5 + 0.3 * sin(p * 6 + Double(built % 10) * 0.3)
                    return TouchSample(x: Float(size.width * x),
                                       y: Float(size.height * y),
                                       pressure: 0.5,
                                       t: Double(built) + p)
                }
                if let entry = geometryBuffer(samples: samples) {
                    strokes.append(Stroke(kind: Dump.kindPencil, samples: samples,
                                          delivered: UInt32(samples.count), predicted: 0))
                    strokeBuffers.append(entry.buffer)
                    strokeVertexCounts.append(entry.count)
                }
                built += 1
            }
            if built < target {
                DispatchQueue.main.async { chunk() }
                return
            }
            let elapsed = (CACurrentMediaTime() - started) * 1000
            let after = R7.footprintKB()
            R7.writeMemoryRow(strokes: target, samples: samplesPerStroke, buildMs: elapsed,
                              beforeKB: before, afterKB: after)
            R5Log.write("R7: память, %d штрихов за %.0f мс, footprint %.1f → %.1f МБ, "
                        + "%.0f байт на штрих",
                        target, elapsed, before / 1024, after / 1024,
                        (after - before) * 1024 / Double(target))
        }
        R5Log.write("R7: память, цель %d штрихов по %d сэмплов, footprint до %.1f МБ",
                    target, samplesPerStroke, before / 1024)
        chunk()
    }
}

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // R7: до окна — момент старта процесса и разбор режимов; иначе pre-main не измерить.
        // Окно создаёт SceneDelegate: с SDK 27 UIKit требует жизненного цикла сцены
        // (без манифеста сцены приложение падает при запуске — крэшлог R4b 2026-12-05).
        R7.begin()
        return true
    }

    func applicationDidBecomeActive(_ application: UIApplication) {
        R7.becameActive()
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession,
               options connectionOptions: UIScene.ConnectionOptions) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = ViewController()
        window.makeKeyAndVisible()
        self.window = window
    }
}
