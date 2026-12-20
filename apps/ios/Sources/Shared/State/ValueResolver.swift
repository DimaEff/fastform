import Foundation

/// Neutral `ValueResolving` implementation over `UiState` (`design/50 §10.1`).
///
/// Stub for the Task 5 red commit; the resolution table lands in the feature
/// commit.
struct StateValueResolver: ValueResolving {
    var state: UiState

    init(state: UiState = UiState()) {
        self.state = state
    }

    func value(for ref: ValueRef) -> ControlValue? {
        _ = (state, ref)
        return nil
    }

    func isEnabled(_ ref: ValueRef) -> Bool {
        value(for: ref) == .bool(true)
    }

    func isSelected(_ option: SegmentedValue, for ref: ValueRef) -> Bool {
        _ = (state, option, ref)
        return false
    }
}
