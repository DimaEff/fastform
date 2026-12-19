/// A neutral history snapshot matching `ff_doc_history` (`design/48 §2.12`,
/// `design/49 §2`). After reopen the history is empty.
struct HistoryState: Equatable, Hashable, Sendable, Codable {
    var canUndo: Bool
    var canRedo: Bool
    var undoDepth: UInt64
    var redoDepth: UInt64
    var generation: UInt64

    static let empty = HistoryState(
        canUndo: false,
        canRedo: false,
        undoDepth: 0,
        redoDepth: 0,
        generation: 0
    )

    init(
        canUndo: Bool = false,
        canRedo: Bool = false,
        undoDepth: UInt64 = 0,
        redoDepth: UInt64 = 0,
        generation: UInt64 = 0
    ) {
        self.canUndo = canUndo
        self.canRedo = canRedo
        self.undoDepth = undoDepth
        self.redoDepth = redoDepth
        self.generation = generation
    }
}
