import Foundation

/// One typed event entering the state flow
/// `event -> UiAction -> CommandDispatcher -> domain -> UiState -> UiNode`
/// (`design/48 §3.6`).
///
/// Commands use the closed `CommandId` registry; state updates carry only
/// neutral `Shared/Contracts` DTOs.
enum UiAction: Equatable, Sendable {
    case command(CommandId)
    case selectTool(ToolId)
    case setToolOptionsPresented(Bool)
    case setInspectorPresented(Bool)
    case updateStroke(StrokeSummary?)
    case replaceState(UiState)
    case setControlValue(ref: ValueRef, value: ControlValue)
    case controlEnded(ref: ValueRef)
    case setExportFrameEditing(Bool)
    case updateObjectCount(Int)
}
