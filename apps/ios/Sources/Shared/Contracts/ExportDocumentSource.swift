/// Neutral document source consumed by the export presenter
/// (`design/50 §7.3`). `FastForm` conforms in `Shared/FFI`; tests supply fakes.
/// Uses only `RectRef` and `CanvasFrame` from `Shared/Contracts`.
protocol ExportDocumentSource: AnyObject {
    var objectCount: Int { get }
    func exportBounds() throws -> RectRef
    func exportSceneFrame(viewport: RectRef) throws -> CanvasFrame
}
