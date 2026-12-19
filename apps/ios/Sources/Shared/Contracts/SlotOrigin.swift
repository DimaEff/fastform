import Foundation

/// A reverse-DNS plugin identity, bounded and normalized like the Rust
/// `PluginId` (`design/45 §2`, `design/48 §1.3`).
struct PluginId: Equatable, Hashable, Sendable, RawRepresentable {
    static let maxLength = 96

    let rawValue: String

    init?(rawValue: String) {
        guard Self.isValid(rawValue) else { return nil }
        self.rawValue = rawValue
    }

    init?(_ rawValue: String) {
        self.init(rawValue: rawValue)
    }

    static func isValid(_ value: String) -> Bool {
        guard (3...maxLength).contains(value.count) else { return false }
        let labels = value.split(separator: ".", omittingEmptySubsequences: false)
        guard labels.count >= 2 else { return false }
        return labels.allSatisfy { label in
            guard let first = label.first, let last = label.last else { return false }
            guard isLowerAlphanumeric(first), isLowerAlphanumeric(last) else { return false }
            return label.allSatisfy { character in
                character.isASCII
                    && (character == "-" || (character >= "a" && character <= "z")
                        || (character >= "0" && character <= "9"))
            }
        }
    }

    private static func isLowerAlphanumeric(_ character: Character) -> Bool {
        character.isASCII
            && ((character >= "a" && character <= "z") || (character >= "0" && character <= "9"))
    }
}

extension PluginId: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let value = try container.decode(String.self)
        guard let id = PluginId(value) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "invalid PluginId `\(value)`"
            )
        }
        self = id
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// The host-authoritative origin of a slot invocation (`design/48 §3.10`).
///
/// A host call carries no token and owns full host authority. A plugin call
/// carries the registered plugin id, its ABI version and an optional
/// generation-bound capability token; the host derives telemetry fields from
/// this value, never from handler output.
enum SlotOrigin: Equatable, Hashable, Sendable {
    case host
    case plugin(PluginId, AbiVersion, CapabilityToken?)

    var isHost: Bool {
        if case .host = self { return true }
        return false
    }

    var pluginId: PluginId? {
        if case .plugin(let id, _, _) = self { return id }
        return nil
    }

    var version: AbiVersion? {
        if case .plugin(_, let version, _) = self { return version }
        return nil
    }

    var capabilityToken: CapabilityToken? {
        if case .plugin(_, _, let token) = self { return token }
        return nil
    }
}
