import Foundation

/// Outcome of resolving a plugin's host requirements against host
/// capabilities (`design/48 §4.9`).
struct CapabilityEvaluation: Equatable, Sendable {
    enum Outcome: Equatable, Sendable {
        case supported
        case skipped(PluginSkipReason)
        case denied(PluginError)
    }

    var outcome: Outcome

    var isSupported: Bool {
        if case .supported = outcome { return true }
        return false
    }
}

/// Resolves only against the host API level, the host-published
/// `CapabilitySet` and the manifest's declared permissions/artifact metadata.
///
/// The resolver reads only the host API level, the published capability names
/// and manifest permissions/artifact metadata; capability filtering is the
/// same on every platform.
final class CapabilityResolver {
    let hostApi: AbiVersion
    let hostCapabilities: CapabilitySet

    init(hostApi: AbiVersion = .apiLevel1, capabilities: CapabilitySet = .all) {
        self.hostApi = hostApi
        self.hostCapabilities = capabilities
    }

    func evaluate(_ descriptor: PluginDescriptor) -> CapabilityEvaluation {
        // `api_level` is exact equality: no `>=N` ranges, no N-1 matrix.
        guard descriptor.hostApi == hostApi else {
            return CapabilityEvaluation(outcome: .skipped(.hostApiMismatch))
        }

        // External T1/T2/T3 native code is denied; only bundled T0 may be
        // native. T2 is data-only in every case.
        if descriptor.nativeCode && !descriptor.tier.allowsNativeCode {
            return CapabilityEvaluation(outcome: .denied(.nativeCodeDenied))
        }
        if descriptor.tier == .t2Data {
            return CapabilityEvaluation(outcome: .denied(.tierViolation))
        }

        for feature in descriptor.requires.hostFeatures where !hostCapabilities.contains(feature) {
            return CapabilityEvaluation(outcome: .skipped(.unsupportedHostFeature(feature)))
        }

        // `surface:embedded` maps onto the existing capability + permission.
        if descriptor.requires.hostFeatures.contains(.surfaceEmbedded) {
            guard !descriptor.embeddedMediaTypes.isEmpty,
                  descriptor.documentResources == "read"
            else {
                return CapabilityEvaluation(outcome: .skipped(.capabilityPermissionMissing))
            }
        }
        return CapabilityEvaluation(outcome: .supported)
    }

    static func mapping(for feature: HostFeature) -> CapabilityMapping? {
        CapabilityMapping(feature: feature)
    }
}
