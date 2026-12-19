import Foundation

/// Ephemeral presence snapshot of one actor (`design/48 §5`).
///
/// Presence is not document state: it never enters undo, save or export.
/// `color` is the frozen descriptor semantic token (`ColorToken`); the
/// deterministic palette color is `actorColor`
/// (`presence.actor[hash(ActorId) % 8]`).
struct Presence: Equatable, Hashable, Sendable {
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

    /// The deterministic actor color from `presence.actor[hash(ActorId) % 8]`.
    var actorColor: ActorColor { ActorColor.forActor(actor) }

    /// Neutral snapshot for `PresenceView` and slots.
    var view: PresenceView.Actor {
        PresenceView.Actor(
            actor: actor,
            displayName: displayName,
            color: color,
            cursor: cursor,
            selection: selection,
            lastSeen: lastSeen
        )
    }
}

/// A remote actor's selection: drawn in the actor color and never locally
/// selectable (`design/48 §5`).
struct RemoteSelection: Equatable, Hashable, Sendable {
    /// Remote selections never join the local selection or undo.
    static let isSelectable = false
    static let allowsHitTesting = false

    var actor: UInt64
    var actorColor: ActorColor
    var selection: SelectionSummary

    var isSelectable: Bool { Self.isSelectable }
    var allowsHitTesting: Bool { Self.allowsHitTesting }

    init(actor: UInt64, selection: SelectionSummary) {
        self.actor = actor
        self.actorColor = ActorColor.forActor(actor)
        self.selection = selection
    }

    init(presence: Presence) {
        self.init(actor: presence.actor, selection: presence.selection)
    }
}
