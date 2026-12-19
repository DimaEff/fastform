/// Closed leaf kinds from `contracts/ui/ui-node.schema.json`.
enum LeafKind: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case text
    case icon
    case button
    case toggle
    case slider
    case colorSwatch = "color-swatch"
    case segmented
    case menu
    case spacer
    case divider
    case progress
    case canvasSurface = "canvas-surface"
    case poster
    case placeholder
    case imageThumb = "image-thumb"
    case canvasPreview = "canvas-preview"
}

/// A semantic leaf: kind, closed per-kind fields, semantic style, and optional
/// host references. Identity (`id`), a11y and focus order live on `UiNode`.
struct Leaf: Equatable, Hashable, Sendable {
    var kind: LeafKind
    var fields: LeafFields
    var style: StyleRef
    var command: CommandId?
    var valueRef: ValueRef?
    var enabled: ValueRef?
    var selected: ValueRef?
    var payload: PayloadRef?

    init(
        kind: LeafKind,
        fields: LeafFields,
        style: StyleRef = StyleRef(),
        command: CommandId? = nil,
        valueRef: ValueRef? = nil,
        enabled: ValueRef? = nil,
        selected: ValueRef? = nil,
        payload: PayloadRef? = nil
    ) {
        self.kind = kind
        self.fields = fields
        self.style = style
        self.command = command
        self.valueRef = valueRef
        self.enabled = enabled
        self.selected = selected
        self.payload = payload
    }
}

extension Leaf: Codable {
    private static let allowedKeys: Set<String> = [
        "kind", "fields", "style", "command", "valueRef", "enabled", "selected", "payload",
    ]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let kind = try container.decode(LeafKind.self, forKey: "kind")
        let fieldsContainer = try container.nestedContainer(
            keyedBy: DynamicCodingKey.self,
            forKey: "fields"
        )
        let fields = try LeafFields.decode(kind: kind, from: fieldsContainer)
        let style = try container.decode(StyleRef.self, forKey: "style")
        let command = try container.decodeIfPresent(CommandId.self, forKey: "command")
        if let command, !command.isBuiltIn {
            throw DecodingError.dataCorrupted(
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "leaf commands are closed host ids"
                )
            )
        }
        self.init(
            kind: kind,
            fields: fields,
            style: style,
            command: command,
            valueRef: try container.decodeIfPresent(String.self, forKey: "valueRef"),
            enabled: try container.decodeIfPresent(String.self, forKey: "enabled"),
            selected: try container.decodeIfPresent(String.self, forKey: "selected"),
            payload: try container.decodeIfPresent(PayloadRef.self, forKey: "payload")
        )
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(kind, forKey: "kind")
        var fieldsContainer = container.nestedContainer(
            keyedBy: DynamicCodingKey.self,
            forKey: "fields"
        )
        try fields.encodeFields(to: &fieldsContainer)
        try container.encode(style, forKey: "style")
        try container.encodeIfPresent(command, forKey: "command")
        try container.encodeIfPresent(valueRef, forKey: "valueRef")
        try container.encodeIfPresent(enabled, forKey: "enabled")
        try container.encodeIfPresent(selected, forKey: "selected")
        try container.encodeIfPresent(payload, forKey: "payload")
    }
}
