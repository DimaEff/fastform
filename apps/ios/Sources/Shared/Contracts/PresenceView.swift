/// A neutral snapshot of ephemeral presence for the overlay and avatar stack.
///
/// Presence is not document state: it never enters undo or export, and the
/// actor order is always deterministic (sorted by `ActorId`).
struct PresenceView: Equatable, Hashable, Sendable {
    /// One remote actor's ephemeral cursor/selection snapshot.
    struct Actor: Equatable, Hashable, Sendable {
        var actor: UInt64
        var displayName: String?
        var color: ColorToken
        var cursor: PointRef?
        var selection: SelectionSummary
        var lastSeen: UInt64

        init(
            actor: UInt64,
            displayName: String? = nil,
            color: ColorToken = .colorPlugin,
            cursor: PointRef? = nil,
            selection: SelectionSummary = .empty,
            lastSeen: UInt64 = 0
        ) {
            self.actor = actor
            self.displayName = displayName
            self.color = color
            self.cursor = cursor
            self.selection = selection
            self.lastSeen = lastSeen
        }
    }

    var actors: [Actor]

    static let empty = PresenceView()

    init(actors: [Actor] = []) {
        self.actors = actors.sorted { $0.actor < $1.actor }
    }
}
