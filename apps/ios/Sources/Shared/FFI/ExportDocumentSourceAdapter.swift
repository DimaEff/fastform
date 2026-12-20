import Foundation

/// `FastForm` conformance to the neutral `ExportDocumentSource` protocol moved
/// to `Shared/Contracts` (`design/50 §7.3`, Task 5 move-only).
extension FastForm: ExportDocumentSource {
    func exportBounds() throws -> RectRef {
        try bounds()
    }

    func exportSceneFrame(viewport: RectRef) throws -> CanvasFrame {
        try buildScene(viewport: viewport)
    }
}
