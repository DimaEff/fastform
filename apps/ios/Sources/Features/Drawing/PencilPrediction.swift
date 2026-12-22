import Foundation

/// Pencil prediction policy and lifecycle (`design/50 §9.1`).
///
/// Prediction is representation-only: the predicted tail is capped at 16
/// samples and never enters the live stroke samples, the document, a change
/// set, undo, save, export or a golden. Above `maxSamples` the tail is
/// disabled for the rest of the stroke (M4 path).
struct PencilPredictionPolicy: Equatable, Sendable {
    static let maxSamples = 2000
    static let maxTailSamples = 16

    var isEnabled: Bool = true

    /// Filters a predicted tail: finite coordinates/pressure/tilt,
    /// non-decreasing `tMicros`, cap 16 and only for Pencil touches.
    static func sanitize(_ samples: [SlotSample]) -> [SlotSample] {
        var result: [SlotSample] = []
        var lastTime: UInt64?
        for sample in samples {
            guard sample.x.isFinite, sample.y.isFinite,
                  sample.pressure.isFinite,
                  sample.tiltX.isFinite, sample.tiltY.isFinite
            else {
                continue
            }
            if let lastTime, sample.tMicros < lastTime {
                continue
            }
            lastTime = sample.tMicros
            result.append(sample)
            if result.count == maxTailSamples {
                break
            }
        }
        return result
    }

    func tail(
        kind: TouchKind,
        deliveredCount: Int,
        predicted: [SlotSample]
    ) -> [SlotSample] {
        guard isEnabled, kind == .pencil else { return [] }
        guard deliveredCount < Self.maxSamples else { return [] }
        let limit = min(Self.maxTailSamples, Self.maxSamples - deliveredCount)
        return Array(Self.sanitize(predicted).prefix(max(0, limit)))
    }
}

/// Per-stroke prediction state: delivered samples plus the current predicted
/// tail for the scratch preview (`design/50 §9.1`).
final class PencilPredictionController {
    let policy: PencilPredictionPolicy

    private(set) var kind: TouchKind = .direct
    private(set) var delivered: [SlotSample] = []
    private(set) var tail: [SlotSample] = []
    private(set) var isPredictionSuppressed = false

    init(policy: PencilPredictionPolicy = PencilPredictionPolicy()) {
        self.policy = policy
    }

    /// UI-budget observability: true when the live stroke grew past 2000
    /// samples and prediction was disabled until lift.
    var isAboveSampleCap: Bool { delivered.count > PencilPredictionPolicy.maxSamples }

    func begin(kind: TouchKind) {
        self.kind = kind
        delivered = []
        tail = []
        isPredictionSuppressed = false
    }

    /// Appends delivered samples and rebuilds the predicted tail. Returns the
    /// tail for this frame (empty for `.direct`, disabled prediction or above
    /// the cap).
    @discardableResult
    func append(delivered newSamples: [SlotSample], predicted: [SlotSample]) -> [SlotSample] {
        delivered.append(contentsOf: newSamples)
        if delivered.count > PencilPredictionPolicy.maxSamples {
            isPredictionSuppressed = true
        }
        if isPredictionSuppressed || delivered.count >= PencilPredictionPolicy.maxSamples {
            tail = []
            return []
        }
        tail = policy.tail(
            kind: kind,
            deliveredCount: delivered.count,
            predicted: predicted
        )
        return tail
    }

    /// Tail is cleared immediately on lift/cancel; the final frame is the
    /// delivered samples only.
    @discardableResult
    func end() -> [SlotSample] {
        tail = []
        return delivered
    }

    func reset() {
        delivered = []
        tail = []
        isPredictionSuppressed = false
        kind = .direct
    }
}
