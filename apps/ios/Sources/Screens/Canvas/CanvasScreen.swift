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

                SlotView(slot: .toolbar, environment: environment) {
                    HStack(spacing: 12) {
                        Text("\(presenter.strokeCount) strokes")
                            .font(.callout.monospacedDigit())
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Undo") {
                            dispatch(.editUndo)
                        }
                        .disabled(!presenter.canUndo)
                        Button("Redo") {
                            dispatch(.editRedo)
                        }
                        .disabled(!presenter.canRedo)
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

                VStack(spacing: 0) {
                    Spacer()
                    if tools.state.isToolOptionsPresented {
                        slotHost.render(
                            ToolOptionsPresenter.present(uiState, toolState: tools.state),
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
                syncStore()
            }
            .onChange(of: presenter.generation) { _, _ in
                syncStore()
            }
        }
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
        let canUndo = presenter.canUndo
        let canRedo = presenter.canRedo
        stateStore.update { state in
            state.generation = generation
            state.camera = cameraState
            state.history = HistoryState(
                canUndo: canUndo,
                canRedo: canRedo,
                undoDepth: state.history.undoDepth,
                redoDepth: state.history.redoDepth,
                generation: generation
            )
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
            let canUndo = presenter.canUndo
            let canRedo = presenter.canRedo
            stateStore.update { state in
                state.generation = generation
                state.camera = cameraState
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
                }
                return nil
            }
            switch command {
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
