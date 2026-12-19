import Foundation

/// Minimal host-owned panel mounting seam (`design/48 §4.8`).
///
/// Panels are declarative data mounted per host-issued plugin instance, not
/// host chrome and not a global decoration surface. Task 14 wires the concrete
/// renderer; this seam only validates the plugin-panel zone and lifecycle.
final class PanelHost {
    struct MountedPanel: Equatable, Sendable {
        var pluginId: PluginId
        var zone: PanelZone
        var panel: PanelNode?
    }

    private var mounted: [PluginInstanceId: MountedPanel] = [:]

    var isEmpty: Bool { mounted.isEmpty }
    var mountedInstances: [PluginInstanceId] { mounted.keys.sorted() }

    @discardableResult
    func mount(
        instance: PluginInstanceId,
        pluginId: PluginId,
        zone: PanelZone,
        panel: PanelNode? = nil
    ) -> Bool {
        guard !instance.isEmpty, let first = instance.first, first.isASCII, first.isLetter else {
            return false
        }
        mounted[instance] = MountedPanel(pluginId: pluginId, zone: zone, panel: panel)
        return true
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
}
