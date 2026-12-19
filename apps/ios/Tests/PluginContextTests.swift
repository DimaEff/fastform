import XCTest
@testable import FastFormDemo

// MARK: - Shared Task 12 test support

extension Result where Failure == PluginError {
    var failureError: PluginError? {
        if case .failure(let error) = self { return error }
        return nil
    }
}

func makePluginRef(_ id: String, _ version: String) -> PluginRef {
    PluginRef(id: PluginId(id)!, version: version)!
}

func makeDescriptor(
    _ id: String,
    version: String = "1.0.0",
    hostApi: AbiVersion = .apiLevel1,
    tier: PluginTier = .t1Sandboxed,
    dependencies: [PluginRef] = [],
    requires: PluginRequires = PluginRequires(),
    nativeCode: Bool = false,
    capabilityGrants: Set<CapabilityNeed> = [],
    embeddedMediaTypes: [String] = [],
    documentResources: String? = nil
) -> PluginDescriptor {
    PluginDescriptor(
        id: PluginId(id)!,
        version: version,
        hostApi: hostApi,
        tier: tier,
        dependencies: dependencies,
        requires: requires,
        nativeCode: nativeCode,
        capabilityGrants: capabilityGrants,
        embeddedMediaTypes: embeddedMediaTypes,
        documentResources: documentResources
    )
}

final class TestPlugin: Plugin, PluginIdentity {
    let descriptor: PluginDescriptor
    var result: Result<PluginContributions, PluginError>
    var deactivateDisposer: Disposer = .missing
    private(set) var registeredContext: PluginContext?
    private(set) var registerCalls = 0
    private(set) var deactivateCalls = 0
    var onCallback: (() -> Void)?
    var callbackActive = false

    init(
        _ descriptor: PluginDescriptor,
        contributions: PluginContributions = PluginContributions(disposer: Disposer({})),
        deactivate: Disposer = .missing
    ) {
        self.descriptor = descriptor
        result = .success(contributions)
        deactivateDisposer = deactivate
    }

    convenience init(_ id: String, tier: PluginTier = .t1Sandboxed, contributions: PluginContributions? = nil) {
        self.init(
            makeDescriptor(id, tier: tier),
            contributions: contributions ?? PluginContributions(disposer: Disposer({}))
        )
    }

    func register(_ ctx: PluginContext) -> Result<PluginContributions, PluginError> {
        registerCalls += 1
        if ctx.name != descriptor.id {
            return .failure(.denied)
        }
        registeredContext = ctx
        callbackActive = true
        return result
    }

    func deactivate() -> Disposer {
        deactivateCalls += 1
        return deactivateDisposer
    }

    func setCallbackActive(_ active: Bool) {
        callbackActive = active
    }

    func fireCallback() {
        if callbackActive {
            onCallback?()
        }
    }
}

private final class DummySlotHandler: SlotHandler {
    typealias I = TestPluginInput
    typealias O = TestPluginOutput
    let id: String
    init(_ id: String = "handler") { self.id = id }
    func handle(_ input: TestPluginInput) -> Result<SlotOutput<TestPluginOutput>, SlotError> {
        .success(SlotOutput(value: TestPluginOutput()))
    }
}

struct TestPluginInput: SlotInput, Equatable, Sendable {
    var inputContract: InputContract { .renderInput }
}

struct TestPluginOutput: SlotOutputValue, Equatable, Sendable {
    var outputContract: OutputContract { .renderTree }
}

func pluginSlotHandler(
    slot: SlotId = .pluginPanelToolOptions,
    namespace: SlotNamespace,
    id: String = "handler"
) -> SlotHandlerRef {
    SlotHandlerRef(slot: slot, namespace: namespace, handler: DummySlotHandler(id), handlerId: id)
}

func makeObjectOutput(_ node: ObjectContentNode) -> ObjectViewOutput {
    ObjectViewOutput(content: node)
}

// MARK: - PluginContext tests

final class PluginContextTests: XCTestCase {
    func testRegisterReturnsContributionsWithoutGlobalMutation() {
        let registryA = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let registryB = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(
            "com.example.alpha",
            contributions: PluginContributions(
                objectTypes: [ObjTypeDesc(typeId: "com.example.alpha.card")],
                data: [DataContribution(key: "com.example.alpha.data", bytes: [1, 2, 3])],
                disposer: Disposer({})
            )
        )

        let state = registryA.register(plugin)
        XCTAssertEqual(state, .mounted)
        XCTAssertEqual(plugin.registerCalls, 1)
        XCTAssertEqual(registryA.contributions(for: plugin.descriptor.id)?.data.count, 1)
        XCTAssertNil(registryB.contributions(for: plugin.descriptor.id))
        XCTAssertTrue(registryB.mountedOrder.isEmpty)
        XCTAssertEqual(plugin.registeredContext?.slotNamespace.owner, plugin.descriptor.id)
        XCTAssertEqual(plugin.registeredContext?.typeIdNamespace.owner, plugin.descriptor.id)
    }

    func testNoGlobalDecorateApiExists() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let source = try? String(contentsOfFile: Self.pluginContextRegistryPath, encoding: .utf8)
        XCTAssertNotNil(source)
        let text = source ?? ""
        for forbidden in ["func decorate", "globalDecorate", "registerGlobal", "addDecorator", "addGlobalDecorator"] {
            XCTAssertFalse(text.contains(forbidden), "unexpected global decorate API: \(forbidden)")
        }
        XCTAssertFalse(Mirror(reflecting: registry).children.contains { $0.label == "decorators" })
        XCTAssertTrue(registry.visibleContributions(to: PluginId("com.example.alpha")!).isEmpty)
    }

    func testDependencyCycleRejectedAsSkippedNotGlobalFailure() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let a = TestPlugin(makeDescriptor("com.example.a", dependencies: [makePluginRef("com.example.b", "1.0.0")]))
        let b = TestPlugin(makeDescriptor("com.example.b", dependencies: [makePluginRef("com.example.a", "1.0.0")]))
        let c = TestPlugin("com.example.c")
        let states = registry.registerAll([
            PluginDeclaration(plugin: a),
            PluginDeclaration(plugin: b),
            PluginDeclaration(plugin: c),
        ])
        XCTAssertEqual(states[a.descriptor.id], .skipped(.dependencyCycle))
        XCTAssertEqual(states[b.descriptor.id], .skipped(.dependencyCycle))
        XCTAssertEqual(states[c.descriptor.id], .mounted)
        XCTAssertEqual(registry.mountedOrder, [c.descriptor.id])
        XCTAssertTrue(registry.isAlive)
    }

    func testDependencyVersionMismatchRejectedAsSkipped() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let b = TestPlugin(makeDescriptor("com.example.b", version: "1.0.0"))
        let a = TestPlugin(makeDescriptor(
            "com.example.a",
            dependencies: [makePluginRef("com.example.b", "2.0.0")]
        ))
        let states = registry.registerAll([PluginDeclaration(plugin: b), PluginDeclaration(plugin: a)])
        XCTAssertEqual(states[b.descriptor.id], .mounted)
        XCTAssertEqual(states[a.descriptor.id], .skipped(.dependencyMismatch))
        XCTAssertTrue(registry.isAlive)
    }

    func testHostApiMismatchRejected() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(makeDescriptor("com.example.a", hostApi: AbiVersion(major: 2, minor: 0, patch: 0)))
        XCTAssertEqual(registry.register(plugin), .skipped(.hostApiMismatch))
        XCTAssertEqual(plugin.registerCalls, 0)
        let resolver = CapabilityResolver(hostApi: .apiLevel1, capabilities: .all)
        XCTAssertEqual(resolver.evaluate(plugin.descriptor).outcome, .skipped(.hostApiMismatch))
    }

    func testPluginHasNoDirectMutationPath() {
        let contextSource = try? String(contentsOfFile: Self.pluginContextPath, encoding: .utf8)
        XCTAssertNotNil(contextSource)
        let text = contextSource ?? ""
        for forbidden in ["DocumentEditing", "EffectApplier", "SlotRuntime", "Shared.FFI", "ff_edit_", "ff_doc_apply"] {
            XCTAssertFalse(text.contains(forbidden), "PluginContext must not expose \(forbidden)")
        }
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin("com.example.a")
        XCTAssertEqual(registry.register(plugin), .mounted)
        let labels = Mirror(reflecting: plugin.registeredContext!).children.compactMap(\.label)
        XCTAssertFalse(labels.contains("document"))
        XCTAssertTrue(labels.contains("effectSink"))
        XCTAssertFalse(labels.contains("logger"))
        XCTAssertFalse(labels.contains("telemetry"))
    }

    private static let repositoryRoot: URL = {
        if let root = ProcessInfo.processInfo.environment["FASTFORM_REPO_ROOT"] {
            return URL(fileURLWithPath: root)
        }
        return URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }()
    private static let pluginContextPath = repositoryRoot
        .appendingPathComponent("apps/ios/Sources/Shared/Contracts/PluginContext.swift").path
    private static let pluginContextRegistryPath = repositoryRoot
        .appendingPathComponent("apps/ios/Sources/Shared/State/PluginContextRegistry.swift").path
}
