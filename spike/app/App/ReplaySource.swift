import CoreGraphics
import Foundation
import QuartzCore

// R5: автоматический прогон. Сэмплы берутся из дампа R2 и выдаются пачками с частотой кадра,
// штрих — из 24 событий, после чего «подъём пера». Поток сэмплов один и тот же для обоих путей
// геометрии: иначе W1-AΔ сравнивал бы разный ввод.
//
// Это модель доставки, а не настоящий ввод: `t0` здесь — запланированный момент выдачи, поэтому
// абсолютная задержка в replay оптимистична на квантование доставки (R2: 16,4 мс). Для W1-A
// годится только `live`.

final class ReplaySource {
    /// Когда выдавать события: `steady` — по событию каждый тик дисплея (сплошной поток, как
    /// в R5/R5b), `recorded` — по исходным временам дампа, с паузами между штрихами (R5c:
    /// проверка схемы на ритме живой руки).
    enum Rhythm: String { case steady, recorded }

    struct Event {
        var points: [TouchSample]
        var beginsStroke: Bool
        var endsStroke: Bool
        /// Момент события по часам приложения: для `steady` — момент выдачи, для `recorded` —
        /// запланированный по дампу. Служит `t0` замера, как `UITouch.timestamp` на живой руке.
        var scheduled: Double
    }

    /// Сколько сэмплов в одном событии: у пера R2 было ×3,9 сэмпла на событие.
    let samplesPerEvent = 4
    /// Сколько событий в одном синтетическом штрихе.
    let eventsPerStroke = 24

    private let samples: [TouchSample]
    private let sourceSize: CGSize
    private let rhythm: Rhythm
    /// Запланированные моменты событий от первого сэмпла дампа, секунды. Только для `recorded`.
    private let offsets: [Double]
    private var cursor = 0
    private var positionInStroke = 0
    /// Сколько событий выдано с последнего `restart` — индекс в `offsets`.
    private var emitted = 0
    /// Момент `restart` по часам приложения — от него отсчитываются `offsets`.
    private var startAt: Double = 0

    var isEmpty: Bool { samples.isEmpty }

    /// Поток в ритме дампа конечен: события кончились. `steady` не кончается никогда — он
    /// циклически повторяет сэмплы, чтобы длинная ячейка не встала.
    var isExhausted: Bool { rhythm == .recorded && emitted >= offsets.count }

    init?(strokes: [Stroke], viewSize: CGSize, rhythm: Rhythm = .steady) {
        guard viewSize.width > 1, viewSize.height > 1 else { return nil }
        let flat = strokes.flatMap { stroke in
            stroke.samples.filter { $0.x.isFinite && $0.y.isFinite }
        }
        guard flat.count >= 100 else { return nil }
        samples = flat
        sourceSize = viewSize
        self.rhythm = rhythm
        // Времена событий — по первому сэмплу каждой группы: паузы между штрихами сохраняются,
        // потому что `t` в дампе — настоящий `UITouch.timestamp`.
        var marks: [Double] = []
        marks.reserveCapacity(flat.count / 4 + 1)
        if let first = flat.first?.t {
            var index = 0
            while index < flat.count {
                marks.append(flat[index].t - first)
                index += 4
            }
        }
        offsets = marks
    }

    func restart() {
        cursor = 0
        positionInStroke = 0
        emitted = 0
        startAt = CACurrentMediaTime()
    }

    /// Следующее событие, если его время пришло; точки пересчитаны из вида дампа в текущий вид.
    func nextEvent(for size: CGSize, at now: Double) -> Event? {
        switch rhythm {
        case .steady:
            return makeEvent(for: size)
        case .recorded:
            // Время проверяется до того, как сэмплы взяты из курсора: иначе ранний вызов съел бы
            // группу сэмплов, а событие не выдал.
            guard emitted < offsets.count else { return nil }
            let mark = startAt + offsets[emitted]
            guard now >= mark, let event = makeEvent(for: size) else { return nil }
            // Одно событие за тик: если тик опоздал, догонять пачкой нельзя — на живой руке
            // доставка тоже идёт не чаще кадра.
            emitted += 1
            return Event(points: event.points, beginsStroke: event.beginsStroke,
                         endsStroke: event.endsStroke, scheduled: mark)
        }
    }

    private func makeEvent(for size: CGSize) -> Event? {
        guard !samples.isEmpty, sourceSize.width > 1, sourceSize.height > 1,
              size.width > 1, size.height > 1 else { return nil }
        var points: [TouchSample] = []
        points.reserveCapacity(samplesPerEvent)
        for _ in 0..<samplesPerEvent {
            let sample = samples[cursor % samples.count]
            cursor += 1
            points.append(TouchSample(
                x: Float(Double(sample.x) / Double(sourceSize.width) * Double(size.width)),
                y: Float(Double(sample.y) / Double(sourceSize.height) * Double(size.height)),
                pressure: sample.pressure,
                t: 0
            ))
        }
        let beginsStroke = positionInStroke == 0
        positionInStroke += 1
        var endsStroke = false
        if positionInStroke >= eventsPerStroke {
            positionInStroke = 0
            endsStroke = true
        }
        return Event(points: points, beginsStroke: beginsStroke, endsStroke: endsStroke,
                     scheduled: CACurrentMediaTime())
    }
}
