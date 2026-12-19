import Foundation

/// Host-issued slot namespace for one plugin (`design/48 §4.8`).
///
/// A plugin owns only its `plugin-panel.<zone>` mount slots, never a system
/// slot. The namespace value is part of every `SlotHandlerRef` so the host
/// can reject a contribution that tries to land in a sibling's namespace.
struct SlotNamespace: Equatable, Hashable, Sendable, Codable {
    let owner: PluginId
    let prefix: String

    init(owner: PluginId) {
        self.owner = owner
        self.prefix = "plugin.\(owner.rawValue)"
    }

    /// Owns only the mountable `plugin-panel.<zone>` sub-slots.
    func owns(_ slot: SlotId) -> Bool {
        slot.isPluginPanelSubSlot
    }

    /// True only when `candidate` is this namespace's owner and the slot is a
    /// mountable plugin-panel sub-slot.
    func owns(_ slot: SlotId, ownedBy candidate: PluginId) -> Bool {
        candidate == owner && owns(slot)
    }
}
