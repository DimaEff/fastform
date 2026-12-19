import Foundation

/// Minimal host-owned mounting seam for namespaced slot contributions
/// (`design/48 §4.8`).
///
/// It never creates chrome or a global decorator: contributions stay keyed by
/// their host-issued `PluginInstanceId`, are validated against the plugin's
/// namespace, and disappear on deactivate/unmount. Task 14 builds the actual
/// renderer on top of this seam.
final class SlotHost {
    private struct Mounted {
        var pluginId: PluginId
        var contributions: PluginContributions
    }

    private var mounted: [PluginInstanceId: Mounted] = [:]

    var isEmpty: Bool { mounted.isEmpty }
    var mountedInstances: [PluginInstanceId] { mounted.keys.sorted() }

    /// Mounts contributions only when every handler and view is scoped to the
    /// owning plugin's namespace. Host chrome and sibling namespaces fail.
    @discardableResult
    func mount(
        instance: PluginInstanceId,
        pluginId: PluginId,
        contributions: PluginContributions
    ) -> Bool {
        let slotsValid = contributions.slotHandlers.allSatisfy { ref in
            ref.namespace.owner == pluginId && ref.slot.isPluginPanelSubSlot
        }
        let viewsValid = contributions.objectViews.allSatisfy { view in
            view.typeId.belongs(to: pluginId)
        }
        guard slotsValid, viewsValid else { return false }
        mounted[instance] = Mounted(pluginId: pluginId, contributions: contributions)
        return true
    }

    func slotHandlers(instance: PluginInstanceId) -> [SlotHandlerRef]? {
        mounted[instance]?.contributions.slotHandlers
    }

    func objectViews(instance: PluginInstanceId) -> [ObjectView]? {
        mounted[instance]?.contributions.objectViews
    }

    func unmount(instance: PluginInstanceId) {
        mounted.removeValue(forKey: instance)
    }

    func unmountAll() {
        mounted.removeAll()
    }
}
