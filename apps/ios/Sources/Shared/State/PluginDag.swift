import Foundation

/// Host-side descriptor of a plugin manifest/registration (`design/48 §4.8`).
struct PluginDescriptor: Equatable, Sendable {
    var id: PluginId
    var version: String
    var hostApi: AbiVersion
    var tier: PluginTier
    var dependencies: [PluginRef]
    var requires: PluginRequires
    var nativeCode: Bool
    var capabilityGrants: Set<CapabilityNeed>
    var documentReadScope: DocumentReadScope
    var embeddedMediaTypes: [String]
    var documentResources: String?
    var artifactArch: String?

    init(
        id: PluginId,
        version: String = "1.0.0",
        hostApi: AbiVersion = .apiLevel1,
        tier: PluginTier = .t1Sandboxed,
        dependencies: [PluginRef] = [],
        requires: PluginRequires = PluginRequires(),
        nativeCode: Bool = false,
        capabilityGrants: Set<CapabilityNeed> = [],
        documentReadScope: DocumentReadScope = .selection,
        embeddedMediaTypes: [String] = [],
        documentResources: String? = nil,
        artifactArch: String? = nil
    ) {
        self.id = id
        self.version = version
        self.hostApi = hostApi
        self.tier = tier
        self.dependencies = dependencies
        self.requires = requires
        self.nativeCode = nativeCode
        self.capabilityGrants = capabilityGrants
        self.documentReadScope = documentReadScope
        self.embeddedMediaTypes = embeddedMediaTypes
        self.documentResources = documentResources
        self.artifactArch = artifactArch
    }
}

/// Why a plugin was skipped/placeholder-quarantined instead of mounted.
enum PluginSkipReason: Equatable, Hashable, Sendable, CustomStringConvertible {
    case hostApiMismatch
    case dependencyCycle
    case dependencyMismatch
    case missingDependency
    case dependencySkipped
    case duplicatePluginId
    case unsupportedHostFeature(HostFeature)
    case capabilityPermissionMissing
    case missingDisposer
    case pluginFailure
    case dataOnly
    case invalidContributions(String)

    var reason: String {
        switch self {
        case .hostApiMismatch: "host api mismatch (exact equality required)"
        case .dependencyCycle: "dependency cycle"
        case .dependencyMismatch: "dependency version mismatch (exact version required)"
        case .missingDependency: "missing dependency"
        case .dependencySkipped: "dependency was skipped"
        case .duplicatePluginId: "duplicate plugin id"
        case .unsupportedHostFeature(let feature): "unsupported host feature \(feature.rawValue)"
        case .capabilityPermissionMissing: "surface:embedded requires embedded capability and document.resources=read"
        case .missingDisposer: "plugin has no disposer"
        case .pluginFailure: "plugin registration failed"
        case .dataOnly: "data-only package has no runnable plugin"
        case .invalidContributions(let detail): "invalid contributions: \(detail)"
        }
    }

    var description: String { reason }
}

/// Result of attempting to register one plugin.
enum PluginMountState: Equatable, Sendable {
    case mounted
    case skipped(PluginSkipReason)
    case placeholder(PluginSkipReason)
    case denied(PluginError)
    case deactivated

    var isMounted: Bool {
        if case .mounted = self { return true }
        return false
    }

    var reason: String {
        switch self {
        case .mounted: "mounted"
        case .skipped(let reason), .placeholder(let reason): reason.reason
        case .denied(let error): error.description
        case .deactivated: "deactivated"
        }
    }
}

/// A plugin that carries its host descriptor alongside the Swift interface.
protocol PluginIdentity {
    var descriptor: PluginDescriptor { get }
}

/// Type-erased declaration passed to the registry DAG and mount pass.
struct PluginDeclaration: @unchecked Sendable {
    let descriptor: PluginDescriptor
    private let registerFn: (PluginContext) -> Result<PluginContributions, PluginError>
    private let deactivateFn: () -> Disposer

    init(
        descriptor: PluginDescriptor,
        register: @escaping (PluginContext) -> Result<PluginContributions, PluginError>,
        deactivate: @escaping () -> Disposer = { .missing }
    ) {
        self.descriptor = descriptor
        registerFn = register
        deactivateFn = deactivate
    }

    init<P: Plugin & PluginIdentity>(plugin: P) {
        descriptor = plugin.descriptor
        registerFn = { context in plugin.register(context) }
        deactivateFn = { plugin.deactivate() }
    }

    func register(_ context: PluginContext) -> Result<PluginContributions, PluginError> {
        registerFn(context)
    }

    func deactivate() -> Disposer {
        deactivateFn()
    }
}

/// Exact-version dependency graph and deterministic topological order
/// (`design/48 §4.8`).
enum PluginDag {
    struct Resolution: Equatable, Sendable {
        var order: [PluginId]
        var skipped: [PluginId: PluginSkipReason]
    }

    static func resolve(_ descriptors: [PluginDescriptor]) -> Resolution {
        var byId: [PluginId: PluginDescriptor] = [:]
        var orderOfInput: [PluginId] = []
        var skipped: [PluginId: PluginSkipReason] = [:]
        for descriptor in descriptors {
            if byId[descriptor.id] != nil {
                skipped[descriptor.id] = .duplicatePluginId
                continue
            }
            byId[descriptor.id] = descriptor
            orderOfInput.append(descriptor.id)
        }

        // 1. Exact dependency version check; missing/wrong version is skipped,
        // never fatal to the host.
        for (id, descriptor) in byId {
            for dependency in descriptor.dependencies {
                guard let target = byId[dependency.id] else {
                    skipped[id] = .missingDependency
                    break
                }
                if target.version != dependency.version {
                    skipped[id] = .dependencyMismatch
                    break
                }
            }
        }

        // 2. Cycle detection over the remaining graph.
        var state: [PluginId: Int] = [:]
        var stack: [PluginId] = []
        var cycleNodes: Set<PluginId> = []

        func visitForCycles(_ id: PluginId) {
            state[id] = 1
            stack.append(id)
            if let descriptor = byId[id] {
                for dependency in descriptor.dependencies where skipped[dependency.id] == nil {
                    let depId = dependency.id
                    switch state[depId] ?? 0 {
                    case 0:
                        visitForCycles(depId)
                    case 1:
                        if let index = stack.firstIndex(of: depId) {
                            for node in stack[index...] {
                                cycleNodes.insert(node)
                            }
                        }
                    default:
                        break
                    }
                }
            }
            if let last = stack.last, last == id {
                stack.removeLast()
            } else if let index = stack.lastIndex(of: id) {
                stack.remove(at: index)
            }
            state[id] = 2
        }

        for id in orderOfInput where skipped[id] == nil && state[id] == nil {
            visitForCycles(id)
        }
        for id in cycleNodes {
            skipped[id] = .dependencyCycle
        }

        // 3. Propagate skipped dependencies to dependents.
        var changed = true
        while changed {
            changed = false
            for id in orderOfInput where skipped[id] == nil {
                guard let descriptor = byId[id] else { continue }
                if descriptor.dependencies.contains(where: { skipped[$0.id] != nil }) {
                    skipped[id] = .dependencySkipped
                    changed = true
                }
            }
        }

        // 4. Deterministic dependencies-first topological order.
        var visited: Set<PluginId> = []
        var order: [PluginId] = []
        func visitOrder(_ id: PluginId) {
            guard !visited.contains(id), skipped[id] == nil else { return }
            visited.insert(id)
            if let descriptor = byId[id] {
                for dependency in descriptor.dependencies where skipped[dependency.id] == nil {
                    visitOrder(dependency.id)
                }
            }
            order.append(id)
        }
        for id in orderOfInput where skipped[id] == nil {
            visitOrder(id)
        }
        return Resolution(order: order, skipped: skipped)
    }
}
