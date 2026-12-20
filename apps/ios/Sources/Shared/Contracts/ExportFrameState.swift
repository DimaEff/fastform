/// Local export frame vocabulary (`design/50 §7.1`). The frame is view state,
/// never part of the document, change set, undo or generation.
enum ExportFrameMode: String, Equatable, Sendable {
    case content
    case custom
}

/// Per-document export frame state (`design/50 §7.1`). Default is the content
/// bounds plus padding; a custom frame is valid when its sides are at least
/// 16 pt and finite.
struct ExportFrameState: Equatable, Sendable {
    static let minSide: Float = 16

    var mode: ExportFrameMode
    var frame: RectRef?

    init(mode: ExportFrameMode = .content, frame: RectRef? = nil) {
        self.mode = mode
        self.frame = frame
    }

    /// The custom frame when it is present, finite and at least 16×16 pt.
    var validFrame: RectRef? {
        guard let frame,
              frame.x.isFinite, frame.y.isFinite,
              frame.w.isFinite, frame.h.isFinite,
              frame.w >= Self.minSide, frame.h >= Self.minSide
        else {
            return nil
        }
        return frame
    }
}
