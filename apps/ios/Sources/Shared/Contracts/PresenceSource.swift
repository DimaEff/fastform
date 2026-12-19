/// Neutral read-only source of ephemeral presence snapshots (`design/48 §5`,
/// `§6.1`).
///
/// `Shared/Contracts` cannot reference `Entities/Presence`, so the protocol
/// speaks the neutral `PresenceView` DTO; `Entities/Presence/PresenceStore`
/// conforms and publishes its actors ordered by `ActorId`. There is no
/// network, iCloud, CRDT or remote undo in M4.
protocol PresenceSource: AnyObject {
    /// Ephemeral actors ordered by `ActorId` for slots and overlays.
    var presenceView: PresenceView { get }
}
