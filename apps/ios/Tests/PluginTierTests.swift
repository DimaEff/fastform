import XCTest
@testable import FastFormDemo

final class FakeToolABI: ToolABI {
    struct Session: Equatable {
        var kind: ToolId
        var samples: [SlotSample] = []
    }

    var began: [ToolId] = []
    var updatedSamples: [SlotSample] = []
    var ended = 0
    var cancelled = 0
    var failEnd = false

    func begin(kind: ToolId, params: ToolSlotParameters) throws {
        began.append(kind)
    }

    func update(samples: [SlotSample]) throws -> ToolPreview? {
        updatedSamples.append(contentsOf: samples)
        return .path(samples)
    }

    func end() throws -> ToolEndResult {
        ended += 1
        if failEnd {
            throw SlotError.trap
        }
        return ToolEndResult(canonicalBytes: [1, 2, 3], selection: nil)
    }

    func cancel() {
        cancelled += 1
    }
}

final class PluginTierTests: XCTestCase {
    func testT0RustToolIsWrappedByToolSlotHandler() {
        let abi = FakeToolABI()
        let handler = ToolSlotHandler(abi: abi)
        let selection = SelectionSummary(ids: [])
        let begin = ToolInput(
            tool: .eraser,
            phase: .begin,
            samples: [],
            selection: selection,
            hits: [],
            bounds: nil
        )
        _ = handler.handle(begin)
        XCTAssertEqual(abi.began, [.eraser])

        let sample = SlotSample(x: 1, y: 2, pressure: 0.5, tiltX: 0, tiltY: 0, tMicros: 10)
        let update = ToolInput(
            tool: .eraser,
            phase: .update,
            samples: [sample],
            selection: selection,
            hits: [],
            bounds: nil
        )
        let updateResult = handler.handle(update)
        XCTAssertEqual(abi.updatedSamples, [sample])
        XCTAssertEqual(updateResult.failureError, nil)
        XCTAssertEqual(updateResult.successValue?.value.preview, .path([sample]))

        let finish = ToolInput(
            tool: .eraser,
            phase: .end,
            samples: [],
            selection: selection,
            hits: [],
            bounds: nil
        )
        let finishResult = handler.handle(finish)
        XCTAssertEqual(abi.ended, 1)
        XCTAssertEqual(finishResult.successValue?.value.preview, nil)

        let cancel = ToolInput(
            tool: .eraser,
            phase: .cancel,
            samples: [],
            selection: selection,
            hits: [],
            bounds: nil
        )
        _ = handler.handle(cancel)
        XCTAssertEqual(abi.cancelled, 1)

        // The T0 Rust tools never implement the Swift Plugin or SlotHandler
        // protocols: the host ToolSlotHandler is the single wrapper.
        XCTAssertEqual(PluginTier.t0Builtin.allowsRequestChangeSet, true)
        XCTAssertEqual(PluginTier.t0Builtin.allowsRequestEdit, false)
    }

    func testT0RequestChangeSetGoesThroughHost() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(makeDescriptor("com.example.t0", tier: .t0Builtin))
        XCTAssertEqual(registry.register(plugin), .mounted)
        let ctx = plugin.registeredContext!
        XCTAssertNil(ctx.cap, "T0 is host-trusted and has no capability token")
        XCTAssertEqual(ctx.tier, .t0Builtin)
        XCTAssertFalse(PluginTypeId("com.example.t0").rawValue.isEmpty)

        let target = ObjIdRef(actor: 7, counter: 9)
        let proposal = ChangeSetProposal(intents: [.delete([target])])
        XCTAssertTrue(proposal.isValid)
        let labels = Mirror(reflecting: proposal).children.compactMap(\.label)
        XCTAssertEqual(labels, ["intents"])
        for forbidden in ["id", "tx", "lamport", "transaction", "actor", "seq"] {
            XCTAssertFalse(labels.contains(forbidden), "proposal must not carry host field \(forbidden)")
        }

        let document = FakeDocumentEditing()
        let applier = EffectApplier(document: document)
        XCTAssertEqual(document.generation, 0)
        switch ctx.effectSink.requestChangeSet(proposal) {
        case .failure(let error):
            XCTFail("T0 requestChangeSet failed: \(error)")
        case .success(.proposalResolved(let batch)):
            XCTAssertTrue(batch.canonical)
            XCTAssertEqual(batch.pluginId, plugin.descriptor.id)
            XCTAssertEqual(batch.transaction, 1)
            XCTAssertEqual(batch.lamport, 1)
            XCTAssertEqual(batch.intents, proposal.intents)
            XCTAssertNotEqual(batch.id, ObjIdRef(actor: 0, counter: 0))
            XCTAssertEqual(document.generation, 0, "the sink call itself never mutates the document")
            let applied = registry.applyResolved(batch, using: applier)
            XCTAssertEqual(applied.failureError, nil)
            XCTAssertEqual(document.generation, 1)
            XCTAssertEqual(document.appliedIntents, proposal.intents)
        case .success:
            XCTFail("unexpected receipt")
        }
    }

    func testT1RequestChangeSetAndEscapeHatchAreDenied() {
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let plugin = TestPlugin(makeDescriptor(
            "com.example.t1",
            tier: .t1Sandboxed,
            capabilityGrants: [.documentWrite]
        ))
        XCTAssertEqual(registry.register(plugin), .mounted)
        let ctx = plugin.registeredContext!
        XCTAssertNotNil(ctx.cap)

        let proposal = ChangeSetProposal(intents: [.delete([ObjIdRef(actor: 1, counter: 2)])])
        XCTAssertEqual(ctx.effectSink.requestChangeSet(proposal).failureError, .denied)
        XCTAssertEqual(
            ctx.effectSink.hostInternalEscapeHatch(EscapeHatchRequest(reason: "skip-override")).failureError,
            .denied
        )
        XCTAssertEqual(
            ctx.effectSink.requestEdit(.delete([ObjIdRef(actor: 1, counter: 2)])).failureError,
            nil
        )
        registry.authority.revoke(slot: ctx.cap!.slot)
        XCTAssertEqual(
            ctx.effectSink.requestEdit(.delete([ObjIdRef(actor: 1, counter: 2)])).failureError,
            .denied
        )
    }

    func testT2DoesNotImplementPluginOrGetSlotHandlers() {
        let tier = PluginTier.t2Data
        XCTAssertFalse(tier.implementsPlugin)
        XCTAssertFalse(tier.allowsSlotHandlers)
        XCTAssertFalse(tier.issuesCapabilityToken)
        XCTAssertFalse(tier.allowsRequestChangeSet)
        XCTAssertFalse(tier.allowsRequestEdit)
        XCTAssertFalse(tier.allowsNativeCode)

        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let dataPlugin = TestPlugin(makeDescriptor("com.example.t2", tier: .t2Data))
        XCTAssertEqual(registry.register(dataPlugin), .denied(.tierViolation))
        XCTAssertNil(registry.context(for: dataPlugin.descriptor.id))
        XCTAssertTrue(registry.slotHandlers(for: dataPlugin.descriptor.id).isEmpty)
        XCTAssertNil(registry.contributions(for: dataPlugin.descriptor.id))
    }

    func testT3IsT1LikeWithoutSystemChrome() {
        let tier = PluginTier.t3Dev
        XCTAssertTrue(tier.allowsRequestEdit)
        XCTAssertFalse(tier.allowsRequestChangeSet)
        XCTAssertFalse(tier.allowsSystemChrome)
        XCTAssertFalse(tier.allowsNativeCode)
        XCTAssertTrue(tier.usesWasmSandbox)

        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let ownNamespace = SlotNamespace(owner: PluginId("com.example.dev")!)
        let visible = TestPlugin(
            makeDescriptor("com.example.dev", tier: .t3Dev, capabilityGrants: [.documentWrite]),
            contributions: PluginContributions(
                slotHandlers: [pluginSlotHandler(namespace: ownNamespace)],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(registry.register(visible), .mounted)
        let ctx = visible.registeredContext!
        XCTAssertEqual(
            ctx.effectSink.requestChangeSet(ChangeSetProposal(intents: [.delete([ObjIdRef(actor: 1, counter: 2)])])).failureError,
            .denied
        )
        XCTAssertEqual(
            ctx.effectSink.hostInternalEscapeHatch(EscapeHatchRequest(reason: "chrome")).failureError,
            .denied
        )
        XCTAssertEqual(
            ctx.effectSink.requestEdit(.delete([ObjIdRef(actor: 1, counter: 2)])).failureError,
            nil
        )

        let chrome = TestPlugin(
            makeDescriptor("com.example.devchrome", tier: .t3Dev),
            contributions: PluginContributions(
                slotHandlers: [pluginSlotHandler(
                    slot: .dialogsExport,
                    namespace: SlotNamespace(owner: PluginId("com.example.devchrome")!)
                )],
                disposer: Disposer({})
            )
        )
        XCTAssertEqual(registry.register(chrome), .denied(.systemChromeDenied))
        XCTAssertNil(registry.contributions(for: chrome.descriptor.id))
    }
}

private extension Result where Failure == SlotError {
    var successValue: Success? {
        if case .success(let value) = self { return value }
        return nil
    }
}
