/// Closed plugin-panel zones (`contracts/ui/panel.schema.json`).
enum PanelZone: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case toolOptions = "tool-options"
    case inspector
    case contextual
    case status
}

/// Button/menu emphasis inside a panel; never a color literal.
enum PanelRole: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case normal
    case primary
    case danger
}

/// The normalized `PanelNode` kind subset (`design/48 §3.9`).
enum PanelKind: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case column
    case row
    case slider
    case colorPicker = "color-picker"
    case colorSwatch = "color-swatch"
    case button
    case text
    case toggle
    case segmented
    case menu
    case canvasPreview = "canvas-preview"
    case placeholder
}

/// One item of a panel menu; unlike `MenuItem`, it carries no execution command.
struct PanelMenuItem: Equatable, Hashable, Sendable {
    var id: StableID
    var labelKey: I18nKey
    var iconId: IconId?
    var destructive: Bool?

    init(id: StableID, labelKey: I18nKey, iconId: IconId? = nil, destructive: Bool? = nil) {
        self.id = id
        self.labelKey = labelKey
        self.iconId = iconId
        self.destructive = destructive
    }
}

extension PanelMenuItem: Codable {
    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["id", "label_key", "icon_id", "destructive"])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        id = try container.decode(String.self, forKey: "id")
        labelKey = try container.decode(String.self, forKey: "label_key")
        iconId = try container.decodeIfPresent(String.self, forKey: "icon_id")
        destructive = try container.decodeIfPresent(Bool.self, forKey: "destructive")
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(id, forKey: "id")
        try container.encode(labelKey, forKey: "label_key")
        try container.encodeIfPresent(iconId, forKey: "icon_id")
        try container.encodeIfPresent(destructive, forKey: "destructive")
    }
}

/// One node of the normalized panel subset. Every unknown field (including
/// pixel `height`) fails decoding; `enabled_when` is a closed predicate, not an
/// expression.
struct PanelElement: Equatable, Hashable, Sendable {
    var kind: PanelKind
    var id: StableID?
    var labelKey: I18nKey?
    var labelText: String?
    var textKey: I18nKey?
    var valueRef: ValueRef?
    var iconId: IconId?
    var role: PanelRole?
    var min: Double?
    var max: Double?
    var step: Double?
    var gap: SpaceToken?
    var children: [PanelElement]?
    var options: [SegmentedOption]?
    var items: [PanelMenuItem]?
    var previewRef: PreviewRef?
    var previewSize: PreviewSizeToken?
    var reasonKey: I18nKey?
    var detailKey: I18nKey?
    var enabledWhen: PredicateId?

    init(
        kind: PanelKind,
        id: StableID? = nil,
        labelKey: I18nKey? = nil,
        labelText: String? = nil,
        textKey: I18nKey? = nil,
        valueRef: ValueRef? = nil,
        iconId: IconId? = nil,
        role: PanelRole? = nil,
        min: Double? = nil,
        max: Double? = nil,
        step: Double? = nil,
        gap: SpaceToken? = nil,
        children: [PanelElement]? = nil,
        options: [SegmentedOption]? = nil,
        items: [PanelMenuItem]? = nil,
        previewRef: PreviewRef? = nil,
        previewSize: PreviewSizeToken? = nil,
        reasonKey: I18nKey? = nil,
        detailKey: I18nKey? = nil,
        enabledWhen: PredicateId? = nil
    ) {
        self.kind = kind
        self.id = id
        self.labelKey = labelKey
        self.labelText = labelText
        self.textKey = textKey
        self.valueRef = valueRef
        self.iconId = iconId
        self.role = role
        self.min = min
        self.max = max
        self.step = step
        self.gap = gap
        self.children = children
        self.options = options
        self.items = items
        self.previewRef = previewRef
        self.previewSize = previewSize
        self.reasonKey = reasonKey
        self.detailKey = detailKey
        self.enabledWhen = enabledWhen
    }
}

extension PanelElement: Codable {
    private static let allowedKeys: Set<String> = [
        "kind", "id", "label_key", "label_text", "text_key", "value_ref", "icon_id",
        "role", "min", "max", "step", "gap", "children", "options", "items",
        "preview_ref", "preview_size", "reason_key", "detail_key", "enabled_when",
    ]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        kind = try container.decode(PanelKind.self, forKey: "kind")
        id = try container.decodeIfPresent(String.self, forKey: "id")
        labelKey = try container.decodeIfPresent(String.self, forKey: "label_key")
        labelText = try container.decodeIfPresent(String.self, forKey: "label_text")
        textKey = try container.decodeIfPresent(String.self, forKey: "text_key")
        valueRef = try container.decodeIfPresent(String.self, forKey: "value_ref")
        iconId = try container.decodeIfPresent(String.self, forKey: "icon_id")
        role = try container.decodeIfPresent(PanelRole.self, forKey: "role")
        min = try container.decodeIfPresent(Double.self, forKey: "min")
        max = try container.decodeIfPresent(Double.self, forKey: "max")
        step = try container.decodeIfPresent(Double.self, forKey: "step")
        gap = try container.decodeIfPresent(SpaceToken.self, forKey: "gap")
        children = try container.decodeIfPresent([PanelElement].self, forKey: "children")
        options = try container.decodeIfPresent([SegmentedOption].self, forKey: "options")
        items = try container.decodeIfPresent([PanelMenuItem].self, forKey: "items")
        previewRef = try container.decodeIfPresent(String.self, forKey: "preview_ref")
        previewSize = try container.decodeIfPresent(PreviewSizeToken.self, forKey: "preview_size")
        reasonKey = try container.decodeIfPresent(String.self, forKey: "reason_key")
        detailKey = try container.decodeIfPresent(String.self, forKey: "detail_key")
        enabledWhen = try container.decodeIfPresent(PredicateId.self, forKey: "enabled_when")
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(kind, forKey: "kind")
        try container.encodeIfPresent(id, forKey: "id")
        try container.encodeIfPresent(labelKey, forKey: "label_key")
        try container.encodeIfPresent(labelText, forKey: "label_text")
        try container.encodeIfPresent(textKey, forKey: "text_key")
        try container.encodeIfPresent(valueRef, forKey: "value_ref")
        try container.encodeIfPresent(iconId, forKey: "icon_id")
        try container.encodeIfPresent(role, forKey: "role")
        try container.encodeIfPresent(min, forKey: "min")
        try container.encodeIfPresent(max, forKey: "max")
        try container.encodeIfPresent(step, forKey: "step")
        try container.encodeIfPresent(gap, forKey: "gap")
        try container.encodeIfPresent(children, forKey: "children")
        try container.encodeIfPresent(options, forKey: "options")
        try container.encodeIfPresent(items, forKey: "items")
        try container.encodeIfPresent(previewRef, forKey: "preview_ref")
        try container.encodeIfPresent(previewSize, forKey: "preview_size")
        try container.encodeIfPresent(reasonKey, forKey: "reason_key")
        try container.encodeIfPresent(detailKey, forKey: "detail_key")
        try container.encodeIfPresent(enabledWhen, forKey: "enabled_when")
    }
}

/// The panel envelope (`panel.schema.json`): schema tag, zone, optional title,
/// and the normalized root element. `SlotContent.pluginPanel(panel:)` carries
/// this object.
struct PanelNode: Equatable, Hashable, Sendable {
    static let schemaVersion = "fastform.panel/1"

    var schema: String
    var zone: PanelZone
    var titleKey: I18nKey?
    var titleText: String?
    var root: PanelElement

    init(
        schema: String = PanelNode.schemaVersion,
        zone: PanelZone,
        titleKey: I18nKey? = nil,
        titleText: String? = nil,
        root: PanelElement
    ) {
        self.schema = schema
        self.zone = zone
        self.titleKey = titleKey
        self.titleText = titleText
        self.root = root
    }
}

extension PanelNode: Codable {
    private enum CodingKeys: String, CodingKey {
        case schema
        case zone
        case titleKey = "title_key"
        case titleText = "title_text"
        case root
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["schema", "zone", "title_key", "title_text", "root"])
        let container = try decoder.container(keyedBy: CodingKeys.self)
        schema = try container.decode(String.self, forKey: .schema)
        guard schema == Self.schemaVersion else {
            throw DecodingError.dataCorruptedError(
                forKey: .schema,
                in: container,
                debugDescription: "unsupported panel schema `\(schema)`"
            )
        }
        zone = try container.decode(PanelZone.self, forKey: .zone)
        titleKey = try container.decodeIfPresent(String.self, forKey: .titleKey)
        titleText = try container.decodeIfPresent(String.self, forKey: .titleText)
        root = try container.decode(PanelElement.self, forKey: .root)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(schema, forKey: .schema)
        try container.encode(zone, forKey: .zone)
        try container.encodeIfPresent(titleKey, forKey: .titleKey)
        try container.encodeIfPresent(titleText, forKey: .titleText)
        try container.encode(root, forKey: .root)
    }
}

/// Panel presentation constants (`design/48 §4.2`): three visible control
/// rows in the 320×220 tool-options popover and a host-owned 320×480 More
/// sheet for the rest.
extension PanelNode {
    /// `max_visible = floor((220 − header 32 − padding 16) / row 44) = 3`.
    static let maxVisibleControls = 3
    /// Host-owned More sheet width in points.
    static let moreSheetWidth = 320
    /// Host-owned More sheet height in points.
    static let moreSheetHeight = 480
}

/// Placeholder reason keys produced by the brush panel host
/// (`design/48 §3.7`, `§4.1–§4.2`).
enum PanelPlaceholderKey {
    /// No brush with the selected id is registered.
    static let unknownBrush: I18nKey = "panel.brush.not_found"
    /// A stroke cannot begin because the selected brush is missing.
    static let missingBrush: I18nKey = "panel.missing_brush"
    /// An unknown or ambiguous schema control renders a placeholder.
    static let unknownKind: I18nKey = "panel.unknown_kind"
    /// Schema/panel validation failed.
    static let error: I18nKey = "panel.error"
    /// A revoked capability token unmounted the panel.
    static let revoked: I18nKey = "panel.revoked"
}
