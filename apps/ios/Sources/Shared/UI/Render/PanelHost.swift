import Foundation

/// Why a `PanelNode` cannot mount in a slot (`design/48 §3.2`, `§3.7`).
enum PanelHostError: Error, Equatable, Sendable, CustomStringConvertible {
    case invalidInstance
    case slotNotPluginPanel(SlotId)
    case zoneMismatch(slot: SlotId, slotZone: PanelZone, panelZone: PanelZone)

    var description: String {
        switch self {
        case .invalidInstance:
            "invalid plugin instance id"
        case .slotNotPluginPanel(let slot):
            "plugin panel is not mountable in `\(slot.rawValue)`"
        case .zoneMismatch(let slot, let slotZone, let panelZone):
            "panel zone `\(panelZone.rawValue)` does not match `\(slot.rawValue)` (`\(slotZone.rawValue)`)"
        }
    }
}

/// Placeholder reasons for rejected panel mounts.
enum PanelHostPlaceholder {
    static let outsideSlot: I18nKey = "placeholder.plugin_panel_outside_slot"
    static let zoneMismatch: I18nKey = "placeholder.plugin_panel_zone_mismatch"
}

/// Pure result of mounting a panel into a slot; invalid placements render a
/// placeholder instead of system chrome.
enum PanelRenderOutcome: Equatable, Sendable {
    case panel(PanelNode)
    case placeholder(reasonKey: I18nKey)
}

/// Host-owned panel mounting seam (`design/48 §4.8`, `§3.7`, `§3.9`).
///
/// Panels are declarative data mounted per host-issued plugin instance and
/// only under `plugin-panel.*`; they never mount under `canvas`, `toolbar`,
/// `overlay` or another host slot. Task 17 expands `PanelNode` consumption on
/// top of this guarded seam.
final class PanelHost {
    struct MountedPanel: Equatable, Sendable {
        var pluginId: PluginId
        var zone: PanelZone
        var slot: SlotId?
        var panel: PanelNode?
    }

    private var mounted: [PluginInstanceId: MountedPanel] = [:]

    var isEmpty: Bool { mounted.isEmpty }
    var mountedInstances: [PluginInstanceId] { mounted.keys.sorted() }

    /// Pure mount check: `plugin-panel.*` only and the panel's declared zone
    /// must match the sub-slot zone.
    static func outcome(slot: SlotId, panel: PanelNode) -> PanelRenderOutcome {
        guard slot.isPluginPanelSubSlot, let slotZone = slot.panelZone else {
            return .placeholder(reasonKey: PanelHostPlaceholder.outsideSlot)
        }
        guard panel.zone == slotZone else {
            return .placeholder(reasonKey: PanelHostPlaceholder.zoneMismatch)
        }
        return .panel(panel)
    }

    /// True only for `plugin-panel.<zone>` sub-slots.
    static func isAllowedSlot(_ slot: SlotId) -> Bool {
        slot.isPluginPanelSubSlot
    }

    @discardableResult
    func mount(
        instance: PluginInstanceId,
        pluginId: PluginId,
        zone: PanelZone,
        panel: PanelNode? = nil
    ) -> Bool {
        guard Self.isValidInstance(instance) else { return false }
        mounted[instance] = MountedPanel(
            pluginId: pluginId,
            zone: zone,
            slot: nil,
            panel: panel
        )
        return true
    }

    /// Slot-aware mount used by the renderer: rejects non-plugin-panel slots
    /// and panels declared for another zone, leaving no mounted UI behind.
    func mount(
        instance: PluginInstanceId,
        pluginId: PluginId,
        slot: SlotId,
        panel: PanelNode
    ) -> Result<MountedPanel, PanelHostError> {
        guard Self.isValidInstance(instance) else {
            return .failure(.invalidInstance)
        }
        guard slot.isPluginPanelSubSlot, let slotZone = slot.panelZone else {
            return .failure(.slotNotPluginPanel(slot))
        }
        guard panel.zone == slotZone else {
            return .failure(
                .zoneMismatch(slot: slot, slotZone: slotZone, panelZone: panel.zone)
            )
        }
        let mountedPanel = MountedPanel(
            pluginId: pluginId,
            zone: slotZone,
            slot: slot,
            panel: panel
        )
        mounted[instance] = mountedPanel
        return .success(mountedPanel)
    }

    func panel(instance: PluginInstanceId) -> MountedPanel? {
        mounted[instance]
    }

    func unmount(instance: PluginInstanceId) {
        mounted.removeValue(forKey: instance)
    }

    func unmountAll() {
        mounted.removeAll()
    }

    private static func isValidInstance(_ instance: PluginInstanceId) -> Bool {
        guard !instance.isEmpty, let first = instance.first else { return false }
        return first.isASCII && first.isLetter
    }
}
