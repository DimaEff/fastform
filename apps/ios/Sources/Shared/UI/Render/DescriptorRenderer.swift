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

/// Value-binding descriptor for one interactive leaf (`design/50 §10.1`).
///
/// Adds the binding vocabulary without changing the closed `LeafKind`.
struct ValueBinding: Equatable, Hashable, Sendable {
    var valueRef: ValueRef
    var enabled: ValueRef?
    var selected: ValueRef?
}

extension DescriptorRenderer {
    /// The value ref a leaf reads and writes (fields first, then leaf ref).
    static func leafValueRef(_ leaf: Leaf) -> ValueRef? {
        switch leaf.fields {
        case .toggle(_, let ref):
            return ref
        case .slider(_, let ref, _, _, _):
            return ref
        case .colorSwatch(_, let ref):
            return ref
        case .segmented(_, let ref):
            return ref
        case .progress(_, let ref):
            return ref
        case .text(_, let ref):
            return ref ?? leaf.valueRef
        default:
            return leaf.valueRef
        }
    }

    /// Value-binding descriptor for an interactive leaf, if it has one.
    static func binding(for leaf: Leaf) -> ValueBinding? {
        guard let ref = leafValueRef(leaf) else { return nil }
        return ValueBinding(
            valueRef: ref,
            enabled: leaf.enabled,
            selected: leaf.selected
        )
    }
}

/// Pure state adapter for interactive leaf views (`design/50 §10.2`).
///
/// The SwiftUI layer only wraps these reads/writes/pushes in `Binding` and
/// `Slider`/`Toggle`/`Button` callbacks; the rules live here so the host
/// tests exercise the same path the rendered controls use.
enum LeafControl {
    static func controlValue(_ value: SegmentedValue) -> ControlValue {
        switch value {
        case .string(let text): .string(text)
        case .integer(let number): .integer(number)
        case .number(let number): .number(number)
        case .boolean(let flag): .bool(flag)
        }
    }

    static func isEnabled(_ leaf: Leaf, values: ValueResolving) -> Bool {
        guard let enabled = leaf.enabled else { return true }
        return values.isEnabled(enabled)
    }

    static func toggleIsOn(_ leaf: Leaf, values: ValueResolving) -> Bool {
        guard case .toggle(_, let ref) = leaf.fields else { return false }
        if case .bool(let value)? = values.value(for: ref) {
            return value
        }
        return false
    }

    static func sliderRange(_ leaf: Leaf) -> (min: Double, max: Double, step: Double) {
        guard case .slider(_, _, let min, let max, let step) = leaf.fields else {
            return (0, 1, 1)
        }
        let lower = min < max ? min : 0
        let upper = min < max ? max : 1
        return (lower, upper, step > 0 ? step : 1)
    }

    static func sliderValue(_ leaf: Leaf, values: ValueResolving) -> Double {
        let range = sliderRange(leaf)
        guard case .slider(_, let ref, _, _, _) = leaf.fields,
              let value = values.value(for: ref)
        else {
            return range.min
        }
        switch value {
        case .number(let number):
            return number
        case .integer(let number):
            return Double(number)
        default:
            return range.min
        }
    }

    static func setSlider(
        _ leaf: Leaf,
        value: Double,
        values: ValueResolving,
        events: ControlEventSink
    ) {
        guard isEnabled(leaf, values: values),
              let ref = DescriptorRenderer.leafValueRef(leaf)
        else { return }
        events.send(.setControlValue(ref: ref, value: .number(value)))
    }

    static func setToggle(
        _ leaf: Leaf,
        isOn: Bool,
        values: ValueResolving,
        events: ControlEventSink
    ) {
        guard isEnabled(leaf, values: values),
              let ref = DescriptorRenderer.leafValueRef(leaf)
        else { return }
        events.send(.setControlValue(ref: ref, value: .bool(isOn)))
    }

    static func endEditing(
        _ leaf: Leaf,
        values: ValueResolving,
        events: ControlEventSink
    ) {
        guard isEnabled(leaf, values: values),
              let ref = DescriptorRenderer.leafValueRef(leaf)
        else { return }
        events.send(.controlEnded(ref: ref))
    }

    static func colorValue(_ leaf: Leaf, values: ValueResolving) -> (isHex: Bool, string: String, rgba: UInt32)? {
        guard let ref = DescriptorRenderer.leafValueRef(leaf),
              let value = values.value(for: ref)
        else { return nil }
        switch value {
        case .string(let text):
            return (true, text, 0)
        case .integer(let number):
            return (false, "", UInt32(truncatingIfNeeded: number))
        default:
            return nil
        }
    }

    static func setColor(
        _ leaf: Leaf,
        value: ControlValue,
        values: ValueResolving,
        events: ControlEventSink
    ) {
        guard isEnabled(leaf, values: values),
              let ref = DescriptorRenderer.leafValueRef(leaf)
        else { return }
        switch value {
        case .string, .integer:
            events.send(.setControlValue(ref: ref, value: value))
        case .number, .bool:
            break
        }
    }

    static func isSelected(
        _ option: SegmentedOption,
        leaf: Leaf,
        values: ValueResolving
    ) -> Bool {
        if let selected = leaf.selected {
            return values.isEnabled(selected)
        }
        guard let ref = DescriptorRenderer.leafValueRef(leaf) else { return false }
        return values.isSelected(option.value, for: ref)
    }

    /// A segmented option value that names a closed host command dispatches
    /// through the host sink (the M4 path, e.g. `selection.mode.*`).
    static func optionCommand(_ option: SegmentedOption) -> CommandId? {
        guard case .string(let value) = option.value,
              let command = CommandId(rawValue: value),
              command.isBuiltIn
        else {
            return nil
        }
        return command
    }

    /// Activates one segmented option: command value → `CommandId`, otherwise a
    /// `setControlValue` event. Disabled leaves are a no-op.
    @discardableResult
    static func activate(
        option: SegmentedOption,
        leaf: Leaf,
        values: ValueResolving,
        events: ControlEventSink,
        dispatch: (CommandId) -> Void
    ) -> Bool {
        guard isEnabled(leaf, values: values) else { return false }
        if let command = optionCommand(option) {
            dispatch(command)
            return true
        }
        guard let ref = DescriptorRenderer.leafValueRef(leaf) else { return false }
        events.send(.setControlValue(ref: ref, value: controlValue(option.value)))
        return true
    }
}
