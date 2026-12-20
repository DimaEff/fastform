import Foundation

/// Per-frame scratch `FfStroke` preview for Pencil prediction
/// (`design/50 §9.1`). The scratch handle is never finished or applied.
///
/// Stub for the Task 5 red commit; the implementation lands in the feature
/// commit.
final class StrokePreviewScratch {
    static let maxSamples = 2000
    static let maxTailSamples = 16

    private let bridge: FastForm

    init(bridge: FastForm) {
        self.bridge = bridge
    }

    var isActive: Bool { false }

    /// Filters a predicted tail: finite coordinates/pressure/tilt, sorted by
    /// `tMicros`, zero `_reserved`, capped at `maxTailSamples`.
    static func sanitizeTail(_ samples: [SlotSample]) -> [SlotSample] {
        _ = samples
        return []
    }

    func begin(common: BuiltBrushParams, seed: UInt64) throws {
        _ = (bridge, common, seed)
        throw FastFormError(operation: "ff_stroke_begin", status: FfCode.unsupported)
    }

    func push(_ samples: [SlotSample]) throws {
        _ = samples
        throw FastFormError(operation: "ff_stroke_push", status: FfCode.unsupported)
    }

    func flush() throws {
        throw FastFormError(operation: "ff_stroke_flush", status: FfCode.unsupported)
    }

    func geometry() throws -> CanvasFrame {
        throw FastFormError(operation: "ff_stroke_geometry", status: FfCode.unsupported)
    }

    func reset() {}

    /// One-frame preview of delivered + sanitized predicted tail.
    func preview(
        common: BuiltBrushParams,
        seed: UInt64,
        delivered: [SlotSample],
        tail: [SlotSample]
    ) throws -> CanvasFrame {
        _ = (delivered, tail)
        try begin(common: common, seed: seed)
        defer { reset() }
        return try geometry()
    }
}
