import Foundation
import QuartzCore

// R11: планировщик кадров на старте штриха (P1 внешнего ревью 2026-11-24 §5).
//
// Здесь только две вещи, которым не место в `App.swift`: расписание ввода, повторяющее живую
// форму из дампа R2, и журнал кадров. Сама схема кадра живёт в `App.swift`: она вмешивается
// в настоящий путь ввода (`rebuildLastStroke` → `render` → `FrameRecord`), и вынесенная «рядом»
// схема мерила бы свою копию, а не тот код, который поедет в продукт.
//
// Ввод синтетический, но повторяет то, что делает рука и что делает система при доставке:
//   * первое событие штриха несёт ОДИН сэмпл (как `touchesBegan`: палец только коснулся);
//   * дальше — пачки по 4 сэмпла (R2: перо ×3,9 сэмпла на событие);
//   * времена событий — из дампа, поэтому события идут с частотой кадра (R2: 60,8 событий/с);
//   * событие выдаётся в том тике, когда его время пришло; если приложение отстало, в одном
//     тике выдаётся несколько событий сразу — так система и отдаёт накопленное после медленного
//     кадра, и именно в этом случае схеме A приходится делать несколько коммитов за цикл UI.
//
// Штрихи берутся из пера (21 штрих, 10 984 сэмпла, 239 сэмплов/с), по кругу: 1 000 событий
// на ячейку ≈ 16,7 с ввода при живой частоте.

/// Событие синтетического ввода: точки, границы штриха и момент, когда оно должно быть выдано.
struct R11Event {
    var points: [TouchSample]
    var beginsStroke: Bool
    var endsStroke: Bool

    /// `t0` замера — запланированный момент выдачи (как `UITouch.timestamp` на живой руке).
    var scheduled: Double
}

/// Схема кадра: A — текущий код (`guarded`: кадр по событию), B — P1 (нет геометрии — нет кадра,
/// один коммит на цикл UI). `noEmpty` и `noDouble` — R11b: те же две правки по отдельности, чтобы
/// разложить снятый хвост на вклад каждой. `noEmpty` — только «нет геометрии — нет кадра»;
/// `noDouble` — только «один коммит на цикл UI».
enum R11Scheme: String {
    case a, b, noEmpty = "b1", noDouble = "b2"
}

/// Одна запись о коммите: что ушло в кадр и в каком цикле UI это случилось.
struct R11Commit {
    var frame: Int
    /// Вершин во всём кадре — то, что реально нарисовано.
    var verts: Int
    /// Вершин в активном (последнем) штрихе: 0 — кадр не несёт нового содержимого, и это ровно
    /// тот кадр, который схема B не выпускает.
    var newVerts: Int
    /// Сколько событий ввода кадр забрал. Ноль событий и ноль новых вершин — кадр выпущен без
    /// причины: именно так отличим дубль после показа от кадра, забравшего, например, подъём пера.
    var events: Int
    /// Номер цикла UI (тика дисплея, 60 Гц), в котором случился коммит.
    var cycle: Int
    /// Порядковый номер коммита внутри своего цикла: 1, 2, …
    var ordinal: Int
    /// Почему начался кадр. `показ` — повтор после показа кадра; без разбора по этой колонке
    /// проверка V2 не могла отличить кадр по событию от дубля.
    var reason: String
    /// Кадр дошёл до экрана (`presentedTime > 0`).
    var shown: Bool
}

/// Журнал прогона: `Documents/spike/r11-frames.csv`. Строки пишутся на ячейку целиком, когда она
/// закрылась: «показан» к этому моменту известен у всех кадров, а у незакрытой ячейки он врёт.
enum R11Log {
    private static let queue = DispatchQueue(label: "dev.fastform.r11log")

    static let header =
        "ячейка,схема,кадр,вершин,новых_вершин,событий,коммит_в_цикле,причина,показан\n"

    static var fileURL: URL { LatencyLog.fileURL.deletingLastPathComponent()
        .appendingPathComponent("r11-frames.csv") }

    static func reset() {
        queue.sync { try? FileManager.default.removeItem(at: fileURL) }
    }

    static func append(_ lines: [String]) {
        guard !lines.isEmpty else { return }
        let payload = lines.joined()
        queue.sync {
            let url = fileURL
            if !FileManager.default.fileExists(atPath: url.path) {
                try? (header + payload).write(to: url, atomically: true, encoding: .utf8)
                return
            }
            guard let handle = try? FileHandle(forWritingTo: url) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(payload.utf8))
        }
    }
}

/// Расписание синтетического ввода. Строится один раз на ячейку; `restart` возвращает курсор
/// в начало, поэтому все три ячейки получают буквально одни и те же события.
final class R11Source {
    /// Одно запланированное событие в координатах дампа.
    private struct Planned {
        var points: [TouchSample]
        var begins: Bool
        var ends: Bool
        /// Смещение от начала ячейки, секунды.
        var offset: Double
    }

    /// Сколько событий отдать в одном тике максимум (как в файле прогона: не больше 8). При
    /// ровном потоке (60,8 событий/с против 60 тиков/с) обычно приходит одно событие; восемь —
    /// это уже «система отдала накопленное после медленного кадра», и именно там схеме A
    /// приходится делать второй коммит за цикл.
    private static let maxEventsPerTick = 8
    /// Пауза между штрихами синтетического потока: перо поднято, ввода нет. В дампе паузы разные,
    /// и они не предмет замера — важно, что поток плотный и повторяемый.
    private static let strokeGap = 0.04

    private let plan: [Planned]
    private let sourceSize: CGSize
    private var cursor = 0
    private var startAt: Double = 0

    let eventCount: Int
    /// Сколько штрихов в расписании — печатается в журнал, чтобы форма потока была видна.
    let strokeCount: Int

    init?(strokes: [Stroke], viewSize: CGSize, targetEvents: Int) {
        let pen = strokes.filter { $0.kind == Dump.kindPencil && $0.samples.count >= 8 }
        guard viewSize.width > 1, viewSize.height > 1, !pen.isEmpty, targetEvents > 0 else {
            return nil
        }
        sourceSize = viewSize

        var built: [Planned] = []
        built.reserveCapacity(targetEvents)
        var base = 0.0
        var strokesUsed = 0
        var index = 0
        while built.count < targetEvents {
            let stroke = pen[index % pen.count]
            index += 1
            let samples = stroke.samples.filter { $0.x.isFinite && $0.y.isFinite }
            guard samples.count >= 2 else { continue }
            let t0 = samples[0].t
            var k = 0
            var first = true
            var lastIndex = -1
            while k < samples.count, built.count < targetEvents {
                // Первое событие — один сэмпл (касание), дальше пачки по четыре (перо R2).
                let take = first ? 1 : min(4, samples.count - k)
                let chunk = Array(samples[k..<(k + take)])
                built.append(Planned(points: chunk, begins: first, ends: false,
                                     offset: base + (chunk[0].t - t0)))
                lastIndex = built.count - 1
                k += take
                first = false
            }
            if lastIndex >= 0 { built[lastIndex].ends = true }
            strokesUsed += 1
            base += (samples[samples.count - 1].t - t0) + Self.strokeGap
        }
        plan = built
        eventCount = built.count
        strokeCount = strokesUsed
    }

    func restart(at now: Double) {
        cursor = 0
        startAt = now
    }

    var isExhausted: Bool { cursor >= plan.count }

    /// Сколько событий уже выдано — для сторожа прогона.
    var emitted: Int { cursor }

    /// Все события, чьё время пришло. Больше одного — это и есть «система отдала накопленное
    /// после медленного кадра»: ровно та ситуация, в которой схема A делает второй коммит.
    func dueEvents(for size: CGSize, at now: Double) -> [R11Event] {
        guard size.width > 1, size.height > 1 else { return [] }
        var events: [R11Event] = []
        while cursor < plan.count, events.count < Self.maxEventsPerTick {
            let planned = plan[cursor]
            let when = startAt + planned.offset
            guard now >= when else { break }
            cursor += 1
            events.append(R11Event(
                points: planned.points.map { sample in
                    TouchSample(
                        x: Float(Double(sample.x) / Double(sourceSize.width) * Double(size.width)),
                        y: Float(Double(sample.y) / Double(sourceSize.height) * Double(size.height)),
                        pressure: sample.pressure,
                        t: 0
                    )
                },
                beginsStroke: planned.begins,
                endsStroke: planned.ends,
                scheduled: when
            ))
        }
        return events
    }
}
