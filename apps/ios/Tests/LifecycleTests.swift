import XCTest
@testable import FastFormDemo

final class LifecycleTests: XCTestCase {
    func testPluginDisposerUnwindsInReverseOrder() {
        var events: [String] = []
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugins = (1...3).map { index -> TestPlugin in
            let id = "com.example.life\(index)"
            return TestPlugin(
                id,
                contributions: PluginContributions(disposer: Disposer({ events.append(id) }))
            )
        }
        for plugin in plugins {
            XCTAssertEqual(registry.register(plugin), .mounted)
        }
        XCTAssertEqual(registry.mountedOrder, plugins.map(\.descriptor.id))
        registry.deactivateAll()
        XCTAssertEqual(events, [
            "com.example.life3",
            "com.example.life2",
            "com.example.life1",
        ])
        registry.deactivateAll()
        XCTAssertEqual(events.count, 3, "each disposer runs once")
        XCTAssertTrue(registry.mountedOrder.isEmpty)
    }

    func testRegisterDeactivateLeavesNoCallbacksOrMountedUi() {
        var callbacks = 0
        var disposed = 0
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        var active = true
        let plugin = TestPlugin(
            "com.example.callback",
            contributions: PluginContributions(
                slotHandlers: [pluginSlotHandler(namespace: SlotNamespace(owner: PluginId("com.example.callback")!))],
                objectViews: [
                    ObjectView(typeId: "com.example.callback.card") { _ in
                        .success(ObjectViewOutput(content: .text("mounted")))
                    },
                ],
                objectTypes: [ObjTypeDesc(typeId: "com.example.callback.card", canEdit: true)],
                commands: [CommandContribution(command: .plugin("com.example.callback.run"))],
                data: [DataContribution(key: "com.example.callback.data", bytes: [1])],
                disposer: Disposer({
                    disposed += 1
                    active = false
                })
            )
        )
        plugin.onCallback = {
            if active { callbacks += 1 }
        }
        XCTAssertEqual(registry.register(plugin), .mounted)
        let instance = "plugin-instance-callback"
        let slotHost = SlotHost()
        let panelHost = PanelHost()
        XCTAssertTrue(slotHost.mount(
            instance: instance,
            pluginId: plugin.descriptor.id,
            contributions: registry.contributions(for: plugin.descriptor.id)!
        ))
        XCTAssertTrue(panelHost.mount(
            instance: instance,
            pluginId: plugin.descriptor.id,
            zone: .toolOptions
        ))
        plugin.fireCallback()
        XCTAssertEqual(callbacks, 1)
        XCTAssertNotNil(registry.contributions(for: plugin.descriptor.id))
        XCTAssertNotNil(registry.objectTypeDesc(for: "com.example.callback.card", requesting: plugin.descriptor.id))

        XCTAssertTrue(registry.deactivate(plugin.descriptor.id))
        slotHost.unmount(instance: instance)
        panelHost.unmount(instance: instance)
        XCTAssertTrue(slotHost.isEmpty, "no mounted slot UI remains after deactivate")
        XCTAssertTrue(panelHost.isEmpty, "no mounted panel UI remains after deactivate")
        XCTAssertEqual(disposed, 1)
        XCTAssertEqual(registry.state(for: plugin.descriptor.id), .deactivated)
        XCTAssertNil(registry.contributions(for: plugin.descriptor.id))
        XCTAssertTrue(registry.slotHandlers(for: plugin.descriptor.id).isEmpty)
        XCTAssertTrue(registry.objectTypes(for: plugin.descriptor.id).isEmpty)
        XCTAssertTrue(registry.commands(for: plugin.descriptor.id).isEmpty)
        XCTAssertTrue(registry.data(for: plugin.descriptor.id).isEmpty)
        XCTAssertNil(registry.objectTypeDesc(for: "com.example.callback.card", requesting: nil))
        XCTAssertTrue(registry.mountedOrder.isEmpty)
        plugin.fireCallback()
        XCTAssertEqual(callbacks, 1, "callbacks stop after deactivate")
        XCTAssertFalse(registry.deactivate(plugin.descriptor.id))
    }

    func testPluginWithoutDisposerIsNotMounted() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(
            "com.example.nodisposer",
            contributions: PluginContributions(
                objectTypes: [ObjTypeDesc(typeId: "com.example.nodisposer.card")],
                disposer: .missing
            )
        )
        XCTAssertEqual(registry.register(plugin), .skipped(.missingDisposer))
        XCTAssertNil(registry.contributions(for: plugin.descriptor.id))
        XCTAssertTrue(registry.mountedOrder.isEmpty)
        XCTAssertNil(registry.objectTypeDesc(for: "com.example.nodisposer.card", requesting: nil))
        XCTAssertFalse(Disposer.missing.isPresent)
        XCTAssertTrue(Disposer({}).isPresent)
    }
}
