import Foundation

/// Production `StrokeStyleReading`/`BrushParamsDrafting` over
/// `ff_doc_stroke_style` and `ff_brush_params_load/set/finish`
/// (`design/50 §6.3`, `§10.1`).
///
/// Stub for the Task 5 red commit; the implementation lands in the feature
/// commit.
final class StrokeStyleAdapter: StrokeStyleReading, BrushParamsDrafting {
    private let bridge: FastForm

    init(bridge: FastForm) {
        self.bridge = bridge
    }

    func readStrokeStyle(_ ids: [ObjIdRef]) throws -> StrokeStyleReadResult {
        _ = (bridge, ids)
        throw FastFormError(operation: "ff_doc_stroke_style", status: FfCode.unsupported)
    }

    func draftExtra(brush: BrushRef, fields: [String: ControlValue]) throws -> Data {
        _ = (bridge, brush, fields)
        throw FastFormError(operation: "ff_brush_params_load", status: FfCode.unsupported)
    }

    func decodeExtra(brush: BrushRef, extra: Data) throws -> [String: ControlValue] {
        _ = (bridge, brush, extra)
        throw FastFormError(operation: "ff_brush_params_load", status: FfCode.unsupported)
    }
}
