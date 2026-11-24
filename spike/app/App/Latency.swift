import Foundation
import QuartzCore

// R5: оснастка задержки. Три времени на событие:
//   t0 — `UITouch.timestamp` (момент события в системе), в replay — запланированный момент выдачи;
//   t_submit — сразу после `commit` командного буфера (наш конвейер закончил кадр);
//   t1 — `presentedTime` из `addPresentedHandler` (кадр показан).
// Задержка = t1 − t0. Стадии: t0→t_proc (доставка), t_proc→t_submit (наш конвейер),
// t_submit→t1 (презентация). Смешивать их в одно число нельзя — это разные виновники.

/// Одна ячейка измерения: источник × путь × состояние.
struct Cell {
    enum Source: String { case live, replay }
    var source: Source
    var path: GeometryPath
    /// `cold` — первые 180 с после запуска, `warm` — после прогрева.
    var state: String

    var name: String { "\(source.rawValue)_\(path.rawValue)_\(state)" }
}

/// Событие, которое ждёт своего кадра.
struct PendingEvent {
    var t0: Double
    var tProc: Double
    var samples: Int
    var stroke: Int
}

/// Итог ячейки — то, что печатается в консоль и пишется в CSV.
struct CellSummary {
    var cell: Cell
    var events: Int
    var frames: Int
    var presented: Int
    var dropped: Int
    var p50: Double
    var p95: Double
    var p99: Double
    var max: Double
    /// `t_proc → t_submit` целиком: включает и нашу работу, и ожидание буфера.
    var cpuP95: Double
    /// `t_drawable → t_submit`: только наша работа (геометрия, кодирование, commit).
    var workP95: Double
    /// `t_frame → t_drawable`: ожидание свободного буфера презентации. Это не наш код.
    var waitP95: Double
    var gpuP95: Double
}

/// Журнал сессии: то же, что `NSLog`, но ещё и в файл. Консоль через `devicectl` не сохраняется,
/// а файл забирается командой `make latency` и остаётся в отчёте.
enum R5Log {
    private static let queue = DispatchQueue(label: "dev.fastform.r5log")
    private static var fileURL: URL { LatencyLog.fileURL.deletingLastPathComponent()
        .appendingPathComponent("session.log") }

    static func write(_ format: String, _ args: CVarArg...) {
        let message = String(format: format, arguments: args)
        NSLog("%@", message)
        queue.async {
            let url = fileURL
            let line = "\(message)\n"
            if !FileManager.default.fileExists(atPath: url.path) {
                try? line.write(to: url, atomically: true, encoding: .utf8)
                return
            }
            guard let handle = try? FileHandle(forWritingTo: url) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(line.utf8))
        }
    }

    /// Пачка строк только в файл: диагностика кадров пишется тысячами строк на ячейку, и звать
    /// ради каждой `NSLog` — значит мерить собственную запись в консоль.
    static func dump(_ lines: [String]) {
        guard !lines.isEmpty else { return }
        let payload = lines.map { $0 + "\n" }.joined()
        queue.async {
            let url = fileURL
            if !FileManager.default.fileExists(atPath: url.path) {
                try? payload.write(to: url, atomically: true, encoding: .utf8)
                return
            }
            guard let handle = try? FileHandle(forWritingTo: url) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(payload.utf8))
        }
    }

    static func reset() {
        try? FileManager.default.removeItem(at: fileURL)
    }
}

func percentile(_ sorted: [Double], _ p: Double) -> Double {
    guard !sorted.isEmpty else { return .nan }
    let index = Int((Double(sorted.count) * p).rounded(.up)) - 1
    return sorted[max(0, min(index, sorted.count - 1))]
}

/// Одна строка диагностики кадра. Все времена в миллисекундах, путь кадра — от `commit`
/// до `presentedTime`.
struct FrameDiag {
    var frameIndex: Int
    var wait: Double
    var work: Double
    var present: Double
    var events: Int
    var gpuMs: Double

    var line: String {
        String(format: "frame %d wait=%.2f work=%.2f present=%.2f events=%d gpu=%.2f",
               frameIndex, wait, work, present, events, gpuMs)
    }
}

/// Кадр в полёте: ждёт `presentedTime` и GPU-время, потом пишет строки своего события.
final class FrameRecord {
    private let lock = NSLock()
    private let events: [PendingEvent]
    private let cell: Cell
    private let frameIndex: Int
    /// Начало работы над кадром — до `nextDrawable`.
    private let frameAt: Double
    /// Момент, когда `nextDrawable` вернул буфер. `drawableAt - frameAt` — ожидание свободного
    /// буфера (плата за глубину конвейера презентации), а не наша работа.
    private let drawableAt: Double
    private var submittedAt: Double?
    private var presentedAt: Double?
    private var gpuMs: Double?
    private var emitted = false
    /// Вызывается на главной очереди после того, как строки кадра записаны.
    var onEmit: (() -> Void)?
    /// Диагностика кадра — одна строка в `session.log`. Нужна, чтобы видеть гистограмму ожидания
    /// буфера по кадрам, а не только p95 по событиям: ожидание живёт на кадре, а не на событии.
    var onDiagnostics: ((FrameDiag) -> Void)?
    /// Вызывается на главной очереди, когда кадр показан: в этот момент буфер уже свободен.
    var onPresented: (() -> Void)?

    init(events: [PendingEvent], cell: Cell, frameIndex: Int, frameAt: Double, drawableAt: Double) {
        self.events = events
        self.cell = cell
        self.frameIndex = frameIndex
        self.frameAt = frameAt
        self.drawableAt = drawableAt
    }

    /// Регистрирует оба обработчика. Вызывать до `present` — иначе `presentedTime` не придёт.
    func attach(drawable: CAMetalDrawable, commandBuffer: MTLCommandBuffer) {
        drawable.addPresentedHandler { [self] presented in
            let t = presented.presentedTime
            lock.lock()
            let lost = t <= 0 && !emitted
            if lost { emitted = true } else { presentedAt = t }
            let gpu = gpuMs ?? -1
            let work = submittedAt.map { ($0 - drawableAt) * 1000 } ?? 0
            lock.unlock()
            if lost {
                // presentedTime == 0 — кадр не показан (потерян). Строк у него нет, но кадр
                // обязан закрыться, иначе счётчик кадров в полёте не вернётся к нулю.
                LatencyLog.shared.frameDropped()
                DispatchQueue.main.async { [self] in
                    onDiagnostics?(FrameDiag(frameIndex: frameIndex,
                                             wait: (drawableAt - frameAt) * 1000,
                                             work: work,
                                             present: 0,
                                             events: events.count,
                                             gpuMs: gpu))
                    onEmit?()
                }
                return
            }
            DispatchQueue.main.async { [self] in onPresented?() }
            tryEmit()
        }
        commandBuffer.addCompletedHandler { [self] buffer in
            let start = buffer.gpuStartTime
            let end = buffer.gpuEndTime
            lock.lock()
            gpuMs = end > start ? (end - start) * 1000 : nil
            lock.unlock()
            tryEmit()
        }
    }

    func submitted(at time: Double) {
        lock.lock()
        submittedAt = time
        lock.unlock()
        tryEmit()
    }

    /// Состояние кадра строкой — для сторожа R11: когда кадр «в полёте» не закрывается, нужно
    /// видеть, чего именно ему не хватает — показа, GPU или собственно `submitted`.
    func state() -> String {
        lock.lock()
        defer { lock.unlock() }
        return String(format: "кадр %d submitted=%@ presented=%@ gpu=%@ emitted=%@",
                      frameIndex, submittedAt != nil ? "да" : "нет",
                      presentedAt != nil ? "да" : "нет",
                      gpuMs != nil ? "да" : "нет", emitted ? "да" : "нет")
    }

    private func tryEmit() {
        // GPU-время не обязательное: если его нет (сборка без Metal-таймингов), строка всё равно
        // должна попасть в CSV, иначе ячейка «зависает» и число событий перестаёт расти.
        lock.lock()
        guard !emitted, let submit = submittedAt, let presented = presentedAt else {
            lock.unlock()
            return
        }
        let gpu = gpuMs ?? -1
        emitted = true
        lock.unlock()

        let diag = FrameDiag(frameIndex: frameIndex,
                             wait: (drawableAt - frameAt) * 1000,
                             work: (submit - drawableAt) * 1000,
                             present: (presented - submit) * 1000,
                             events: events.count,
                             gpuMs: gpu)

        for event in events {
            LatencyLog.shared.append(
                cell: cell,
                event: event,
                tFrame: frameAt,
                tDrawable: drawableAt,
                tSubmit: submit,
                tPresented: presented,
                gpuMs: gpu,
                frame: frameIndex
            )
        }
        LatencyLog.shared.framePresented(cell: cell)
        DispatchQueue.main.async { [self] in
            onDiagnostics?(diag)
            onEmit?()
        }
    }
}

/// Приёмник строк. Пишет CSV по завершении ячейки, чтобы обрыв сессии не съел уже снятое.
final class LatencyLog {
    static let shared = LatencyLog()

    private let queue = DispatchQueue(label: "dev.fastform.latency")
    private var rows: [String] = []
    private var samples: [(latency: Double, cpu: Double, work: Double, wait: Double, gpu: Double)]
        = []
    private var cell: Cell?
    private var eventIndex = 0
    private var framesSubmitted = 0
    private var framesPresented = 0
    private var framesDropped = 0
    private var loggedGpuAvailability = false

    static let header =
        "cell,path,source,state,event,stroke,samples,latency_ms,t0_us,t_proc_us,t_frame_us,"
        + "t_drawable_us,t_submit_us,t_presented_us,cpu_ms,gpu_ms,frame\n"

    static var fileURL: URL {
        let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let dir = documents.appendingPathComponent("spike", isDirectory: true)
        if !FileManager.default.fileExists(atPath: dir.path) {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        return dir.appendingPathComponent("latency.csv")
    }

    var currentCell: Cell? { queue.sync { cell } }
    var currentEvents: Int { queue.sync { eventIndex } }

    func begin(_ cell: Cell) {
        queue.sync {
            self.cell = cell
            rows.removeAll(keepingCapacity: true)
            samples.removeAll(keepingCapacity: true)
            eventIndex = 0
            framesSubmitted = 0
            framesPresented = 0
            framesDropped = 0
        }
    }

    func frameSubmitted() {
        queue.sync { if cell != nil { framesSubmitted += 1 } }
    }

    func framePresented(cell: Cell) {
        queue.sync { if self.cell?.name == cell.name { framesPresented += 1 } }
    }

    func frameDropped() {
        queue.sync { if cell != nil { framesDropped += 1 } }
    }

    func append(cell: Cell, event: PendingEvent, tFrame: Double, tDrawable: Double,
                tSubmit: Double, tPresented: Double, gpuMs: Double, frame: Int) {
        queue.sync {
            guard let active = self.cell, active.name == cell.name else { return }
            eventIndex += 1
            let latency = (tPresented - event.t0) * 1000
            let cpu = (tSubmit - event.tProc) * 1000
            let work = (tSubmit - tDrawable) * 1000
            let wait = (tDrawable - tFrame) * 1000
            samples.append((latency, cpu, work, wait, gpuMs))
            if !loggedGpuAvailability {
                loggedGpuAvailability = true
                if gpuMs >= 0 {
                    R5Log.write("R5: GPU-время кадра доступно: %.3f мс", gpuMs)
                } else {
                    R5Log.write("R5: GPU-время кадра НЕдоступно (gpuStartTime/gpuEndTime = 0) — "
                                + "бюджет кадра считается только по CPU")
                }
            }
            rows.append(String(
                format: "%@,%@,%@,%@,%d,%d,%d,%.3f,%.0f,%.0f,%.0f,%.0f,%.0f,%.0f,%.3f,%.3f,%d\n",
                cell.name, cell.path.rawValue, cell.source.rawValue, cell.state,
                eventIndex, event.stroke, event.samples,
                latency, event.t0 * 1e6, event.tProc * 1e6, tFrame * 1e6, tDrawable * 1e6,
                tSubmit * 1e6, tPresented * 1e6, cpu, gpuMs, frame
            ))
        }
    }

    /// Закрывает ячейку: дописывает строки в файл и возвращает сводку для консоли.
    @discardableResult
    func end() -> CellSummary? {
        queue.sync { () -> CellSummary? in
            guard let active = cell else { return nil }
            let written = rows
            let captured = samples
            let frames = framesSubmitted
            let presented = framesPresented
            let dropped = framesDropped
            cell = nil
            rows.removeAll(keepingCapacity: true)
            samples.removeAll(keepingCapacity: true)
            eventIndex = 0
            framesSubmitted = 0
            framesPresented = 0
            framesDropped = 0

            if !written.isEmpty { Self.appendToFile(written) }

            let latencies = captured.map(\.latency).sorted()
            let cpus = captured.map(\.cpu).sorted()
            let works = captured.map(\.work).sorted()
            let waits = captured.map(\.wait).sorted()
            let gpus = captured.map(\.gpu).sorted()
            return CellSummary(
                cell: active,
                events: captured.count,
                frames: frames,
                presented: presented,
                dropped: dropped,
                p50: percentile(latencies, 0.50),
                p95: percentile(latencies, 0.95),
                p99: percentile(latencies, 0.99),
                max: latencies.last ?? .nan,
                cpuP95: percentile(cpus, 0.95),
                workP95: percentile(works, 0.95),
                waitP95: percentile(waits, 0.95),
                gpuP95: percentile(gpus, 0.95)
            )
        }
    }

    private static func appendToFile(_ rows: [String]) {
        let url = fileURL
        let text = rows.joined()
        if !FileManager.default.fileExists(atPath: url.path) {
            try? (header + text).write(to: url, atomically: true, encoding: .utf8)
            return
        }
        guard let handle = try? FileHandle(forWritingTo: url) else { return }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: Data(text.utf8))
    }

    /// Полная очистка файла — перед сессией, чтобы ячейки не смешивались с прошлыми.
    static func resetFile() {
        try? FileManager.default.removeItem(at: fileURL)
    }
}

/// R5i: кончик штриха, нарисованный в кадре. Ждёт `presentedTime` того буфера, в котором он ушёл,
/// и только потом пишет свою строку: воспринимаемая задержка — это `t_presented − t_content`,
/// и без времени показа её не измерить. Точка берётся та, из которой реально построена геометрия:
/// предсказанная (`pred`) или последний доставленный сэмпл (`real`).
final class TipRecord {
    private let lock = NSLock()
    private let cell: String
    private let stroke: Int
    /// Вид кончика: 0 — по доставленному сэмплу, 1 — по системной догадке, 2 — по своему
    /// линейному предсказанию, 3 — по своему с ускорением. По этому полю строки делятся на
    /// выборки (R5i: 0/1, R5j: 0/1/2, R5k: 0/1/2/3).
    private let kind: Int
    private let mode: String
    private let frame: Int
    private let x: Double
    private let y: Double
    /// Время сэмпла, к которому относится нарисованный кончик.
    private let tContent: Double
    /// R5k: что посчитало своё предсказание в этом кадре — горизонт (мс), скорость пера и
    /// ускорение (точки/с и точки/с²). У видов без хвоста — нули. Без этих полей разбор R5j
    /// мог только догадываться, ошибся ли момент показа или оценка скорости.
    private let horizon: Double
    private let speed: Double
    private let accel: Double
    private var submit: Double?
    private var presented: Double?
    private var emitted = false

    init(cell: String, stroke: Int, kind: Int, mode: String, frame: Int,
         x: Double, y: Double, tContent: Double,
         horizon: Double = 0, speed: Double = 0, accel: Double = 0) {
        self.cell = cell
        self.stroke = stroke
        self.kind = kind
        self.mode = mode
        self.frame = frame
        self.x = x
        self.y = y
        self.tContent = tContent
        self.horizon = horizon
        self.speed = speed
        self.accel = accel
    }

    /// Регистрируется до `commit` — иначе `presentedTime` не придёт.
    func attach(drawable: CAMetalDrawable) {
        drawable.addPresentedHandler { [self] handler in
            let t = handler.presentedTime
            lock.lock()
            // Кадр не показан — строки нет: считать задержку по нулю значило бы выдумать число.
            if t <= 0 { emitted = true }
            presented = t > 0 ? t : nil
            lock.unlock()
            tryEmit()
        }
    }

    func submitted(at time: Double) {
        lock.lock()
        submit = time
        lock.unlock()
        tryEmit()
    }

    private func tryEmit() {
        lock.lock()
        guard !emitted, let submit, let presented else {
            lock.unlock()
            return
        }
        emitted = true
        lock.unlock()
        // R5j: путь до показа для оценки следующего момента — не константа из R5g, а ЭМА по уже
        // показанным кадрам этой же сессии.
        TipLog.notePresentationDelta(presented - submit)
        TipLog.append(String(
            format: "%@,%d,%d,%@,%d,%.3f,%.3f,%.0f,%.0f,%.0f,%.2f,%.1f,%.1f\n",
            cell, stroke, kind, mode, frame, x, y,
            tContent * 1e6, submit * 1e6, presented * 1e6,
            horizon, speed, accel
        ))
    }
}

/// R5i: приёмник строк кончика (`tip.csv`). Одна строка на кадр, в котором нарисован кончик
/// активного штриха живой ячейки.
enum TipLog {
    private static let queue = DispatchQueue(label: "dev.fastform.tiplog")

    /// R5k дописал три поля (`horizon_ms,speed_pt_s,accel_pt_s2`); первые десять — формат R5i/R5j,
    /// поэтому старые файлы и разборы читаются как раньше.
    static let header =
        "cell,stroke,predict,mode,frame,x,y,t_content_us,t_submit_us,t_presented_us,"
        + "horizon_ms,speed_pt_s,accel_pt_s2\n"

    /// R5j: сколько кадр живёт от коммита до показа. Своё предсказание целится в момент показа,
    /// а он в момент коммита неизвестен; оценка — ЭМА по уже показанным кадрам. Начало — 33 мс
    /// (измерено в R5g/R5i), дальше двигается каждым кадром.
    private static let deltaLock = NSLock()
    private static var deltaEMA = 0.033

    static func notePresentationDelta(_ delta: Double) {
        // Ноль и абсурдные значения не должны попасть в оценку: это кадр без показа.
        guard delta > 0.002, delta < 0.2 else { return }
        deltaLock.lock()
        deltaEMA = 0.75 * deltaEMA + 0.25 * delta
        deltaLock.unlock()
    }

    static func presentationDelta() -> Double {
        deltaLock.lock()
        defer { deltaLock.unlock() }
        return deltaEMA
    }

    static var fileURL: URL { LatencyLog.fileURL.deletingLastPathComponent()
        .appendingPathComponent("tip.csv") }

    static func reset() {
        queue.sync { try? FileManager.default.removeItem(at: fileURL) }
        deltaLock.lock()
        deltaEMA = 0.033
        deltaLock.unlock()
    }

    static func append(_ row: String) {
        queue.async {
            let url = fileURL
            if !FileManager.default.fileExists(atPath: url.path) {
                try? (header + row).write(to: url, atomically: true, encoding: .utf8)
                return
            }
            guard let handle = try? FileHandle(forWritingTo: url) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(row.utf8))
        }
    }
}

/// Живая трасса для F3 (R5g): доставленные и предсказанные точки с координатами и временем.
/// Строка: `вид,штрих,событие,номер,время,x,y`; вид `a` — доставлено (coalesced), `p` — догадка
/// системы (`predictedTouches`). В геометрию предсказанные точки по-прежнему не идут.
enum LiveTraceLog {
    private static let queue = DispatchQueue(label: "dev.fastform.livetrace")

    static var fileURL: URL { LatencyLog.fileURL.deletingLastPathComponent()
        .appendingPathComponent("trace.csv") }

    static func reset() {
        queue.sync { try? FileManager.default.removeItem(at: fileURL) }
    }

    /// Пачка строк одного события: файл открывается один раз на событие, а не на строку.
    static func append(lines: [String]) {
        guard !lines.isEmpty else { return }
        let payload = lines.map { $0 + "\n" }.joined()
        queue.async {
            let url = fileURL
            if !FileManager.default.fileExists(atPath: url.path) {
                try? payload.write(to: url, atomically: true, encoding: .utf8)
                return
            }
            guard let handle = try? FileHandle(forWritingTo: url) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(payload.utf8))
        }
    }
}
