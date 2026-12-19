/// An immutable state snapshot that presenters turn into `UiNode` trees
/// (`design/48 §3.6`). It carries only neutral Contracts DTOs, never domain
/// models from `Entities`.
struct UiState: Equatable, Sendable {
    var generation: UInt64
    var tool: ToolId
    var selection: SelectionSummary
    var camera: CameraState
    var saveState: SaveState
    var history: HistoryState
    var presence: PresenceView
    /// Summary of the selected stroke for the read-only inspector section.
    var stroke: StrokeSummary?

    init(
        generation: UInt64 = 0,
        tool: ToolId = .brush,
        selection: SelectionSummary = .empty,
        camera: CameraState = CameraState(),
        saveState: SaveState = .clean,
        history: HistoryState = .empty,
        presence: PresenceView = .empty,
        stroke: StrokeSummary? = nil
    ) {
        self.generation = generation
        self.tool = tool
        self.selection = selection
        self.camera = camera
        self.saveState = saveState
        self.history = history
        self.presence = presence
        self.stroke = stroke
    }

    var canUndo: Bool { history.canUndo }

    var canRedo: Bool { history.canRedo }

    var documentEmpty: Bool { generation == 0 && selection.isEmpty }
}
