/// Neutral restyle draft state (`design/50 §10.1`).
struct RestyleDraftState: Equatable, Sendable {
    var style: StrokeStyleDraft
    var targetIds: [ObjIdRef]

    init(style: StrokeStyleDraft, targetIds: [ObjIdRef]) {
        self.style = style
        self.targetIds = targetIds
    }
}
