import Foundation

/// Closed dialogs a host command may open; no free-form titles.
enum DialogId: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case export
    case settings
    case recovery
    case confirm
    case error
}

/// Closed haptic vocabulary.
enum HapticId: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case selection
    case impact
    case success
    case warning
    case error
}

/// Closed accessibility announcement keys (i18n keys, never free text).
enum A11yAnnouncementKey: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case selectionChanged = "a11y.selection_changed"
    case toolChanged = "a11y.tool_changed"
    case documentSaved = "a11y.document_saved"
    case errorOccurred = "a11y.error"
}

/// Closed preference keys: host preferences plus plugin-namespaced keys.
///
/// A plugin may only persist a key in its own namespace
/// `plugin.<plugin-id>.<field>`; the host checks this together with
/// `storage.own` in `requiredCap`.
enum PreferenceKey: Equatable, Hashable, Sendable {
    case brushSize
    case brushOpacity
    case drawWithFinger
    case lastTool
    case plugin(PluginId, String)

    var rawValue: String {
        switch self {
        case .brushSize: return "brush.size"
        case .brushOpacity: return "brush.opacity"
        case .drawWithFinger: return "draw_with_finger"
        case .lastTool: return "last_tool"
        case .plugin(let id, let field): return "plugin.\(id.rawValue).\(field)"
        }
    }

    var pluginNamespace: PluginId? {
        if case .plugin(let id, _) = self { return id }
        return nil
    }

    init?(rawValue: String) {
        switch rawValue {
        case "brush.size": self = .brushSize
        case "brush.opacity": self = .brushOpacity
        case "draw_with_finger": self = .drawWithFinger
        case "last_tool": self = .lastTool
        default:
            guard rawValue.hasPrefix("plugin.") else { return nil }
            let remainder = rawValue.dropFirst("plugin.".count)
            guard let lastDot = remainder.lastIndex(of: ".") else { return nil }
            let idPart = String(remainder[..<lastDot])
            let field = String(remainder[remainder.index(after: lastDot)...])
            guard let id = PluginId(idPart), Self.isValidField(field) else { return nil }
            self = .plugin(id, field)
        }
    }

    static func isValidField(_ value: String) -> Bool {
        guard (1...32).contains(value.count), let first = value.first else { return false }
        guard first.isASCII && (first.isLetter || first.isNumber) else { return false }
        return value.allSatisfy { character in
            character.isASCII
                && (character.isLetter || character.isNumber || character == "_" || character == "-")
        }
    }
}

extension PreferenceKey: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let value = try container.decode(String.self)
        guard let key = PreferenceKey(rawValue: value) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "invalid PreferenceKey `\(value)`"
            )
        }
        self = key
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// Bounded preference value: closed tag plus a boolean, number or safe token.
enum PreferenceValue: Equatable, Hashable, Sendable {
    static let maxTextLength = 128

    case flag(Bool)
    case number(Double)
    case text(String)

    var isValid: Bool {
        switch self {
        case .flag:
            return true
        case .number(let value):
            return value.isFinite
        case .text(let value):
            guard (1...Self.maxTextLength).contains(value.count) else { return false }
            return value.allSatisfy(DiagnosticScalar.isCodeCharacter)
        }
    }
}

extension PreferenceValue: Codable {
    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["type", "value"])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let type = try container.decode(String.self, forKey: "type")
        switch type {
        case "flag":
            self = .flag(try container.decode(Bool.self, forKey: "value"))
        case "number":
            self = .number(try container.decode(Double.self, forKey: "value"))
        case "text":
            self = .text(try container.decode(String.self, forKey: "value"))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: DynamicCodingKey(stringValue: "type"),
                in: container,
                debugDescription: "unknown PreferenceValue type `\(type)`"
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        switch self {
        case .flag(let value):
            try container.encode("flag", forKey: "type")
            try container.encode(value, forKey: "value")
        case .number(let value):
            try container.encode("number", forKey: "type")
            try container.encode(value, forKey: "value")
        case .text(let value):
            try container.encode("text", forKey: "type")
            try container.encode(value, forKey: "value")
        }
    }
}

/// The closed effect request a handler may return (`design/48 §3.10`).
///
/// Effects are semantic requests only; the host validates them and applies all
/// of them atomically through `EffectApplier`. No case carries a host command
/// or raw document mutation.
enum Effect: Equatable, Sendable {
    case applyEdit(EditIntent)
    case beginTool(ToolId)
    case commitTool
    case cancelTool
    case select(SelectionSummary)
    case setCamera(CameraState)
    case openDialog(DialogId)
    case focus(StableID)
    case haptic(HapticId)
    case announce(A11yAnnouncementKey)
    case persistPreference(PreferenceKey, PreferenceValue)
    case requestRender

    var kind: EffectKind {
        switch self {
        case .applyEdit: return .applyEdit
        case .beginTool: return .beginTool
        case .commitTool: return .commitTool
        case .cancelTool: return .cancelTool
        case .select: return .select
        case .setCamera: return .setCamera
        case .openDialog: return .openDialog
        case .focus: return .focus
        case .haptic: return .haptic
        case .announce: return .announce
        case .persistPreference: return .persistPreference
        case .requestRender: return .requestRender
        }
    }
}
