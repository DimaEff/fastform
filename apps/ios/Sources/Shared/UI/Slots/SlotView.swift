import SwiftUI

// MARK: - Environment keys

private struct UiTokensEnvironmentKey: EnvironmentKey {
    static let defaultValue: UiTokens.Type = UiTokens.self
}

private struct UiDispatchEnvironmentKey: EnvironmentKey {
    static let defaultValue = UiDispatch.noop
}

private struct UiLocaleEnvironmentKey: EnvironmentKey {
    static let defaultValue: UiLocale = .en
}

private struct UiA11yEnvironmentKey: EnvironmentKey {
    static let defaultValue = UiA11y()
}

private struct UiFocusOrderEnvironmentKey: EnvironmentKey {
    static let defaultValue = UiFocusOrder()
}

private struct SlotMetricsEnvironmentKey: EnvironmentKey {
    static let defaultValue = SlotMetrics()
}

private struct LayoutContextEnvironmentKey: EnvironmentKey {
    static let defaultValue: LayoutContext = .regular
}

private struct ThemeEnvironmentKey: EnvironmentKey {
    static let defaultValue: Theme = .light
}

private struct CanvasSurfaceBuilderEnvironmentKey: EnvironmentKey {
    static let defaultValue: CanvasSurfaceBuilder? = nil
}

private struct SlotIdEnvironmentKey: EnvironmentKey {
    static let defaultValue: SlotId? = nil
}

extension EnvironmentValues {
    /// Generated semantic token namespace (`Shared/UI/Tokens`).
    var uiTokens: UiTokens.Type {
        get { self[UiTokensEnvironmentKey.self] }
        set { self[UiTokensEnvironmentKey.self] = newValue }
    }

    /// Host dispatch for closed `CommandId` actions.
    var uiDispatch: UiDispatch {
        get { self[UiDispatchEnvironmentKey.self] }
        set { self[UiDispatchEnvironmentKey.self] = newValue }
    }

    /// Active UI language (`en`/`ru`).
    var uiLocale: UiLocale {
        get { self[UiLocaleEnvironmentKey.self] }
        set { self[UiLocaleEnvironmentKey.self] = newValue }
    }

    /// Host accessibility settings.
    var uiA11y: UiA11y {
        get { self[UiA11yEnvironmentKey.self] }
        set { self[UiA11yEnvironmentKey.self] = newValue }
    }

    /// Resolved focus order for the rendered tree.
    var uiFocusOrder: UiFocusOrder {
        get { self[UiFocusOrderEnvironmentKey.self] }
        set { self[UiFocusOrderEnvironmentKey.self] = newValue }
    }

    /// Pure §3.8 intrinsic-size / min-hit metrics.
    var slotMetrics: SlotMetrics {
        get { self[SlotMetricsEnvironmentKey.self] }
        set { self[SlotMetricsEnvironmentKey.self] = newValue }
    }

    /// Size class and width; never serialized into a descriptor.
    var layoutContext: LayoutContext {
        get { self[LayoutContextEnvironmentKey.self] }
        set { self[LayoutContextEnvironmentKey.self] = newValue }
    }

    /// Light/dark renderer theme; never serialized into a descriptor.
    var theme: Theme {
        get { self[ThemeEnvironmentKey.self] }
        set { self[ThemeEnvironmentKey.self] = newValue }
    }

    /// Optional host-owned cached builder for the single `canvas-surface`.
    var canvasSurfaceBuilder: CanvasSurfaceBuilder? {
        get { self[CanvasSurfaceBuilderEnvironmentKey.self] }
        set { self[CanvasSurfaceBuilderEnvironmentKey.self] = newValue }
    }

    /// Slot owning the currently rendered subtree.
    var slotId: SlotId? {
        get { self[SlotIdEnvironmentKey.self] }
        set { self[SlotIdEnvironmentKey.self] = newValue }
    }
}

// MARK: - Slot environment bundle

/// The renderer inputs injected at a slot root (`design/48 §3.5`).
///
/// Theme, layout, metrics and dispatch are environment values; none of them
/// enters `UiNode` or its JSON golden.
struct SlotEnvironment {
    var tokens: UiTokens.Type
    var dispatch: UiDispatch
    var locale: UiLocale
    var a11y: UiA11y
    var focusOrder: UiFocusOrder
    var metrics: SlotMetrics
    var theme: Theme
    var layout: LayoutContext
    var canvasSurfaceBuilder: CanvasSurfaceBuilder?
    /// Snapshot values for interactive leaf bindings (`design/50 §10.2`).
    var values: ValueResolving
    /// Sink for leaf value changes and commit-on-end events.
    var events: ControlEventSink

    init(
        tokens: UiTokens.Type = UiTokens.self,
        dispatch: UiDispatch = .noop,
        locale: UiLocale = .en,
        a11y: UiA11y = UiA11y(),
        focusOrder: UiFocusOrder = UiFocusOrder(),
        metrics: SlotMetrics = SlotMetrics(),
        theme: Theme = .light,
        layout: LayoutContext = .regular,
        canvasSurfaceBuilder: CanvasSurfaceBuilder? = nil,
        values: ValueResolving = EmptyValueResolver(),
        events: ControlEventSink = NoopControlEventSink()
    ) {
        self.tokens = tokens
        self.dispatch = dispatch
        self.locale = locale
        self.a11y = a11y
        self.focusOrder = focusOrder
        self.metrics = metrics
        self.theme = theme
        self.layout = layout
        self.canvasSurfaceBuilder = canvasSurfaceBuilder
        self.values = values
        self.events = events
    }
}

// MARK: - SlotView

/// A named slot boundary with `@ViewBuilder` content (`design/48 §3.5`).
///
/// The slot injects the renderer environment once for its subtree; content
/// stays concrete (`AnyView` is only allowed at the `canvas-surface` builder
/// boundary).
struct SlotView<Content: View>: View {
    let slot: SlotId
    let nodeID: StableID?
    let environment: SlotEnvironment
    private let content: Content

    init(
        slot: SlotId,
        nodeID: StableID? = nil,
        environment: SlotEnvironment = SlotEnvironment(),
        @ViewBuilder content: () -> Content
    ) {
        self.slot = slot
        self.nodeID = nodeID
        self.environment = environment
        self.content = content()
    }

    var body: some View {
        identified
            .dynamicTypeSize(...DynamicTypeSize.accessibility3)
            .environment(\.uiTokens, environment.tokens)
            .environment(\.uiDispatch, environment.dispatch)
            .environment(\.uiLocale, environment.locale)
            .environment(\.uiA11y, environment.a11y)
            .environment(\.uiFocusOrder, environment.focusOrder)
            .environment(\.slotMetrics, environment.metrics)
            .environment(\.layoutContext, environment.layout)
            .environment(\.theme, environment.theme)
            .environment(\.canvasSurfaceBuilder, environment.canvasSurfaceBuilder)
            .environment(\.slotId, slot)
    }

    @ViewBuilder
    private var identified: some View {
        if let nodeID {
            content.id(nodeID)
        } else {
            content
        }
    }
}
