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
    @State private var showsBrushMoreSheet = false

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme

    private let slotHost = SlotHost()
    private let locale: UiLocale

    init(locale: UiLocale = .en) {
        self.locale = locale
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
                        Text("\(presenter.strokeCount) strokes")
                            .font(.callout.monospacedDigit())
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Undo") {
                            dispatch(.editUndo)
                        }
                        .disabled(!presenter.undoEnabled)
                        Button("Redo") {
                            dispatch(.editRedo)
                        }
                        .disabled(!presenter.redoEnabled)
                        Button("Fit") {
                            dispatch(.viewFit)
                        }
                        Button("Clear") {
                            dispatch(.documentNew)
                        }
                    }
                    .buttonStyle(.bordered)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(.ultraThinMaterial)
                }

                inspectorOverlay(
                    node: inspectorNode,
                    layout: layout,
                    environment: environment
                )

                if presenter.pendingDialog != nil {
                    dialogOverlay(environment: environment)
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
                configureSelection()
                configureEraser()
                configureBrush()
                presenter.setActiveTool(stateStore.state.tool)
                syncStore()
            }
            .onChange(of: presenter.generation) { _, _ in
                configureSelection()
                configureEraser()
                syncStore()
            }
        }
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
        let canUndo = presenter.undoEnabled
        let canRedo = presenter.redoEnabled
        stateStore.update { state in
            state.generation = generation
            state.camera = cameraState
            state.selection = presenter.selectionModel.summary
            state.history = HistoryState(
                canUndo: canUndo,
                canRedo: canRedo,
                undoDepth: state.history.undoDepth,
                redoDepth: state.history.redoDepth,
                generation: generation
            )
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
        let sync: () -> Void = {
            let cameraState = presenter.camera.cameraState
            let generation = presenter.generation
            let canUndo = presenter.undoEnabled
            let canRedo = presenter.redoEnabled
            stateStore.update { state in
                state.generation = generation
                state.camera = cameraState
                state.selection = presenter.selectionModel.summary
                state.history = HistoryState(
                    canUndo: canUndo,
                    canRedo: canRedo,
                    undoDepth: state.history.undoDepth,
                    redoDepth: state.history.redoDepth,
                    generation: generation
                )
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
