import Foundation

/// Dispatches commands and UI actions through the single-route
/// `CommandRouter` (`design/48 §3.6`, `§3.10`).
///
/// Host commands (`undo`, `redo`, `save`, `open`, `export`) bypass
/// `SlotRuntime` and are never effects; plugin commands route to a `command`
/// slot. Unknown commands fail the registry check instead of being ignored.
final class CommandDispatcher {
    let router: CommandRouter

    init(router: CommandRouter = CommandRouter()) {
        self.router = router
    }

    /// Routes one closed `CommandId`.
    func dispatch(
        _ command: CommandId,
        host: HostCommandSink,
        slotInvoker: (CommandId) -> Result<[Effect], SlotError> = { _ in .success([]) }
    ) throws -> Result<CommandDispatchResult, SlotError> {
        try router.dispatch(command, host: host, slotInvoker: slotInvoker)
    }

    /// Routes a typed `UiAction`; state-only actions return `nil` and are
    /// applied to `UiStateStore` by the owner.
    func dispatch(
        _ action: UiAction,
        host: HostCommandSink,
        slotInvoker: (CommandId) -> Result<[Effect], SlotError> = { _ in .success([]) }
    ) throws -> Result<CommandDispatchResult, SlotError>? {
        switch action {
        case .command(let command):
            return try dispatch(command, host: host, slotInvoker: slotInvoker)
        case .selectTool(let tool):
            return try dispatch(tool.command, host: host, slotInvoker: slotInvoker)
        case .setToolOptionsPresented, .setInspectorPresented, .updateStroke, .replaceState,
             .setControlValue, .controlEnded, .setExportFrameEditing, .updateObjectCount:
            return nil
        }
    }
}
