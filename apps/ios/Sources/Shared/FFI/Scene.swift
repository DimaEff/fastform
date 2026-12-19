import Foundation

/// The changed-id report returned by `ff_scene_dirty` (`design/48 §1.8`).
struct SceneDirtyReport: Equatable, Sendable {
    var changed: [ObjIdRef]
    var fullRebuild: Bool
    var generation: UInt64
}

/// The narrow scene source over the document ABI (`ff_scene_build_v2`,
/// `ff_scene_dirty`, `ff_scene_build_selection`).
///
/// `FastForm` is the production conformer; tests provide a fake so the sync
/// policy is verifiable without Metal or the C ABI.
protocol SceneSource: AnyObject {
    var generation: UInt64 { get }
    func dirty(since generation: UInt64) throws -> SceneDirtyReport
    func buildScene(viewport: RectRef) throws -> CanvasFrame
    func buildSelection(ids: [ObjIdRef]) throws -> CanvasFrame?
}

/// Host-side committed-scene sync with per-object dirty updates
/// (`design/48 §1.8`, `plan/59` Task 13).
///
/// The frame is rebuilt only when the document generation or the viewport
/// changed. On an incremental edit, `ff_scene_dirty` names the changed
/// objects and only those items are reported for GPU re-upload; an unchanged
/// frame returns `nil` and is reused.
final class SceneSync {
    private let source: SceneSource
    private var builtGeneration: UInt64?
    private var builtViewport: RectRef?
    private var currentItems: [ObjIdRef: CanvasItem] = [:]
    private var builtIDs: [ObjIdRef] = []

    init(source: SceneSource) {
        self.source = source
    }

    /// Drops the cached generation/viewport after a document switch.
    func reset() {
        builtGeneration = nil
        builtViewport = nil
        currentItems = [:]
        builtIDs = []
    }

    /// Syncs the committed frame for `viewport`.
    ///
    /// Returns `nil` when neither the document generation nor the viewport
    /// changed; otherwise returns the frame plus the object ids that changed.
    func sync(viewport: RectRef) throws -> CanvasSceneUpdate? {
        let generation = source.generation
        if builtGeneration == generation, builtViewport == viewport {
            return nil
        }

        let frame = try source.buildScene(viewport: viewport)
        let newIDs = frame.items.map(\.objectId)
        let firstBuild = builtGeneration == nil
        let viewportChanged = builtViewport != viewport

        let fullRebuild: Bool
        let changedIDs: [ObjIdRef]
        if firstBuild || viewportChanged {
            fullRebuild = true
            changedIDs = newIDs
        } else {
            let report = try source.dirty(since: builtGeneration ?? 0)
            if report.fullRebuild || report.changed.isEmpty {
                fullRebuild = true
                changedIDs = newIDs
            } else if Set(builtIDs) != Set(newIDs) {
                // Structural changes (added/removed objects) require a full
                // item set on the host; `ff_scene_dirty` normally flags this.
                fullRebuild = true
                changedIDs = newIDs
            } else {
                let dirty = Set(report.changed)
                fullRebuild = false
                changedIDs = newIDs.filter { dirty.contains($0) }
            }
        }

        let changedSet = Set(changedIDs)
        if fullRebuild {
            currentItems = Dictionary(uniqueKeysWithValues: frame.items.map { ($0.objectId, $0) })
        } else {
            let present = Set(newIDs)
            for id in currentItems.keys where !present.contains(id) {
                currentItems.removeValue(forKey: id)
            }
            for item in frame.items where changedSet.contains(item.objectId) {
                currentItems[item.objectId] = item
            }
        }

        builtGeneration = generation
        builtViewport = viewport
        builtIDs = newIDs

        return CanvasSceneUpdate(
            frame: frame,
            updatedObjectIDs: changedIDs,
            fullRebuild: fullRebuild,
            rebuilt: true
        )
    }

    /// Builds the selection preview sub-frame without mutating the document.
    func selectionFrame(ids: [ObjIdRef]) throws -> CanvasFrame? {
        try source.buildSelection(ids: ids)
    }
}
