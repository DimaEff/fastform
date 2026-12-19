import Foundation

/// Closed host features a plugin requires (`[host_requirements].features`).
struct PluginRequires: Equatable, Hashable, Sendable, Codable {
    var hostFeatures: [HostFeature]

    init(hostFeatures: [HostFeature] = []) {
        self.hostFeatures = hostFeatures
    }

    var isValid: Bool {
        guard hostFeatures.count <= HostFeature.maxFeatures else { return false }
        return Set(hostFeatures).count == hostFeatures.count
    }

    func mappedRequirements() -> [CapabilityMapping] {
        hostFeatures.compactMap(\.capabilityMapping)
    }
}
