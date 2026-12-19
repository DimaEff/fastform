import XCTest
@testable import FastFormDemo

final class ObjectTypeDescTests: XCTestCase {
    private func makeRegistryWithCard() -> (PluginContextRegistry, TestPlugin) {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(
            "com.example.x",
            contributions: PluginContributions(
                objectTypes: [ObjTypeDesc(
                    typeId: "com.example.x.card",
                    canEdit: true,
                    canResize: false,
                    canBind: false,
                    canReceive: []
                )],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(registry.register(plugin), .mounted)
        return (registry, plugin)
    }

    func testObjectTypeDescDrivesFfObjInfoFlags() {
        let (registry, _) = makeRegistryWithCard()
        let flags = registry.ffObjInfoFlags(typeId: PluginTypeId(rawValue: "com.example.x.card"))
        XCTAssertTrue(flags.contains(.canEdit))
        XCTAssertFalse(flags.contains(.canResize))
        XCTAssertFalse(flags.contains(.canBind))
        XCTAssertTrue(flags.contains(.available))
        XCTAssertEqual(flags.rawValue & 0b0000_0111, ObjInfoFlags.canEdit.rawValue)
        XCTAssertTrue(registry.ffObjInfoFlags(typeId: "com.example.x.missing").isEmpty)
        XCTAssertEqual(ObjInfoFlags.canEdit.rawValue, 1)
        XCTAssertEqual(ObjInfoFlags.canResize.rawValue, 2)
        XCTAssertEqual(ObjInfoFlags.canBind.rawValue, 4)
        XCTAssertEqual(ObjInfoFlags.available.rawValue, 8)
    }

    func testResizeDeniedWhenCanResizeFalse() {
        let (registry, _) = makeRegistryWithCard()
        let before = registry.resizeRequests
        XCTAssertThrowsError(try registry.resize(typeId: "com.example.x.card", to: RectRef(x: 1, y: 2, w: 30, h: 40))) { error in
            XCTAssertEqual(error as? PluginError, .denied)
        }
        XCTAssertEqual(registry.resizeRequests, before)
        XCTAssertEqual(registry.ffObjInfoFlags(typeId: "com.example.x.card").rawValue & ObjInfoFlags.canResize.rawValue, 0)

        let resizable = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(
            "com.example.y",
            contributions: PluginContributions(
                objectTypes: [ObjTypeDesc(typeId: "com.example.y.card", canResize: true)],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(resizable.register(plugin), .mounted)
        XCTAssertNoThrow(try resizable.resize(typeId: "com.example.y.card", to: RectRef(x: 1, y: 2, w: 30, h: 40)))
        XCTAssertEqual(resizable.resizeRequests.count, 1)
    }

    func testObjectViewRestrictedVocabularyRejectsSlotAndChrome() {
        let allowed = ["text", "icon", "image-thumb", "poster", "placeholder", "stack", "list", "when"]
        for kind in allowed {
            XCTAssertNoThrow(try ObjectContentView.validate(kind: kind).get(), kind)
        }
        let forbidden = [
            "slot", "canvas-surface", "button", "menu", "toggle", "slider",
            "color-swatch", "segmented", "canvas-preview", "dialog", "toolbar",
            "inspector", "something-else",
        ]
        for kind in forbidden {
            XCTAssertThrowsError(try ObjectContentView.validate(kind: kind).get(), kind) { error in
                XCTAssertEqual(error as? SlotError, .invalidOutput)
            }
            let output = ObjectViewOutput(rawKind: kind)
            XCTAssertEqual(ObjectContentView.validate(output).failureError, .invalidOutput, kind)
            guard case .placeholder(let placeholder) = ObjectContentView.render(output) else {
                return XCTFail("\(kind) must render a placeholder")
            }
            XCTAssertEqual(placeholder.reason, .invalidOutput)
        }

        let typed = ObjectViewOutput(content: .stack([
            .text("Title"),
            .icon("icon.card"),
            .imageThumb("res.thumb"),
            .poster("res.poster"),
            .list([.placeholder("placeholder.unavailable")]),
            .when(predicate: .selectionNonempty, then: .text("Selected"), else: nil),
        ]))
        XCTAssertNoThrow(try ObjectContentView.validate(typed).get())
        guard case .content = ObjectContentView.render(typed) else {
            return XCTFail("restricted vocabulary must render")
        }
    }

    func testUnknownPayloadRendersUnavailableAndSaveKeepsOriginalBytes() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let originalBytes: [UInt8] = [0xDE, 0xAD, 0xBE, 0xEF, 0x42]
        let payload = ObjectPayload(
            typeId: "com.example.unknown.widget",
            originalType: "com.example.unknown.widget",
            bytes: originalBytes,
            isAvailable: true
        )
        let render = registry.renderObject(payload, width: 120, height: 90)
        guard case .placeholder(let placeholder) = render else {
            return XCTFail("unknown type must render Unavailable placeholder")
        }
        XCTAssertEqual(placeholder.reason, .unavailable)
        XCTAssertEqual(placeholder.typeId, "com.example.unknown.widget")
        XCTAssertEqual(placeholder.originalBytes, originalBytes)

        let saved = payload.preservedForSave()
        XCTAssertEqual(saved.bytes, originalBytes)
        XCTAssertEqual(saved.originalBytes, originalBytes)
        XCTAssertEqual(ObjectContentView.render(payload: payload).placeholder?.originalBytes, originalBytes)
    }

    func testPluginFailureRendersPlaceholderAndFrameAlive() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let good = TestPlugin(
            "com.example.good",
            contributions: PluginContributions(
                objectViews: [
                    ObjectView(typeId: "com.example.good.card") { _ in
                        .success(ObjectViewOutput(content: .text("ok")))
                    },
                ],
                disposer: Disposer({})
            )
        )
        let bad = TestPlugin(
            "com.example.bad",
            contributions: PluginContributions(
                objectViews: [
                    ObjectView(typeId: "com.example.bad.card") { _ in
                        .failure(.trap)
                    },
                ],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(registry.register(good), .mounted)
        XCTAssertEqual(registry.register(bad), .mounted)

        let failed = registry.renderObject(ObjectPayload(typeId: "com.example.bad.card", bytes: [1]))
        guard case .placeholder(let placeholder) = failed else {
            return XCTFail("plugin failure must render a placeholder")
        }
        XCTAssertEqual(placeholder.reason, .pluginFailure)
        XCTAssertEqual(placeholder.originalBytes, [1])

        let alive = registry.renderObject(ObjectPayload(typeId: "com.example.good.card", bytes: [2]))
        XCTAssertEqual(alive, .content(.text("ok")))
        XCTAssertTrue(registry.isAlive)
    }
}
