import SwiftUI
import XCTest
@testable import FastFormDemo

/// A scripted scene source for the host-only scene sync tests.
private final class FakeSceneSource: SceneSource {
    var generation: UInt64 = 1
    var frame: CanvasFrame = .empty
    var dirtyReports: [UInt64: SceneDirtyReport] = [:]
    var dirtyQueries: [UInt64] = []
    var buildCount = 0

    func dirty(since generation: UInt64) throws -> SceneDirtyReport {
        dirtyQueries.append(generation)
        return dirtyReports[generation]
            ?? SceneDirtyReport(changed: [], fullRebuild: true, generation: self.generation)
    }

    func buildScene(viewport: RectRef) throws -> CanvasFrame {
        buildCount += 1
        return frame
    }

    func buildSelection(ids: [ObjIdRef]) throws -> CanvasFrame? {
        nil
    }
}

/// Scene v2 dirty updates and the single `canvas-surface` builder
/// (`plan/59` Task 13, `design/48 §1.8`, `§3.5`).
final class SceneSyncTests: XCTestCase {
    private func item(
        _ objectID: ObjIdRef,
        z: UInt32,
        x: Float
    ) -> CanvasItem {
        CanvasItem(
            objectId: objectID,
            kind: 0,
            pipeline: 0,
            textureIndex: UInt32.max,
            z: z,
            vertexStart: 0,
            vertexCount: 4,
            indexStart: 0,
            indexCount: 6,
            boundsWorld: RectRef(x: x, y: 0, w: 10, h: 10)
        )
    }

    private func frame(generation: UInt64, items: [CanvasItem]) -> CanvasFrame {
        CanvasFrame(
            vertices: [],
            indices: [],
            batches: [],
            items: items,
            textures: [],
            bounds: RectRef(x: 0, y: 0, w: 100, h: 100),
            generation: generation,
            fullRebuild: true
        )
    }

    func testSceneDirtyUpdatesOnlyChangedItems() throws {
        let idA = ObjIdRef(actor: 1, counter: 2)
        let idB = ObjIdRef(actor: 1, counter: 3)
        let idC = ObjIdRef(actor: 1, counter: 4)
        let itemA = item(idA, z: 0, x: 0)
        let itemB1 = item(idB, z: 1, x: 20)

        let source = FakeSceneSource()
        source.generation = 1
        source.frame = frame(generation: 1, items: [itemA, itemB1])

        let sync = SceneSync(source: source)
        let viewport = RectRef(x: 0, y: 0, w: 500, h: 400)

        let first = try XCTUnwrap(try sync.sync(viewport: viewport))
        XCTAssertTrue(first.rebuilt)
        XCTAssertTrue(first.fullRebuild)
        XCTAssertEqual(first.updatedObjectIDs, [idA, idB])
        XCTAssertEqual(first.frame.items.count, 2)
        XCTAssertNil(try sync.sync(viewport: viewport), "an unchanged frame is reused")

        // Edit only B.
        source.generation = 2
        let itemB2 = item(idB, z: 1, x: 40)
        source.frame = frame(generation: 2, items: [itemA, itemB2])
        source.dirtyReports[1] = SceneDirtyReport(
            changed: [idB],
            fullRebuild: false,
            generation: 2
        )

        let edited = try XCTUnwrap(try sync.sync(viewport: viewport))
        XCTAssertTrue(edited.rebuilt)
        XCTAssertFalse(edited.fullRebuild)
        XCTAssertEqual(edited.updatedObjectIDs, [idB])
        XCTAssertEqual(edited.frame.items.map(\.objectId), [idA, idB])
        XCTAssertEqual(edited.frame.items[0].boundsWorld, itemA.boundsWorld)
        XCTAssertEqual(edited.frame.items[1].boundsWorld, itemB2.boundsWorld)
        XCTAssertEqual(source.dirtyQueries, [1])
        XCTAssertEqual(source.buildCount, 2)

        // A structural change marks every item for re-upload.
        source.generation = 3
        let itemC = item(idC, z: 2, x: 80)
        source.frame = frame(generation: 3, items: [itemA, itemB2, itemC])
        source.dirtyReports[2] = SceneDirtyReport(changed: [], fullRebuild: true, generation: 3)

        let full = try XCTUnwrap(try sync.sync(viewport: viewport))
        XCTAssertTrue(full.rebuilt)
        XCTAssertTrue(full.fullRebuild)
        XCTAssertEqual(full.updatedObjectIDs, [idA, idB, idC])
        XCTAssertEqual(source.dirtyQueries, [1, 2])
        XCTAssertEqual(source.buildCount, 3)
    }

    func testCanvasSurfaceBuilderIsCalledOnce() {
        let cache = CanvasSurfaceBuilderCache()
        var calls = 0
        let builder: CanvasSurfaceBuilder = {
            calls += 1
            return AnyView(Text("canvas-surface"))
        }

        for _ in 0..<5 {
            _ = cache.view(
                surfaceID: "canvas.primary",
                documentRef: "doc-1",
                builder: builder
            )
        }
        XCTAssertEqual(calls, 1, "the builder runs once per surface_id")
        XCTAssertEqual(cache.buildCount, 1)
        XCTAssertEqual(cache.identity(for: "canvas.primary"), "canvas.primary")

        // Another surface gets its own builder invocation.
        _ = cache.view(
            surfaceID: "canvas.secondary",
            documentRef: "doc-1",
            builder: builder
        )
        XCTAssertEqual(calls, 2)
        XCTAssertEqual(cache.buildCount, 2)
        XCTAssertEqual(cache.identity(for: "canvas.secondary"), "canvas.secondary")

        // A different document reuses nothing and rebuilds the surface once.
        for _ in 0..<3 {
            _ = cache.view(
                surfaceID: "canvas.primary",
                documentRef: "doc-2",
                builder: builder
            )
        }
        XCTAssertEqual(calls, 3)
        XCTAssertEqual(cache.buildCount, 3)
        XCTAssertEqual(cache.identity(for: "canvas.primary"), "canvas.primary")
    }
}
