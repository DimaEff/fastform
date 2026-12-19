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

/// The demo screen: one `canvas-surface` slot plus the minimal toolbar.
///
/// The thin coordinator only composes views; all domain state lives in
/// `CanvasPresenter` (`design/48 §6.1`).
struct CanvasScreen: View {
    @StateObject private var presenter = CanvasPresenter()
    @StateObject private var surfaceCache = CanvasSurfaceBuilderCache()

    var body: some View {
        GeometryReader { proxy in
            let insets = CanvasInsets(
                top: Float(proxy.safeAreaInsets.top),
                left: Float(proxy.safeAreaInsets.leading),
                bottom: Float(proxy.safeAreaInsets.bottom),
                right: Float(proxy.safeAreaInsets.trailing)
            )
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

            ZStack(alignment: .top) {
                surface
                    .id(surfaceCache.identity(for: "canvas.primary") ?? "canvas.primary")
                    .ignoresSafeArea()

                HStack(spacing: 12) {
                    Text("\(presenter.strokeCount) strokes")
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Undo") { presenter.undo() }
                        .disabled(!presenter.canUndo)
                    Button("Redo") { presenter.redo() }
                        .disabled(!presenter.canRedo)
                    Button("Fit") { presenter.fit() }
                    Button("Clear") { presenter.clear() }
                }
                .buttonStyle(.bordered)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(.ultraThinMaterial)
            }
        }
    }
}
