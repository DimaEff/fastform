import Foundation

/// Per-frame scratch `FfStroke` preview for Pencil prediction
/// (`design/50 §9.1`).
///
/// The scratch handle uses the same `params`/`seed` as the live stroke but is
/// **never** passed to `ff_stroke_finish` or applied: it is aborted and freed
/// after each preview frame. This class is the only place that owns a scratch
/// `FfStroke` handle; no document call is involved.
final class StrokePreviewScratch {
    /// Prediction is disabled once the live stroke grows past this cap.
    static let maxSamples = 2000
    /// Maximum number of predicted tail samples per frame.
    static let maxTailSamples = 16

    private let bridge: FastForm
    private let acceptance: AcceptanceHarness
    private var stroke: OpaquePointer?

    init(bridge: FastForm, acceptance: AcceptanceHarness = .inactive) {
        self.bridge = bridge
        self.acceptance = acceptance
    }

    deinit {
        reset()
    }

    var isActive: Bool { stroke != nil }

    /// Filters a predicted tail: finite x/y/pressure/tilt, strictly
    /// non-decreasing `tMicros`, zero `_reserved` (enforced on push), capped
    /// at `maxTailSamples`. Invalid or out-of-order samples are dropped.
    static func sanitizeTail(_ samples: [SlotSample]) -> [SlotSample] {
        var result: [SlotSample] = []
        var lastTime: UInt64?
        for sample in samples {
            guard sample.x.isFinite, sample.y.isFinite,
                  sample.pressure.isFinite, sample.tiltX.isFinite, sample.tiltY.isFinite
            else {
                continue
            }
            if let lastTime, sample.tMicros < lastTime {
                continue
            }
            lastTime = sample.tMicros
            result.append(SlotSample(
                x: sample.x,
                y: sample.y,
                pressure: sample.pressure,
                tiltX: sample.tiltX,
                tiltY: sample.tiltY,
                tMicros: sample.tMicros
            ))
            if result.count == maxTailSamples {
                break
            }
        }
        return result
    }

    func begin(common: BuiltBrushParams, seed: UInt64) throws {
        reset()
        var params = FfBrushParams()
        params.size = common.size
        params.opacity = common.opacity
        params.color = common.color
        params.reserved = 0
        var pointer: OpaquePointer?
        let status = common.extra.withUnsafeBufferPointer { buffer in
            ff_stroke_begin(
                &params,
                common.extra.isEmpty ? nil : buffer.baseAddress,
                buffer.count,
                seed,
                &pointer
            )
        }
        guard status == FfCode.ok, let pointer else {
            throw FastFormError(operation: "ff_stroke_begin", status: status)
        }
        stroke = pointer
    }

    func push(_ samples: [SlotSample]) throws {
        guard let stroke else {
            throw FastFormError(operation: "ff_stroke_push", status: FfCode.invalidArgument)
        }
        let raw = samples.map(FfiMapping.ffSample)
        let status = raw.withUnsafeBufferPointer { buffer in
            ff_stroke_push(stroke, buffer.baseAddress, buffer.count)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_stroke_push", status: status)
        }
    }

    func flush() throws {
        guard let stroke else {
            throw FastFormError(operation: "ff_stroke_flush", status: FfCode.invalidArgument)
        }
        let status = ff_stroke_flush(stroke)
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_stroke_flush", status: status)
        }
    }

    func geometry() throws -> CanvasFrame {
        guard let stroke else {
            throw FastFormError(operation: "ff_stroke_geometry", status: FfCode.invalidArgument)
        }
        var view = FfGeometryView()
        let status = ff_stroke_geometry(stroke, &view)
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_stroke_geometry", status: status)
        }
        return FfiMapping.canvasFrame(view)
    }

    /// Aborts and frees the scratch handle; safe to call repeatedly.
    func reset() {
        if let stroke {
            ff_stroke_abort(stroke)
            ff_stroke_free(stroke)
            self.stroke = nil
        }
    }

    /// One-frame preview of `delivered` plus a sanitized predicted tail.
    ///
    /// The predicted tail is dropped past `maxSamples` (cap) and never
    /// reaches the document; the scratch handle is always aborted and freed.
    func preview(
        common: BuiltBrushParams,
        seed: UInt64,
        delivered: [SlotSample],
        tail: [SlotSample]
    ) throws -> CanvasFrame {
        let startNs = acceptance.beginMeasurement()
        Signposts.event(.previewReplay)
        try begin(common: common, seed: seed)
        defer { reset() }
        try push(delivered)
        var replaySamples = delivered.count
        if delivered.count < Self.maxSamples {
            let limit = min(Self.maxTailSamples, Self.maxSamples - delivered.count)
            let sanitized = Self.sanitizeTail(tail)
            let bounded = Array(sanitized.prefix(max(0, limit)))
            if !bounded.isEmpty {
                try push(bounded)
                replaySamples += bounded.count
            }
        }
        try flush()
        let frame = try geometry()
        if let startNs,
           let endNs = acceptance.timestamp(),
           (1...Self.maxSamples).contains(replaySamples) {
            acceptance.recordPreviewReplay(
                startNs: startNs,
                endNs: endNs,
                samples: replaySamples
            )
        }
        return frame
    }
}
