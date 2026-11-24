import Foundation
import Metal
import QuartzCore
import UIKit

// R10: масштаб документа (`runs/R10-scale.md`).
//
// Вопрос прогона: держит ли путь отрисовки документ реального размера — W4/E5 (10 000 штрихов,
// pan/zoom, стоимость кадра p95 ≤ 8,33 мс, провал > 16,7) и E8 (1M точек: открытие ≤ 1 с,
// рисование p95 ≤ 20 мс). Человека нет: документы генерируются детерминированно, камера
// программная, кадры идут по тикам дисплея.
//
// Стоимость кадра = `кодирование` (от возврата `nextDrawable` до `commit()`) + `gpu`
// (`gpuEndTime − gpuStartTime`). Кадры рисуются по одному в полёте: это стоимость работы,
// а не пропускная способность, — объявлено в файле прогона.

// MARK: - Файлы прогона

enum R10Log {
    private static var dir: URL { LatencyLog.fileURL.deletingLastPathComponent() }
    static var framesURL: URL { dir.appendingPathComponent("r10-frames.csv") }
    static var docsURL: URL { dir.appendingPathComponent("r10-docs.csv") }
    static var strokeURL: URL { dir.appendingPathComponent("r10-stroke.csv") }

    static let framesHeader =
        "документ,вариант,фаза,кадр,штрихов,видимых,вершин,вызовов,"
        + "ожидание_буфера_мкс,отсечение_мкс,кодирование_мкс,gpu_мкс,показан,интервал_мкс\n"
    static let docsHeader =
        "документ,вариант,штрихов,сэмплов,вершин,построение_мс,открытие_мс,"
        + "footprint_до_кб,footprint_после_кб,вершин_хеш\n"
    static let strokeHeader = "путь,событие,сэмплов,геометрия_мкс,кодирование_мкс,gpu_мкс,вершин\n"

    /// Строки пишутся из двух мест (главная очередь и обработчик показа) — запись под замком,
    /// иначе `seekToEnd` + `write` двух потоков дают склеенную или потерянную строку.
    private static let queue = DispatchQueue(label: "dev.fastform.r10log")

    static func reset() {
        queue.sync {
            for url in [framesURL, docsURL, strokeURL] {
                try? FileManager.default.removeItem(at: url)
            }
        }
    }

    static func append(_ url: URL, header: String, row: String) {
        queue.sync {
            let payload: String
            if FileManager.default.fileExists(atPath: url.path) {
                payload = row + "\n"
            } else {
                payload = header + row + "\n"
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
}

// MARK: - Состояние кадра

/// Всё, что нужно для строки кадра: снимается главной очередью до коммита, GPU-время и
/// `presentedTime` приходят позже и дописываются под замком.
final class R10Frame {
    let doc: String
    let variant: String
    let phase: String
    let index: Int
    let strokes: Int
    let waitUs: Double
    /// Длинный штрих: путь геометрии, число сэмплов события и время пересборки.
    let path: String
    let samples: Int
    let geometryUs: Double

    var stats = R10EncodeStats()
    var encodeUs: Double = 0
    var ready = false
    var gpuUs: Double = -1
    var presentedAt: Double = 0
    var presentedKnown = false
    var intervalUs: Double = 0
    var emitted = false
    let lock = NSLock()

    init(doc: String, variant: String, phase: String, index: Int, strokes: Int, waitUs: Double,
         path: String = "", samples: Int = 0, geometryUs: Double = 0) {
        self.doc = doc
        self.variant = variant
        self.phase = phase
        self.index = index
        self.strokes = strokes
        self.waitUs = waitUs
        self.path = path
        self.samples = samples
        self.geometryUs = geometryUs
    }
}

struct R10EncodeStats {
    var cullUs: Double = 0
    var drawCalls: Int = 0
    var visible: Int = 0
    var verts: Int = 0
}

// MARK: - Прогон

final class ScaleRunner {
    enum Variant: String, CaseIterable {
        case perStroke = "A"
        case perStrokeCull = "B"
        case merged = "C"
        case mergedCull = "D"
    }

    enum Phase: String, CaseIterable {
        case fit
        case pan1to1
        case zoom4
        case zoomanim
    }

    struct Doc {
        let name: String
        let strokes: Int
        let samples: Int
    }

    private struct Job {
        let doc: Doc
        let name: String
        let variant: Variant
    }

    private struct BBox {
        var minX: Float
        var minY: Float
        var maxX: Float
        var maxY: Float
    }

    private struct StrokeRange {
        var offset: Int
        var count: Int
        var box: BBox
    }

    private struct BuiltDoc {
        var buffers: [MTLBuffer] = []
        var counts: [Int] = []
        var merged: MTLBuffer?
        var ranges: [StrokeRange] = []
        var totalVerts = 0
        var hash: UInt64 = 0
    }

    private enum State {
        case building
        case settling(Double)
        case measuring(Double)
        case finished
    }

    /// 64 сэмпла — объявленная величина R7; 1M точек = 15 625 × 64 ровно.
    private static let docs: [Doc] = [
        Doc(name: "1k", strokes: 1_000, samples: 64),
        Doc(name: "10k", strokes: 10_000, samples: 64),
        Doc(name: "50k", strokes: 50_000, samples: 64),
        Doc(name: "1m", strokes: 15_625, samples: 64),
    ]
    private static let strokeCount = 2_841
    private static let phaseSeconds: Double = 4.0
    /// Фаза не кончается с недобором кадров: при стоимости 100 мс за 4 с их было бы 40, а при
    /// 200 мс — 20, и p99 по двадцати не считается. Фаза ждёт 30 показанных кадров, но не дольше
    /// +8 с; камера в это время стоит в конце фазы.
    private static let phaseMinFrames = 30
    private static let phaseGraceSeconds: Double = 8.0
    private static let settleSeconds: Double = 0.5
    /// Толщина в координатах документа: при 1:1 (`s = 8`) это 0,06 NDC — ширина R5/R7.
    private static let width: Float = 0.0075
    private static let strokeLength: Float = 0.025
    private static let strokeBend: Float = 0.004
    private static let stride = MemoryLayout<FFVertex>.stride

    let device: MTLDevice

    private(set) var cameraScale: Float = 1
    private(set) var cameraOffset = SIMD2<Float>(0, 0)
    private(set) var frameInFlight = false

    private var jobs: [Job] = []
    private var jobIndex = 0
    private var state: State = .finished
    private var phaseIndex = 0
    private var phaseStartedAt: Double = 0
    private var phaseCosts: [Double] = []
    /// Строк CSV, записанных на каждую фазу. Кадр попадает в CSV при своём завершении, а не при
    /// закрытии фазы, поэтому «кадров» в журнале и строк фазы в CSV расходились на 1–2 (проверка
    /// V2: 57 фаз на 2, 11 — на 1). Журнал теперь печатает оба числа.
    private var rowsPerPhase: [String: Int] = [:]
    private var frameNo = 0
    private var debugFrames = 0
    private var lastPresented: Double = 0
    private var stopped = false

    private var built: BuiltDoc?
    private var scratch: MTLBuffer?
    private var currentJob: Job?

    private var buildStart: Double = 0
    private var footprintBefore: Double = 0
    private var buildMs: Double = 0
    private var openWritten = false

    private var currentFrame: R10Frame?

    private var longMode = false
    private var longAfterBuild = false
    private var longPath: GeometryPath = .native
    /// В CSV путь называется `native`/`wasm` (так в файле прогона); `GeometryPath.native`
    /// в коде называется `static`.
    private var longPathLabel: String { longPath == .native ? "native" : "wasm" }
    private var longSamples: [FFSample] = []
    private var longDelivered = 0
    private var longBuffer: MTLBuffer?
    private var longVerts = 0
    private var longEvent = 0

    private let emitLock = NSLock()

    init(device: MTLDevice) {
        self.device = device
    }

    private var isMeasuring: Bool {
        if case .measuring = state { return true }
        return false
    }

    // MARK: - Запуск

    func start() {
        var list: [Job] = []
        for doc in Self.docs {
            for variant in Variant.allCases {
                list.append(Job(doc: doc, name: doc.name, variant: variant))
            }
        }
        // Контроль дрейфа нагрева: тот же документ и вариант в конце прогона.
        list.append(Job(doc: Self.docs[1], name: "10k-control", variant: .perStroke))
        jobs = list
        jobIndex = 0
        beginBuild()
    }

    // MARK: - Тик

    /// Возвращает true, если этот тик должен нарисовать кадр.
    func tick(now: Double) -> Bool {
        guard !stopped else { return false }
        if longMode { return tickLong() }
        switch state {
        case .building:
            return false
        case .settling(let until):
            if now >= until { startPhase(now: now) }
            return false
        case .measuring(let until):
            if now >= until {
                emitLock.lock()
                let frames = phaseCosts.count
                emitLock.unlock()
                if frames >= Self.phaseMinFrames || now >= until + Self.phaseGraceSeconds {
                    endPhase(now: now)
                    return false
                }
            }
            let u = (now - phaseStartedAt) / Self.phaseSeconds
            setCamera(Phase.allCases[phaseIndex], u)
            return !frameInFlight
        case .finished:
            return false
        }
    }

    // MARK: - Сборка документа

    private func beginBuild() {
        guard jobIndex < jobs.count else {
            beginLongStroke()
            return
        }
        let job = jobs[jobIndex]
        currentJob = job
        built = nil
        // Счётчик строк — на документ и вариант: одинаковые имена фаз у следующего задания
        // иначе сложились бы с прошлыми.
        rowsPerPhase.removeAll(keepingCapacity: true)
        scratch = nil
        frameInFlight = false
        openWritten = false
        state = .building
        buildStart = CACurrentMediaTime()
        footprintBefore = R7.footprintKB()
        R5Log.write("R10: документ %@, вариант %@ — сборка", job.name, job.variant.rawValue)
        let device = self.device
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Self.buildDocument(job: job, device: device)
            DispatchQueue.main.async {
                self?.finishBuild(job: job, result: result)
            }
        }
    }

    private func finishBuild(job: Job, result: BuiltDoc?) {
        buildMs = (CACurrentMediaTime() - buildStart) * 1000
        guard let result else {
            R5Log.write("R10: документ %@, вариант %@ — сборка НЕ удалась", job.name,
                        job.variant.rawValue)
            stopped = true
            state = .finished
            return
        }
        built = result
        let footprintAfter = R7.footprintKB()
        R5Log.write("R10: документ %@, вариант %@ — %d штрихов, %d вершин, сборка %.1f мс, "
                    + "footprint %.1f → %.1f МБ, хеш %016llx",
                    job.name, job.variant.rawValue, result.ranges.count, result.totalVerts,
                    buildMs, footprintBefore / 1024, footprintAfter / 1024, result.hash)
        // Фон длинного штриха — не ячейка документов: в `r10-docs.csv` ему места нет.
        if job.name != "long-base" {
            Self.writeDocRow(job: job, verts: result.totalVerts, hash: result.hash,
                             buildMs: buildMs, openMs: -1,
                             beforeKB: footprintBefore, afterKB: footprintAfter)
        }
        if longAfterBuild {
            longAfterBuild = false
            longMode = true
            longPath = .native
            startLong()
            return
        }
        phaseIndex = 0
        // Первая фаза начинается сразу: простой перед ней попал бы в «открытие» (E8), а это
        // время прогона, а не продукта. Простой остаётся только между фазами — там он нужен,
        // чтобы кадры прошлой камеры не мешались с новой.
        startPhase(now: CACurrentMediaTime())
    }

    /// Детерминированная генерация: один и тот же LCG и те же штрихи во всех вариантах.
    /// Хеш вершин пишется в CSV — по нему видно, что варианты получили одну геометрию.
    private static func buildDocument(job: Job, device: MTLDevice) -> BuiltDoc? {
        var doc = BuiltDoc()
        var lcg = LCG(seed: 20_261_124)
        let samples = job.doc.samples
        let capacity = Int(ff_vertex_capacity(samples))
        doc.totalVerts = job.doc.strokes * capacity
        let merged = job.variant == .merged || job.variant == .mergedCull
        if merged {
            guard let buffer = device.makeBuffer(length: doc.totalVerts * stride,
                                                 options: .storageModeShared) else { return nil }
            doc.merged = buffer
        }
        var vertices = [FFVertex](repeating: FFVertex(), count: capacity)
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        var offset = 0

        for _ in 0..<job.doc.strokes {
            let x0 = -0.98 + 1.96 * lcg.unit()
            let y0 = -0.98 + 1.96 * lcg.unit()
            let angle = 2 * Float.pi * lcg.unit()
            let bend = (lcg.unit() - 0.5) * 2 * strokeBend
            let dx = cos(angle)
            let dy = sin(angle)
            var input = [FFSample](repeating: FFSample(), count: samples)
            for i in 0..<samples {
                let p = Float(i) / Float(samples - 1)
                let along = (p - 0.5) * strokeLength
                let bow = bend * sin(p * Float.pi)
                input[i] = FFSample(x: x0 + dx * along - dy * bow,
                                    y: y0 + dy * along + dx * bow,
                                    pressure: 1.0, phase: p, t: 0)
            }
            let written = input.withUnsafeBufferPointer { src -> Int in
                guard let base = src.baseAddress else { return 0 }
                return vertices.withUnsafeMutableBufferPointer { dst -> Int in
                    guard let out = dst.baseAddress else { return 0 }
                    return Geometry.vertices(path: .native, samples: base, count: samples,
                                             width: width, out: out, cap: dst.count)
                }
            }
            guard written > 0 else { return nil }
            let box = vertices.withUnsafeBufferPointer { buf -> BBox in
                var box = BBox(minX: .greatestFiniteMagnitude, minY: .greatestFiniteMagnitude,
                               maxX: -.greatestFiniteMagnitude, maxY: -.greatestFiniteMagnitude)
                for i in 0..<written {
                    box.minX = min(box.minX, buf[i].x)
                    box.minY = min(box.minY, buf[i].y)
                    box.maxX = max(box.maxX, buf[i].x)
                    box.maxY = max(box.maxY, buf[i].y)
                }
                return box
            }
            let bytes = written * stride
            // Хеш — выборочный (каждый `step`-й вершина, не больше 32 на штрих): полный обход
            // 100 МБ попал бы в «открытие» и исказил E8.
            vertices.withUnsafeBytes { raw in
                guard let base = raw.baseAddress else { return }
                let step = max(1, written / 32)
                var i = 0
                while i < written {
                    hash = fnv1a(base.advanced(by: i * stride), count: stride, into: hash)
                    i += step
                }
            }
            if merged {
                guard let buffer = doc.merged else { return nil }
                vertices.withUnsafeBytes { raw in
                    guard let base = raw.baseAddress else { return }
                    memcpy(buffer.contents().advanced(by: offset * stride), base, bytes)
                }
                doc.ranges.append(StrokeRange(offset: offset, count: written, box: box))
                offset += written
            } else {
                guard let buffer = device.makeBuffer(bytes: vertices,
                                                     length: bytes,
                                                     options: .storageModeShared) else { return nil }
                doc.buffers.append(buffer)
                doc.counts.append(written)
                doc.ranges.append(StrokeRange(offset: 0, count: written, box: box))
            }
        }
        if merged && offset != doc.totalVerts {
            // Геометрия вернула не по 2 вершины на сэмпл: дальше считать «общий буфер» нельзя.
            return nil
        }
        doc.hash = hash
        return doc
    }

    private static func fnv1a(_ base: UnsafeRawPointer, count: Int, into seed: UInt64) -> UInt64 {
        var hash = seed
        for i in 0..<count {
            hash ^= UInt64(base.load(fromByteOffset: i, as: UInt8.self))
            hash = hash &* 0x100_0000_01b3
        }
        return hash
    }

    // MARK: - Фазы

    private func startPhase(now: Double) {
        phaseIndex = min(phaseIndex, Phase.allCases.count - 1)
        phaseStartedAt = now
        emitLock.lock()
        phaseCosts.removeAll(keepingCapacity: true)
        emitLock.unlock()
        prepareScratch(for: Phase.allCases[phaseIndex])
        state = .measuring(now + Self.phaseSeconds)
        setCamera(Phase.allCases[phaseIndex], 0)
        R5Log.write("R10: %@ %@ — фаза %@", currentJob?.name ?? "—",
                    currentJob?.variant.rawValue ?? "—", Phase.allCases[phaseIndex].rawValue)
    }

    private func endPhase(now: Double) {
        emitLock.lock()
        let costs = phaseCosts
        emitLock.unlock()
        // Стоимость хранится в микросекундах, в журнал и сравнение идёт в миллисекундах.
        let p95 = Self.percentile(costs, 0.95) / 1000
        let phaseName = Phase.allCases[phaseIndex].rawValue
        R5Log.write("R10: %@ %@ — фаза %@ кончена, кадров %d, строк CSV %d, "
                    + "p95 стоимости %.2f мс",
                    currentJob?.name ?? "—", currentJob?.variant.rawValue ?? "—",
                    phaseName, costs.count, rowsPerPhase[phaseName] ?? 0, p95)
        // Стоп-условие: 200 мс — это уже «архитектура не держит», дальнейшие варианты не спасут.
        if costs.count >= 5, p95 > 200 {
            R5Log.write("R10: стоп — p95 стоимости кадра %.1f мс > 200 в фазе %@", p95,
                        Phase.allCases[phaseIndex].rawValue)
            finishAll()
            return
        }
        phaseIndex += 1
        if phaseIndex >= Phase.allCases.count {
            jobIndex += 1
            beginBuild()
        } else {
            state = .settling(now + Self.settleSeconds)
        }
    }

    /// Камера: `pos_screen = pos_doc * s + offset`, `offset = −s · центр`.
    private func setCamera(_ phase: Phase, _ u: Double) {
        let t = Float(min(max(u, 0), 1))
        var scale: Float
        var center = SIMD2<Float>(0, 0)
        switch phase {
        case .fit:
            scale = 1
        case .pan1to1:
            scale = 8
            center.x = -0.75 + 1.5 * t
        case .zoom4:
            scale = 32
        case .zoomanim:
            scale = exp(log(1) + (log(32) - log(1)) * t)
        }
        cameraScale = scale
        cameraOffset = SIMD2<Float>(-scale * center.x, -scale * center.y)
    }

    private func isVisible(_ box: BBox) -> Bool {
        let minX = box.minX * cameraScale + cameraOffset.x
        let maxX = box.maxX * cameraScale + cameraOffset.x
        let minY = box.minY * cameraScale + cameraOffset.y
        let maxY = box.maxY * cameraScale + cameraOffset.y
        return maxX >= -1 && minX <= 1 && maxY >= -1 && minY <= 1
    }

    /// Буфер компакции варианта D — по числу видимых вершин в худшей точке фазы.
    private func prepareScratch(for phase: Phase) {
        guard currentJob?.variant == .mergedCull, let built else { return }
        var worst = 0
        for step in 0...4 {
            setCamera(phase, Double(step) / 4.0)
            var total = 0
            for range in built.ranges where isVisible(range.box) {
                total += range.count
            }
            worst = max(worst, total)
        }
        setCamera(phase, 0)
        guard worst > 0 else { return }
        if scratch == nil || (scratch?.length ?? 0) < worst * Self.stride {
            scratch = device.makeBuffer(length: worst * Self.stride, options: .storageModeShared)
            R5Log.write("R10: буфер компакции %.1f МБ (фаза %@)",
                        Double(worst * Self.stride) / 1_048_576, phase.rawValue)
        }
    }

    // MARK: - Кадр

    /// Вызывается из `render()` до кодирования: камера и обработчики времени.
    func attach(drawable: CAMetalDrawable, commandBuffer: MTLCommandBuffer, waitUs: Double) {
        guard !stopped, let job = currentJob else { return }
        if longMode {
            let frame = R10Frame(doc: "long", variant: longPathLabel, phase: "draw",
                                 index: longEvent, strokes: 1, waitUs: waitUs,
                                 path: longPathLabel, samples: longDelivered,
                                 geometryUs: pendingLongGeometryUs)
            frameInFlight = true
            currentFrame = frame
            arm(frame: frame, drawable: drawable, commandBuffer: commandBuffer)
            return
        }
        guard isMeasuring else { return }
        let frame = R10Frame(doc: job.name, variant: job.variant.rawValue,
                             phase: Phase.allCases[phaseIndex].rawValue,
                             index: frameNo, strokes: built?.ranges.count ?? 0, waitUs: waitUs)
        frameNo += 1
        currentFrame = frame
        frameInFlight = true
        arm(frame: frame, drawable: drawable, commandBuffer: commandBuffer)
    }

    private func arm(frame: R10Frame, drawable: CAMetalDrawable, commandBuffer: MTLCommandBuffer) {
        let committedAt = CACurrentMediaTime()
        var debug = false
        if debugFrames < 8 {
            debugFrames += 1
            debug = true
        }
        commandBuffer.addCompletedHandler { [weak self] buffer in
            let start = buffer.gpuStartTime
            let end = buffer.gpuEndTime
            frame.lock.lock()
            frame.gpuUs = end > start ? (end - start) * 1e6 : -1
            frame.lock.unlock()
            // Первые кадры: сколько реально прошло от коммита до завершения GPU против того, что
            // дают `gpuStartTime`/`gpuEndTime`. Эти два числа обязаны совпадать по порядку.
            if debug {
                R5Log.write("R10debug: кадр %d, от коммита до completion %.2f мс, "
                            + "gpuStart=%.6f gpuEnd=%.6f Δ=%.2f мс",
                            frame.index, (CACurrentMediaTime() - committedAt) * 1000,
                            start, end, (end - start) * 1000)
            }
            DispatchQueue.main.async {
                self?.frameInFlight = false
                self?.emit(frame, force: false)
            }
        }
        drawable.addPresentedHandler { [weak self] presented in
            frame.lock.lock()
            frame.presentedKnown = true
            frame.presentedAt = presented.presentedTime
            frame.lock.unlock()
            self?.emit(frame, force: false)
        }
    }

    /// Кодирование: отсечение, компакция и вызовы. Время отсечения — диагностика.
    func encode(into encoder: MTLRenderCommandEncoder) -> R10EncodeStats {
        if longMode { return encodeLong(into: encoder) }
        guard let built, let job = currentJob else { return R10EncodeStats() }
        var stats = R10EncodeStats()
        let t0 = CACurrentMediaTime()
        var visible: [Int] = []
        if job.variant == .perStrokeCull || job.variant == .mergedCull {
            visible.reserveCapacity(built.ranges.count)
            for index in built.ranges.indices where isVisible(built.ranges[index].box) {
                visible.append(index)
            }
        }
        let t1 = CACurrentMediaTime()
        stats.cullUs = (t1 - t0) * 1e6

        switch job.variant {
        case .perStroke:
            for index in built.buffers.indices {
                encoder.setVertexBuffer(built.buffers[index], offset: 0, index: 0)
                encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                       vertexCount: built.counts[index])
            }
            stats.visible = built.ranges.count
            stats.drawCalls = built.buffers.count
            stats.verts = built.totalVerts
        case .perStrokeCull:
            for index in visible {
                encoder.setVertexBuffer(built.buffers[index], offset: 0, index: 0)
                encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                       vertexCount: built.counts[index])
                stats.drawCalls += 1
                stats.verts += built.counts[index]
            }
            stats.visible = visible.count
        case .merged:
            if let merged = built.merged, built.totalVerts > 0 {
                encoder.setVertexBuffer(merged, offset: 0, index: 0)
                encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                       vertexCount: built.totalVerts)
                stats.drawCalls = 1
                stats.verts = built.totalVerts
            }
            stats.visible = built.ranges.count
        case .mergedCull:
            if let merged = built.merged, let scratch {
                let dst = scratch.contents()
                let src = merged.contents()
                var written = 0
                for index in visible {
                    let range = built.ranges[index]
                    let bytes = range.count * Self.stride
                    if (written + range.count) * Self.stride > scratch.length { break }
                    memcpy(dst.advanced(by: written * Self.stride),
                           src.advanced(by: range.offset * Self.stride), bytes)
                    written += range.count
                }
                if written > 0 {
                    encoder.setVertexBuffer(scratch, offset: 0, index: 0)
                    encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                           vertexCount: written)
                    stats.drawCalls = 1
                    stats.verts = written
                }
            }
            stats.visible = visible.count
        }
        return stats
    }

    func frameCommitted(encodeUs: Double, stats: R10EncodeStats) {
        guard let frame = currentFrame else { return }
        currentFrame = nil
        frame.lock.lock()
        frame.encodeUs = encodeUs
        frame.stats = stats
        frame.ready = true
        frame.lock.unlock()
        emit(frame, force: false)
    }

    private func emit(_ frame: R10Frame, force: Bool) {
        emitLock.lock()
        frame.lock.lock()
        guard !frame.emitted else {
            frame.lock.unlock()
            emitLock.unlock()
            return
        }
        guard frame.ready, frame.gpuUs >= 0, frame.presentedKnown || force else {
            frame.lock.unlock()
            emitLock.unlock()
            return
        }
        frame.emitted = true
        let shown = frame.presentedAt > 0
        if shown {
            frame.intervalUs = lastPresented > 0 ? (frame.presentedAt - lastPresented) * 1e6 : 0
            lastPresented = frame.presentedAt
        }
        let stats = frame.stats
        let isLong = frame.doc == "long"
        let cost = frame.encodeUs + max(frame.gpuUs, 0)
        if isLong {
            let row = String(format: "%@,%d,%d,%.1f,%.1f,%.1f,%d",
                             frame.path, frame.index, frame.samples, frame.geometryUs,
                             frame.encodeUs, frame.gpuUs, stats.verts)
            R10Log.append(R10Log.strokeURL, header: R10Log.strokeHeader, row: row)
            frame.lock.unlock()
            emitLock.unlock()
            return
        }
        let row = String(format: "%@,%@,%@,%d,%d,%d,%d,%d,%.1f,%.1f,%.1f,%.1f,%d,%.0f",
                         frame.doc, frame.variant, frame.phase, frame.index, frame.strokes,
                         stats.visible, stats.verts, stats.drawCalls,
                         frame.waitUs, stats.cullUs, frame.encodeUs, frame.gpuUs,
                         shown ? 1 : 0, frame.intervalUs)
        R10Log.append(R10Log.framesURL, header: R10Log.framesHeader, row: row)
        rowsPerPhase[frame.phase, default: 0] += 1
        // Стоимость фазы — только её собственные кадры: кадр, завершившийся после закрытия фазы,
        // иначе попадал в p95 следующей (и там числился лишним кадром).
        if shown, frame.phase == Phase.allCases[phaseIndex].rawValue {
            phaseCosts.append(cost)
        }
        // Открытие (E8): первый показанный кадр фазы fit после сборки.
        if !openWritten, shown, frame.phase == Phase.fit.rawValue, let job = currentJob,
           let built {
            openWritten = true
            let open = (frame.presentedAt - buildStart) * 1000
            Self.writeDocRow(job: job, verts: built.totalVerts, hash: built.hash,
                             buildMs: buildMs, openMs: open, beforeKB: footprintBefore,
                             afterKB: R7.footprintKB())
            R5Log.write("R10: открытие %@ %@ — %.1f мс", job.name, job.variant.rawValue, open)
        }
        frame.lock.unlock()
        emitLock.unlock()
    }

    // MARK: - Длинный штрих

    /// E8 спрашивает «рисование» на документе 1M, а не на пустом холсте: длинный штрих рисуется
    /// поверх документа 1M (вариант A — текущий код). Сначала собирается этот фон, потом идёт штрих.
    private func beginLongStroke() {
        longAfterBuild = true
        built = nil
        scratch = nil
        let job = Job(doc: Self.docs[3], name: "long-base", variant: .perStroke)
        currentJob = job
        state = .building
        buildStart = CACurrentMediaTime()
        footprintBefore = R7.footprintKB()
        R5Log.write("R10: длинный штрих — фон 1M, вариант A, сборка")
        let device = self.device
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Self.buildDocument(job: job, device: device)
            DispatchQueue.main.async {
                guard let self else { return }
                self.finishBuild(job: job, result: result)
            }
        }
    }

    private func startLong() {
        var base = [FFSample](repeating: FFSample(), count: Self.strokeCount)
        for i in 0..<Self.strokeCount {
            let p = Float(i) / Float(Self.strokeCount - 1)
            base[i] = FFSample(x: -0.02 + 0.04 * p, y: 0.012 * sin(p * 40),
                               pressure: 1.0, phase: p, t: Double(i) * 0.004)
        }
        longSamples = base
        longDelivered = 2
        longEvent = 0
        longBuffer = nil
        longVerts = 0
        currentJob = Job(doc: Doc(name: "long", strokes: 1, samples: Self.strokeCount),
                         name: "long", variant: .perStroke)
        state = .measuring(Double.greatestFiniteMagnitude)
        cameraScale = 8
        cameraOffset = SIMD2<Float>(0, 0)
        R5Log.write("R10: длинный штрих, путь %@ — %d сэмплов по 4 на событие",
                    longPathLabel, Self.strokeCount)
    }

    /// Тик длинного штриха: новое событие и кадр.
    private func tickLong() -> Bool {
        guard longDelivered < Self.strokeCount else {
            if longPath == .native {
                longPath = .wasm
                startLong()
            } else {
                finishAll()
            }
            return false
        }
        guard !frameInFlight else { return false }
        longDelivered = min(Self.strokeCount, longDelivered + 4)
        longEvent += 1
        let t0 = CACurrentMediaTime()
        let entry = longGeometry()
        pendingLongGeometryUs = (CACurrentMediaTime() - t0) * 1e6
        longBuffer = entry?.buffer
        longVerts = entry?.count ?? 0
        return true
    }

    private var pendingLongGeometryUs: Double = 0

    private func longGeometry() -> (buffer: MTLBuffer, count: Int)? {
        let n = longDelivered
        var input = [FFSample]()
        input.reserveCapacity(n)
        for i in 0..<n { input.append(longSamples[i]) }
        let capacity = Int(ff_vertex_capacity(n))
        var vertices = [FFVertex](repeating: FFVertex(), count: capacity)
        let written = input.withUnsafeBufferPointer { src -> Int in
            guard let base = src.baseAddress else { return 0 }
            return vertices.withUnsafeMutableBufferPointer { dst -> Int in
                guard let out = dst.baseAddress else { return 0 }
                return Geometry.vertices(path: longPath, samples: base, count: n,
                                         width: Self.width, out: out, cap: dst.count)
            }
        }
        guard written > 0,
              let buffer = device.makeBuffer(bytes: vertices, length: written * Self.stride,
                                             options: .storageModeShared) else { return nil }
        return (buffer, written)
    }

    /// Кадр рисования: фон 1M (вариант A, как текущий код) плюс активный штрих.
    private func encodeLong(into encoder: MTLRenderCommandEncoder) -> R10EncodeStats {
        var stats = R10EncodeStats()
        if let built {
            for index in built.buffers.indices {
                encoder.setVertexBuffer(built.buffers[index], offset: 0, index: 0)
                encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0,
                                       vertexCount: built.counts[index])
            }
            stats.drawCalls = built.buffers.count
            stats.visible = built.ranges.count
            stats.verts = built.totalVerts
        }
        if let buffer = longBuffer, longVerts > 0 {
            encoder.setVertexBuffer(buffer, offset: 0, index: 0)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: longVerts)
            stats.drawCalls += 1
            stats.verts += longVerts
        }
        return stats
    }

    // MARK: - Служебное

    private func finishAll() {
        state = .finished
        stopped = true
        R5Log.write("R10: конец")
    }

    static func percentile(_ values: [Double], _ p: Double) -> Double {
        guard !values.isEmpty else { return .nan }
        let sorted = values.sorted()
        let index = min(sorted.count - 1, Int((Double(sorted.count) * p).rounded(.up)) - 1)
        return sorted[max(0, index)]
    }

    private static func writeDocRow(job: Job, verts: Int, hash: UInt64, buildMs: Double,
                                    openMs: Double, beforeKB: Double, afterKB: Double) {
        let row = String(format: "%@,%@,%d,%d,%d,%.1f,%.1f,%.1f,%.1f,%016llx",
                         job.name, job.variant.rawValue, job.doc.strokes, job.doc.samples, verts,
                         buildMs, openMs, beforeKB, afterKB, hash)
        R10Log.append(R10Log.docsURL, header: R10Log.docsHeader, row: row)
    }
}

// MARK: - Детерминированный генератор

/// LCG из численного рецепта: одно и то же число на любом запуске и устройстве.
struct LCG {
    private var state: UInt64
    init(seed: UInt64) { state = seed }
    mutating func next() -> UInt64 {
        state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
        return state
    }
    /// [0, 1] из старших 24 бит.
    mutating func unit() -> Float {
        Float(next() >> 40) / Float(1 << 24)
    }
}
