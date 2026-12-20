import Combine
import os
import SwiftUI

/// The `UIViewRepresentable` shell around `MetalCanvasView`
/// (`design/43 U8`, `design/48 §3.5`).
///
/// This is the only `UIViewRepresentable` in the app. The builder cache
/// guarantees `makeUIView` is called once per `surface_id` and descriptor
/// updates reuse the same view.
struct CanvasSurfaceRepresentable: UIViewRepresentable {
    let presenter: CanvasPresenter
    let contentInsets: CanvasInsets

    private static let signpostLog = OSLog(
        subsystem: "dev.fastform.spike",
        category: .pointsOfInterest
    )

    func makeUIView(context: Context) -> MetalCanvasView {
        os_signpost(.begin, log: Self.signpostLog, name: "canvas.makeUIView")
        defer {
            os_signpost(.end, log: Self.signpostLog, name: "canvas.makeUIView")
        }
        let view = MetalCanvasView()
        view.accessibilityIdentifier = CanvasAccessibilityContainer.identifier?.rawValue
            ?? "canvas.surface"
        view.configure(presenter: presenter, contentInsets: contentInsets)
        presenter.refreshDocumentState()
        return view
    }

    func updateUIView(_ uiView: MetalCanvasView, context: Context) {
        // Descriptor/toolbar updates must not rebuild or remount the surface;
        // only the safe-area insets flow into the existing view.
        uiView.updateContentInsets(contentInsets)
    }
}

/// Host command sink for the screen's `CommandDispatcher`: host commands go
/// directly to `CanvasPresenter`/`UiStateStore`, never through `SlotRuntime`
/// (`design/48 §3.6`, `§3.10`).
private final class CanvasHostCommandSink: HostCommandSink {
    var performHandler: (CommandId) -> SlotError? = { _ in .invalidInput }

    func perform(_ command: CommandId) -> SlotError? {
        performHandler(command)
    }
}

/// The demo screen: one `canvas-surface` slot plus the floating capsule,
/// tool-options surface and inspector composed through slots
/// (`design/48 §2.1–2.5`, `§3.5–3.6`).
///
/// The thin coordinator only composes views and owns the single
/// `UiStateStore`; all domain state lives in `CanvasPresenter` and presenters.
struct CanvasScreen: View {
    @StateObject private var presenter = CanvasPresenter()
    @StateObject private var surfaceCache = CanvasSurfaceBuilderCache()
    @StateObject private var stateStore = UiStateStore()
    @StateObject private var tools = ToolStateStore()
    @StateObject private var brushPanel = BrushPanelPresenter()
    @ObservedObject private var settings: SettingsPresenter
    @State private var showsBrushMoreSheet = false
    @State private var showsLibrary = false
    @State private var showsExport = false
    @State private var exportedURL: URL?
    @State private var onboardingHints: [OnboardingHint] = OnboardingStore().visibleHints
    @StateObject private var exporter = ExportPresenter()
    /// Local presence stub for the overlay/avatar hooks (no network,
    /// `design/48 §5`); ephemeral and outside the document/undo/export.
    @StateObject private var presence = PresenceStore.localStub()

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.scenePhase) private var scenePhase

    private let slotHost = SlotHost()
    private let locale: UiLocale
    private let onboardingStore = OnboardingStore()
    /// App-layer composition seam for the library screen; Screens never
    /// reference sibling screens (`design/48 §6.2`).
    private let libraryContent: (
        (@escaping (OpenedDocument) -> Void, @escaping () -> Void) -> AnyView
    )?

    init(
        locale: UiLocale = .en,
        settings: SettingsPresenter? = nil,
        libraryContent: (
            (@escaping (OpenedDocument) -> Void, @escaping () -> Void) -> AnyView
        )? = nil
    ) {
        self.locale = locale
        _settings = ObservedObject(wrappedValue: settings ?? SettingsPresenter())
        self.libraryContent = libraryContent
    }

    var body: some View {
        GeometryReader { proxy in
            let insets = CanvasInsets(
                top: Float(proxy.safeAreaInsets.top),
                left: Float(proxy.safeAreaInsets.leading),
                bottom: Float(proxy.safeAreaInsets.bottom),
                right: Float(proxy.safeAreaInsets.trailing)
            )
            let layout = LayoutContext(
                sizeClass: horizontalSizeClass == .compact ? .compact : .regular,
                width: proxy.size.width
            )
            let theme = Theme(colorScheme: colorScheme == .dark ? .dark : .light)
            let uiState = stateStore.state
            let dispatch = makeDispatch()
            let surface = surfaceCache.view(
                surfaceID: "canvas.primary",
                documentRef: presenter.documentRef
            ) {
                AnyView(
                    CanvasSurfaceRepresentable(
                        presenter: presenter,
                        contentInsets: insets
                    )
                )
            }
            let environment = SlotEnvironment(
                dispatch: dispatch,
                locale: locale,
                metrics: SlotMetrics(),
                theme: theme,
                layout: layout,
                canvasSurfaceBuilder: { surface }
            )
            let canvasNode = UiNode(
                id: "canvas.primary",
                slot: .canvasSurface,
                content: .leaf(Leaf(
                    kind: .canvasSurface,
                    fields: .canvasSurface(
                        documentRef: presenter.documentRef,
                        surfaceId: "canvas.primary",
                        cameraRef: nil
                    ),
                    style: StyleRef()
                ))
            )
            let paletteNode = ToolPalettePresenter.present(
                uiState,
                toolState: tools.state
            )
            let inspectorNode = InspectorPresenter.present(uiState)

            ZStack(alignment: .top) {
                slotHost.render(canvasNode, environment: environment)
                    .ignoresSafeArea()

                SlotView(slot: .overlayPresence, environment: environment) {
                    PresenceOverlay(
                        presences: presence.presences,
                        camera: presenter.camera,
                        viewSize: CanvasSize(
                            width: Float(proxy.size.width),
                            height: Float(proxy.size.height)
                        ),
                        locale: locale,
                        palette: UiTokens.Presence.actors
                    )
                }
                .allowsHitTesting(false)

                SlotView(slot: .overlayHandles, environment: environment) {
                    ZStack {
                        SelectionOverlay(
                            model: presenter.selectionModel,
                            camera: presenter.camera,
                            viewSize: CanvasSize(
                                width: Float(proxy.size.width),
                                height: Float(proxy.size.height)
                            ),
                            color: UiTokens.Color.selection
                        )
                        EraserPreviewOverlay(
                            bounds: presenter.eraserHighlightBounds,
                            camera: presenter.camera,
                            viewSize: CanvasSize(
                                width: Float(proxy.size.width),
                                height: Float(proxy.size.height)
                            ),
                            color: UiTokens.Color.danger
                        )
                    }
                    .allowsHitTesting(false)
                }
                .allowsHitTesting(false)

                SlotView(slot: .toolbar, environment: environment) {
                    HStack(spacing: 12) {
                        Button(Strings.text("library.title", locale: locale)) {
                            showsLibrary = true
                        }
                        .accessibilityIdentifier("toolbar.library")
                        Text("\(presenter.strokeCount) strokes")
                            .font(.callout.monospacedDigit())
                            .foregroundStyle(.secondary)
                            .accessibilityIdentifier("canvas.stroke-count")
                        if presenter.saveState == .saving {
                            Text(Strings.text("status.saving", locale: locale))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        SlotView(slot: .toolbarTrailing, environment: environment) {
                            HStack(spacing: 8) {
                                AvatarStack(
                                    presences: presence.presences,
                                    locale: locale,
                                    palette: UiTokens.Presence.actors
                                )
                                CollaborateControl(locale: locale)
                            }
                        }
                        Button("Undo") {
                            dispatch(.editUndo)
                        }
                        .accessibilityIdentifier("toolbar.undo")
                        .disabled(!presenter.undoEnabled)
                        Button("Redo") {
                            dispatch(.editRedo)
                        }
                        .accessibilityIdentifier("toolbar.redo")
                        .disabled(!presenter.redoEnabled)
                        Button(Strings.text("document.save", locale: locale)) {
                            dispatch(.documentSave)
                        }
                        .accessibilityIdentifier("toolbar.save")
                        Button(Strings.text("export.confirm", locale: locale)) {
                            showsExport = true
                        }
                        .accessibilityIdentifier("toolbar.export")
                        .disabled(!exporter.isEnabled)
                        Button("Fit") {
                            dispatch(.viewFit)
                        }
                        .accessibilityIdentifier("toolbar.fit")
                        Button("Clear") {
                            dispatch(.documentNew)
                        }
                        .accessibilityIdentifier("toolbar.clear")
                    }
                    .buttonStyle(.bordered)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(.ultraThinMaterial)
                }

                if presenter.documentEmpty {
                    emptyStateOverlay(environment: environment)
                }

                inspectorOverlay(
                    node: inspectorNode,
                    layout: layout,
                    environment: environment
                )

                if presenter.pendingDialog != nil {
                    dialogOverlay(environment: environment)
                }

                if showsExport {
                    exportOverlay(environment: environment)
                }

                VStack(spacing: 0) {
                    Spacer()
                    if tools.state.isToolOptionsPresented {
                        toolOptionsContent(
                            state: uiState,
                            environment: environment
                        )
                        .padding(.bottom, ToolOptionsPresenter.anchorGap)
                    }
                    slotHost.render(paletteNode, environment: environment)
                        .padding(.bottom, layout.sizeClass == .regular ? 20 : 12)
                        .task(id: tools.state.activeTool) {
                            guard tools.state.showsActiveToolLabel else { return }
                            try? await Task.sleep(
                                nanoseconds: UInt64(ToolState.activeLabelDuration * 1_000_000_000)
                            )
                            tools.tick(by: ToolState.activeLabelDuration)
                        }
                }
            }
            .onAppear {
                presenter.configureSettings(settings)
                configureSelection()
                configureEraser()
                configureBrush()
                presenter.setActiveTool(stateStore.state.tool)
                if let bridge = presenter.bridge {
                    exporter.attach(bridge)
                }
                syncStore()
            }
            .onChange(of: presenter.generation) { _, _ in
                configureSelection()
                configureEraser()
                exporter.refresh()
                syncStore()
            }
            .onChange(of: presence.presences) { _, _ in
                syncStore()
            }
            .onChange(of: presenter.documentRef) { _, _ in
                configureSelection()
                configureEraser()
                if let bridge = presenter.bridge {
                    exporter.attach(bridge)
                }
                syncStore()
            }
            .sheet(isPresented: $showsLibrary) {
                if let libraryContent {
                    libraryContent({ opened in
                        presenter.openDocument(opened.bridge)
                        presenter.attach(documentSession: opened.session)
                        exporter.attach(opened.bridge)
                        onboardingHints = onboardingStore.visibleHints
                        syncStore()
                    }, {
                        showsLibrary = false
                    })
                } else {
                    EmptyView()
                }
            }
            .sheet(
                isPresented: Binding(
                    get: { exportedURL != nil },
                    set: { if !$0 { exportedURL = nil } }
                )
            ) {
                if let exportedURL {
                    ShareSheet(url: exportedURL)
                }
            }
            .onChange(of: scenePhase) { _, phase in
                if phase == .background {
                    presenter.applicationDidEnterBackground()
                }
            }
        }
    }

    /// Non-modal empty-state surface: the canvas stays live behind it and
    /// the first stroke creates the first object/document (`design/48 §2.2`).
    @ViewBuilder
    private func emptyStateOverlay(environment: SlotEnvironment) -> some View {
        let nodes = EmptyStatePresenter.present(
            documentEmpty: presenter.documentEmpty,
            recent: [],
            hints: onboardingHints,
            target: .current
        )
        ZStack {
            Color.clear.allowsHitTesting(false)
            VStack(spacing: 8) {
                ForEach(nodes, id: \.id) { node in
                    slotHost.render(node, environment: environment)
                }
                if !onboardingHints.isEmpty {
                    Button(Strings.text("onboarding.dismiss", locale: locale)) {
                        onboardingStore.dismissAll()
                        onboardingHints = onboardingStore.visibleHints
                    }
                    .buttonStyle(.bordered)
                }
            }
            .padding(16)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: UiTokens.Radius.l))
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// Export dialog (`design/48 §2.7`): explicit format/scale/background;
    /// the Export button is disabled for an empty document.
    @ViewBuilder
    private func exportOverlay(environment: SlotEnvironment) -> some View {
        ZStack {
            Color.black.opacity(0.15).allowsHitTesting(false)
            SlotView(slot: .dialogsExport, environment: environment) {
                VStack(spacing: 12) {
                    Text(Strings.text("export.title", locale: locale))
                        .font(.headline)
                    Picker(
                        Strings.text("export.format", locale: locale),
                        selection: Binding(
                            get: { exporter.request.format },
                            set: { exporter.selectFormat($0) }
                        )
                    ) {
                        ForEach(ExportFormat.allCases, id: \.self) { format in
                            Text(Strings.text(format.labelKey, locale: locale)).tag(format)
                        }
                    }
                    .pickerStyle(.segmented)
                    .accessibilityIdentifier("export.format")
                    Picker(
                        Strings.text("export.scale", locale: locale),
                        selection: Binding(
                            get: { exporter.request.scale },
                            set: { exporter.selectScale($0) }
                        )
                    ) {
                        ForEach(ExportScale.allCases, id: \.self) { scale in
                            Text(Strings.text(scale.labelKey, locale: locale)).tag(scale)
                        }
                    }
                    .pickerStyle(.segmented)
                    .accessibilityIdentifier("export.scale")
                    Picker(
                        Strings.text("export.background", locale: locale),
                        selection: Binding(
                            get: { exporter.request.background },
                            set: { exporter.selectBackground($0) }
                        )
                    ) {
                        ForEach(ExportBackground.allCases, id: \.self) { background in
                            Text(Strings.text(background.labelKey, locale: locale)).tag(background)
                        }
                    }
                    .pickerStyle(.segmented)
                    .accessibilityIdentifier("export.background")
                    HStack(spacing: 12) {
                        Button(Strings.text("export.cancel", locale: locale)) {
                            showsExport = false
                        }
                        .accessibilityIdentifier("export.cancel")
                        Button(Strings.text("export.confirm", locale: locale)) {
                            if let result = try? exporter.export() {
                                let url = FileManager.default.temporaryDirectory
                                    .appendingPathComponent("FastForm.\(result.format.rawValue)")
                                if (try? result.data.write(to: url, options: .atomic)) != nil {
                                    exportedURL = url
                                }
                            }
                            showsExport = false
                        }
                        .accessibilityIdentifier("export.dialog.confirm")
                        .disabled(!exporter.isEnabled)
                    }
                }
                .padding(20)
                .frame(maxWidth: 320)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// Tool-options surface. The brush panel is mounted from `ff_brush_*`
    /// data in `plugin-panel.tool-options`; the More button and its 320×480
    /// sheet are host chrome, not `PanelNode` widgets (`design/48 §4.1–4.2`).
    @ViewBuilder
    private func toolOptionsContent(
        state: UiState,
        environment: SlotEnvironment
    ) -> some View {
        if state.tool == .brush {
            VStack(spacing: 8) {
                slotHost.render(
                    brushPanel.rootNode(instance: "p1"),
                    environment: environment
                )
                if brushPanel.moreSheet() != nil {
                    Button(Strings.text("panel.brush.more", locale: locale)) {
                        showsBrushMoreSheet = true
                    }
                    .buttonStyle(.bordered)
                }
                if case .ready = brushPanel.state {
                    Button(Strings.text("panel.brush.reset", locale: locale)) {
                        _ = try? brushPanel.reset()
                    }
                    .buttonStyle(.bordered)
                }
            }
            .sheet(isPresented: $showsBrushMoreSheet) {
                brushMoreSheet(environment: environment)
            }
        } else {
            slotHost.render(
                ToolOptionsPresenter.present(
                    state,
                    toolState: tools.state,
                    selectionMode: presenter.selectionMode
                ),
                environment: environment
            )
        }
    }

    /// Host-owned More sheet: a scrollable 320×480 container rendering the
    /// overflow controls through the same normalizer/renderer.
    @ViewBuilder
    private func brushMoreSheet(environment: SlotEnvironment) -> some View {
        ScrollView {
            if let sheet = brushPanel.moreSheet() {
                let node = UiNode(
                    id: "plugin-panel.tool-options.more",
                    slot: .pluginPanelToolOptions,
                    content: .pluginPanel(
                        zone: .toolOptions,
                        pluginInstance: "p1",
                        panel: sheet.panel
                    )
                )
                slotHost.render(node, environment: environment)
            }
        }
        .frame(width: PanelMoreSheet.width, height: PanelMoreSheet.height)
    }

    private func configureBrush() {
        presenter.configureBrush(brushPanel)
    }

    @ViewBuilder
    private func inspectorOverlay(
        node: UiNode,
        layout: LayoutContext,
        environment: SlotEnvironment
    ) -> some View {
        let presentation = InspectorPresenter.presentation(for: layout)
        switch presentation {
        case .sidePanel(let width):
            HStack(alignment: .top) {
                Spacer()
                slotHost.render(node, environment: environment)
                    .frame(width: width)
                    .background(.ultraThinMaterial)
            }
        case .overlay(let width):
            HStack(alignment: .top) {
                Spacer()
                slotHost.render(node, environment: environment)
                    .frame(width: width)
                    .padding(.top, 48)
                    .background(.ultraThinMaterial)
            }
        case .bottomSheet(let width):
            VStack {
                Spacer()
                slotHost.render(node, environment: environment)
                    .frame(width: width)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial)
            }
        }
    }

    private func syncStore() {
        let cameraState = presenter.camera.cameraState
        let generation = presenter.generation
        let history = presenter.history
        let saveState = presenter.saveState
        stateStore.update { state in
            state.generation = generation
            state.camera = cameraState
            state.selection = presenter.selectionModel.summary
            state.history = history
            state.saveState = saveState
            state.presence = presence.presenceView
        }
    }

    private func configureSelection() {
        guard presenter.selectionControl == nil,
              let bridge = presenter.bridge,
              let doc = bridge.doc,
              let editing = presenter.editing
        else { return }
        let session = CFFSelectionSession(doc: doc)
        let controller = SelectionPresenter(
            tool: session,
            editing: editing,
            inputKind: .finger,
            parentLookup: { id in
                (try? bridge.objectInfo(id: id))?.parent
            }
        )
        presenter.configureSelection(controller)
    }

    private func configureEraser() {
        guard presenter.eraserControl == nil,
              let bridge = presenter.bridge,
              bridge.doc != nil
        else { return }
        let session = CFFEraserSession(bridge: bridge)
        let controller = EraserPresenter(tool: session)
        presenter.configureEraser(controller)
    }

    @ViewBuilder
    private func dialogOverlay(environment: SlotEnvironment) -> some View {
        switch presenter.pendingDialog {
        case .some(.confirm):
            SlotView(slot: .dialogsConfirm, environment: environment) {
                VStack(spacing: 12) {
                    Text(Strings.text("edit.delete.confirm", locale: locale))
                    HStack(spacing: 12) {
                        Button(Strings.text("confirm.cancel", locale: locale)) {
                            presenter.cancelDeleteSelection()
                            syncStore()
                        }
                        Button(Strings.text("confirm.accept", locale: locale)) {
                            presenter.confirmDeleteSelection()
                            syncStore()
                        }
                    }
                }
                .padding(20)
                .frame(maxWidth: 280)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.black.opacity(0.15))
            }
        case .some(.error):
            if let key = presenter.lastDialogKey {
                SlotView(slot: .dialogsError, environment: environment) {
                    VStack(spacing: 12) {
                        Text(Strings.text(key, locale: locale))
                        Button(Strings.text("confirm.accept", locale: locale)) {
                            presenter.dismissDialog()
                            syncStore()
                        }
                    }
                    .padding(20)
                    .frame(maxWidth: 280)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color.black.opacity(0.15))
                }
            } else {
                EmptyView()
            }
        default:
            EmptyView()
        }
    }

    private func makeDispatch() -> UiDispatch {
        let sink = CanvasHostCommandSink()
        let dispatcher = CommandDispatcher()
        let presenter = presenter
        let stateStore = stateStore
        let tools = tools
        let presence = presence
        let sync: () -> Void = {
            let cameraState = presenter.camera.cameraState
            let generation = presenter.generation
            let history = presenter.history
            let saveState = presenter.saveState
            stateStore.update { state in
                state.generation = generation
                state.camera = cameraState
                state.selection = presenter.selectionModel.summary
                state.history = history
                state.saveState = saveState
                state.presence = presence.presenceView
            }
        }
        sink.performHandler = { command in
            if let tool = ToolId(command: command) {
                if stateStore.state.tool == tool, tools.state.activeTool == tool {
                    // Tapping the active tool toggles the tool-options popover.
                    tools.setToolOptionsPresented(!tools.state.isToolOptionsPresented)
                } else {
                    stateStore.update { $0.tool = tool }
                    tools.select(tool)
                    tools.setToolOptionsPresented(false)
                    presenter.setActiveTool(tool)
                }
                sync()
                return nil
            }
            if let mode = SelectionMode(command: command) {
                presenter.setSelectionMode(mode)
                sync()
                return nil
            }
            switch command {
            case .editGroup:
                presenter.groupSelection()
                sync()
            case .editUngroup:
                presenter.ungroupSelection()
                sync()
            case .editArrangeForward:
                presenter.arrangeSelection(.forward)
                sync()
            case .editArrangeBackward:
                presenter.arrangeSelection(.backward)
                sync()
            case .editArrangeFront:
                presenter.arrangeSelection(.front)
                sync()
            case .editArrangeBack:
                presenter.arrangeSelection(.back)
                sync()
            case .editDelete:
                presenter.requestDeleteSelection()
                sync()
            case .confirmAccept:
                presenter.confirmDeleteSelection()
                sync()
            case .editUndo:
                presenter.undo()
                sync()
            case .editRedo:
                presenter.redo()
                sync()
            case .viewFit:
                presenter.fit()
                sync()
            case .documentNew:
                presenter.clear()
                sync()
            case .libraryNew:
                presenter.clear()
                sync()
            case .documentSave:
                presenter.saveDocument()
                sync()
            case .libraryOpen, .documentOpen, .documentExport, .exportConfirm, .exportCancel:
                break
            default:
                return .invalidInput
            }
            return nil
        }
        return UiDispatch { command in
            do {
                _ = try dispatcher.dispatch(command, host: sink)
            } catch {
                print("canvas: command rejected: \(error)")
            }
        }
    }
}
