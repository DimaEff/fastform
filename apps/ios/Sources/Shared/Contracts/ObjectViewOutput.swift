import Foundation

/// Restricted host-owned object-content vocabulary (`design/48 §4.8`,
/// `§3.10`).
///
/// There is deliberately no `slot`, `canvas-surface`, `button`, `menu`,
/// `toggle`, `slider`, `color-swatch`, `segmented` or `canvas-preview` case.
indirect enum ObjectContentNode: Equatable, Hashable, Sendable {
    case text(String)
    case icon(IconId)
    case imageThumb(ResourceRef)
    case poster(ResourceRef)
    case placeholder(String?)
    case stack([ObjectContentNode])
    case list([ObjectContentNode])
    case when(predicate: PredicateId, then: ObjectContentNode, else: ObjectContentNode?)

    enum Kind: String, CaseIterable, Equatable, Hashable, Sendable {
        case text
        case icon
        case imageThumb = "image-thumb"
        case poster
        case placeholder
        case stack
        case list
        case when
    }

    var kind: Kind {
        switch self {
        case .text: .text
        case .icon: .icon
        case .imageThumb: .imageThumb
        case .poster: .poster
        case .placeholder: .placeholder
        case .stack: .stack
        case .list: .list
        case .when: .when
        }
    }

    var children: [ObjectContentNode] {
        switch self {
        case .stack(let nodes), .list(let nodes): nodes
        case .when(_, let then, let otherwise): [then] + (otherwise.map { [$0] } ?? [])
        case .text, .icon, .imageThumb, .poster, .placeholder: []
        }
    }

    var depth: Int {
        let childDepth = children.map(\.depth).max() ?? 0
        return 1 + childDepth
    }

    var nodeCount: Int {
        1 + children.reduce(0) { $0 + $1.nodeCount }
    }

    var byteCount: Int {
        switch self {
        case .text(let value): 16 + value.utf8.count
        case .icon(let value): 16 + value.utf8.count
        case .imageThumb(let value): 16 + value.utf8.count
        case .poster(let value): 16 + value.utf8.count
        case .placeholder(let key): 16 + (key?.utf8.count ?? 0)
        case .stack, .list, .when: 16 + children.reduce(0) { $0 + $1.byteCount }
        }
    }
}

/// Output of one `ObjectView` render.
///
/// `content` is the typed restricted node. `init(rawKind:)` models untrusted
/// wire output at the host boundary; validation rejects every kind outside
/// the restricted vocabulary with `.invalidOutput`.
struct ObjectViewOutput: Equatable, Sendable {
    var content: ObjectContentNode
    private var rawKind: String?

    init(content: ObjectContentNode) {
        self.content = content
        self.rawKind = nil
    }

    init(rawKind: String) {
        self.content = .placeholder(nil)
        self.rawKind = rawKind
    }

    var declaredKind: String { rawKind ?? content.kind.rawValue }
    var isTyped: Bool { rawKind == nil }
    var rawKindValue: String? { rawKind }
}

/// Why the host rendered a placeholder instead of object content.
enum ObjectPlaceholderReason: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case unavailable
    case unknownType = "unknown_type"
    case invalidOutput = "invalid_output"
    case pluginFailure = "plugin_failure"
    case mainThreadOnly = "main_thread_only"
}

struct ObjectPlaceholder: Equatable, Sendable {
    var reason: ObjectPlaceholderReason
    var typeId: String?
    var originalType: String?
    var originalBytes: [UInt8]

    var byteCount: Int { 32 + originalBytes.count + (typeId?.utf8.count ?? 0) }

    init(
        reason: ObjectPlaceholderReason,
        typeId: String? = nil,
        originalType: String? = nil,
        originalBytes: [UInt8] = []
    ) {
        self.reason = reason
        self.typeId = typeId
        self.originalType = originalType
        self.originalBytes = originalBytes
    }
}

/// Host render result for an object payload: content or a safe placeholder.
enum ObjectContentRender: Equatable, Sendable {
    case content(ObjectContentNode)
    case placeholder(ObjectPlaceholder)

    var placeholder: ObjectPlaceholder? {
        if case .placeholder(let placeholder) = self { return placeholder }
        return nil
    }

    var contentNode: ObjectContentNode? {
        if case .content(let node) = self { return node }
        return nil
    }
}

/// A stored object payload with its original bytes preserved.
///
/// Unknown/unavailable payloads keep `originalBytes`; saving never drops them.
struct ObjectPayload: Equatable, Sendable {
    var typeId: String
    var originalType: String
    var bytes: [UInt8]
    var isAvailable: Bool

    init(typeId: String, originalType: String? = nil, bytes: [UInt8], isAvailable: Bool = true) {
        self.typeId = typeId
        self.originalType = originalType ?? typeId
        self.bytes = bytes
        self.isAvailable = isAvailable
    }

    var originalBytes: [UInt8] { bytes }
    var byteCount: Int { bytes.count }

    /// Save path: preserves the original payload bytes byte-for-byte.
    func preservedForSave() -> ObjectPayload {
        self
    }
}

/// Neutral validation of the restricted object-content vocabulary
/// (`design/48 §4.8`, `§3.10`).
///
/// It lives in Contracts so host State can validate untrusted output without
/// depending on the UI layer; `ObjectContentView` in `Shared/UI/Render`
/// renders the validated nodes.
enum ObjectContentValidation {
    static let maxDepth = 8
    static let maxNodes = 200
    static let maxBytes = 65_536

    static let allowedKinds: [String] = ObjectContentNode.Kind.allCases.map(\.rawValue)
    static let forbiddenKinds: [String] = [
        "slot", "canvas-surface", "button", "menu", "toggle", "slider",
        "color-swatch", "segmented", "canvas-preview", "dialog", "toolbar",
        "inspector",
    ]

    static func validate(kind: String) -> Result<ObjectContentNode.Kind, SlotError> {
        guard let parsed = ObjectContentNode.Kind(rawValue: kind) else {
            return .failure(.invalidOutput)
        }
        return .success(parsed)
    }

    static func validate(_ node: ObjectContentNode) -> Result<ObjectContentNode, SlotError> {
        guard node.depth <= maxDepth,
              node.nodeCount <= maxNodes,
              node.byteCount <= maxBytes
        else {
            return .failure(.invalidOutput)
        }
        return .success(node)
    }

    static func validate(_ output: ObjectViewOutput) -> Result<ObjectContentNode, SlotError> {
        if let raw = output.rawKindValue {
            switch validate(kind: raw) {
            case .success:
                return validate(.placeholder(nil))
            case .failure:
                return .failure(.invalidOutput)
            }
        }
        return validate(output.content)
    }
}
