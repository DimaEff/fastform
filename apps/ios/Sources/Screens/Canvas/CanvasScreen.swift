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

/// Screen-local presentation state shared with host command closures.
private final class CanvasScreenUIState: ObservableObject {
    @Published var showsExport = false
    @Published var exportedURL: URL?
    @Published var importErrorKey: I18nKey?
}

/// Bridges interactive leaf events into the screen's control router.
private struct CanvasControlEventSink: ControlEventSink {
    let handler: (ControlEvent) -> Void

    func send(_ event: ControlEvent) {
        handler(event)
    }
}

/// The demo screen: one `canvas-surface` slot plus the floating capsule,
/// tool-options surface and inspector composed through slots
/// (`design/48 §2.1–2.5`, `§3.5–3.6`).
///
/// The thin coordinator only composes views and owns the single
/// `UiStateStore`; all domain state lives in `CanvasPresenter` and presenters.
struct CanvasScreen: View {
    @StateObject private var presenter: CanvasPresenter
    @StateObject private var surfaceCache = CanvasSurfaceBuilderCache()
    @StateObject private var stateStore = UiStateStore()
    @StateObject private var tools = ToolStateStore()
    @StateObject private var brushPanel = BrushPanelPresenter()
    @ObservedObject private var settings: SettingsPresenter
    @State private var showsBrushMoreSheet = false
    @State private var showsLibrary = false
    @State private var onboardingHints: [OnboardingHint] = OnboardingStore().visibleHints
    @StateObject private var exporter = ExportPresenter()
    @StateObject private var inspector = InspectorPresenter()
    @StateObject private var ui = CanvasScreenUIState()
    @State private var importer: ImportPresenter?
    /// Local presence stub for the overlay/avatar hooks (no network,
    /// `design/48 §5`); ephemeral and outside the document/undo/export.
    @StateObject private var presence = PresenceStore.localStub()

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme

    private let slotHost = SlotHost()
    private let locale: UiLocale
    private let acceptance: AcceptanceHarness
    private let onboardingStore = OnboardingStore()
    /// App-layer composition seam for the library screen; Screens never
    /// reference sibling screens (`design/48 §6.2`).
    private let libraryContent: (
        (@escaping (OpenedDocument) -> Void, @escaping () -> Void) -> AnyView
    )?

    init(
        locale: UiLocale = .en,
        settings: SettingsPresenter? = nil,
        acceptance: AcceptanceHarness = .inactive,
        onDocumentSessionOpened: ((@escaping () -> Bool) -> Void)? = nil,
        onDocumentSessionClosed: (() -> Void)? = nil,
        libraryContent: (
            (@escaping (OpenedDocument) -> Void, @escaping () -> Void) -> AnyView
        )? = nil
    ) {
        self.locale = locale
        self.acceptance = acceptance
        _settings = ObservedObject(wrappedValue: settings ?? SettingsPresenter())
        _presenter = StateObject(wrappedValue: CanvasPresenter(
            acceptance: acceptance,
            onDocumentSessionOpened: onDocumentSessionOpened,
            onDocumentSessionClosed: onDocumentSessionClosed
        ))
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
                canvasSurfaceBuilder: { surface },
                values: StateValueResolver(state: uiState),
                events: CanvasControlEventSink { event in
                    _ = handleControlEvent(event)
                }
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
                            ui.showsExport = true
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

                if ui.showsExport {
                    exportOverlay(environment: environment)
                }

                if exporter.exportFrameEditing {
                    let draft = exporter.frameDraft
                        ?? exporter.frameState.validFrame
                        ?? RectRef(x: 40, y: 40, w: 240, h: 180)
                    ExportFrameOverlay(
                        frame: draft,
                        locale: locale,
                        onCommit: { frame in
                            exporter.commitFrame(frame)
                            syncStore()
                        },
                        onCancel: {
                            exporter.cancelFrameEditing()
                            syncStore()
                        }
                    )
                    .ignoresSafeArea()
                }

                if uiState.importing {
                    importProgressOverlay(environment: environment)
                } else if let errorKey = ui.importErrorKey {
                    importErrorOverlay(key: errorKey, environment: environment)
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
                presenter.setPredictionEnabled(settings.predictionEnabled)
                configureSelection()
                configureEraser()
                configureBrush()
                configureInspector()
                configureImporter()
                presenter.setActiveTool(stateStore.state.tool)
                if let bridge = presenter.bridge {
                    exporter.attach(bridge, documentRef: bridge.documentID)
                }
                syncStore()
                syncInspectorSelection()
                acceptance.markActivated()
            }
            .onChange(of: presenter.generation) { _, _ in
                configureSelection()
                configureEraser()
                exporter.refresh()
                syncStore()
                syncInspectorSelection()
            }
            .onChange(of: presenter.selectionModel) { _, _ in
                syncStore()
                syncInspectorSelection()
            }
            .onChange(of: settings.predictionEnabled) { _, enabled in
                presenter.setPredictionEnabled(enabled)
                syncStore()
            }
            .onChange(of: presence.presences) { _, _ in
                syncStore()
            }
            .onChange(of: presenter.documentRef) { _, _ in
                configureSelection()
                configureEraser()
                configureInspector()
                importer = nil
                configureImporter()
                if let bridge = presenter.bridge {
                    exporter.attach(bridge, documentRef: bridge.documentID)
                }
                syncStore()
                syncInspectorSelection()
            }
            .sheet(isPresented: $showsLibrary) {
                if let libraryContent {
                    libraryContent({ opened in
                        presenter.openDocument(opened.bridge)
                        presenter.attach(documentSession: opened.session)
                        exporter.attach(opened.bridge, documentRef: opened.bridge.documentID)
                        importer = nil
                        configureImporter()
                        onboardingHints = onboardingStore.visibleHints
                        syncStore()
                        syncInspectorSelection()
                    }, {
                        showsLibrary = false
                    })
                } else {
                    EmptyView()
                }
            }
            .sheet(
                isPresented: Binding(
                    get: { ui.exportedURL != nil },
                    set: { if !$0 { ui.exportedURL = nil } }
                )
            ) {
                if let exportedURL = ui.exportedURL {
                    ShareSheet(url: exportedURL)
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

    /// Export dialog (`design/50 §7.4`): the canonical presenter tree rendered
    /// through the interactive leaf bindings; commands route through the host
    /// sink (`export.confirm`, `export.cancel`, `export.frame.edit`,
    /// `export.frame.reset`).
    @ViewBuilder
    private func exportOverlay(environment: SlotEnvironment) -> some View {
        ZStack {
            Color.black.opacity(0.15).allowsHitTesting(false)
            SlotView(slot: .dialogsExport, environment: environment) {
                slotHost.render(
                    ExportPresenter.dialogNode(state: stateStore.state),
                    environment: environment
                )
                .padding(20)
                .frame(maxWidth: 340)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// Modal import progress (`UiState.importing`); mutations are blocked
    /// while the owner-thread resource writer runs.
    @ViewBuilder
    private func importProgressOverlay(environment: SlotEnvironment) -> some View {
        ZStack {
            Color.black.opacity(0.2)
            VStack(spacing: 12) {
                ProgressView()
                Text(Strings.text("import.error.title", locale: locale))
                    .font(.caption)
            }
            .padding(24)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
            .accessibilityIdentifier("import.modal")
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .allowsHitTesting(true)
    }

    /// Localized import error dialog (`state-import-error` shape).
    @ViewBuilder
    private func importErrorOverlay(key: I18nKey, environment: SlotEnvironment) -> some View {
        ZStack {
            Color.black.opacity(0.15).allowsHitTesting(false)
            SlotView(slot: .dialogsError, environment: environment) {
                VStack(spacing: 12) {
                    Text(Strings.text("import.error.title", locale: locale))
                        .font(.headline)
                    Text(Strings.text(key, locale: locale))
                    Button(Strings.text("confirm.accept", locale: locale)) {
                        ui.importErrorKey = nil
                    }
                    .accessibilityIdentifier("import.error.confirm")
                }
                .padding(20)
                .frame(maxWidth: 300)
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
        let objectCount = presenter.strokeCount
        let exportDialog = exporter.dialogState
        let exportFrame = exporter.frameState
        let exportFrameEditing = exporter.exportFrameEditing
        let importing = importer?.isImporting ?? false
        let predictionEnabled = settings.predictionEnabled
        stateStore.update { state in
            state.generation = generation
            state.camera = cameraState
            state.selection = presenter.selectionModel.summary
            state.history = history
            state.saveState = saveState
            state.presence = presence.presenceView
            state.objectCount = objectCount
            state.exportDialog = exportDialog
            state.exportFrame = exportFrame
            state.exportFrameEditing = exportFrameEditing
            state.importing = importing
            state.pencil.predictionEnabled = predictionEnabled
        }
    }

    private func configureInspector() {
        guard let bridge = presenter.bridge else { return }
        let adapter = StrokeStyleAdapter(bridge: bridge)
        inspector.configure(reader: adapter, drafting: adapter)
    }

    private func syncInspectorSelection() {
        let ids = presenter.selectionModel.ids
        guard !ids.isEmpty else {
            inspector.selectionChanged(ids: [], tool: stateStore.state.tool)
            inspector.resetDraft()
            stateStore.update { $0.restyleDraft = nil }
            return
        }
        var brush: BrushRef?
        if ids.count == 1, let info = try? presenter.bridge?.objectInfo(id: ids[0]) {
            brush = BrushRef(id: info.brushId, version: info.brushVersion)
        }
        let draft = try? inspector.updateSelection(
            ids: ids,
            tool: stateStore.state.tool,
            brush: brush,
            readOnly: presenter.isReadOnly
        )
        stateStore.update { $0.restyleDraft = draft }
    }

    private func configureImporter() {
        guard importer == nil,
              let bridge = presenter.bridge,
              let editing = presenter.editing
        else { return }
        let stateStore = stateStore
        importer = ImportPresenter(
            picker: SystemDocumentPickerPresenter(),
            normalizer: ImageImportNormalizer(),
            resources: ResourceAddAdapter(bridge: bridge, acceptance: acceptance),
            editing: editing,
            onImportingChange: { importing in
                stateStore.update { $0.importing = importing }
            }
        )
    }

    /// Routes one interactive control event by ref (`design/50 §10.2`).
    private func handleControlEvent(_ event: ControlEvent) -> SlotError? {
        switch event {
        case .setControlValue(let ref, let value):
            switch ControlRefRoute.route(for: ref) {
            case .exportArea, .exportFormat, .exportScale, .exportBackground:
                _ = exporter.applyControl(ref: ref, value: value)
                syncStore()
            case .inspectorStyle:
                if inspector.applyControl(ref: ref, value: value) {
                    stateStore.update { $0.restyleDraft = inspector.draft }
                }
            case .toolEraserMode:
                if case .integer(let raw) = value,
                   raw >= 0,
                   let mode = EraserMode(rawValue: UInt32(raw)) {
                    tools.setEraserMode(mode)
                    (presenter.eraserControl as? EraserPresenter)?.setMode(mode)
                }
            case .toolEraserRadius:
                if case .number(let radius) = value {
                    tools.setEraserRadius(Float(radius))
                    (presenter.eraserControl as? EraserPresenter)?.setRadius(Float(radius))
                }
            case .inspectorControlEnded, .unknown:
                break
            }
        case .controlEnded(let ref):
            if case .inspectorControlEnded = ControlRefRoute.route(for: ref, ended: true),
               let intent = inspector.commitDraft() {
                if presenter.applyEdit(intent) != nil {
                    syncStore()
                    syncInspectorSelection()
                } else {
                    stateStore.update { $0.restyleDraft = inspector.draft }
                }
            }
        }
        return nil
    }

    private func runImport() {
        guard let importer else { return }
        Task { @MainActor in
            do {
                _ = try await importer.importImage()
                presenter.documentDidMutate()
                syncStore()
            } catch let error as ImageImportError {
                ui.importErrorKey = error.key
                syncStore()
            } catch let error as ImportFailure {
                ui.importErrorKey = error.key
                syncStore()
            } catch DocumentEditingError.readOnly {
                ui.importErrorKey = "inspector.restyle.readonly"
                syncStore()
            } catch {
                ui.importErrorKey = "import.failed"
                syncStore()
            }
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
        let exporter = exporter
        let ui = ui
        let sync: () -> Void = {
            let cameraState = presenter.camera.cameraState
            let generation = presenter.generation
            let history = presenter.history
            let saveState = presenter.saveState
            let objectCount = presenter.strokeCount
            let exportDialog = exporter.dialogState
            let exportFrame = exporter.frameState
            let exportFrameEditing = exporter.exportFrameEditing
            stateStore.update { state in
                state.generation = generation
                state.camera = cameraState
                state.selection = presenter.selectionModel.summary
                state.history = history
                state.saveState = saveState
                state.presence = presence.presenceView
                state.objectCount = objectCount
                state.exportDialog = exportDialog
                state.exportFrame = exportFrame
                state.exportFrameEditing = exportFrameEditing
            }
        }
        sink.performHandler = { [self] command in
            if let tool = ToolId(command: command) {
                if stateStore.state.tool == tool, tools.state.activeTool == tool {
                    // Tapping the active tool toggles the tool-options popover.
                    tools.setToolOptionsPresented(!tools.state.isToolOptionsPresented)
                } else {
                    stateStore.update { $0.tool = tool }
                    tools.select(tool)
                    tools.setToolOptionsPresented(false)
                    presenter.setActiveTool(tool)
                    inspector.selectionChanged(ids: presenter.selectionModel.ids, tool: tool)
                    syncInspectorSelection()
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
                syncInspectorSelection()
            case .editUngroup:
                presenter.ungroupSelection()
                sync()
                syncInspectorSelection()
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
                syncInspectorSelection()
            case .editUndo:
                presenter.undo()
                sync()
                syncInspectorSelection()
            case .editRedo:
                presenter.redo()
                sync()
                syncInspectorSelection()
            case .viewFit:
                presenter.fit()
                sync()
            case .documentNew:
                presenter.clear()
                sync()
                syncInspectorSelection()
            case .libraryNew:
                presenter.clear()
                sync()
                syncInspectorSelection()
            case .documentSave:
                presenter.saveDocument()
                sync()
            case .documentExport, .exportConfirm:
                if let result = try? exporter.export() {
                    let url = FileManager.default.temporaryDirectory
                        .appendingPathComponent("FastForm.\(result.format.rawValue)")
                    if (try? result.data.write(to: url, options: .atomic)) != nil {
                        ui.exportedURL = url
                    }
                }
                ui.showsExport = false
                sync()
            case .exportCancel:
                ui.showsExport = false
            case .exportFrameEdit:
                exporter.beginFrameEditing()
                ui.showsExport = false
                sync()
            case .exportFrameReset:
                exporter.resetFrame()
                sync()
            case .insertImage:
                tools.setToolOptionsPresented(false)
                runImport()
            case .libraryOpen, .documentOpen, .insertFile, .insertNote, .insertText,
                 .insertShape, .insertDrawing:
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
