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
    static let revoked: I18nKey = PanelPlaceholderKey.revoked
    static let error: I18nKey = PanelPlaceholderKey.error
}

/// Pure result of mounting a panel into a slot; invalid placements render a
/// placeholder instead of system chrome.
enum PanelRenderOutcome: Equatable, Sendable {
    case panel(PanelNode)
    case placeholder(reasonKey: I18nKey)
}

/// Host-owned More sheet chrome (`design/48 §4.2`): a 320×480 scrollable
/// host container, never a `PanelNode` widget or element.
struct PanelMoreSheet: Equatable, Sendable {
    static let width: CGFloat = 320
    static let height: CGFloat = 480

    var panel: PanelNode

    var isScrollable: Bool { true }
}

/// Split of a normalized panel into the popover controls and host More
/// chrome (`design/48 §4.2`: `max_visible = 3`, advanced always in More).
struct PanelSplit: Equatable, Sendable {
    var visible: PanelNode
    var more: PanelMoreSheet?
    var placeholderReasonKey: I18nKey?
}

/// Host-owned panel mounting seam (`design/48 §4.8`, `§3.7`, `§3.9`).
///
/// Panels are declarative data mounted per host-issued plugin instance and
/// only under `plugin-panel.*`; they never mount under `canvas`, `toolbar`,
/// `overlay` or another host slot. Task 17 consumes the full `PanelNode`:
/// visible controls stay in the panel, overflow moves to the host-owned More
/// sheet, invalid panels and revoked fixture tokens unmount to placeholders.
final class PanelHost {
    struct MountedPanel: Equatable, Sendable {
        var pluginId: PluginId
        var zone: PanelZone
        var slot: SlotId?
        var panel: PanelNode?
        var moreSheet: PanelMoreSheet?
        var token: CapabilityToken?
        var placeholderReasonKey: I18nKey?

        init(
            pluginId: PluginId,
            zone: PanelZone,
            slot: SlotId?,
            panel: PanelNode?,
            moreSheet: PanelMoreSheet? = nil,
            token: CapabilityToken? = nil,
            placeholderReasonKey: I18nKey? = nil
        ) {
            self.pluginId = pluginId
            self.zone = zone
            self.slot = slot
            self.panel = panel
            self.moreSheet = moreSheet
            self.token = token
            self.placeholderReasonKey = placeholderReasonKey
        }
    }

    /// `max_visible = floor((220 − header 32 − padding 16) / row 44) = 3`.
    static let maxVisibleControls = PanelNode.maxVisibleControls
    /// Host-owned More sheet size 320×480 pt (`design/48 §4.2`).
    static let moreSheetSize = SlotSize(
        width: PanelMoreSheet.width,
        height: PanelMoreSheet.height
    )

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

    /// Builds a host placeholder panel for a rejected/missing/revoked panel.
    static func placeholderPanel(
        zone: PanelZone = .toolOptions,
        reasonKey: I18nKey = PanelPlaceholderKey.error
    ) -> PanelNode {
        PanelNode(
            zone: zone,
            root: PanelElement(
                kind: .placeholder,
                id: "panel.placeholder",
                reasonKey: reasonKey
            )
        )
    }

    /// Validates a `PanelNode` through the shared fixture validator on a
    /// matching `plugin-panel.<zone>` probe (`design/48 §3.7`, `§4.2`).
    static func validatePanel(
        _ panel: PanelNode,
        instance: PluginInstanceId = "p1"
    ) -> Bool {
        let slot: SlotId
        switch panel.zone {
        case .toolOptions:
            slot = .pluginPanelToolOptions
        case .inspector:
            slot = .pluginPanelInspector
        case .contextual:
            slot = .pluginPanelContextual
        case .status:
            slot = .pluginPanelStatus
        }
        let probe = UiNode(
            id: "plugin-panel.probe",
            slot: slot,
            content: .pluginPanel(
                zone: panel.zone,
                pluginInstance: instance,
                panel: panel
            )
        )
        return (try? UiNodeValidator.validate(probe)) != nil
    }

    /// Splits controls into the visible panel and the host-owned More sheet.
    ///
    /// Controls listed in `advancedIDs` (`x-fastform-advanced: true`) always
    /// go to More; otherwise the first `maxVisible` rows are visible and the
    /// rest overflow into the host container.
    static func split(
        panel: PanelNode,
        advancedIDs: Set<StableID> = [],
        maxVisible: Int = PanelNode.maxVisibleControls
    ) -> PanelSplit {
        if panel.root.kind == .placeholder {
            return PanelSplit(
                visible: panel,
                more: nil,
                placeholderReasonKey: panel.root.reasonKey ?? PanelPlaceholderKey.error
            )
        }
        guard panel.root.kind == .column || panel.root.kind == .row else {
            return PanelSplit(visible: panel, more: nil, placeholderReasonKey: nil)
        }
        let children = panel.root.children ?? []
        let limit = max(0, maxVisible)
        var visibleChildren: [PanelElement] = []
        var overflow: [PanelElement] = []
        for child in children {
            let isAdvanced = child.id.map { advancedIDs.contains($0) } ?? false
            if isAdvanced || visibleChildren.count >= limit {
                overflow.append(child)
            } else {
                visibleChildren.append(child)
            }
        }
        var visibleRoot = panel.root
        visibleRoot.children = visibleChildren
        let visible = PanelNode(
            schema: panel.schema,
            zone: panel.zone,
            titleKey: panel.titleKey,
            titleText: panel.titleText,
            root: visibleRoot
        )
        guard !overflow.isEmpty else {
            return PanelSplit(visible: visible, more: nil, placeholderReasonKey: nil)
        }
        var moreRoot = panel.root
        moreRoot.id = "panel.more.root"
        moreRoot.children = overflow
        let morePanel = PanelNode(
            schema: panel.schema,
            zone: panel.zone,
            titleKey: panel.titleKey,
            titleText: panel.titleText,
            root: moreRoot
        )
        return PanelSplit(
            visible: visible,
            more: PanelMoreSheet(panel: morePanel),
            placeholderReasonKey: nil
        )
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

    /// Full Task 17 mount: validates the panel against `panel.schema.json`,
    /// splits the controls at `max_visible = 3` into the host More sheet and
    /// checks the fixture `CapabilityToken` when one is supplied.
    ///
    /// Invalid panels, unknown kinds and revoked tokens leave a host
    /// placeholder instead of a partial panel; the canvas stays alive.
    func mount(
        instance: PluginInstanceId,
        pluginId: PluginId,
        slot: SlotId,
        panel: PanelNode,
        advancedIDs: Set<StableID>,
        token: CapabilityToken?,
        authority: CapabilityAuthority?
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
        if let token, let authority, !token.check(.uiPanel, in: authority) {
            let mountedPanel = MountedPanel(
                pluginId: pluginId,
                zone: slotZone,
                slot: slot,
                panel: nil,
                token: token,
                placeholderReasonKey: PanelPlaceholderKey.revoked
            )
            mounted[instance] = mountedPanel
            return .success(mountedPanel)
        }
        guard Self.validatePanel(panel) else {
            let mountedPanel = MountedPanel(
                pluginId: pluginId,
                zone: slotZone,
                slot: slot,
                panel: nil,
                token: token,
                placeholderReasonKey: PanelPlaceholderKey.error
            )
            mounted[instance] = mountedPanel
            return .success(mountedPanel)
        }
        let split = Self.split(panel: panel, advancedIDs: advancedIDs)
        if let reason = split.placeholderReasonKey {
            let mountedPanel = MountedPanel(
                pluginId: pluginId,
                zone: slotZone,
                slot: slot,
                panel: nil,
                token: token,
                placeholderReasonKey: reason
            )
            mounted[instance] = mountedPanel
            return .success(mountedPanel)
        }
        let mountedPanel = MountedPanel(
            pluginId: pluginId,
            zone: slotZone,
            slot: slot,
            panel: split.visible,
            moreSheet: split.more,
            token: token,
            placeholderReasonKey: nil
        )
        mounted[instance] = mountedPanel
        return .success(mountedPanel)
    }

    func panel(instance: PluginInstanceId) -> MountedPanel? {
        mounted[instance]
    }

    /// Current render outcome for a mounted instance.
    ///
    /// Re-checks the fixture token against `authority`; a revoked token
    /// unmounts the panel to a placeholder immediately (no stale values).
    func renderOutcome(
        instance: PluginInstanceId,
        authority: CapabilityAuthority? = nil
    ) -> PanelRenderOutcome? {
        guard let current = mounted[instance] else { return nil }
        if let authority, let token = current.token, !token.check(.uiPanel, in: authority) {
            mounted[instance] = MountedPanel(
                pluginId: current.pluginId,
                zone: current.zone,
                slot: current.slot,
                panel: nil,
                moreSheet: nil,
                token: token,
                placeholderReasonKey: PanelPlaceholderKey.revoked
            )
            return .placeholder(reasonKey: PanelPlaceholderKey.revoked)
        }
        if let reason = current.placeholderReasonKey, current.panel == nil {
            return .placeholder(reasonKey: reason)
        }
        if let panel = current.panel {
            if let slot = current.slot, let slotZone = slot.panelZone, slotZone == panel.zone {
                return Self.outcome(slot: slot, panel: panel)
            }
            return .panel(panel)
        }
        return .placeholder(reasonKey: current.placeholderReasonKey ?? PanelHostPlaceholder.error)
    }

    func refresh(
        instance: PluginInstanceId,
        authority: CapabilityAuthority
    ) -> PanelRenderOutcome? {
        renderOutcome(instance: instance, authority: authority)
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
