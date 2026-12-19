import Combine
import Foundation

/// Ephemeral store of actor presence keyed by `ActorId` (`design/48 §5`).
///
/// The dictionary is private; every exposed list is sorted by `ActorId`
/// (never dictionary order). The store has no document, history or export
/// dependency: presence updates never change undo or exported bytes. There is
/// no network, iCloud, CRDT or remote undo.
final class PresenceStore: ObservableObject, PresenceSource {
    /// Ordered snapshot events for the screen.
    @Published private(set) var presences: [Presence]

    private var byActor: [UInt64: Presence]

    init(presences: [Presence] = []) {
        var map: [UInt64: Presence] = [:]
        for presence in presences {
            map[presence.actor] = presence
        }
        byActor = map
        self.presences = map.values.sorted { $0.actor < $1.actor }
    }

    /// Neutral snapshot for `UiState` and slots, ordered by `ActorId`.
    var presenceView: PresenceView {
        PresenceView(actors: presences.map(\.view))
    }

    /// Remote selections that the overlay draws in actor colors.
    var remoteSelections: [RemoteSelection] {
        presences.compactMap { presence in
            guard !presence.selection.isEmpty else { return nil }
            return RemoteSelection(presence: presence)
        }
    }

    func upsert(_ presence: Presence) {
        byActor[presence.actor] = presence
        publish()
    }

    func remove(actor: UInt64) {
        byActor.removeValue(forKey: actor)
        publish()
    }

    func replaceAll(_ list: [Presence]) {
        var map: [UInt64: Presence] = [:]
        for presence in list {
            map[presence.actor] = presence
        }
        byActor = map
        publish()
    }

    func clear() {
        byActor.removeAll()
        publish()
    }

    private func publish() {
        presences = byActor.values.sorted { $0.actor < $1.actor }
    }

    /// Local stub with two actors for overlay, color and follow checks; no
    /// network. Actors 1/2 use the localized `presence.actor.one/two` labels
    /// and deterministic `ActorColor` values.
    static func localStub() -> PresenceStore {
        PresenceStore(presences: [
            Presence(
                actor: 2,
                displayName: nil,
                color: .colorSelection,
                cursor: PointRef(x: 300, y: 160),
                selection: SelectionSummary(
                    ids: [ObjIdRef(actor: 2, counter: 1)],
                    bounds: RectRef(x: 280, y: 140, w: 120, h: 80),
                    handles: [],
                    transform: []
                ),
                lastSeen: 2
            ),
            Presence(
                actor: 1,
                displayName: nil,
                color: .colorPlugin,
                cursor: PointRef(x: 120, y: 220),
                selection: .empty,
                lastSeen: 1
            ),
        ])
    }
}

/// Camera follower mode (`design/48 §5`: follow/stop/return; stop on local
/// input).
enum CameraFollowMode: Equatable, Sendable {
    case local
    case following(UInt64)
}

/// Camera follow hook over remote actors (`design/48 §5`).
///
/// Follow tracks a remote actor until local input (`stop`) or an explicit
/// `returnToLocal` returns the viewport to the local camera. It holds no
/// document state and never writes undo or export.
final class CameraFollower {
    private(set) var mode: CameraFollowMode = .local

    var isFollowing: Bool {
        if case .following = mode { return true }
        return false
    }

    var followedActor: UInt64? {
        if case .following(let actor) = mode { return actor }
        return nil
    }

    /// Starts following `actor`.
    func follow(actor: UInt64) {
        mode = .following(actor)
    }

    /// Stops following and returns to the local viewport. Returns true when a
    /// follow was active.
    @discardableResult
    func stop() -> Bool {
        guard isFollowing else { return false }
        mode = .local
        return true
    }

    /// Returns to the local viewport; idempotent.
    func returnToLocal() {
        mode = .local
    }

    /// Any local input stops camera follow (`design/48 §5`).
    @discardableResult
    func noteLocalInput() -> Bool {
        stop()
    }
}
