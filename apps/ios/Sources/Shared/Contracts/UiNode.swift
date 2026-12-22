import Foundation

/// One node of the serializable UI descriptor (`design/48 §3.3`).
///
/// `id` is the single node identity; `SlotContent` variants carry no second
/// id. Theme and layout are renderer inputs, never fields of `UiNode`.
struct UiNode: Equatable, Hashable, Sendable {
    var id: StableID
    var slot: SlotId
    var content: SlotContent
    var a11y: A11yNode?
    var focusOrder: Int?

    init(
        id: StableID,
        slot: SlotId,
        content: SlotContent,
        a11y: A11yNode? = nil,
        focusOrder: Int? = nil
    ) {
        self.id = id
        self.slot = slot
        self.content = content
        self.a11y = a11y
        self.focusOrder = focusOrder
    }
}

extension UiNode: Codable {
    private static let allowedKeys: Set<String> = ["id", "slot", "content", "a11y", "focusOrder"]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let id = try container.decode(String.self, forKey: "id")
        let slot = try container.decode(SlotId.self, forKey: "slot")
        let content = try container.decode(SlotContent.self, forKey: "content")
        let a11y = try container.decodeIfPresent(A11yNode.self, forKey: "a11y")
        let focusOrder = try container.decodeIfPresent(Int.self, forKey: "focusOrder")
        if let focusOrder, !(0...Int(UInt32.max)).contains(focusOrder) {
            throw DecodingError.dataCorrupted(
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "focusOrder must be within 0...4294967295"
                )
            )
        }
        self.init(id: id, slot: slot, content: content, a11y: a11y, focusOrder: focusOrder)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(id, forKey: "id")
        try container.encode(slot, forKey: "slot")
        try container.encode(content, forKey: "content")
        try container.encodeIfPresent(a11y, forKey: "a11y")
        try container.encodeIfPresent(focusOrder, forKey: "focusOrder")
    }
}

/// A schema, matrix or semantic validation failure.
struct UiNodeValidationError: Error, Equatable, CustomStringConvertible {
    let message: String

    init(_ message: String) {
        self.message = message
    }

    var description: String { message }
}

/// Validates decoded `UiNode` values against the closed schema vocabulary,
/// the `(SlotId, SlotContent)` matrix, the panel normalization subset and the
/// a11y/identity invariants (`design/48 §3.2–3.4`, `§3.7`, `§3.8`).
enum UiNodeValidator {
    static let maxPanelBytes = 32 * 1024
    static let maxPanelNodes = 200
    static let maxPanelDepth = 8

    /// Strict decoding gate used by the fixture tests and renderer input.
    static func decode(_ data: Data) throws -> UiNode {
        do {
            return try JSONDecoder().decode(UiNode.self, from: data)
        } catch let error as UiNodeValidationError {
            throw error
        } catch {
            throw UiNodeValidationError("decode failed: \(error)")
        }
    }

    /// Decodes and validates one JSON descriptor.
    static func validate(_ data: Data) throws -> UiNode {
        let node = try decode(data)
        try validate(node)
        return node
    }

    /// Validates one decoded descriptor.
    static func validate(_ node: UiNode) throws {
        var context = ValidationContext()
        try context.validate(node: node)
    }
}

// MARK: - Validation

private struct ValidationContext {
    private var nodeIDs: Set<String> = []
    private var a11yIDs: Set<String> = []

    mutating func validate(node: UiNode) throws {
        guard Lex.isStableID(node.id) else {
            throw Lex.error("invalid UiNode id `\(node.id)`")
        }
        guard nodeIDs.insert(node.id).inserted else {
            throw Lex.error("duplicate UiNode id `\(node.id)`")
        }
        if let focus = node.focusOrder {
            guard (0...Int(UInt32.max)).contains(focus) else {
                throw Lex.error("focusOrder \(focus) out of range for `\(node.id)`")
            }
        }
        if let a11y = node.a11y {
            try validate(a11y: a11y)
        }
        try validate(content: node.content, slot: node.slot)
    }

    private mutating func validate(a11y: A11yNode) throws {
        if let label = a11y.labelKey {
            guard Lex.isI18nKey(label) else {
                throw Lex.error("invalid a11y label_key `\(label)`")
            }
        }
        if let hint = a11y.hintKey {
            guard Lex.isI18nKey(hint) else {
                throw Lex.error("invalid a11y hint_key `\(hint)`")
            }
        }
        if let traits = a11y.traits, Set(traits).count != traits.count {
            throw Lex.error("duplicate a11y traits")
        }
        if let id = a11y.a11yID {
            guard a11yIDs.insert(id.rawValue).inserted else {
                throw Lex.error("duplicate a11y id `\(id.rawValue)`")
            }
        }
    }

    private mutating func validate(content: SlotContent, slot: SlotId) throws {
        switch content {
        case .empty:
            break
        case .leaf(let leaf):
            try validate(leaf: leaf, slot: slot)
        case .stack(_, let gap, let children):
            guard SpaceToken.allCases.contains(gap) else {
                throw Lex.error("invalid stack gap")
            }
            for child in children {
                try validate(node: child)
            }
        case .keyed(let child):
            try validate(node: child)
        case .list(let items, let itemKey):
            guard Lex.isItemIDRef(itemKey) else {
                throw Lex.error("invalid list itemKey `\(itemKey)`")
            }
            for item in items {
                try validate(node: item)
            }
        case .when(_, let then, let otherwise):
            try validate(node: then)
            if let otherwise {
                try validate(node: otherwise)
            }
        case .slot(_, let child):
            try validate(node: child)
        case .pluginPanel(let zone, let pluginInstance, let panel):
            guard Lex.isPluginInstanceId(pluginInstance) else {
                throw Lex.error("invalid pluginInstance `\(pluginInstance)`")
            }
            guard let slotZone = slot.panelZone else {
                throw Lex.error("pluginPanel is only mountable under plugin-panel.*")
            }
            guard slotZone == zone else {
                throw Lex.error("pluginPanel zone `\(zone.rawValue)` does not match slot `\(slot.rawValue)`")
            }
            try validate(panel: panel, expectedZone: zone)
        }
    }

    private mutating func validate(leaf: Leaf, slot: SlotId) throws {
        guard leaf.fields.kind == leaf.kind else {
            throw Lex.error("leaf fields do not match kind `\(leaf.kind.rawValue)`")
        }
        switch leaf.kind {
        case .canvasSurface:
            guard slot == .canvasSurface else {
                throw Lex.error("canvas-surface is only allowed in canvas.surface")
            }
        case .poster, .imageThumb:
            guard slot == .inspectorProperties || slot == .emptyStateRecent else {
                throw Lex.error("\(leaf.kind.rawValue) is only allowed in inspector.properties/empty-state.recent")
            }
        case .canvasPreview:
            guard slot == .pluginPanelToolOptions else {
                throw Lex.error("canvas-preview is only allowed in plugin-panel.tool-options")
            }
        case .text, .icon, .button, .toggle, .slider, .colorSwatch, .segmented, .menu, .spacer,
             .divider, .progress, .placeholder:
            break
        }

        if let command = leaf.command, !command.isBuiltIn {
            throw Lex.error("leaf command must be a built-in CommandId")
        }
        if let valueRef = leaf.valueRef, !Lex.isValueRef(valueRef) {
            throw Lex.error("invalid leaf valueRef `\(valueRef)`")
        }
        if let enabled = leaf.enabled, !Lex.isValueRef(enabled) {
            throw Lex.error("invalid leaf enabled `\(enabled)`")
        }
        if let selected = leaf.selected, !Lex.isValueRef(selected) {
            throw Lex.error("invalid leaf selected `\(selected)`")
        }
        if let payload = leaf.payload, !Lex.isPayloadID(payload.id) {
            throw Lex.error("invalid payload id `\(payload.id)`")
        }
        try validate(fields: leaf.fields)
    }

    private func validate(fields: LeafFields) throws {
        switch fields {
        case .text(let textKey, let valueRef):
            guard textKey != nil || valueRef != nil else {
                throw Lex.error("text leaf requires text_key or value_ref")
            }
            if let textKey { guard Lex.isI18nKey(textKey) else { throw Lex.error("invalid text_key `\(textKey)`") } }
            if let valueRef { guard Lex.isValueRef(valueRef) else { throw Lex.error("invalid value_ref `\(valueRef)`") } }
        case .icon(let iconId, let labelKey):
            guard Lex.isIconId(iconId) else { throw Lex.error("invalid icon_id `\(iconId)`") }
            if let labelKey { guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") } }
        case .button(let labelKey, let iconId, let role):
            guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") }
            if let iconId { guard Lex.isIconId(iconId) else { throw Lex.error("invalid icon_id `\(iconId)`") } }
            if let role, !ButtonRole.allCases.contains(role) { throw Lex.error("invalid button role") }
        case .toggle(let labelKey, let valueRef):
            guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") }
            guard Lex.isValueRef(valueRef) else { throw Lex.error("invalid value_ref `\(valueRef)`") }
        case .slider(let labelKey, let valueRef, _, _, let step):
            guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") }
            guard Lex.isValueRef(valueRef) else { throw Lex.error("invalid value_ref `\(valueRef)`") }
            guard step > 0 else { throw Lex.error("slider step must be > 0") }
        case .colorSwatch(let labelKey, let valueRef):
            if let labelKey { guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") } }
            guard Lex.isValueRef(valueRef) else { throw Lex.error("invalid value_ref `\(valueRef)`") }
        case .segmented(let options, let valueRef):
            guard !options.isEmpty else { throw Lex.error("segmented requires at least one option") }
            guard Lex.isValueRef(valueRef) else { throw Lex.error("invalid value_ref `\(valueRef)`") }
            for option in options {
                guard Lex.isStableID(option.id) else { throw Lex.error("invalid option id `\(option.id)`") }
                guard Lex.isI18nKey(option.labelKey) else { throw Lex.error("invalid option label_key `\(option.labelKey)`") }
                if let iconId = option.iconId, !Lex.isIconId(iconId) {
                    throw Lex.error("invalid option icon_id `\(iconId)`")
                }
            }
        case .menu(let labelKey, let items):
            guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") }
            guard !items.isEmpty else { throw Lex.error("menu requires at least one item") }
            for item in items {
                guard Lex.isStableID(item.id) else { throw Lex.error("invalid menu item id `\(item.id)`") }
                guard Lex.isI18nKey(item.labelKey) else { throw Lex.error("invalid menu item label_key `\(item.labelKey)`") }
                if let iconId = item.iconId, !Lex.isIconId(iconId) {
                    throw Lex.error("invalid menu item icon_id `\(iconId)`")
                }
                guard item.command.isBuiltIn else {
                    throw Lex.error("menu item command must be a built-in CommandId")
                }
            }
        case .spacer:
            break
        case .divider:
            break
        case .progress(let labelKey, let valueRef):
            if let labelKey { guard Lex.isI18nKey(labelKey) else { throw Lex.error("invalid label_key `\(labelKey)`") } }
            guard Lex.isValueRef(valueRef) else { throw Lex.error("invalid value_ref `\(valueRef)`") }
        case .canvasSurface(let documentRef, let surfaceId, let cameraRef):
            guard Lex.isDocumentRef(documentRef) else { throw Lex.error("invalid document_ref `\(documentRef)`") }
            guard Lex.isStableID(surfaceId) else { throw Lex.error("invalid surface_id `\(surfaceId)`") }
            if let cameraRef, !Lex.isValueRef(cameraRef) {
                throw Lex.error("invalid camera_ref `\(cameraRef)`")
            }
        case .poster(let resourceRef, let placeholder, let mediaType, let altKey):
            guard resourceRef != nil || placeholder != nil else {
                throw Lex.error("poster requires resource_ref or placeholder")
            }
            if let resourceRef { guard Lex.isResourceRef(resourceRef) else { throw Lex.error("invalid resource_ref `\(resourceRef)`") } }
            if let mediaType, !(1...64).contains(mediaType.count) {
                throw Lex.error("invalid media_type length")
            }
            if let altKey { guard Lex.isI18nKey(altKey) else { throw Lex.error("invalid alt_key `\(altKey)`") } }
        case .placeholder(let reasonKey, let detailKey, let iconId):
            guard Lex.isI18nKey(reasonKey) else { throw Lex.error("invalid reason_key `\(reasonKey)`") }
            if let detailKey { guard Lex.isI18nKey(detailKey) else { throw Lex.error("invalid detail_key `\(detailKey)`") } }
            if let iconId { guard Lex.isIconId(iconId) else { throw Lex.error("invalid icon_id `\(iconId)`") } }
        case .imageThumb(let documentRef, let resourceRef, let altKey):
            guard documentRef != nil || resourceRef != nil else {
                throw Lex.error("image-thumb requires document_ref or resource_ref")
            }
            if let documentRef { guard Lex.isDocumentRef(documentRef) else { throw Lex.error("invalid document_ref `\(documentRef)`") } }
            if let resourceRef { guard Lex.isResourceRef(resourceRef) else { throw Lex.error("invalid resource_ref `\(resourceRef)`") } }
            if let altKey { guard Lex.isI18nKey(altKey) else { throw Lex.error("invalid alt_key `\(altKey)`") } }
        case .canvasPreview(let previewRef, let previewSize):
            guard Lex.isPreviewRef(previewRef), Lex.previewScope.contains(previewRef) else {
                throw Lex.error("canvas-preview preview_ref must be selection or viewport")
            }
            guard PreviewSizeToken.allCases.contains(previewSize) else {
                throw Lex.error("invalid preview_size")
            }
        }
    }

    private mutating func validate(panel: PanelNode, expectedZone: PanelZone) throws {
        guard panel.schema == PanelNode.schemaVersion else {
            throw Lex.error("unsupported panel schema `\(panel.schema)`")
        }
        guard panel.zone == expectedZone else {
            throw Lex.error("panel zone `\(panel.zone.rawValue)` does not match `\(expectedZone.rawValue)`")
        }
        if let titleKey = panel.titleKey, !Lex.isI18nKey(titleKey) {
            throw Lex.error("invalid panel title_key `\(titleKey)`")
        }
        if let titleText = panel.titleText, !(1...4096).contains(titleText.count) {
            throw Lex.error("invalid panel title_text length")
        }
        var ids: Set<String> = []
        var nodes = 0
        try validate(panelElement: panel.root, depth: 1, nodes: &nodes, ids: &ids)
        let bytes = try JSONEncoder().encode(panel).count
        guard bytes <= UiNodeValidator.maxPanelBytes else {
            throw Lex.error("panel copy budget exceeded: \(bytes) > \(UiNodeValidator.maxPanelBytes)")
        }
    }

    private mutating func validate(
        panelElement: PanelElement,
        depth: Int,
        nodes: inout Int,
        ids: inout Set<String>
    ) throws {
        guard depth <= UiNodeValidator.maxPanelDepth else {
            throw Lex.error("panel depth exceeded")
        }
        nodes += 1
        guard nodes <= UiNodeValidator.maxPanelNodes else {
            throw Lex.error("panel node count exceeded")
        }
        if let id = panelElement.id {
            guard Lex.isStableID(id) else { throw Lex.error("invalid panel id `\(id)`") }
            guard ids.insert(id).inserted else { throw Lex.error("duplicate panel field id `\(id)`") }
        }
        if let labelKey = panelElement.labelKey, !Lex.isI18nKey(labelKey) {
            throw Lex.error("invalid panel label_key `\(labelKey)`")
        }
        if let labelText = panelElement.labelText, !(1...4096).contains(labelText.count) {
            throw Lex.error("invalid panel label_text length")
        }
        if let textKey = panelElement.textKey, !Lex.isI18nKey(textKey) {
            throw Lex.error("invalid panel text_key `\(textKey)`")
        }
        if let valueRef = panelElement.valueRef, !Lex.isPanelValueRef(valueRef) {
            throw Lex.error("panel value_ref `\(valueRef)` must be panel.<plugin_instance>.<field>")
        }
        if let iconId = panelElement.iconId, !Lex.isIconId(iconId) {
            throw Lex.error("invalid panel icon_id `\(iconId)`")
        }
        if let step = panelElement.step, step <= 0 {
            throw Lex.error("panel step must be > 0")
        }
        if let previewRef = panelElement.previewRef {
            guard Lex.isPreviewRef(previewRef), Lex.previewScope.contains(previewRef) else {
                throw Lex.error("panel preview_ref must be selection or viewport")
            }
        }
        if panelElement.kind == .canvasPreview {
            guard panelElement.previewRef != nil, panelElement.previewSize != nil else {
                throw Lex.error("canvas-preview panel node requires preview_ref and preview_size")
            }
        }
        if let reasonKey = panelElement.reasonKey, !Lex.isI18nKey(reasonKey) {
            throw Lex.error("invalid panel reason_key `\(reasonKey)`")
        }
        if let detailKey = panelElement.detailKey, !Lex.isI18nKey(detailKey) {
            throw Lex.error("invalid panel detail_key `\(detailKey)`")
        }
        if let children = panelElement.children {
            for child in children {
                try validate(panelElement: child, depth: depth + 1, nodes: &nodes, ids: &ids)
            }
        }
        if let options = panelElement.options {
            for option in options {
                guard Lex.isStableID(option.id) else { throw Lex.error("invalid panel option id `\(option.id)`") }
                guard ids.insert(option.id).inserted else {
                    throw Lex.error("duplicate panel field id `\(option.id)`")
                }
                guard Lex.isI18nKey(option.labelKey) else {
                    throw Lex.error("invalid panel option label_key `\(option.labelKey)`")
                }
                if let iconId = option.iconId, !Lex.isIconId(iconId) {
                    throw Lex.error("invalid panel option icon_id `\(iconId)`")
                }
            }
        }
        if let items = panelElement.items {
            for item in items {
                guard Lex.isStableID(item.id) else { throw Lex.error("invalid panel item id `\(item.id)`") }
                guard ids.insert(item.id).inserted else {
                    throw Lex.error("duplicate panel field id `\(item.id)`")
                }
                guard Lex.isI18nKey(item.labelKey) else {
                    throw Lex.error("invalid panel item label_key `\(item.labelKey)`")
                }
                if let iconId = item.iconId, !Lex.isIconId(iconId) {
                    throw Lex.error("invalid panel item icon_id `\(iconId)`")
                }
            }
        }
    }
}

// MARK: - Lexical rules

private enum Lex {
    static let previewScope: Set<String> = ["selection", "viewport"]

    static func error(_ message: String) -> UiNodeValidationError {
        UiNodeValidationError(message)
    }

    static func isLowerLetter(_ character: Character) -> Bool {
        character.isASCII && character.isLowercase && character.isLetter
    }

    static func isLowerAlphanumeric(_ character: Character) -> Bool {
        character.isASCII && (character.isNumber || isLowerLetter(character))
    }

    static func isLowerTokenCharacter(_ character: Character) -> Bool {
        isLowerAlphanumeric(character) || character == "." || character == "_" || character == "-"
    }

    static func isStableID(_ value: String) -> Bool {
        guard (1...128).contains(value.count), let first = value.first else { return false }
        guard first.isASCII && first.isLetter || first.isASCII && first.isNumber else { return false }
        return value.dropFirst().allSatisfy { character in
            character.isASCII && (character.isLetter || character.isNumber)
                || character == "." || character == "_" || character == ":" || character == "-"
        }
    }

    static func isI18nKey(_ value: String) -> Bool {
        guard (1...128).contains(value.count), let first = value.first, isLowerLetter(first) else {
            return false
        }
        return value.dropFirst().allSatisfy { isLowerAlphanumeric($0) || $0 == "." || $0 == "_" || $0 == "-" }
    }

    static func isValueRef(_ value: String) -> Bool {
        guard (3...128).contains(value.count), let first = value.first, isLowerLetter(first) else {
            return false
        }
        // Value refs may contain camelCase segments (`document.hasObjects`,
        // `exportFrame.custom`; `design/50 §10.1`).
        return value.dropFirst().allSatisfy { character in
            isLowerAlphanumeric(character)
                || (character.isASCII && character.isUppercase && character.isLetter)
                || character == "." || character == "_" || character == "-"
        }
    }

    static func isItemIDRef(_ value: String) -> Bool {
        guard (1...128).contains(value.count), let first = value.first, isLowerLetter(first) else {
            return false
        }
        return value.dropFirst().allSatisfy { isLowerAlphanumeric($0) || $0 == "." || $0 == "_" || $0 == "-" }
    }

    static func isPluginInstanceId(_ value: String) -> Bool {
        guard (1...128).contains(value.count), let first = value.first else { return false }
        guard isLowerAlphanumeric(first) else { return false }
        return value.dropFirst().allSatisfy { isLowerAlphanumeric($0) || $0 == "." || $0 == "-" }
    }

    static func isIconId(_ value: String) -> Bool {
        guard (1...64).contains(value.count), let first = value.first, isLowerLetter(first) else {
            return false
        }
        return value.dropFirst().allSatisfy { isLowerAlphanumeric($0) || $0 == "." || $0 == "_" || $0 == "-" }
    }

    static func isDocumentRef(_ value: String) -> Bool {
        (1...128).contains(value.count)
    }

    static func isResourceRef(_ value: String) -> Bool {
        (1...128).contains(value.count)
    }

    static func isPreviewRef(_ value: String) -> Bool {
        (1...128).contains(value.count)
    }

    static func isPayloadID(_ value: String) -> Bool {
        (1...128).contains(value.count)
    }

    static func isPanelValueRef(_ value: String) -> Bool {
        guard isValueRef(value), value.hasPrefix("panel.") else { return false }
        let remainder = value.dropFirst("panel.".count)
        guard remainder.contains("."), remainder.first != ".", remainder.last != "." else { return false }
        return true
    }
}

// MARK: - Deterministic codec and renderer fallback

/// Deterministic descriptor encoding used by fixtures and conformance checks.
enum DescriptorCodec {
    static func encode(_ node: UiNode) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(node)
    }

    static func decode(_ data: Data) throws -> UiNode {
        try JSONDecoder().decode(UiNode.self, from: data)
    }

    /// Canonical JSON bytes: keys sorted, no insignificant whitespace.
    static func canonical(_ data: Data) throws -> Data {
        let object = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        return try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    }
}

/// Render-time fallback for descriptors that fail strict decoding: an unknown
/// `LeafKind` becomes a placeholder leaf instead of crashing the frame
/// (`design/48 §3.7`–`§3.8`; `PlaceholderView` is rendered by Task 14).
enum DescriptorFallback {
    static let unknownKindReasonKey: I18nKey = "placeholder.unknown_kind"

    static func placeholderLeaf(reasonKey: I18nKey = unknownKindReasonKey) -> Leaf {
        Leaf(
            kind: .placeholder,
            fields: .placeholder(reasonKey: reasonKey, detailKey: nil, iconId: nil),
            style: StyleRef()
        )
    }

    /// Strictly decodes a valid descriptor; if the leaf kind is unknown,
    /// returns the same slot/id with a placeholder leaf. Other malformed
    /// descriptors return `nil` (the host renders a panel placeholder).
    static func decodeForRendering(_ data: Data) -> UiNode? {
        if let node = try? DescriptorCodec.decode(data) {
            return node
        }
        guard
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let id = object["id"] as? String,
            let slotRaw = object["slot"] as? String,
            let slot = SlotId(rawValue: slotRaw),
            let content = object["content"] as? [String: Any],
            content["type"] as? String == "leaf",
            let leaf = content["leaf"] as? [String: Any],
            let kindRaw = leaf["kind"] as? String,
            LeafKind(rawValue: kindRaw) == nil
        else {
            return nil
        }
        return UiNode(id: id, slot: slot, content: .leaf(placeholderLeaf()))
    }
}
