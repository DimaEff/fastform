import Foundation

/// A validated accessibility identifier.
///
/// Host ids are lowercase dotted tokens; plugin ids must use the host-issued
/// grammar `plugin.<opaque_instance>.<node>` and stay within 128 characters
/// (`design/48 §3.7`, `ui-node.schema.json#/$defs/A11yNode`).
struct A11yID: Equatable, Hashable, Sendable, RawRepresentable {
    var rawValue: String

    init?(rawValue: String) {
        guard Self.isValid(rawValue) else { return nil }
        self.rawValue = rawValue
    }

    init?(_ rawValue: String) {
        self.init(rawValue: rawValue)
    }

    /// Builds a plugin-scoped id from the opaque host instance and node ids.
    static func plugin(instance: String, node: String) -> A11yID? {
        A11yID("plugin.\(instance).\(node)")
    }

    static func isValid(_ value: String) -> Bool {
        guard (1...128).contains(value.count) else { return false }
        if value.hasPrefix("plugin.") {
            let remainder = value.dropFirst("plugin.".count)
            guard let first = remainder.first, isLowerAlphanumeric(first) else { return false }
            guard remainder.contains(".") else { return false }
            guard remainder.last != "." else { return false }
            return remainder.allSatisfy(isLowerTokenCharacter)
        }
        guard let first = value.first, isLowerLetter(first) else { return false }
        return value.dropFirst().allSatisfy(isHostTokenCharacter)
    }

    private static func isLowerLetter(_ character: Character) -> Bool {
        character.isASCII && character.isLowercase && character.isLetter
    }

    private static func isLowerAlphanumeric(_ character: Character) -> Bool {
        character.isASCII && (character.isNumber || isLowerLetter(character))
    }

    private static func isHostTokenCharacter(_ character: Character) -> Bool {
        isLowerAlphanumeric(character) || character == "." || character == "_" || character == "-"
    }

    private static func isLowerTokenCharacter(_ character: Character) -> Bool {
        isLowerAlphanumeric(character) || character == "." || character == "_" || character == "-"
    }
}

extension A11yID: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let value = try container.decode(String.self)
        guard let id = A11yID(value) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "invalid a11y_id `\(value)`"
            )
        }
        self = id
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// Accessibility metadata attached to a `UiNode` (one owner per node).
struct A11yNode: Equatable, Hashable, Sendable {
    var a11yID: A11yID?
    var labelKey: I18nKey?
    var hintKey: I18nKey?
    var role: A11yRole?
    var traits: [A11yTrait]?

    init(
        a11yID: A11yID? = nil,
        labelKey: I18nKey? = nil,
        hintKey: I18nKey? = nil,
        role: A11yRole? = nil,
        traits: [A11yTrait]? = nil
    ) {
        self.a11yID = a11yID
        self.labelKey = labelKey
        self.hintKey = hintKey
        self.role = role
        self.traits = traits
    }
}

extension A11yNode: Codable {
    private enum CodingKeys: String, CodingKey {
        case a11yID = "a11y_id"
        case labelKey = "label_key"
        case hintKey = "hint_key"
        case role
        case traits
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["a11y_id", "label_key", "hint_key", "role", "traits"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        a11yID = try container.decodeIfPresent(A11yID.self, forKey: .a11yID)
        labelKey = try container.decodeIfPresent(String.self, forKey: .labelKey)
        hintKey = try container.decodeIfPresent(String.self, forKey: .hintKey)
        role = try container.decodeIfPresent(A11yRole.self, forKey: .role)
        let decodedTraits = try container.decodeIfPresent([A11yTrait].self, forKey: .traits)
        if let decodedTraits, Set(decodedTraits).count != decodedTraits.count {
            throw DecodingError.dataCorruptedError(
                forKey: .traits,
                in: container,
                debugDescription: "a11y traits must be unique"
            )
        }
        traits = decodedTraits
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(a11yID, forKey: .a11yID)
        try container.encodeIfPresent(labelKey, forKey: .labelKey)
        try container.encodeIfPresent(hintKey, forKey: .hintKey)
        try container.encodeIfPresent(role, forKey: .role)
        try container.encodeIfPresent(traits, forKey: .traits)
    }
}
