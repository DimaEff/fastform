import Foundation

/// A plugin object type identity (`<plugin>:<name>` / reverse-DNS).
struct PluginTypeId: RawRepresentable, Hashable, Equatable, Sendable, ExpressibleByStringLiteral, CustomStringConvertible {
    static let maxLength = 128

    let rawValue: String

    init(rawValue: String) {
        self.rawValue = rawValue
    }

    /// Validates the opaque type identity bounds.
    init?(_ value: String) {
        guard Self.isValid(value) else { return nil }
        self.rawValue = value
    }

    init(stringLiteral value: String) {
        self.rawValue = value
    }

    var description: String { rawValue }

    static func isValid(_ value: String) -> Bool {
        guard (1...maxLength).contains(value.count) else { return false }
        return value.allSatisfy { character in
            character.isASCII
                && (character.isLetter || character.isNumber
                    || character == "." || character == ":" || character == "_" || character == "-")
        }
    }

    /// True when the type id is rooted at the plugin's reverse-DNS id.
    func belongs(to plugin: PluginId) -> Bool {
        rawValue.hasPrefix("\(plugin.rawValue).") || rawValue.hasPrefix("\(plugin.rawValue):")
    }
}

extension PluginTypeId: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let value = try container.decode(String.self)
        guard Self.isValid(value) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "invalid PluginTypeId `\(value)`"
            )
        }
        self.rawValue = value
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// Host-issued type-id namespace of one plugin.
struct TypeIdNamespace: Equatable, Hashable, Sendable {
    let owner: PluginId

    init(owner: PluginId) {
        self.owner = owner
    }

    /// Only the plugin's own type ids belong here; sibling types are denied.
    func owns(_ typeId: PluginTypeId) -> Bool {
        typeId.belongs(to: owner)
    }
}
