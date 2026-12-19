import Foundation

/// An exact plugin dependency (`id@version`); ranges are never accepted.
struct PluginRef: Equatable, Hashable, Sendable, Codable, CustomStringConvertible {
    var id: PluginId
    var version: String

    init?(id: PluginId, version: String) {
        guard Self.isExactVersion(version) else { return nil }
        self.id = id
        self.version = version
    }

    static func isExactVersion(_ value: String) -> Bool {
        let parts = value.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return false }
        return parts.allSatisfy { part in
            !part.isEmpty && part.allSatisfy { character in
                character.isASCII && character.isNumber
            }
        }
    }

    var description: String { "\(id.rawValue)@\(version)" }
}

extension AbiVersion {
    /// The M4 plugin host API level (`plugin.api_level = 1`).
    static let apiLevel1 = AbiVersion(major: 1, minor: 0, patch: 0)
    static let apiLevel2 = AbiVersion(major: 2, minor: 0, patch: 0)
}

/// Errors surfaced by registration, namespaces, tiers and capability checks.
enum PluginError: Error, Equatable, Hashable, Sendable, CustomStringConvertible {
    case denied
    case invalidManifest(String)
    case invalidContributions(String)
    case hostApiMismatch
    case dependencyMismatch
    case dependencyCycle
    case namespaceViolation
    case typeIdNotOwned
    case systemChromeDenied
    case tierViolation
    case missingDisposer
    case nativeCodeDenied
    case unsupportedCapability(String)
    case pluginFailure
    case invalidOutput

    var description: String {
        switch self {
        case .denied: "denied"
        case .invalidManifest(let reason): "invalid manifest: \(reason)"
        case .invalidContributions(let reason): "invalid contributions: \(reason)"
        case .hostApiMismatch: "host api mismatch"
        case .dependencyMismatch: "dependency version mismatch"
        case .dependencyCycle: "dependency cycle"
        case .namespaceViolation: "namespace violation"
        case .typeIdNotOwned: "type id is not owned by this plugin"
        case .systemChromeDenied: "system chrome denied"
        case .tierViolation: "tier violation"
        case .missingDisposer: "missing disposer"
        case .nativeCodeDenied: "native code denied for this tier"
        case .unsupportedCapability(let name): "unsupported capability \(name)"
        case .pluginFailure: "plugin failure"
        case .invalidOutput: "invalid output"
        }
    }
}

/// Host-issued context for one plugin instance (`design/48 §4.8`).
///
/// It carries namespaced contributions and a read-only view plus the unique
/// mutation-request `effectSink`. There is no document handle, UI, logger,
/// telemetry or FFI reference and no global decoration API.
struct PluginContext: Sendable {
    var name: PluginId
    var hostApi: AbiVersion
    var dependencies: [PluginRef]
    var slotNamespace: SlotNamespace
    var typeIdNamespace: TypeIdNamespace
    var readView: PluginReadView
    var effectSink: EffectSink
    var diagnostics: PluginDiagnostics
    var tier: PluginTier
    var cap: CapabilityToken?

    init(
        name: PluginId,
        hostApi: AbiVersion,
        dependencies: [PluginRef],
        slotNamespace: SlotNamespace,
        typeIdNamespace: TypeIdNamespace,
        readView: PluginReadView,
        effectSink: EffectSink,
        diagnostics: PluginDiagnostics,
        tier: PluginTier,
        cap: CapabilityToken?
    ) {
        self.name = name
        self.hostApi = hostApi
        self.dependencies = dependencies
        self.slotNamespace = slotNamespace
        self.typeIdNamespace = typeIdNamespace
        self.readView = readView
        self.effectSink = effectSink
        self.diagnostics = diagnostics
        self.tier = tier
        self.cap = cap
    }
}
