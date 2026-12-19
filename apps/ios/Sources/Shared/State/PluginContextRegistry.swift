import Foundation

/// Host-side record of a mounted plugin and its host-held disposer.
private struct MountedEntry {
    var descriptor: PluginDescriptor
    var context: PluginContext
    var contributions: PluginContributions
    var disposer: Disposer
    var order: Int
}

/// One host-recorded object resize request.
struct ResizeRequest: Equatable, Sendable {
    var typeId: PluginTypeId
    var rect: RectRef
}

/// Host-owned backend of a plugin's `EffectSink`.
///
/// It is the single mutation-request path: tier rules and capability tokens
/// are checked on every call, `ChangeSetProposal` is resolved into a
/// host-identified batch, and nothing here mutates the document.
private final class PluginSinkBackend: EffectSinkBackend {
    weak var registry: PluginContextRegistry?
    let pluginId: PluginId
    let tier: PluginTier
    let token: CapabilityToken?

    init(registry: PluginContextRegistry, pluginId: PluginId, tier: PluginTier, token: CapabilityToken?) {
        self.registry = registry
        self.pluginId = pluginId
        self.tier = tier
        self.token = token
    }

    private func checkToken(_ need: CapabilityNeed?) -> SlotError? {
        if tier == .t0Builtin { return nil }
        guard let token, let registry, registry.authority.isValid(token) else {
            return .denied
        }
        if let need, !registry.authority.check(token, need) {
            return .denied
        }
        return nil
    }

    func requestEdit(_ intent: EditIntent) -> Result<EffectSinkReceipt, SlotError> {
        guard tier.allowsRequestEdit else { return .failure(.denied) }
        if let error = checkToken(.documentWrite) { return .failure(error) }
        guard registry != nil else { return .failure(.internalError) }
        return .success(.editQueued(intent))
    }

    func requestChangeSet(_ proposal: ChangeSetProposal) -> Result<EffectSinkReceipt, SlotError> {
        guard tier.allowsRequestChangeSet else { return .failure(.denied) }
        guard proposal.isValid else { return .failure(.invalidEffect) }
        guard let registry else { return .failure(.internalError) }
        return registry.resolveProposal(proposal, pluginId: pluginId)
    }

    func requestCommand(_ command: CommandId, payload: PayloadRef?) -> Result<EffectSinkReceipt, SlotError> {
        guard tier.implementsPlugin else { return .failure(.denied) }
        if let error = checkToken(nil) { return .failure(error) }
        guard command.isPlugin,
              command.rawValue.hasPrefix("plugin.\(pluginId.rawValue).")
        else {
            return .failure(.denied)
        }
        return .success(.commandQueued(command))
    }

    func requestPanel(_ request: PanelEffectRequest) -> Result<EffectSinkReceipt, SlotError> {
        guard tier.implementsPlugin else { return .failure(.denied) }
        if let error = checkToken(.uiPanel) { return .failure(error) }
        return .success(.panelQueued(request))
    }

    func requestDiagnostic(_ diagnostic: SlotDiagnostic) -> Result<SlotDiagnostic, SlotError> {
        guard diagnostic.isValid else { return .failure(.invalidOutput) }
        if let error = checkToken(nil) { return .failure(error) }
        let sanitized = diagnostic.sanitized()
        guard sanitized.isValid else { return .failure(.invalidOutput) }
        return .success(sanitized)
    }

    func requestEscapeHatch(_ request: EscapeHatchRequest) -> Result<EffectSinkReceipt, SlotError> {
        guard tier.allowsEscapeHatch else { return .failure(.denied) }
        return .success(.escapeHatchGranted(request.reason))
    }
}

/// The only host registry and mutator of plugin contributions
/// (`design/48 §4.8`, `§4.9`).
///
/// Registration builds an exact-version dependency DAG, validates namespaces,
/// tiers, capabilities and contributions, mounts typed contributions, and
/// unwinds disposers in reverse registration order. There is no global
/// decorate API; a plugin never sees a sibling's contributions.
final class PluginContextRegistry {
    let hostApi: AbiVersion
    let capabilities: CapabilitySet
    let authority: CapabilityAuthority
    let resolver: CapabilityResolver

    private var entries: [PluginId: MountedEntry] = [:]
    private var states: [PluginId: PluginMountState] = [:]
    private var contexts: [PluginId: PluginContext] = [:]
    private var typeDescs: [PluginTypeId: (owner: PluginId, descriptor: ObjTypeDesc)] = [:]
    private var objectViews: [PluginTypeId: (owner: PluginId, view: ObjectView)] = [:]
    private var mountSequence: [PluginId] = []
    private var nextOrder = 0
    private var nextTransaction: UInt64 = 1
    private var nextLamport: UInt64 = 1
    private var nextActorCounter: UInt64 = 2
    private let hostActor: UInt64 = 1
    private(set) var resolvedBatches: [ResolvedEditBatch] = []
    private(set) var resizeRequests: [ResizeRequest] = []

    init(
        hostApi: AbiVersion = .apiLevel1,
        capabilities: CapabilitySet = .all,
        authority: CapabilityAuthority = CapabilityAuthority()
    ) {
        self.hostApi = hostApi
        self.capabilities = capabilities
        self.authority = authority
        resolver = CapabilityResolver(hostApi: hostApi, capabilities: capabilities)
    }

    /// A skipped plugin or failed render never takes the host down.
    var isAlive: Bool { true }

    var mountedOrder: [PluginId] { mountSequence }

    func state(for id: PluginId) -> PluginMountState? {
        states[id]
    }

    @discardableResult
    func register<P: Plugin & PluginIdentity>(_ plugin: P) -> PluginMountState {
        register(PluginDeclaration(plugin: plugin))
    }

    @discardableResult
    func register(_ declaration: PluginDeclaration) -> PluginMountState {
        let id = declaration.descriptor.id
        return registerAll([declaration])[id]
            ?? .denied(.invalidContributions("registration produced no state"))
    }

    /// Registers a batch through the DAG; all nodes are validated against the
    /// exact dependency graph and deterministic topological order.
    @discardableResult
    func registerAll(_ declarations: [PluginDeclaration]) -> [PluginId: PluginMountState] {
        var results: [PluginId: PluginMountState] = [:]
        var newDeclarations: [PluginId: PluginDeclaration] = [:]
        var newOrder: [PluginId] = []

        for declaration in declarations {
            let id = declaration.descriptor.id
            if entries[id] != nil || newDeclarations[id] != nil {
                results[id] = results[id] ?? .skipped(.duplicatePluginId)
                continue
            }
            newDeclarations[id] = declaration
            newOrder.append(id)
        }

        var allDescriptors: [PluginDescriptor] = entries.values
            .sorted { $0.order < $1.order }
            .map(\.descriptor)
        allDescriptors.append(contentsOf: newOrder.compactMap { newDeclarations[$0]?.descriptor })
        let resolution = PluginDag.resolve(allDescriptors)

        for id in resolution.order {
            guard let declaration = newDeclarations[id], results[id] == nil else { continue }
            let descriptor = declaration.descriptor

            if let reason = resolution.skipped[id] {
                results[id] = .skipped(reason)
                states[id] = results[id]
                continue
            }

            // Runtime dependencies must actually be mounted at the exact
            // version, not merely present in the graph.
            if let failedDependency = descriptor.dependencies.first(where: { dependency in
                guard let mounted = entries[dependency.id] else { return true }
                return mounted.descriptor.version != dependency.version
            }) {
                _ = failedDependency
                results[id] = .skipped(.dependencySkipped)
                states[id] = results[id]
                continue
            }

            let evaluation = resolver.evaluate(descriptor)
            switch evaluation.outcome {
            case .skipped(let reason):
                results[id] = .skipped(reason)
                states[id] = results[id]
            case .denied(let error):
                results[id] = .denied(error)
                states[id] = results[id]
            case .supported:
                results[id] = mount(declaration)
                states[id] = results[id]
            }
        }

        // New nodes not in topological order could only be graph-skipped
        // duplicates; ensure they have a state.
        for id in newOrder where results[id] == nil {
            let state = PluginMountState.skipped(resolution.skipped[id] ?? .dependencySkipped)
            results[id] = state
            states[id] = state
        }
        return results
    }

    private func mount(_ declaration: PluginDeclaration) -> PluginMountState {
        let descriptor = declaration.descriptor
        let context = makeContext(for: descriptor)
        let result: Result<PluginContributions, PluginError>
        do {
            result = declaration.register(context)
        }
        switch result {
        case .failure(let error):
            if error == .denied {
                return .denied(.denied)
            }
            return .placeholder(.pluginFailure)
        case .success(let contributions):
            let deactivation = declaration.deactivate()
            let disposer = deactivation.isPresent ? deactivation : contributions.disposer
            guard disposer.isPresent else {
                return .skipped(.missingDisposer)
            }
            if let error = validate(contributions, context: context, descriptor: descriptor) {
                return .denied(error)
            }

            let order = nextOrder
            nextOrder += 1
            entries[descriptor.id] = MountedEntry(
                descriptor: descriptor,
                context: context,
                contributions: contributions,
                disposer: disposer,
                order: order
            )
            contexts[descriptor.id] = context
            mountSequence.append(descriptor.id)
            for descriptorType in contributions.objectTypes {
                typeDescs[descriptorType.typeId] = (descriptor.id, descriptorType)
            }
            for view in contributions.objectViews {
                objectViews[view.typeId] = (descriptor.id, view)
            }
            return .mounted
        }
    }

    private func makeContext(for descriptor: PluginDescriptor) -> PluginContext {
        let token: CapabilityToken?
        if descriptor.tier.issuesCapabilityToken {
            token = authority.issue(needs: descriptor.capabilityGrants)
        } else {
            token = nil
        }
        let backend = PluginSinkBackend(
            registry: self,
            pluginId: descriptor.id,
            tier: descriptor.tier,
            token: token
        )
        return PluginContext(
            name: descriptor.id,
            hostApi: hostApi,
            dependencies: descriptor.dependencies,
            slotNamespace: SlotNamespace(owner: descriptor.id),
            typeIdNamespace: TypeIdNamespace(owner: descriptor.id),
            readView: PluginReadView(
                pluginId: descriptor.id,
                documentScope: descriptor.documentReadScope
            ),
            effectSink: EffectSink(backend: backend),
            diagnostics: PluginDiagnostics(),
            tier: descriptor.tier,
            cap: token
        )
    }

    private func validate(
        _ contributions: PluginContributions,
        context: PluginContext,
        descriptor: PluginDescriptor
    ) -> PluginError? {
        guard descriptor.tier != .t2Data else { return .tierViolation }
        guard descriptor.tier.allowsSlotHandlers || contributions.slotHandlers.isEmpty else {
            return .tierViolation
        }

        for ref in contributions.slotHandlers {
            guard ref.namespace == context.slotNamespace,
                  ref.namespace.owner == descriptor.id
            else {
                return .namespaceViolation
            }
            guard ref.slot.isPluginPanelSubSlot else {
                return descriptor.tier == .t3Dev ? .systemChromeDenied : .namespaceViolation
            }
        }

        for desc in contributions.objectTypes {
            guard context.typeIdNamespace.owns(desc.typeId) else { return .typeIdNotOwned }
            if let existing = typeDescs[desc.typeId], existing.owner != descriptor.id {
                return .typeIdNotOwned
            }
            guard !desc.typeId.rawValue.isEmpty else {
                return .invalidContributions("empty type id")
            }
        }
        for view in contributions.objectViews {
            guard context.typeIdNamespace.owns(view.typeId) else { return .typeIdNotOwned }
            if let existing = objectViews[view.typeId], existing.owner != descriptor.id {
                return .typeIdNotOwned
            }
        }

        let commandPrefix = "plugin.\(descriptor.id.rawValue)."
        for contribution in contributions.commands {
            guard contribution.command.isPlugin,
                  contribution.command.rawValue.hasPrefix(commandPrefix)
            else {
                return .namespaceViolation
            }
        }

        let dataPrefix = "\(descriptor.id.rawValue)."
        let pluginDataPrefix = "plugin.\(descriptor.id.rawValue)."
        for data in contributions.data {
            guard data.isValid,
                  data.key.hasPrefix(dataPrefix) || data.key.hasPrefix(pluginDataPrefix)
            else {
                return .namespaceViolation
            }
        }
        return nil
    }

    // MARK: - Isolation and host visibility

    func contributions(for id: PluginId) -> PluginContributions? {
        entries[id]?.contributions
    }

    /// A plugin sees only its own contributions; the host sees all.
    func visibleContributions(to viewer: PluginId) -> [PluginId: PluginContributions] {
        guard let own = entries[viewer]?.contributions else { return [:] }
        return [viewer: own]
    }

    func slotHandlers(for id: PluginId) -> [SlotHandlerRef] {
        entries[id]?.contributions.slotHandlers ?? []
    }

    func objectTypes(for id: PluginId) -> [ObjTypeDesc] {
        entries[id]?.contributions.objectTypes ?? []
    }

    func commands(for id: PluginId) -> [CommandContribution] {
        entries[id]?.contributions.commands ?? []
    }

    func data(for id: PluginId) -> [DataContribution] {
        entries[id]?.contributions.data ?? []
    }

    func context(for id: PluginId) -> PluginContext? {
        contexts[id]
    }

    /// Host-issued context for a declared plugin; if not yet mounted, issues
    /// a transient context for registration/authorization tests.
    func context<P: Plugin & PluginIdentity>(for plugin: P) -> PluginContext {
        if let existing = contexts[plugin.descriptor.id] {
            return existing
        }
        return makeContext(for: plugin.descriptor)
    }

    // MARK: - Lifecycle

    @discardableResult
    func deactivate(_ id: PluginId) -> Bool {
        guard let entry = entries.removeValue(forKey: id) else { return false }
        contexts.removeValue(forKey: id)
        mountSequence.removeAll { $0 == id }
        for (typeId, info) in typeDescs where info.owner == id {
            typeDescs.removeValue(forKey: typeId)
        }
        for (typeId, info) in objectViews where info.owner == id {
            objectViews.removeValue(forKey: typeId)
        }
        entry.disposer.dispose()
        states[id] = .deactivated
        return true
    }

    /// Unwinds all mounted plugins in reverse registration order.
    func deactivateAll() {
        for id in mountSequence.reversed() {
            _ = deactivate(id)
        }
    }

    // MARK: - Object types and rendering

    func objectTypeDesc(for typeId: PluginTypeId, requesting: PluginId? = nil) -> ObjTypeDesc? {
        guard let info = typeDescs[typeId] else { return nil }
        if let requesting, requesting != info.owner {
            return nil
        }
        return info.descriptor
    }

    /// Host derives `FfObjInfo.flags` from `ObjTypeDesc`, never plugin code.
    func ffObjInfoFlags(typeId: PluginTypeId) -> ObjInfoFlags {
        guard let info = typeDescs[typeId] else { return [] }
        return ObjInfoFlags.from(info.descriptor)
    }

    func resize(typeId: PluginTypeId, to rect: RectRef) throws {
        guard let info = typeDescs[typeId], info.descriptor.canResize else {
            throw PluginError.denied
        }
        resizeRequests.append(ResizeRequest(typeId: typeId, rect: rect))
    }

    func renderObject(_ payload: ObjectPayload, width: Float = 0, height: Float = 0) -> ObjectContentRender {
        let original = ObjectPlaceholder(
            reason: .unavailable,
            typeId: payload.typeId,
            originalType: payload.originalType,
            originalBytes: payload.originalBytes
        )
        guard payload.isAvailable else { return .placeholder(original) }
        guard let typeId = PluginTypeId(payload.typeId),
              let viewInfo = objectViews[typeId],
              entries[viewInfo.owner] != nil
        else {
            return .placeholder(original)
        }
        let input = ObjectRenderInput(
            typeId: typeId,
            width: width,
            height: height,
            payloadBytes: payload.bytes.count
        )
        switch viewInfo.view.handle(input) {
        case .failure(let error):
            let reason: ObjectPlaceholderReason = error == .invalidOutput ? .invalidOutput : .pluginFailure
            return .placeholder(ObjectPlaceholder(
                reason: reason,
                typeId: payload.typeId,
                originalType: payload.originalType,
                originalBytes: payload.originalBytes
            ))
        case .success(let output):
            switch ObjectContentValidation.validate(output) {
            case .success(let node):
                return .content(node)
            case .failure:
                return .placeholder(ObjectPlaceholder(
                    reason: .invalidOutput,
                    typeId: payload.typeId,
                    originalType: payload.originalType,
                    originalBytes: payload.originalBytes
                ))
            }
        }
    }

    // MARK: - Host-resolved change proposals

    func resolveProposal(_ proposal: ChangeSetProposal, pluginId: PluginId) -> Result<EffectSinkReceipt, SlotError> {
        guard proposal.isValid else { return .failure(.invalidEffect) }
        let batch = ResolvedEditBatch(
            id: ObjIdRef(actor: hostActor, counter: nextActorCounter),
            transaction: nextTransaction,
            lamport: nextLamport,
            intents: proposal.intents,
            pluginId: pluginId,
            canonical: true
        )
        nextActorCounter &+= 1
        nextTransaction &+= 1
        nextLamport &+= 1
        resolvedBatches.append(batch)
        return .success(.proposalResolved(batch))
    }

    /// Host-only application of a resolved T0 batch through `EffectApplier`
    /// (never called by the sink itself).
    func applyResolved(
        _ batch: ResolvedEditBatch,
        using applier: EffectApplier
    ) -> Result<EffectApplier.Applied, SlotError> {
        guard batch.canonical, !batch.intents.isEmpty else {
            return .failure(.invalidEffect)
        }
        var last: Result<EffectApplier.Applied, SlotError> =
            .failure(.invalidEffect)
        for intent in batch.intents {
            last = applier.apply(
                [.applyEdit(intent)],
                allowedEffects: [.applyEdit],
                slot: nil,
                kind: .command,
                origin: .host
            )
            if case .failure = last { return last }
        }
        return last
    }
}
