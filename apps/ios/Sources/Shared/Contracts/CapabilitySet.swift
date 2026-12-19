import Foundation

/// Closed host feature names (`contracts/schema/capabilities.schema.json`).
enum HostFeature: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    static let maxFeatures = 16

    case pencil
    case metal
    case surfaceEmbedded = "surface:embedded"

    init?(name: String) {
        self.init(rawValue: name)
    }

    var capabilityName: CapabilityName { CapabilityName(self) }

    /// Existing capability/permission fields a host feature maps to.
    ///
    /// `surface:embedded` maps onto `[capabilities].embedded` plus
    /// `document.resources = read`; it never invents a separate permission.
    var capabilityMapping: CapabilityMapping? { CapabilityMapping(feature: self) }
}

/// A host-published capability name.
struct CapabilityName: RawRepresentable, Hashable, Equatable, Sendable, Codable, ExpressibleByStringLiteral, CustomStringConvertible {
    let rawValue: String

    init(rawValue: String) {
        self.rawValue = rawValue
    }

    init(stringLiteral value: String) {
        self.rawValue = value
    }

    init(_ feature: HostFeature) {
        self.rawValue = feature.rawValue
    }

    var description: String { rawValue }
    var hostFeature: HostFeature? { HostFeature(rawValue: rawValue) }
    var isKnown: Bool { hostFeature != nil }

    static let all: [CapabilityName] = HostFeature.allCases.map(CapabilityName.init)
}

extension CapabilityName {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        self.rawValue = try container.decode(String.self)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// The set of capabilities a host publishes (`design/48 §4.9`).
struct CapabilitySet: Equatable, Sendable {
    var names: Set<CapabilityName>

    init(names: Set<CapabilityName> = []) {
        self.names = names
    }

    init(_ features: [HostFeature]) {
        self.names = Set(features.map(CapabilityName.init))
    }

    init(features: [HostFeature]) {
        self.names = Set(features.map(CapabilityName.init))
    }

    static let empty = CapabilitySet()
    static let all = CapabilitySet(HostFeature.allCases)

    func contains(_ feature: HostFeature) -> Bool {
        names.contains(CapabilityName(feature))
    }

    func contains(name: CapabilityName) -> Bool {
        names.contains(name)
    }

    func satisfies(_ requires: PluginRequires) -> Bool {
        requires.hostFeatures.allSatisfy(contains)
    }

    var features: Set<HostFeature> {
        Set(names.compactMap(\.hostFeature))
    }

    /// Validates that every name is in the closed host feature vocabulary.
    var isClosed: Bool {
        names.allSatisfy(\.isKnown)
    }
}

/// The mapping of a host feature onto existing capability/permission fields.
struct CapabilityMapping: Equatable, Hashable, Sendable {
    let feature: HostFeature
    let capabilityField: String
    let permissionField: String?
    let permissionValue: String?

    init?(feature: HostFeature) {
        switch feature {
        case .surfaceEmbedded:
            self.feature = feature
            capabilityField = "capabilities.embedded"
            permissionField = "document.resources"
            permissionValue = "read"
        case .pencil, .metal:
            return nil
        }
    }

    init?(featureName: String) {
        guard let feature = HostFeature(rawValue: featureName) else { return nil }
        self.init(feature: feature)
    }
}
