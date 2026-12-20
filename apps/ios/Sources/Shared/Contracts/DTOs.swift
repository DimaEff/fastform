import Foundation

/// Lexical descriptors from `contracts/ui/ui-node.schema.json`.
///
/// The grammar of each alias is checked by `UiNodeValidator`; the aliases keep
/// the semantic names (`StableID`, `ValueRef`, …) without a second dictionary
/// or a hex color representation.
typealias StableID = String
typealias I18nKey = String
typealias ValueRef = String
typealias ItemIDRef = String
typealias PluginInstanceId = String
typealias DocumentRef = String
typealias ResourceRef = String
typealias IconId = String
typealias PreviewRef = String

/// A closed tool identity used by `UiState` and slot effects.
enum ToolId: String, Codable, CaseIterable, Hashable, Sendable {
    case brush
    case eraser
    case select
    case insert
}

/// A typed payload reference: the closed `tool|obj|plugin` discriminators,
/// never a generic dictionary.
enum PayloadRef: Equatable, Hashable, Sendable {
    case tool(String)
    case obj(String)
    case plugin(String)

    var kind: String {
        switch self {
        case .tool: "tool"
        case .obj: "obj"
        case .plugin: "plugin"
        }
    }

    var id: String {
        switch self {
        case .tool(let id), .obj(let id), .plugin(let id): id
        }
    }
}

extension PayloadRef: Codable {
    private enum CodingKeys: String, CodingKey {
        case kind
        case id
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["kind", "id"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        let id = try container.decode(String.self, forKey: .id)
        guard !id.isEmpty, id.count <= 128 else {
            throw DecodingError.dataCorruptedError(
                forKey: .id,
                in: container,
                debugDescription: "PayloadRef id must be 1...128 characters"
            )
        }
        switch kind {
        case "tool": self = .tool(id)
        case "obj": self = .obj(id)
        case "plugin": self = .plugin(id)
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind,
                in: container,
                debugDescription: "unknown PayloadRef kind `\(kind)`"
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(kind, forKey: .kind)
        try container.encode(id, forKey: .id)
    }
}

/// One scalar option value in a segmented control or panel.
enum SegmentedValue: Equatable, Hashable, Sendable {
    case string(String)
    case integer(Int)
    case number(Double)
    case boolean(Bool)
}

extension SegmentedValue: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let value = try? container.decode(Bool.self) {
            self = .boolean(value)
        } else if let value = try? container.decode(Int.self) {
            self = .integer(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else {
            throw DecodingError.typeMismatch(
                SegmentedValue.self,
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "option value must be a string, number or boolean"
                )
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .string(let value): try container.encode(value)
        case .integer(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .boolean(let value): try container.encode(value)
        }
    }
}

/// Closed M4 command registry (`design/48 §3.4`).
///
/// The 48 host commands mirror the `CommandId` enum in
/// `contracts/ui/ui-node.schema.json`. Plugin commands are namespaced as
/// `plugin.<plugin-id>` and never appear in a `UiNode` descriptor leaf.
enum CommandId: Equatable, Hashable, Sendable, CaseIterable, RawRepresentable {
    case documentNew
    case documentOpen
    case documentSave
    case documentExport
    case editUndo
    case editRedo
    case editDelete
    case editDuplicate
    case editGroup
    case editUngroup
    case editArrangeForward
    case editArrangeBackward
    case editArrangeFront
    case editArrangeBack
    case toolBrush
    case toolEraser
    case toolSelect
    case toolInsert
    case insertNote
    case insertText
    case insertShape
    case insertImage
    case insertFile
    case insertDrawing
    case selectionModeTap
    case selectionModeMarquee
    case selectionModeLasso
    case viewFit
    case viewZoomReset
    case viewZoom50
    case viewZoom100
    case viewZoom200
    case viewZoomIn
    case viewZoomOut
    case libraryNew
    case libraryOpen
    case libraryRename
    case libraryDuplicate
    case libraryDelete
    case exportConfirm
    case exportCancel
    case exportFrameEdit
    case exportFrameReset
    case confirmAccept
    case uiLibrary
    case uiSettings
    case uiRecovery
    case uiCollaborate
    case plugin(String)

    static let builtInCases: [CommandId] = [
        .documentNew, .documentOpen, .documentSave, .documentExport,
        .editUndo, .editRedo, .editDelete, .editDuplicate, .editGroup, .editUngroup,
        .editArrangeForward, .editArrangeBackward, .editArrangeFront, .editArrangeBack,
        .toolBrush, .toolEraser, .toolSelect, .toolInsert,
        .insertNote, .insertText, .insertShape, .insertImage, .insertFile, .insertDrawing,
        .selectionModeTap, .selectionModeMarquee, .selectionModeLasso,
        .viewFit, .viewZoomReset, .viewZoom50, .viewZoom100, .viewZoom200, .viewZoomIn, .viewZoomOut,
        .libraryNew, .libraryOpen, .libraryRename, .libraryDuplicate, .libraryDelete,
        .exportConfirm, .exportCancel, .exportFrameEdit, .exportFrameReset, .confirmAccept,
        .uiLibrary, .uiSettings, .uiRecovery, .uiCollaborate,
    ]

    static var allCases: [CommandId] { builtInCases }

    private static let casesByRawValue: [String: CommandId] = {
        var map: [String: CommandId] = [:]
        for command in builtInCases {
            map[command.builtInRawValue!] = command
        }
        return map
    }()

    private var builtInRawValue: String? {
        switch self {
        case .documentNew: "document.new"
        case .documentOpen: "document.open"
        case .documentSave: "document.save"
        case .documentExport: "document.export"
        case .editUndo: "edit.undo"
        case .editRedo: "edit.redo"
        case .editDelete: "edit.delete"
        case .editDuplicate: "edit.duplicate"
        case .editGroup: "edit.group"
        case .editUngroup: "edit.ungroup"
        case .editArrangeForward: "edit.arrange.forward"
        case .editArrangeBackward: "edit.arrange.backward"
        case .editArrangeFront: "edit.arrange.front"
        case .editArrangeBack: "edit.arrange.back"
        case .toolBrush: "tool.brush"
        case .toolEraser: "tool.eraser"
        case .toolSelect: "tool.select"
        case .toolInsert: "tool.insert"
        case .insertNote: "insert.note"
        case .insertText: "insert.text"
        case .insertShape: "insert.shape"
        case .insertImage: "insert.image"
        case .insertFile: "insert.file"
        case .insertDrawing: "insert.drawing"
        case .selectionModeTap: "selection.mode.tap"
        case .selectionModeMarquee: "selection.mode.marquee"
        case .selectionModeLasso: "selection.mode.lasso"
        case .viewFit: "view.fit"
        case .viewZoomReset: "view.zoom.reset"
        case .viewZoom50: "view.zoom.50"
        case .viewZoom100: "view.zoom.100"
        case .viewZoom200: "view.zoom.200"
        case .viewZoomIn: "view.zoom.in"
        case .viewZoomOut: "view.zoom.out"
        case .libraryNew: "library.new"
        case .libraryOpen: "library.open"
        case .libraryRename: "library.rename"
        case .libraryDuplicate: "library.duplicate"
        case .libraryDelete: "library.delete"
        case .exportConfirm: "export.confirm"
        case .exportCancel: "export.cancel"
        case .exportFrameEdit: "export.frame.edit"
        case .exportFrameReset: "export.frame.reset"
        case .confirmAccept: "confirm.accept"
        case .uiLibrary: "ui.library"
        case .uiSettings: "ui.settings"
        case .uiRecovery: "ui.recovery"
        case .uiCollaborate: "ui.collaborate"
        case .plugin: nil
        }
    }

    var rawValue: String {
        if let builtIn = builtInRawValue {
            return builtIn
        }
        guard case .plugin(let id) = self else {
            preconditionFailure("unreachable: only .plugin lacks a built-in raw value")
        }
        return "plugin.\(id)"
    }

    init?(rawValue: String) {
        if let builtIn = Self.casesByRawValue[rawValue] {
            self = builtIn
        } else if rawValue.hasPrefix("plugin.") {
            let id = String(rawValue.dropFirst("plugin.".count))
            guard !id.isEmpty, id.count <= 128 else { return nil }
            self = .plugin(id)
        } else {
            return nil
        }
    }

    var isBuiltIn: Bool {
        if case .plugin = self { return false }
        return true
    }

    var isPlugin: Bool { !isBuiltIn }
}

extension CommandId: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let value = try container.decode(String.self)
        guard let command = CommandId(rawValue: value) else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "unknown CommandId `\(value)`"
            )
        }
        self = command
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

/// Closed predicate registry (`design/48 §3.4`), not an expression language.
/// `layout.*` and `theme.*` are renderer inputs, not predicates.
enum PredicateId: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case selectionNonempty = "selection.nonempty"
    case selectionSingle = "selection.single"
    case selectionMulti = "selection.multi"
    case toolBrush = "tool.brush"
    case toolEraser = "tool.eraser"
    case toolSelect = "tool.select"
    case documentEmpty = "document.empty"
    case documentSaved = "document.saved"
    case documentSaveFailed = "document.save_failed"
    case historyCanUndo = "history.can_undo"
    case historyCanRedo = "history.can_redo"
    case libraryEmpty = "library.empty"
    case recoveryActive = "recovery.active"
}

// MARK: - Strict JSON helpers

/// Dynamic key used to reject unknown properties the way `additionalProperties:
/// false` does in the JSON schema.
struct DynamicCodingKey: CodingKey {
    var stringValue: String
    var intValue: Int?

    init(stringValue: String) {
        self.stringValue = stringValue
        self.intValue = nil
    }

    init?(intValue: Int) {
        self.intValue = intValue
        self.stringValue = "\(intValue)"
    }
}

extension DynamicCodingKey: ExpressibleByStringLiteral {
    init(stringLiteral value: String) {
        self.init(stringValue: value)
    }
}

extension Decoder {
    /// Fails when the current object carries a key outside `allowed`.
    func rejectUnknownKeys(allowed: Set<String>) throws {
        let container = try self.container(keyedBy: DynamicCodingKey.self)
        for key in container.allKeys where !allowed.contains(key.stringValue) {
            throw DecodingError.dataCorrupted(
                DecodingError.Context(
                    codingPath: codingPath + [key],
                    debugDescription: "unknown field `\(key.stringValue)`"
                )
            )
        }
    }
}

extension KeyedDecodingContainer where K == DynamicCodingKey {
    func contains(_ key: String) -> Bool {
        allKeys.contains { $0.stringValue == key }
    }

    func decode<T: Decodable>(_ type: T.Type, forKey name: String) throws -> T {
        try decode(type, forKey: DynamicCodingKey(stringValue: name))
    }

    func decodeIfPresent<T: Decodable>(_ type: T.Type, forKey name: String) throws -> T? {
        try decodeIfPresent(type, forKey: DynamicCodingKey(stringValue: name))
    }
}

extension KeyedEncodingContainer where K == DynamicCodingKey {
    mutating func encode<T: Encodable>(_ value: T, forKey name: String) throws {
        try encode(value, forKey: DynamicCodingKey(stringValue: name))
    }

    mutating func encodeIfPresent<T: Encodable>(_ value: T?, forKey name: String) throws {
        if let value {
            try encode(value, forKey: DynamicCodingKey(stringValue: name))
        }
    }
}
