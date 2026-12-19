import Foundation
import XCTest
@testable import FastFormDemo

/// Presence hooks without network (`plan/59` Task 20, `design/48 §5`):
/// ephemeral actor snapshots, deterministic actor colors, the separate
/// non-hit-testable overlay pass, avatar stack, camera follow stop on local
/// input, non-selectable remote selections and disabled Collaborate.
final class PresenceTests: XCTestCase {
    private func addStroke(to bridge: FastForm, seed: UInt64 = 7) throws {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: seed)
        var first = FfSample()
        first.x = 40
        first.y = 50
        first.pressure = 0.5
        first.tilt_x = 0
        first.tilt_y = 0
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 120
        second.y = 90
        second.pressure = 0.5
        second.tilt_x = 0
        second.tilt_y = 0
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
    }

    private func presence(_ actor: UInt64) -> Presence {
        Presence(
            actor: actor,
            displayName: "Actor \(actor)",
            color: .colorPlugin,
            cursor: nil,
            selection: .empty,
            lastSeen: actor
        )
    }

    func testPresenceOrderIsByActorId() {
        let store = PresenceStore(presences: [
            presence(300),
            presence(2),
            presence(50),
        ])
        XCTAssertEqual(
            store.presences.map(\.actor),
            [2, 50, 300],
            "presence is ordered by ActorId, not dictionary order"
        )
        XCTAssertEqual(store.presenceView.actors.map(\.actor), [2, 50, 300])

        store.upsert(presence(7))
        XCTAssertEqual(
            store.presences.map(\.actor),
            [2, 7, 50, 300],
            "upsert inserts by ActorId rather than hash order"
        )

        store.upsert(Presence(
            actor: 50,
            displayName: "Updated",
            color: .colorSelection,
            cursor: PointRef(x: 1, y: 2),
            selection: .empty,
            lastSeen: 99
        ))
        XCTAssertEqual(store.presences.count, 4)
        XCTAssertEqual(
            store.presences.first { $0.actor == 50 }?.displayName,
            "Updated"
        )

        let view = PresenceView(actors: [
            presence(300).view,
            presence(2).view,
            presence(50).view,
        ])
        XCTAssertEqual(view.actors.map(\.actor), [2, 50, 300])
    }

    func testActorColorIsDeterministic() {
        XCTAssertEqual(ActorColor.allCases.count, 8)
        XCTAssertEqual(ActorColor.paletteSize, 8)
        XCTAssertEqual(
            Set(ActorColor.allCases.map(\.rawValue)),
            Set(0..<8)
        )
        XCTAssertEqual(
            Set(ActorColor.allCases.map(\.tokenKey)),
            Set((0..<8).map { "presence.actor.\($0)" })
        )

        let actors: [UInt64] = [1, 2, 7, 42, 0xDEAD_BEEF, UInt64.max]
        for actor in actors {
            let first = ActorColor.forActor(actor)
            let second = ActorColor.forActor(actor)
            XCTAssertEqual(first, second, "actorColor must be deterministic for \(actor)")
            XCTAssertEqual(
                first.paletteIndex,
                Int(ActorColor.hash(actor) % UInt64(ActorColor.paletteSize)),
                "actorColor = presence.actor[hash(ActorId) % 8]"
            )
            XCTAssertEqual(first.tokenKey, "presence.actor.\(first.rawValue)")
            XCTAssertTrue((0..<8).contains(first.rawValue))
            XCTAssertEqual(Presence(actor: actor).actorColor, first)
        }
    }

    func testPresenceOverlayIsNotHitTestable() throws {
        XCTAssertFalse(PresenceOverlay.allowsHitTesting)
        XCTAssertFalse(PresenceOverlayPolicy.allowsHitTesting)
        XCTAssertTrue(PresenceOverlayPolicy.separatePass)
        XCTAssertEqual(PresenceOverlay.pass, .overlayPresence)

        let store = PresenceStore.localStub()
        let camera = Camera(center: .zero, zoom: 1)
        let viewSize = CanvasSize(width: 800, height: 600)
        let model = PresenceOverlayModel.layout(
            presences: store.presences,
            camera: camera,
            viewSize: viewSize,
            locale: .en
        )
        XCTAssertEqual(model.pass, .overlayPresence)
        XCTAssertFalse(model.allowsHitTesting)
        let cursor = try XCTUnwrap(model.cursors.first)
        XCTAssertFalse(
            PresenceOverlayPolicy.hitTest(at: cursor.screenPoint, in: model),
            "presence overlay does not intercept input"
        )
        XCTAssertNil(PresenceOverlayPolicy.pick(at: cursor.screenPoint, in: model))

        let router = GestureRouter(policy: InputPolicy(target: .pad))
        router.slotHitRegions = [
            SlotHitRegion(
                slot: .overlayPresence,
                rect: RectRef(x: 0, y: 0, w: 800, h: 600),
                allowsHitTesting: false
            ),
        ]
        XCTAssertFalse(router.allowsHitTesting(at: cursor.screenPoint))
        XCTAssertFalse(SelectionOverlay.allowsHitTesting)
    }

    func testCameraFollowStopsOnLocalInput() throws {
        let follower = CameraFollower()
        XCTAssertFalse(follower.isFollowing)
        follower.follow(actor: 2)
        XCTAssertTrue(follower.isFollowing)
        XCTAssertEqual(follower.followedActor, 2)
        XCTAssertEqual(follower.mode, .following(2))
        XCTAssertTrue(follower.noteLocalInput(), "local input stops following")
        XCTAssertFalse(follower.isFollowing)
        XCTAssertNil(follower.followedActor)
        XCTAssertEqual(follower.mode, .local)
        XCTAssertFalse(follower.noteLocalInput())

        follower.follow(actor: 5)
        XCTAssertTrue(follower.stop())
        XCTAssertFalse(follower.isFollowing)
        follower.follow(actor: 9)
        follower.returnToLocal()
        XCTAssertFalse(follower.isFollowing)

        let bridge = try FastForm(actor: 1, nextSeq: 1, nextOp: 2)
        let defaults = try XCTUnwrap(
            UserDefaults(suiteName: "presence.tests.\(UUID().uuidString)")
        )
        let canvas = CanvasPresenter(bridge: bridge, cameraStore: defaults)
        canvas.cameraFollower.follow(actor: 2)
        XCTAssertTrue(canvas.cameraFollower.isFollowing)
        canvas.pan(by: Vec2(x: 10, y: 4))
        XCTAssertFalse(
            canvas.cameraFollower.isFollowing,
            "pan is local input and stops camera follow"
        )
        canvas.cameraFollower.follow(actor: 2)
        canvas.zoom(by: 1.2, anchor: Vec2(x: 100, y: 100))
        XCTAssertFalse(
            canvas.cameraFollower.isFollowing,
            "zoom is local input and stops camera follow"
        )
    }

    func testRemoteSelectionIsNotSelectable() {
        let selection = SelectionSummary(
            ids: [ObjIdRef(actor: 2, counter: 3)],
            bounds: RectRef(x: 40, y: 50, w: 120, h: 80),
            handles: [],
            transform: []
        )
        let source = Presence(
            actor: 2,
            displayName: nil,
            color: .colorSelection,
            cursor: PointRef(x: 60, y: 70),
            selection: selection,
            lastSeen: 3
        )
        let remote = RemoteSelection(presence: source)
        XCTAssertFalse(RemoteSelection.isSelectable)
        XCTAssertFalse(remote.isSelectable)
        XCTAssertFalse(remote.allowsHitTesting)
        XCTAssertEqual(remote.actor, 2)
        XCTAssertEqual(remote.actorColor, ActorColor.forActor(2))
        XCTAssertEqual(remote.selection, selection)

        let store = PresenceStore(presences: [source])
        XCTAssertEqual(store.remoteSelections.count, 1)
        XCTAssertFalse(store.remoteSelections[0].isSelectable)

        let model = PresenceOverlayModel.layout(
            presences: store.presences,
            camera: Camera(center: .zero, zoom: 1),
            viewSize: CanvasSize(width: 800, height: 600),
            locale: .en
        )
        XCTAssertEqual(model.selections.count, 1)
        XCTAssertFalse(model.selections[0].isSelectable)
        XCTAssertEqual(model.selections[0].actorColor, ActorColor.forActor(2))
        XCTAssertNil(
            PresenceOverlayPolicy.pick(at: Vec2(x: 100, y: 90), in: model),
            "remote selection is not locally selectable"
        )
        XCTAssertFalse(
            PresenceOverlayPolicy.hitTest(at: Vec2(x: 100, y: 90), in: model)
        )
    }

    func testCollaborateIsDisabled() throws {
        XCTAssertFalse(CollaborateHook.isEnabled)
        XCTAssertFalse(CollaborateHook.isAvailable)
        XCTAssertTrue(CollaborateHook.showsDisabledReason)
        XCTAssertEqual(CollaborateHook.command, .uiCollaborate)
        XCTAssertEqual(CollaborateHook.titleKey, "collaborate.title")
        XCTAssertEqual(CollaborateHook.reasonKey, "collaborate.later")
        XCTAssertTrue(CommandId.allCases.contains(.uiCollaborate))

        for locale in UiLocale.allCases {
            let catalog = Strings.catalog(locale)
            let title = try XCTUnwrap(
                catalog[CollaborateHook.titleKey],
                "missing \(locale.rawValue) Collaborate title"
            )
            XCTAssertFalse(title.isEmpty)
            let reason = try XCTUnwrap(
                catalog[CollaborateHook.reasonKey],
                "missing \(locale.rawValue) Collaborate disabled reason"
            )
            XCTAssertFalse(reason.isEmpty)
            XCTAssertNotEqual(reason, CollaborateHook.reasonKey)
        }

        let node = CollaborateHook.node()
        var allNodes = [node]
        if case .stack(_, _, let children) = node.content {
            allNodes.append(contentsOf: children)
        }
        let button = try XCTUnwrap(allNodes.first { candidate in
            guard case .leaf(let leaf) = candidate.content else { return false }
            return leaf.command == .uiCollaborate
        })
        guard case .leaf(let buttonLeaf) = button.content else {
            return XCTFail("Collaborate button is a leaf")
        }
        XCTAssertEqual(buttonLeaf.kind, .button)
        XCTAssertNotNil(
            buttonLeaf.enabled,
            "Collaborate is visibly disabled, not hidden or enabled"
        )
        XCTAssertEqual(button.a11y?.hintKey, CollaborateHook.reasonKey)
        let reasonNode = try XCTUnwrap(allNodes.first { candidate in
            guard case .leaf(let leaf) = candidate.content,
                  case .text(let textKey, _) = leaf.fields
            else {
                return false
            }
            return textKey == CollaborateHook.reasonKey
        })
        XCTAssertEqual(reasonNode.id, "toolbar.collaborate.reason")
    }

    func testPresenceIsNotInUndoOrExport() throws {
        let bridge = try FastForm(actor: 1, nextSeq: 1, nextOp: 2)
        try addStroke(to: bridge)
        let exporter = ExportPresenter(source: bridge)
        XCTAssertTrue(exporter.isEnabled)
        let request = ExportRequest(format: .png, scale: .one, background: .canvas)
        let documentBefore = try bridge.saveDocument()
        let pngBefore = try exporter.export(request: request).data
        let generationBefore = bridge.generation
        let countBefore = bridge.objectCount
        let historyBefore = try bridge.historyView()

        let store = PresenceStore.localStub()
        store.upsert(Presence(
            actor: 9,
            displayName: "Ghost",
            color: .colorDanger,
            cursor: PointRef(x: 12, y: 34),
            selection: SelectionSummary(
                ids: [ObjIdRef(actor: 9, counter: 1)],
                bounds: RectRef(x: 0, y: 0, w: 10, h: 10),
                handles: [],
                transform: []
            ),
            lastSeen: 10
        ))
        XCTAssertEqual(store.presences.count, 3)

        XCTAssertEqual(
            try bridge.saveDocument(),
            documentBefore,
            "presence never enters the saved document bytes"
        )
        XCTAssertEqual(bridge.generation, generationBefore)
        XCTAssertEqual(bridge.objectCount, countBefore)
        let historyAfter = try bridge.historyView()
        XCTAssertEqual(historyAfter.undoDepth, historyBefore.undoDepth)
        XCTAssertEqual(historyAfter.redoDepth, historyBefore.redoDepth)
        XCTAssertEqual(historyAfter.generation, historyBefore.generation)
        XCTAssertEqual(
            try exporter.export(request: request).data,
            pngBefore,
            "presence never enters export"
        )

        try bridge.undo()
        XCTAssertEqual(bridge.objectCount, 0)
        XCTAssertEqual(
            store.presences.count,
            3,
            "presence is ephemeral and survives document undo"
        )
    }

    func testStubWithTwoActorsRendersAvatarsAndCursors() throws {
        let store = PresenceStore.localStub()
        XCTAssertEqual(store.presences.count, 2)
        XCTAssertEqual(store.presences.map(\.actor), [1, 2])
        XCTAssertEqual(store.presenceView.actors.map(\.actor), [1, 2])

        let camera = Camera(center: Vec2(x: 100, y: 100), zoom: 2)
        let viewSize = CanvasSize(width: 800, height: 600)
        let model = PresenceOverlayModel.layout(
            presences: store.presences,
            camera: camera,
            viewSize: viewSize,
            locale: .en
        )
        XCTAssertEqual(model.cursors.count, 2)
        for cursor in model.cursors {
            let source = try XCTUnwrap(
                store.presences.first { $0.actor == cursor.actor }
            )
            let worldCursor = try XCTUnwrap(source.cursor)
            XCTAssertEqual(cursor.actorColor, ActorColor.forActor(cursor.actor))
            XCTAssertEqual(cursor.actorColor, source.actorColor)
            XCTAssertEqual(
                cursor.screenPoint,
                camera.screenPoint(
                    forDocument: Vec2(x: worldCursor.x, y: worldCursor.y),
                    viewSize: viewSize
                )
            )
            XCTAssertFalse(cursor.label.isEmpty)
        }
        XCTAssertEqual(model.selections.count, 1)
        XCTAssertFalse(model.selections[0].isSelectable)
        XCTAssertEqual(
            model.selections[0].actorColor,
            ActorColor.forActor(model.selections[0].actor)
        )

        let en = AvatarStackModel.present(store.presences, locale: .en)
        let ru = AvatarStackModel.present(store.presences, locale: .ru)
        XCTAssertEqual(en.avatars.map(\.actor), [1, 2])
        XCTAssertEqual(en.avatars.count, 2)
        XCTAssertEqual(
            en.avatars.map(\.actorColor),
            [ActorColor.forActor(1), ActorColor.forActor(2)]
        )
        XCTAssertEqual(
            en.avatars.map(\.actorColor),
            ru.avatars.map(\.actorColor),
            "actor colors stay stable across locales"
        )
        for avatar in en.avatars {
            XCTAssertFalse(avatar.label.isEmpty)
            XCTAssertFalse(avatar.initials.isEmpty)
        }
        XCTAssertNotEqual(
            en.avatars[0].label,
            ru.avatars[0].label,
            "stub labels follow the locale"
        )
    }
}
