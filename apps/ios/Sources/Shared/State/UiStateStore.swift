import Combine
import Foundation

/// The single owner of immutable `UiState` snapshots for one screen
/// (`design/48 §3.6`).
///
/// Views observe it with `@StateObject`; `@State` is reserved for ephemeral
/// interaction state. Presenters read a snapshot and are pure functions
/// `UiState -> UiNode`. No FFI types cross this store.
final class UiStateStore: ObservableObject {
    @Published private(set) var state: UiState

    init(state: UiState = UiState()) {
        self.state = state
    }

    /// Replaces the snapshot and returns it.
    @discardableResult
    func replace(with newState: UiState) -> UiState {
        state = newState
        return state
    }

    /// Applies a synchronous update to a copy and publishes the new snapshot.
    @discardableResult
    func update(_ transform: (inout UiState) -> Void) -> UiState {
        var next = state
        transform(&next)
        state = next
        return state
    }

    /// Applies the host-owned state actions (`replaceState`,
    /// `updateObjectCount`, frame-editing and tool selection) to the snapshot
    /// (`design/50 §10.1`). Command/control actions are routed elsewhere.
    @discardableResult
    func apply(_ action: UiAction) -> UiState {
        switch action {
        case .replaceState(let newState):
            return replace(with: newState)
        case .updateObjectCount(let count):
            return update { $0.objectCount = max(0, count) }
        case .setExportFrameEditing(let editing):
            return update { $0.exportFrameEditing = editing }
        case .selectTool(let tool):
            return update { $0.tool = tool }
        case .updateStroke(let stroke):
            return update { $0.stroke = stroke }
        case .command, .setToolOptionsPresented, .setInspectorPresented,
             .setControlValue, .controlEnded:
            return state
        }
    }

    /// Returns the current immutable snapshot.
    func snapshot() -> UiState { state }
}
