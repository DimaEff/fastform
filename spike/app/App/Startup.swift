import Darwin
import Foundation
import QuartzCore

// R7: старт и память (`runs/R7-startup.md`).
//
// Холодный старт — от exec процесса (`p_starttime` через sysctl) до первого кадра с настоящим
// `presentedTime`. Две шкалы: старт процесса в стенных часах, `presentedTime` — в шкале
// `CACurrentMediaTime()`. Смещение между ними снимается один раз в `didFinishLaunching`;
// оба счётчика идут с одной частотой, поэтому смещение за время запуска не меняется.
//
// Память — `phys_footprint` из `task_vm_info`: это число, по которому система решает про jetsam,
// а не `resident_size`, который считает и разделяемые страницы.
enum R7 {
    /// Режим `-r7-auto`: после первого кадра вставить штрих тем же путём, что живой ввод.
    private(set) static var autoMode = false
    /// Режим `-r7-memory N`: построить N штрихов по `memorySamples` сэмплов и записать память.
    private(set) static var memoryStrokes = 0
    /// Отладка `-r7-stroke-delay-ms N`: вставить штрих не сразу после первого кадра, а через N мс.
    /// Нужен, чтобы отличить «кадры не показываются до конца анимации запуска» от «не показываются
    /// вообще»: с задержкой штрих попадает уже в спокойный экран.
    private(set) static var strokeDelayMs = 0
    static let memorySamples = 64

    static var mode: Bool { autoMode || memoryStrokes > 0 }

    private static var processStart = 0.0
    private static var wallOffset = 0.0
    private static var launchNumber = 1
    private static var didFinishMs = -1.0
    private static var viewDidLoadMs = -1.0
    private static var wasmMs = -1.0
    private static var firstFrameMs = -1.0
    private static var activeMs = -1.0
    private static var firstStrokeMs = -1.0
    private static var firstFrameSeen = false
    private static var firstHandlers = 0
    private static var firstSkips = 0
    private static var strokeFrameArmed = false
    private static var strokeFrameSeen = false
    private static var strokeHandlers = 0
    private static var strokeAttempts = 0
    private static let strokeAttemptsMax = 5
    /// Что сделать на первом показанном кадре: вставить штрих и попросить следующий кадр.
    static var onFirstFrame: (() -> Void)?

    private static let startupHeader =
        "запуск,pre_main_мс,viewDidLoad_мс,wasm_мс,первый_кадр_мс,активно_мс,первый_штрих_мс,"
        + "footprint_кб"
    private static let memoryHeader =
        "запуск,штрихов,сэмплов_на_штрих,построение_мс,footprint_до_кб,footprint_после_кб,"
        + "рост_кб,байт_на_штрих"

    private static var dir: URL { LatencyLog.fileURL.deletingLastPathComponent() }
    static var startupURL: URL { dir.appendingPathComponent("r7-startup.csv") }
    static var memoryURL: URL { dir.appendingPathComponent("r7-memory.csv") }

    // MARK: - Запуск

    static func reset() {
        try? FileManager.default.removeItem(at: startupURL)
        try? FileManager.default.removeItem(at: memoryURL)
    }

    /// Вызывается первой строкой `didFinishLaunching`, до создания окна.
    static func begin() {
        let args = ProcessInfo.processInfo.arguments
        if args.contains("-r7-reset") { reset() }
        // Отдельный сброс памяти: стартовые строки первого этапа должны пережить второй.
        if args.contains("-r7-reset-memory") { try? FileManager.default.removeItem(at: memoryURL) }
        autoMode = args.contains("-r7-auto")
        if let index = args.firstIndex(of: "-r7-memory"), index + 1 < args.count {
            memoryStrokes = max(0, Int(args[index + 1]) ?? 0)
        }
        if let index = args.firstIndex(of: "-r7-stroke-delay-ms"), index + 1 < args.count {
            strokeDelayMs = max(0, Int(args[index + 1]) ?? 0)
        }
        processStart = processStartTime()
        let wall = wallClock()
        wallOffset = wall - CACurrentMediaTime()
        didFinishMs = (wall - processStart) * 1000
        launchNumber = dataLines(startupURL) + 1
        R5Log.write("R7: запуск %d, процесс стартовал %.3f с назад, pre-main %.1f мс, "
                    + "авто %@, память %d",
                    launchNumber, wall - processStart, didFinishMs,
                    autoMode ? "да" : "нет", memoryStrokes)
    }

    /// Вид в окне: до этого момента показывать нечего.
    static func viewDidAppear() {
        guard mode else { return }
        R5Log.write("R7: viewDidAppear %.1f мс от старта", (wallClock() - processStart) * 1000)
    }

    /// Приложение активно. Кадры, показанные до этого момента, компоновщик вправе пропустить —
    /// поэтому это число нужно рядом с «первым кадром»: разница объясняет пачку пропусков.
    static func becameActive() {
        guard mode else { return }
        activeMs = (wallClock() - processStart) * 1000
        R5Log.write("R7: приложение активно %.1f мс от старта", activeMs)
    }

    /// Конец `viewDidLoad`: здесь уже загружен wasm-модуль.
    static func viewDidLoad(wasmMs: Double) {
        guard mode else { return }
        self.wasmMs = wasmMs
        viewDidLoadMs = (wallClock() - processStart) * 1000
        R5Log.write("R7: viewDidLoad %.1f мс от старта, wasm %.1f мс", viewDidLoadMs, wasmMs)
    }

    // MARK: - Кадры

    /// Нужно ли повесить обработчик на этот кадр: первый кадр ещё не виден.
    static var needsFirstFrame: Bool { mode && !firstFrameSeen }

    /// Нужно ли повесить обработчик на кадр со штрихом.
    static var needsStrokeFrame: Bool { autoMode && strokeFrameArmed && !strokeFrameSeen }

    /// Счётчики попыток первого кадра: без них «кадр пропущен» и «кадр не рисовался» в журнале
    /// выглядят одинаково — тишиной.
    static func firstFrameHandlerArmed() {
        firstHandlers += 1
        if firstHandlers <= 3 || firstHandlers % 20 == 0 {
            R5Log.write("R7: обработчик первого кадра поставлен (раз %d)", firstHandlers)
        }
    }

    /// Вызывать из `addPresentedHandler`. `presentedTime` — в шкале `CACurrentMediaTime()`;
    /// ноль означает «кадр не показан, а пропущен» (`MTLDrawable.h`), такой не считается.
    /// Кадр пришёл без времени (пропущен): попросить ещё. Без этого приложение рисует один кадр
    /// и останавливается, а пока оно не активно, компоновщик этот кадр пропускает — замер пропадал
    /// в 9 запусках из 10 (первый прогон R7).
    static var onFirstFrameMissing: (() -> Void)?

    static func framePresented(_ presentedTime: Double) {
        guard needsFirstFrame else { return }
        guard presentedTime > 0 else {
            firstSkips += 1
            if firstSkips <= 3 || firstSkips % 20 == 0 {
                R5Log.write("R7: первый кадр пропущен (t=0), раз %d", firstSkips)
            }
            let action = onFirstFrameMissing
            DispatchQueue.main.async { action?() }
            return
        }
        firstFrameSeen = true
        firstFrameMs = (presentedTime + wallOffset - processStart) * 1000
        R5Log.write("R7: первый кадр %.1f мс от старта процесса", firstFrameMs)
        if autoMode {
            // `addPresentedHandler` вызывается не на главном потоке: вставка штриха и просьба
            // кадра — только из главной очереди, иначе Metal/UIKit падают (первый заход R7).
            let action = onFirstFrame
            let delay = Double(strokeDelayMs) / 1000.0
            if delay > 0 {
                DispatchQueue.main.asyncAfter(deadline: .now() + delay) { action?() }
            } else {
                DispatchQueue.main.async { action?() }
            }
        }
    }

    /// Штрих вставлен, следующий кадр — тот, в котором он виден.
    static func armStrokeFrame() {
        strokeFrameArmed = true
        strokeAttempts = 0
        scheduleStrokeWatchdog()
    }

    /// Вызывается из `render()` при постановке обработчика: счётчик попыток должен быть в журнале,
    /// иначе «обработчик не позвали» и «обработчик позвали с нулём» не отличить.
    static func strokeHandlerArmed() {
        strokeHandlers += 1
        R5Log.write("R7: обработчик кадра со штрихом поставлен (раз %d)", strokeHandlers)
    }

    /// Что сделать, если кадр со штрихом не показан: попросить ещё кадр, не трогая штрих.
    /// Вызывается на главной очереди.
    static var onStrokeFrameMissing: (() -> Void)?

    /// Сторож: в `guarded` новых кадров без просьбы не будет, поэтому «обработчик не позвали»
    /// иначе выглядит как тишина в журнале. Каждую секунду просим ещё кадр, не больше пяти раз.
    private static func scheduleStrokeWatchdog() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
            guard needsStrokeFrame else { return }
            strokeAttempts += 1
            R5Log.write("R7: кадра со штрихом нет за 1 с (попытка %d)", strokeAttempts)
            guard strokeAttempts < strokeAttemptsMax else {
                R5Log.write("R7: первый штрих не измерен — за %d попыток кадр не показан",
                            strokeAttemptsMax)
                return
            }
            onStrokeFrameMissing?()
            scheduleStrokeWatchdog()
        }
    }

    /// `presentedTime` ноль по заголовку `MTLDrawable.h` значит «кадр не показан, а пропущен» —
    /// такой кадр не измерение, даже если обработчик позвали.
    static func strokePresented(_ presentedTime: Double, drawableID: Int) {
        R5Log.write("R7: presented кадра со штрихом id=%d t=%.6f", drawableID, presentedTime)
        guard needsStrokeFrame else { return }
        guard presentedTime > 0 else {
            // Время не пришло: в `guarded` новых кадров без просьбы не будет, а строка без
            // `presentedTime` — не измерение. Просим ещё кадр; штрих не пересобирается.
            let action = onStrokeFrameMissing
            DispatchQueue.main.async { action?() }
            return
        }
        strokeFrameSeen = true
        firstStrokeMs = (presentedTime + wallOffset - processStart) * 1000
        R5Log.write("R7: первый штрих %.1f мс от старта процесса", firstStrokeMs)
        writeStartupRow()
    }

    private static func writeStartupRow() {
        let row = String(format: "%d,%.1f,%.1f,%.1f,%.1f,%.1f,%.1f,%.1f",
                         launchNumber, didFinishMs, viewDidLoadMs, wasmMs,
                         firstFrameMs, activeMs, firstStrokeMs, footprintKB())
        append(startupURL, header: startupHeader, row: row)
    }

    // MARK: - Память

    /// `phys_footprint` процесса, КиБ. −1 — система не ответила.
    static func footprintKB() -> Double {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { ints in
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), ints, &count)
            }
        }
        guard result == KERN_SUCCESS else { return -1 }
        return Double(info.phys_footprint) / 1024.0
    }

    static func writeMemoryRow(strokes: Int, samples: Int, buildMs: Double,
                               beforeKB: Double, afterKB: Double) {
        let growth = afterKB - beforeKB
        let perStroke = strokes > 0 ? growth * 1024.0 / Double(strokes) : 0
        let row = String(format: "%d,%d,%d,%.1f,%.1f,%.1f,%.1f,%.1f",
                         dataLines(memoryURL) + 1, strokes, samples, buildMs, beforeKB, afterKB,
                         growth, perStroke)
        append(memoryURL, header: memoryHeader, row: row)
    }

    // MARK: - Часы и файлы

    private static func wallClock() -> Double {
        var ts = timespec()
        clock_gettime(CLOCK_REALTIME, &ts)
        return Double(ts.tv_sec) + Double(ts.tv_nsec) / 1_000_000_000
    }

    /// Момент exec процесса, стенные часы. Ноль — sysctl не ответил (тогда старт не считается).
    private static func processStartTime() -> Double {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        let result = sysctl(&mib, u_int(mib.count), &info, &size, nil, 0)
        guard result == 0 else { return 0 }
        let tv = info.kp_proc.p_starttime
        return Double(tv.tv_sec) + Double(tv.tv_usec) / 1_000_000
    }

    private static func dataLines(_ url: URL) -> Int {
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return 0 }
        return max(0, text.split(separator: "\n", omittingEmptySubsequences: true).count - 1)
    }

    private static func append(_ url: URL, header: String, row: String) {
        let payload: String
        if FileManager.default.fileExists(atPath: url.path) {
            payload = row + "\n"
        } else {
            payload = header + "\n" + row + "\n"
        }
        guard let handle = try? FileHandle(forWritingTo: url) else {
            try? payload.write(to: url, atomically: true, encoding: .utf8)
            return
        }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: Data(payload.utf8))
    }
}
