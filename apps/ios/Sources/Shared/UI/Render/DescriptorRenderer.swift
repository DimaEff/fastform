import Foundation
import SwiftUI

/// Rendering primitive a `LeafKind` maps to (`design/48 §3.5`).
enum LeafPrimitive: String, Equatable, Hashable, Sendable {
    case text
    case icon
    case button
    case toggle
    case slider
    case colorSwatch = "color-swatch"
    case segmented
    case menu
    case spacer
    case divider
    case progress
    case canvasSurface = "canvas-surface"
    case poster
    case placeholder
    case imageThumb = "image-thumb"
    case canvasPreview = "canvas-preview"
}

/// Placeholder reason keys produced by the renderer guard.
enum RenderPlaceholderReason {
    static let unknownKind: I18nKey = DescriptorFallback.unknownKindReasonKey
    static let pluginPanelOutsideSlot: I18nKey = PanelHostPlaceholder.outsideSlot
    static let pluginPanelZoneMismatch: I18nKey = PanelHostPlaceholder.zoneMismatch
    static let canvasPreviewOutOfScope: I18nKey = "placeholder.canvas_preview_out_of_scope"
}

/// The closed read scope of a `canvas-preview` (`design/48 §3.7`–`§3.9`).
///
/// A preview may reference only the current selection or the current
/// viewport; another page/region is denied.
enum CanvasPreviewScope: String, Equatable, Hashable, Sendable {
    case selection
    case viewport

    static func resolve(_ previewRef: PreviewRef) -> CanvasPreviewScope? {
        CanvasPreviewScope(rawValue: previewRef)
    }

    static func isAllowed(_ previewRef: PreviewRef) -> Bool {
        resolve(previewRef) != nil
    }
}

/// Pure render plan for one `UiNode` (`design/48 §3.5`).
///
/// Every node keeps exactly the identity of its source `UiNode.id`; list
/// items keep their own item ids. Invalid plugin-panel placement and
/// out-of-scope canvas previews are downgraded to placeholders instead of
/// mounting UI.
struct RenderNode: Equatable, Hashable, Sendable {
    indirect enum Content: Equatable, Hashable, Sendable {
        case empty
        case leaf(Leaf, LeafPrimitive)
        case stack(axis: Axis, gap: SpaceToken, children: [RenderNode])
        case keyed(RenderNode)
        case list(items: [RenderNode], itemKey: ItemIDRef)
        case when(predicate: PredicateId, then: RenderNode, else: RenderNode?)
        case slot(name: SlotId, child: RenderNode)
        case pluginPanel(zone: PanelZone, pluginInstance: PluginInstanceId, panel: PanelNode)
        case placeholder(reasonKey: I18nKey)
    }

    var id: StableID
    var slot: SlotId
    var content: Content
    var a11y: A11yNode?
    var focusOrder: Int?
}

/// Pure `DescriptorRenderer`: maps `LeafKind` to a primitive, guards panel
/// placement/preview scope, and builds the identity-preserving plan used by
/// the SwiftUI `RenderedNodeView`.
enum DescriptorRenderer {
    /// Maps a closed `LeafKind` to its rendering primitive.
    static func primitive(for kind: LeafKind) -> LeafPrimitive {
        switch kind {
        case .text: .text
        case .icon: .icon
        case .button: .button
        case .toggle: .toggle
        case .slider: .slider
        case .colorSwatch: .colorSwatch
        case .segmented: .segmented
        case .menu: .menu
        case .spacer: .spacer
        case .divider: .divider
        case .progress: .progress
        case .canvasSurface: .canvasSurface
        case .poster: .poster
        case .placeholder: .placeholder
        case .imageThumb: .imageThumb
        case .canvasPreview: .canvasPreview
        }
    }

    /// Unknown wire kinds (outside the closed `LeafKind` enum) render
    /// `PlaceholderView`; a known kind never silently disappears.
    static func primitive(forRawKind rawKind: String) -> LeafPrimitive {
        guard let kind = LeafKind(rawValue: rawKind) else {
            return .placeholder
        }
        return primitive(for: kind)
    }

    /// The placeholder view for any unknown wire leaf kind.
    static func placeholderView(forRawKind rawKind: String) -> PlaceholderView {
        PlaceholderView(reasonKey: RenderPlaceholderReason.unknownKind)
    }

    /// The stable SwiftUI identity of a rendered node is its `UiNode.id`.
    static func identity(for node: UiNode) -> StableID { node.id }

    /// A plugin panel may mount only under a matching `plugin-panel.*` slot
    /// and never under `canvas`, `toolbar`, `overlay` or `dialogs`.
    static func canMountPluginPanel(
        nodeSlot: SlotId,
        zone: PanelZone,
        ancestorSlots: [SlotId]
    ) -> Bool {
        guard nodeSlot.isPluginPanelSubSlot, nodeSlot.panelZone == zone else {
            return false
        }
        return !ancestorSlots.contains { slot in
            switch slot.group {
            case .canvas, .toolbar, .overlay, .dialogs:
                true
            case .inspector, .emptyState, .status, .pluginPanel:
                false
            }
        }
    }

    /// Builds the pure render plan for a root node; identical input yields an
    /// identical plan and no state is mutated.
    static func plan(_ root: UiNode) -> RenderNode {
        plan(root, ancestors: [])
    }

    /// Builds the SwiftUI view for one node with every nested rendered node
    /// pinned by `.id(UiNode.id)`.
    static func view(
        for node: UiNode,
        environment: SlotEnvironment = SlotEnvironment()
    ) -> RenderedNodeView {
        RenderedNodeView(plan: plan(node), environment: environment)
    }

    private static func plan(_ node: UiNode, ancestors: [SlotId]) -> RenderNode {
        let content: RenderNode.Content
        switch node.content {
        case .empty:
            content = .empty
        case .leaf(let leaf):
            content = plan(leaf: leaf)
        case .stack(let axis, let gap, let children):
            let childAncestors = ancestors + [node.slot]
            content = .stack(
                axis: axis,
                gap: gap,
                children: children.map { plan($0, ancestors: childAncestors) }
            )
        case .keyed(let child):
            content = .keyed(plan(child, ancestors: ancestors + [node.slot]))
        case .list(let items, let itemKey):
            let childAncestors = ancestors + [node.slot]
            content = .list(
                items: items.map { plan($0, ancestors: childAncestors) },
                itemKey: itemKey
            )
        case .when(let predicate, let then, let otherwise):
            let childAncestors = ancestors + [node.slot]
            content = .when(
                predicate: predicate,
                then: plan(then, ancestors: childAncestors),
                else: otherwise.map { plan($0, ancestors: childAncestors) }
            )
        case .slot(let name, let child):
            content = .slot(
                name: name,
                child: plan(child, ancestors: ancestors + [node.slot, name])
            )
        case .pluginPanel(let zone, let instance, let panel):
            if node.slot.isPluginPanelSubSlot, node.slot.panelZone != zone {
                content = .placeholder(reasonKey: RenderPlaceholderReason.pluginPanelZoneMismatch)
            } else if canMountPluginPanel(
                nodeSlot: node.slot,
                zone: zone,
                ancestorSlots: ancestors
            ) {
                content = .pluginPanel(
                    zone: zone,
                    pluginInstance: instance,
                    panel: panel
                )
            } else {
                content = .placeholder(reasonKey: RenderPlaceholderReason.pluginPanelOutsideSlot)
            }
        }
        return RenderNode(
            id: node.id,
            slot: node.slot,
            content: content,
            a11y: node.a11y,
            focusOrder: node.focusOrder
        )
    }

    private static func plan(leaf: Leaf) -> RenderNode.Content {
        guard leaf.fields.kind == leaf.kind else {
            return .placeholder(reasonKey: RenderPlaceholderReason.unknownKind)
        }
        if leaf.kind == .canvasPreview {
            guard
                case .canvasPreview(let previewRef, _) = leaf.fields,
                CanvasPreviewScope.isAllowed(previewRef)
            else {
                return .placeholder(reasonKey: RenderPlaceholderReason.canvasPreviewOutOfScope)
            }
        }
        return .leaf(leaf, primitive(for: leaf.kind))
    }
}

/// Concrete SwiftUI view for a `RenderNode`; every node is pinned with
/// `.id(plan.id)` so SwiftUI never diffs structure by position
/// (`design/48 §3.5`).
struct RenderedNodeView: View {
    let plan: RenderNode
    let environment: SlotEnvironment

    var body: some View {
        Group {
            switch plan.content {
            case .empty:
                EmptyView()
            case .leaf(let leaf, let primitive):
                LeafPrimitiveView(
                    leaf: leaf,
                    primitive: primitive,
                    environment: environment
                )
            case .stack(let axis, let gap, let children):
                let spacing = environment.metrics.space(for: gap)
                if axis == .horizontal {
                    HStack(spacing: spacing) {
                        ForEach(children, id: \.id) { child in
                            RenderedNodeView(plan: child, environment: environment)
                        }
                    }
                } else {
                    VStack(alignment: .leading, spacing: spacing) {
                        ForEach(children, id: \.id) { child in
                            RenderedNodeView(plan: child, environment: environment)
                        }
                    }
                }
            case .keyed(let child):
                RenderedNodeView(plan: child, environment: environment)
            case .list(let items, _):
                VStack(alignment: .leading, spacing: environment.metrics.space(for: .space1)) {
                    ForEach(items, id: \.id) { item in
                        RenderedNodeView(plan: item, environment: environment)
                    }
                }
            case .when(_, let then, _):
                RenderedNodeView(plan: then, environment: environment)
            case .slot(_, let child):
                RenderedNodeView(plan: child, environment: environment)
            case .pluginPanel(let zone, let pluginInstance, let panel):
                PluginPanelLeafView(
                    zone: zone,
                    pluginInstance: pluginInstance,
                    panel: panel,
                    environment: environment
                )
            case .placeholder(let reasonKey):
                PlaceholderView(reasonKey: reasonKey)
            }
        }
        .id(plan.id)
    }
}
