import Combine
import Foundation

/// The single owner of immutable `UiState` snapshots for one screen
/// (`design/48 §3.6`).
///
/// Views observe it with `@StateObject`; `@State` is reserved for ephemeral
/// interaction state. Presenters read a snapshot and are pure functions
/// `UiState -> UiNode`.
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

    /// Returns the current immutable snapshot.
    func snapshot() -> UiState { state }
}
