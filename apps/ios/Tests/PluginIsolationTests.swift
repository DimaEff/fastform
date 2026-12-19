import XCTest
@testable import FastFormDemo

final class PluginIsolationTests: XCTestCase {
    func testSiblingPluginCannotRegisterInAnotherNamespace() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let pluginA = TestPlugin("com.example.alpha")
        let pluginB = TestPlugin("com.example.beta")
        XCTAssertEqual(registry.register(pluginB), .mounted)
        let ctxB = registry.context(for: pluginB)
        XCTAssertEqual(pluginA.register(ctxB).failureError, .denied)

        let bNamespace = SlotNamespace(owner: pluginB.descriptor.id)
        let badContributions = PluginContributions(
            slotHandlers: [pluginSlotHandler(namespace: bNamespace)],
            disposer: Disposer({})
        )
        let intruder = TestPlugin("com.example.intruder", contributions: badContributions)
        XCTAssertEqual(registry.register(intruder), .denied(.namespaceViolation))
        XCTAssertNil(registry.contributions(for: intruder.descriptor.id))
    }

    func testSiblingPluginDoesNotSeeAnotherPluginsContributions() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let a = TestPlugin(
            "com.example.alpha",
            contributions: PluginContributions(
                slotHandlers: [pluginSlotHandler(namespace: SlotNamespace(owner: PluginId("com.example.alpha")!))],
                objectTypes: [ObjTypeDesc(typeId: "com.example.alpha.card", canEdit: true)],
                commands: [CommandContribution(command: .plugin("com.example.alpha.run"))],
                data: [DataContribution(key: "com.example.alpha.secret", bytes: [9])],
                disposer: Disposer({})
            )
        )
        let b = TestPlugin(
            "com.example.beta",
            contributions: PluginContributions(
                objectTypes: [ObjTypeDesc(typeId: "com.example.beta.card", canEdit: true)],
                data: [DataContribution(key: "com.example.beta.secret", bytes: [7])],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(registry.register(a), .mounted)
        XCTAssertEqual(registry.register(b), .mounted)

        let visibleToA = registry.visibleContributions(to: a.descriptor.id)
        XCTAssertEqual(Set(visibleToA.keys), [a.descriptor.id])
        XCTAssertNil(visibleToA[b.descriptor.id])
        XCTAssertEqual(registry.contributions(for: a.descriptor.id)?.slotHandlers.count, 1)
        XCTAssertNil(registry.contributions(for: b.descriptor.id)?.slotHandlers.first)
        XCTAssertNil(registry.objectTypeDesc(for: PluginTypeId(rawValue: "com.example.beta.card"), requesting: a.descriptor.id))
        XCTAssertNotNil(registry.objectTypeDesc(for: PluginTypeId(rawValue: "com.example.beta.card"), requesting: b.descriptor.id))

        let ctxA = registry.context(for: a.descriptor.id)!
        XCTAssertFalse(ctxA.readView.canSee(owner: b.descriptor.id))
        XCTAssertTrue(ctxA.readView.isReadOnly)
        XCTAssertFalse(ctxA.readView.canMutateDocument)
        XCTAssertNil(registry.slotHandlers(for: a.descriptor.id).first { $0.namespace.owner == b.descriptor.id })
    }

    func testObjectViewOnlyForOwnTypeId() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let b = TestPlugin(
            "com.example.beta",
            contributions: PluginContributions(
                objectTypes: [ObjTypeDesc(typeId: "com.example.beta.card", canEdit: true)],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(registry.register(b), .mounted)
        let stolen = ObjectView(typeId: "com.example.beta.card") { _ in
            .success(ObjectViewOutput(content: .text("stolen")))
        }
        let a = TestPlugin(
            "com.example.alpha",
            contributions: PluginContributions(objectViews: [stolen], disposer: Disposer({}))
        )
        XCTAssertEqual(registry.register(a), .denied(.typeIdNotOwned))
        XCTAssertNil(registry.contributions(for: a.descriptor.id))

        let render = registry.renderObject(
            ObjectPayload(typeId: "com.example.beta.card", bytes: [1]),
            width: 100,
            height: 80
        )
        XCTAssertEqual(
            render,
            .placeholder(ObjectPlaceholder(
                reason: .unavailable,
                typeId: "com.example.beta.card",
                originalType: "com.example.beta.card",
                originalBytes: [1]
            ))
        )
    }
}
