import Combine
import SwiftUI

/// The SwiftUI state shared with the UIKit canvas.
final class CanvasController: ObservableObject {
    @Published var strokeCount: Int = 0
    weak var canvas: MetalCanvasView?

    func clear() {
        canvas?.clearDocument()
    }

    func undo() {
        canvas?.undoDocument()
    }

    func redo() {
        canvas?.redoDocument()
    }
}

/// The `UIViewRepresentable` shell around `MetalCanvasView`
/// (`design/43 U8`, `design/46 §6.1`).
struct MetalCanvasRepresentable: UIViewRepresentable {
    let controller: CanvasController

    func makeUIView(context: Context) -> MetalCanvasView {
        let view = MetalCanvasView()
        view.onCountChange = { [weak controller] count in
            controller?.strokeCount = count
        }
        controller.canvas = view
        view.publishCount()
        return view
    }

    func updateUIView(_ uiView: MetalCanvasView, context: Context) {}
}

/// The demo screen: the canvas plus the minimal toolbar.
struct CanvasScreen: View {
    @StateObject private var controller = CanvasController()

    var body: some View {
        ZStack(alignment: .top) {
            MetalCanvasRepresentable(controller: controller)
                .ignoresSafeArea()

            HStack(spacing: 12) {
                Text("\(controller.strokeCount) strokes")
                    .font(.callout.monospacedDigit())
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Undo") { controller.undo() }
                Button("Redo") { controller.redo() }
                Button("Clear") { controller.clear() }
            }
            .buttonStyle(.bordered)
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(.ultraThinMaterial)
        }
    }
}
