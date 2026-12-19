/// The closed slot vocabulary of `design/48 §3.2`; names match
/// `contracts/ui/ui-node.schema.json` exactly.
enum SlotId: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case canvas
    case canvasSurface = "canvas.surface"
    case toolbar
    case toolbarLeading = "toolbar.leading"
    case toolbarTitle = "toolbar.title"
    case toolbarCenter = "toolbar.center"
    case toolbarTrailing = "toolbar.trailing"
    case toolbarOverflow = "toolbar.overflow"
    case inspector
    case inspectorProperties = "inspector.properties"
    case inspectorContextual = "inspector.contextual"
    case overlay
    case overlayPresence = "overlay.presence"
    case overlayHandles = "overlay.handles"
    case overlayHud = "overlay.hud"
    case dialogs
    case dialogsExport = "dialogs.export"
    case dialogsSettings = "dialogs.settings"
    case dialogsRecovery = "dialogs.recovery"
    case dialogsConfirm = "dialogs.confirm"
    case dialogsError = "dialogs.error"
    case emptyState = "empty-state"
    case emptyStatePrimary = "empty-state.primary"
    case emptyStateRecent = "empty-state.recent"
    case emptyStateTip = "empty-state.tip"
    case status
    case statusLeft = "status.left"
    case statusRight = "status.right"
    case pluginPanel = "plugin-panel"
    case pluginPanelToolOptions = "plugin-panel.tool-options"
    case pluginPanelInspector = "plugin-panel.inspector"
    case pluginPanelContextual = "plugin-panel.contextual"
    case pluginPanelStatus = "plugin-panel.status"

    /// The eight top-level slot groups.
    enum Group: String, CaseIterable, Equatable, Hashable, Sendable {
        case canvas
        case toolbar
        case inspector
        case overlay
        case dialogs
        case emptyState = "empty-state"
        case status
        case pluginPanel = "plugin-panel"
    }

    var group: Group {
        switch self {
        case .canvas, .canvasSurface: .canvas
        case .toolbar, .toolbarLeading, .toolbarTitle, .toolbarCenter, .toolbarTrailing, .toolbarOverflow: .toolbar
        case .inspector, .inspectorProperties, .inspectorContextual: .inspector
        case .overlay, .overlayPresence, .overlayHandles, .overlayHud: .overlay
        case .dialogs, .dialogsExport, .dialogsSettings, .dialogsRecovery, .dialogsConfirm, .dialogsError: .dialogs
        case .emptyState, .emptyStatePrimary, .emptyStateRecent, .emptyStateTip: .emptyState
        case .status, .statusLeft, .statusRight: .status
        case .pluginPanel, .pluginPanelToolOptions, .pluginPanelInspector, .pluginPanelContextual, .pluginPanelStatus:
            .pluginPanel
        }
    }

    /// The sub-slot zone when this slot is one of `plugin-panel.<zone>`.
    var panelZone: PanelZone? {
        switch self {
        case .pluginPanelToolOptions: .toolOptions
        case .pluginPanelInspector: .inspector
        case .pluginPanelContextual: .contextual
        case .pluginPanelStatus: .status
        default: nil
        }
    }

    /// True only for the mountable `plugin-panel.<zone>` sub-slots.
    var isPluginPanelSubSlot: Bool { panelZone != nil }
}
