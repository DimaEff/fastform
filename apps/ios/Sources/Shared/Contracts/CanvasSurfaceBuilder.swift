import SwiftUI

/// The host-owned builder for the single `canvas-surface` view
/// (`design/48 §3.5`, `plan/59` Task 13).
///
/// `AnyView` is allowed only at this boundary; every other leaf and slot uses
/// concrete view types.
typealias CanvasSurfaceBuilder = () -> AnyView

/// Caches the `AnyView` produced by a `CanvasSurfaceBuilder` by surface and
/// document identity.
///
/// The builder runs once per `(surface_id, document_ref)` and not for each
/// descriptor update; the returned view is pinned with `.id(surface_id)` by
/// the rendering host.
final class CanvasSurfaceBuilderCache: ObservableObject {
    private struct Entry {
        let view: AnyView
        let documentRef: String
        let identity: String
    }

    private var entries: [String: Entry] = [:]

    /// Number of builder invocations; tests assert it stays one per surface.
    private(set) var buildCount = 0

    /// Returns the cached view, invoking `builder` only when the surface id
    /// or document ref is new.
    func view(
        surfaceID: String,
        documentRef: String,
        builder: CanvasSurfaceBuilder
    ) -> AnyView {
        if let entry = entries[surfaceID], entry.documentRef == documentRef {
            return entry.view
        }
        buildCount += 1
        let view = builder()
        entries[surfaceID] = Entry(
            view: view,
            documentRef: documentRef,
            identity: surfaceID
        )
        return view
    }

    /// The stable SwiftUI identity used for `.id(...)`.
    func identity(for surfaceID: String) -> String? {
        entries[surfaceID]?.identity
    }

    /// Drops one cached surface so a new document can rebuild it.
    func remove(surfaceID: String) {
        entries.removeValue(forKey: surfaceID)
    }
}
