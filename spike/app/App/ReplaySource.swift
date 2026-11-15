import CoreGraphics
import Foundation

// R5: автоматический прогон. Сэмплы берутся из дампа R2 и выдаются пачками с частотой кадра,
// штрих — из 24 событий, после чего «подъём пера». Поток сэмплов один и тот же для обоих путей
// геометрии: иначе W1-AΔ сравнивал бы разный ввод.
//
// Это модель доставки, а не настоящий ввод: `t0` здесь — запланированный момент выдачи, поэтому
// абсолютная задержка в replay оптимистична на квантование доставки (R2: 16,4 мс). Для W1-A
// годится только `live`.

final class ReplaySource {
    struct Event {
        var points: [TouchSample]
        var beginsStroke: Bool
        var endsStroke: Bool
    }

    /// Сколько сэмплов в одном событии: у пера R2 было ×3,9 сэмпла на событие.
    let samplesPerEvent = 4
    /// Сколько событий в одном синтетическом штрихе.
    let eventsPerStroke = 24

    private let samples: [TouchSample]
    private let sourceSize: CGSize
    private var cursor = 0
    private var positionInStroke = 0

    var isEmpty: Bool { samples.isEmpty }

    init?(strokes: [Stroke], viewSize: CGSize) {
        guard viewSize.width > 1, viewSize.height > 1 else { return nil }
        let flat = strokes.flatMap { stroke in
            stroke.samples.filter { $0.x.isFinite && $0.y.isFinite }
        }
        guard flat.count >= 100 else { return nil }
        samples = flat
        sourceSize = viewSize
    }

    func restart() {
        cursor = 0
        positionInStroke = 0
    }

    /// Следующее событие, точки пересчитаны из вида дампа в текущий вид.
    func nextEvent(for size: CGSize) -> Event? {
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
        return Event(points: points, beginsStroke: beginsStroke, endsStroke: endsStroke)
    }
}
