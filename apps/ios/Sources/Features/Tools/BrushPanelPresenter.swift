import Combine
import Foundation

/// Errors raised by the brush panel presenter when no live panel is mounted.
enum BrushPanelError: Error, Equatable, CustomStringConvertible {
    case notReady
    case revoked

    var description: String {
        switch self {
        case .notReady:
            "brush panel is not mounted"
        case .revoked:
            "brush panel capability token was revoked"
        }
    }
}

/// Data-driven T0 brush panel presenter (`plan/59` Task 17, `design/48 §4.1–
/// §4.2`, `§3.7`, `§3.9`).
///
/// The panel is normalized from `ff_brush_info`'s `params_schema` and
/// capabilities by `PanelStore`; no Swift code names the pencil or its
/// fields. The first three controls stay visible in
/// `plugin-panel.tool-options`; overflow and `x-fastform-advanced` controls go
/// to the host-owned 320×480 More sheet (host chrome, never a `PanelNode`
/// widget). `change`/`press` events go through the typed
/// `ff_brush_params_*` builder and the resulting common params plus
/// canonical-CBOR `extra` feed the next `ff_stroke_begin`.
final class BrushPanelPresenter: ObservableObject, BrushControlling {
    static let maxVisibleControls = PanelNode.maxVisibleControls
    static let moreSheetSize = PanelHost.moreSheetSize

    let catalog: BrushCatalogSource
    let store: PanelStore

    @Published private(set) var state: PanelStoreState = .placeholder(
        reasonKey: PanelPlaceholderKey.unknownBrush
    )
    @Published private(set) var params: BrushParams = .default

    private(set) var split: PanelSplit?
    private(set) var binding: PanelBinding?
    private(set) var selectedBrushId: String?
    private(set) var mountedToken: CapabilityToken?
    private(set) var isMounted = false
    private weak var authority: CapabilityAuthority?

    init(catalog: BrushCatalogSource = FfBrushCatalog(), brushId: String? = nil) {
        self.catalog = catalog
        self.store = PanelStore(catalog: catalog, brushId: brushId)
        configureFromStore()
    }

    // MARK: - Loading

    /// Reloads the panel for `brushId`, or the current/first brush when nil.
    @discardableResult
    func reload(brushId: String? = nil) -> PanelStoreState {
        store.select(brushId ?? selectedBrushId)
        return configureFromStore()
    }

    /// Selects a brush by id (nil selects the first registered brush).
    @discardableResult
    func selectBrush(_ brushId: String?) -> PanelStoreState {
        store.select(brushId)
        return configureFromStore()
    }

    @discardableResult
    private func configureFromStore() -> PanelStoreState {
        binding = nil
        split = nil
        guard store.state == .ready,
              let identifier = store.identifier,
              store.metadata != nil
        else {
            if case .placeholder(let reason) = store.state {
                return unmountPlaceholder(reason)
            }
            return unmountPlaceholder(PanelPlaceholderKey.error)
        }
        do {
            guard let builder = try catalog.makeParamsBuilder(identifier) else {
                return unmountPlaceholder(PanelPlaceholderKey.unknownBrush)
            }
            let binding = PanelBinding(store: store, builder: builder)
            let built = try binding.resetToDefaults()
            self.binding = binding
            self.params = BrushParams(built: built)
            self.selectedBrushId = identifier.id
            let advanced = Set(
                store.controls.filter(\.isAdvanced).compactMap { $0.element.id }
            )
            self.split = PanelHost.split(
                panel: store.panel,
                advancedIDs: advanced,
                maxVisible: Self.maxVisibleControls
            )
            if let token = mountedToken, let authority, !token.check(.uiPanel, in: authority) {
                return unmountPlaceholder(PanelPlaceholderKey.revoked)
            }
            state = .ready
            isMounted = true
            return state
        } catch {
            return unmountPlaceholder(PanelPlaceholderKey.error)
        }
    }

    // MARK: - Presentation

    /// The visible panel (at most three controls), or a placeholder panel.
    func panelNode() -> PanelNode {
        if state == .ready, let split {
            return split.visible
        }
        return PanelStore.placeholderPanel(
            reasonKey: placeholderReasonKey(),
            zone: .toolOptions
        )
    }

    /// The host-owned More sheet, nil when no control overflowed.
    func moreSheet() -> PanelMoreSheet? {
        guard state == .ready else { return nil }
        return split?.more
    }

    /// The rendered `plugin-panel.tool-options` node for the host renderer.
    func rootNode(instance: PluginInstanceId = "p1") -> UiNode {
        UiNode(
            id: "plugin-panel.tool-options.root",
            slot: .pluginPanelToolOptions,
            content: .pluginPanel(
                zone: .toolOptions,
                pluginInstance: instance,
                panel: panelNode()
            )
        )
    }

    private func placeholderReasonKey() -> I18nKey {
        if case .placeholder(let reasonKey) = state {
            return reasonKey
        }
        return PanelPlaceholderKey.error
    }

    // MARK: - Events

    /// Applies one declarative `change`/`press` event through the typed
    /// builder and updates the active params for the next stroke.
    @discardableResult
    func handle(_ event: PanelEvent) throws -> BrushParams {
        try ensureUsableBinding()
        guard let binding else {
            throw BrushPanelError.notReady
        }
        let built = try binding.handle(event)
        let next = BrushParams(built: built)
        params = next
        return next
    }

    /// Resets the active params through `ff_brush_params_defaults` so the
    /// result equals `ff_brush_defaults`.
    @discardableResult
    func reset() throws -> BrushParams {
        try ensureUsableBinding()
        guard let binding else {
            throw BrushPanelError.notReady
        }
        let built = try binding.resetToDefaults()
        let next = BrushParams(built: built)
        params = next
        return next
    }

    private func ensureUsableBinding() throws {
        if let token = mountedToken, let authority, !token.check(.uiPanel, in: authority) {
            _ = unmountPlaceholder(PanelPlaceholderKey.revoked)
            throw BrushPanelError.revoked
        }
        if case .placeholder(let reasonKey) = state, reasonKey == PanelPlaceholderKey.revoked {
            throw BrushPanelError.revoked
        }
        guard state == .ready, binding != nil else {
            throw BrushPanelError.notReady
        }
    }

    // MARK: - Capability token (fixture path)

    /// Attaches the fixture capability token for the T0 panel path; a valid
    /// token keeps the panel mounted, an invalid/revoked one unmounts to a
    /// placeholder immediately.
    func attach(token: CapabilityToken, authority: CapabilityAuthority) {
        mountedToken = token
        self.authority = authority
        if !token.check(.uiPanel, in: authority) {
            _ = unmountPlaceholder(PanelPlaceholderKey.revoked)
        } else if state == .ready {
            isMounted = true
        }
    }

    /// Re-checks the attached token; a revoked token unmounts the panel to a
    /// placeholder instead of freezing stale values.
    @discardableResult
    func refreshToken() -> PanelStoreState {
        if let token = mountedToken, let authority, !token.check(.uiPanel, in: authority) {
            return unmountPlaceholder(PanelPlaceholderKey.revoked)
        }
        return state
    }

    private func unmountPlaceholder(_ reasonKey: I18nKey) -> PanelStoreState {
        state = .placeholder(reasonKey: reasonKey)
        split = nil
        binding = nil
        isMounted = false
        return state
    }

    // MARK: - BrushControlling

    var activeBrushParams: BrushParams { params }

    var strokeStart: BrushStrokeStart {
        guard state == .ready, isMounted, binding != nil else {
            return .placeholder(reasonKey: PanelPlaceholderKey.missingBrush)
        }
        return .ready(params.built)
    }
}
