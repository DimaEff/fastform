import Foundation

/// The single route of a `CommandId` (`design/48 §3.10`).
///
/// Host-imperative commands go directly to `DocumentEditing`/host and are not
/// effects; plugin commands route to a `command` slot through `SlotRuntime`.
enum CommandRoute: Equatable, Hashable, Sendable {
    case host
    case slot(SlotKind)

    var isHost: Bool {
        if case .host = self { return true }
        return false
    }
}
