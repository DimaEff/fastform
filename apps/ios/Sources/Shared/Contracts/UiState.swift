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
    /// Live `ff_doc_object_count`; `documentEmpty == (objectCount == 0)`.
    var objectCount: Int
    var exportFrame: ExportFrameState
    var exportDialog: ExportDialogState
    var exportFrameEditing: Bool
    var restyleDraft: RestyleDraftState?
    var importing: Bool
    var pencil: PencilPresentationState

    init(
        generation: UInt64 = 0,
        tool: ToolId = .brush,
        selection: SelectionSummary = .empty,
        camera: CameraState = CameraState(),
        saveState: SaveState = .clean,
        history: HistoryState = .empty,
        presence: PresenceView = .empty,
        stroke: StrokeSummary? = nil,
        objectCount: Int = 0,
        exportFrame: ExportFrameState = ExportFrameState(),
        exportDialog: ExportDialogState = ExportDialogState(),
        exportFrameEditing: Bool = false,
        restyleDraft: RestyleDraftState? = nil,
        importing: Bool = false,
        pencil: PencilPresentationState = PencilPresentationState()
    ) {
        self.generation = generation
        self.tool = tool
        self.selection = selection
        self.camera = camera
        self.saveState = saveState
        self.history = history
        self.presence = presence
        self.stroke = stroke
        self.objectCount = objectCount
        self.exportFrame = exportFrame
        self.exportDialog = exportDialog
        self.exportFrameEditing = exportFrameEditing
        self.restyleDraft = restyleDraft
        self.importing = importing
        self.pencil = pencil
    }

    var canUndo: Bool { history.canUndo }

    var canRedo: Bool { history.canRedo }

    /// Empty document is a live object count, not generation/selection
    /// (`design/50 §10.1`).
    var documentEmpty: Bool { objectCount == 0 }
}
