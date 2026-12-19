import Foundation
import SwiftUI

/// Host-owned mounting seam for namespaced slot contributions and the
/// `UiNode` composition root (`design/48 §3.5`, `§4.8`).
///
/// It never creates chrome or a global decorator: contributions stay keyed by
/// their host-issued `PluginInstanceId`, are validated against the plugin's
/// namespace, and disappear on deactivate/unmount. `render(_:)` builds the
/// pure `RenderNode` plan and wraps the tree in `SlotView` with the renderer
/// environment.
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

    // MARK: - UiNode composition

    /// Collects the pure render plan for a root `UiNode`; invalid plugin panel
    /// placements and out-of-scope previews become placeholders.
    func compose(_ root: UiNode) -> RenderNode {
        DescriptorRenderer.plan(root)
    }

    /// Renders one `UiNode` tree through `SlotView` with the host environment.
    func render(
        _ root: UiNode,
        environment: SlotEnvironment = SlotEnvironment()
    ) -> SlotHostRenderView {
        SlotHostRenderView(root: root, environment: environment)
    }
}

/// SwiftUI shell for one `UiNode` tree; every node inside is pinned by
/// `.id(UiNode.id)` in `RenderedNodeView`.
struct SlotHostRenderView: View {
    let root: UiNode
    let environment: SlotEnvironment

    var body: some View {
        SlotView(slot: root.slot, environment: environment) {
            RenderedNodeView(
                plan: DescriptorRenderer.plan(root),
                environment: environment
            )
        }
    }
}
