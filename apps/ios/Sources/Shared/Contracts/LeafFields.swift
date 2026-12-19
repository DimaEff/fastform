/// Closed button emphasis vocabulary from `ButtonFields.role`.
enum ButtonRole: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case normal
    case primary
    case danger
}

/// One option of a segmented control; shared by `LeafFields.segmented` and
/// `PanelElement.options` (the schema shapes are identical).
struct SegmentedOption: Equatable, Hashable, Sendable {
    var id: StableID
    var labelKey: I18nKey
    var iconId: IconId?
    var value: SegmentedValue

    init(id: StableID, labelKey: I18nKey, iconId: IconId? = nil, value: SegmentedValue) {
        self.id = id
        self.labelKey = labelKey
        self.iconId = iconId
        self.value = value
    }
}

extension SegmentedOption: Codable {
    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["id", "label_key", "icon_id", "value"])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        id = try container.decode(String.self, forKey: "id")
        labelKey = try container.decode(String.self, forKey: "label_key")
        iconId = try container.decodeIfPresent(String.self, forKey: "icon_id")
        value = try container.decode(SegmentedValue.self, forKey: "value")
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(id, forKey: "id")
        try container.encode(labelKey, forKey: "label_key")
        try container.encodeIfPresent(iconId, forKey: "icon_id")
        try container.encode(value, forKey: "value")
    }
}

/// One menu item of a `LeafFields.menu`; its command is a closed host id.
struct MenuItem: Equatable, Hashable, Sendable {
    var id: StableID
    var labelKey: I18nKey
    var iconId: IconId?
    var command: CommandId
    var destructive: Bool?

    init(
        id: StableID,
        labelKey: I18nKey,
        iconId: IconId? = nil,
        command: CommandId,
        destructive: Bool? = nil
    ) {
        self.id = id
        self.labelKey = labelKey
        self.iconId = iconId
        self.command = command
        self.destructive = destructive
    }
}

extension MenuItem: Codable {
    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["id", "label_key", "icon_id", "command", "destructive"])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        id = try container.decode(String.self, forKey: "id")
        labelKey = try container.decode(String.self, forKey: "label_key")
        iconId = try container.decodeIfPresent(String.self, forKey: "icon_id")
        command = try container.decode(CommandId.self, forKey: "command")
        guard command.isBuiltIn else {
            throw DecodingError.dataCorrupted(
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "menu item commands are closed host ids"
                )
            )
        }
        destructive = try container.decodeIfPresent(Bool.self, forKey: "destructive")
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(id, forKey: "id")
        try container.encode(labelKey, forKey: "label_key")
        try container.encodeIfPresent(iconId, forKey: "icon_id")
        try container.encode(command, forKey: "command")
        try container.encodeIfPresent(destructive, forKey: "destructive")
    }
}

/// Closed per-kind fields of a `Leaf` (`design/48 §3.3`). Never a generic
/// dictionary: each case names the fields of exactly one `LeafKind`.
enum LeafFields: Equatable, Hashable, Sendable {
    case text(textKey: I18nKey?, valueRef: ValueRef?)
    case icon(iconId: IconId, labelKey: I18nKey?)
    case button(labelKey: I18nKey, iconId: IconId?, role: ButtonRole?)
    case toggle(labelKey: I18nKey, valueRef: ValueRef)
    case slider(labelKey: I18nKey, valueRef: ValueRef, min: Double, max: Double, step: Double)
    case colorSwatch(labelKey: I18nKey?, valueRef: ValueRef)
    case segmented(options: [SegmentedOption], valueRef: ValueRef)
    case menu(labelKey: I18nKey, items: [MenuItem])
    case spacer(space: SpaceToken)
    case divider
    case progress(labelKey: I18nKey?, valueRef: ValueRef)
    case canvasSurface(documentRef: DocumentRef, surfaceId: StableID, cameraRef: ValueRef?)
    case poster(resourceRef: ResourceRef?, placeholder: Bool?, mediaType: String?, altKey: I18nKey?)
    case placeholder(reasonKey: I18nKey, detailKey: I18nKey?, iconId: IconId?)
    case imageThumb(documentRef: DocumentRef?, resourceRef: ResourceRef?, altKey: I18nKey?)
    case canvasPreview(previewRef: PreviewRef, previewSize: PreviewSizeToken)

    /// The `LeafKind` this case belongs to.
    var kind: LeafKind {
        switch self {
        case .text: .text
        case .icon: .icon
        case .button: .button
        case .toggle: .toggle
        case .slider: .slider
        case .colorSwatch: .colorSwatch
        case .segmented: .segmented
        case .menu: .menu
        case .spacer: .spacer
        case .divider: .divider
        case .progress: .progress
        case .canvasSurface: .canvasSurface
        case .poster: .poster
        case .placeholder: .placeholder
        case .imageThumb: .imageThumb
        case .canvasPreview: .canvasPreview
        }
    }
}

extension LeafFields {
    private static func fieldError(_ message: String) -> DecodingError {
        DecodingError.dataCorrupted(
            DecodingError.Context(codingPath: [], debugDescription: message)
        )
    }

    private static func requireKeys(
        _ keys: Set<String>,
        kind: LeafKind,
        allowed: Set<String>,
        required: [String] = []
    ) throws {
        let unknown = keys.subtracting(allowed)
        if !unknown.isEmpty {
            throw fieldError(
                "fields \(unknown.sorted()) are not valid for leaf kind `\(kind.rawValue)`"
            )
        }
        for key in required where !keys.contains(key) {
            throw fieldError("leaf kind `\(kind.rawValue)` requires field `\(key)`")
        }
    }

    /// Decodes the kind-specific `fields` object with strict key checking.
    static func decode(
        kind: LeafKind,
        from container: KeyedDecodingContainer<DynamicCodingKey>
    ) throws -> LeafFields {
        let keys = Set(container.allKeys.map(\.stringValue))
        switch kind {
        case .text:
            try requireKeys(keys, kind: kind, allowed: ["text_key", "value_ref"])
            let textKey = try container.decodeIfPresent(String.self, forKey: "text_key")
            let valueRef = try container.decodeIfPresent(String.self, forKey: "value_ref")
            guard textKey != nil || valueRef != nil else {
                throw fieldError("leaf kind `text` requires `text_key` or `value_ref`")
            }
            return .text(textKey: textKey, valueRef: valueRef)
        case .icon:
            try requireKeys(keys, kind: kind, allowed: ["icon_id", "label_key"], required: ["icon_id"])
            return .icon(
                iconId: try container.decode(String.self, forKey: "icon_id"),
                labelKey: try container.decodeIfPresent(String.self, forKey: "label_key")
            )
        case .button:
            try requireKeys(keys, kind: kind, allowed: ["label_key", "icon_id", "role"], required: ["label_key"])
            return .button(
                labelKey: try container.decode(String.self, forKey: "label_key"),
                iconId: try container.decodeIfPresent(String.self, forKey: "icon_id"),
                role: try container.decodeIfPresent(ButtonRole.self, forKey: "role")
            )
        case .toggle:
            try requireKeys(
                keys, kind: kind, allowed: ["label_key", "value_ref"], required: ["label_key", "value_ref"]
            )
            return .toggle(
                labelKey: try container.decode(String.self, forKey: "label_key"),
                valueRef: try container.decode(String.self, forKey: "value_ref")
            )
        case .slider:
            try requireKeys(
                keys, kind: kind,
                allowed: ["label_key", "value_ref", "min", "max", "step"],
                required: ["label_key", "value_ref", "min", "max", "step"]
            )
            let minValue = try container.decode(Double.self, forKey: "min")
            let maxValue = try container.decode(Double.self, forKey: "max")
            let step = try container.decode(Double.self, forKey: "step")
            guard step > 0 else {
                throw fieldError("leaf kind `slider` requires `step` > 0")
            }
            return .slider(
                labelKey: try container.decode(String.self, forKey: "label_key"),
                valueRef: try container.decode(String.self, forKey: "value_ref"),
                min: minValue,
                max: maxValue,
                step: step
            )
        case .colorSwatch:
            try requireKeys(keys, kind: kind, allowed: ["label_key", "value_ref"], required: ["value_ref"])
            return .colorSwatch(
                labelKey: try container.decodeIfPresent(String.self, forKey: "label_key"),
                valueRef: try container.decode(String.self, forKey: "value_ref")
            )
        case .segmented:
            try requireKeys(
                keys, kind: kind, allowed: ["options", "value_ref"], required: ["options", "value_ref"]
            )
            let options = try container.decode([SegmentedOption].self, forKey: "options")
            guard !options.isEmpty else {
                throw fieldError("leaf kind `segmented` requires at least one option")
            }
            return .segmented(
                options: options,
                valueRef: try container.decode(String.self, forKey: "value_ref")
            )
        case .menu:
            try requireKeys(keys, kind: kind, allowed: ["label_key", "items"], required: ["label_key", "items"])
            let items = try container.decode([MenuItem].self, forKey: "items")
            guard !items.isEmpty else {
                throw fieldError("leaf kind `menu` requires at least one item")
            }
            return .menu(
                labelKey: try container.decode(String.self, forKey: "label_key"),
                items: items
            )
        case .spacer:
            try requireKeys(keys, kind: kind, allowed: ["space"], required: ["space"])
            return .spacer(space: try container.decode(SpaceToken.self, forKey: "space"))
        case .divider:
            try requireKeys(keys, kind: kind, allowed: [])
            return .divider
        case .progress:
            try requireKeys(keys, kind: kind, allowed: ["label_key", "value_ref"], required: ["value_ref"])
            return .progress(
                labelKey: try container.decodeIfPresent(String.self, forKey: "label_key"),
                valueRef: try container.decode(String.self, forKey: "value_ref")
            )
        case .canvasSurface:
            try requireKeys(
                keys, kind: kind,
                allowed: ["document_ref", "surface_id", "camera_ref"],
                required: ["document_ref", "surface_id"]
            )
            return .canvasSurface(
                documentRef: try container.decode(String.self, forKey: "document_ref"),
                surfaceId: try container.decode(String.self, forKey: "surface_id"),
                cameraRef: try container.decodeIfPresent(String.self, forKey: "camera_ref")
            )
        case .poster:
            try requireKeys(
                keys, kind: kind,
                allowed: ["resource_ref", "placeholder", "media_type", "alt_key"]
            )
            let resourceRef = try container.decodeIfPresent(String.self, forKey: "resource_ref")
            let placeholder = try container.decodeIfPresent(Bool.self, forKey: "placeholder")
            guard resourceRef != nil || placeholder != nil else {
                throw fieldError("leaf kind `poster` requires `resource_ref` or `placeholder`")
            }
            return .poster(
                resourceRef: resourceRef,
                placeholder: placeholder,
                mediaType: try container.decodeIfPresent(String.self, forKey: "media_type"),
                altKey: try container.decodeIfPresent(String.self, forKey: "alt_key")
            )
        case .placeholder:
            try requireKeys(keys, kind: kind, allowed: ["reason_key", "detail_key", "icon_id"], required: ["reason_key"])
            return .placeholder(
                reasonKey: try container.decode(String.self, forKey: "reason_key"),
                detailKey: try container.decodeIfPresent(String.self, forKey: "detail_key"),
                iconId: try container.decodeIfPresent(String.self, forKey: "icon_id")
            )
        case .imageThumb:
            try requireKeys(keys, kind: kind, allowed: ["document_ref", "resource_ref", "alt_key"])
            let documentRef = try container.decodeIfPresent(String.self, forKey: "document_ref")
            let resourceRef = try container.decodeIfPresent(String.self, forKey: "resource_ref")
            guard documentRef != nil || resourceRef != nil else {
                throw fieldError("leaf kind `image-thumb` requires `document_ref` or `resource_ref`")
            }
            return .imageThumb(
                documentRef: documentRef,
                resourceRef: resourceRef,
                altKey: try container.decodeIfPresent(String.self, forKey: "alt_key")
            )
        case .canvasPreview:
            try requireKeys(
                keys, kind: kind,
                allowed: ["preview_ref", "preview_size"],
                required: ["preview_ref", "preview_size"]
            )
            return .canvasPreview(
                previewRef: try container.decode(String.self, forKey: "preview_ref"),
                previewSize: try container.decode(PreviewSizeToken.self, forKey: "preview_size")
            )
        }
    }

    /// Encodes the inline `fields` object of a `Leaf`.
    func encodeFields(to container: inout KeyedEncodingContainer<DynamicCodingKey>) throws {
        switch self {
        case .text(let textKey, let valueRef):
            try container.encodeIfPresent(textKey, forKey: "text_key")
            try container.encodeIfPresent(valueRef, forKey: "value_ref")
        case .icon(let iconId, let labelKey):
            try container.encode(iconId, forKey: "icon_id")
            try container.encodeIfPresent(labelKey, forKey: "label_key")
        case .button(let labelKey, let iconId, let role):
            try container.encode(labelKey, forKey: "label_key")
            try container.encodeIfPresent(iconId, forKey: "icon_id")
            try container.encodeIfPresent(role, forKey: "role")
        case .toggle(let labelKey, let valueRef):
            try container.encode(labelKey, forKey: "label_key")
            try container.encode(valueRef, forKey: "value_ref")
        case .slider(let labelKey, let valueRef, let minValue, let maxValue, let step):
            try container.encode(labelKey, forKey: "label_key")
            try container.encode(valueRef, forKey: "value_ref")
            try container.encode(minValue, forKey: "min")
            try container.encode(maxValue, forKey: "max")
            try container.encode(step, forKey: "step")
        case .colorSwatch(let labelKey, let valueRef):
            try container.encodeIfPresent(labelKey, forKey: "label_key")
            try container.encode(valueRef, forKey: "value_ref")
        case .segmented(let options, let valueRef):
            try container.encode(options, forKey: "options")
            try container.encode(valueRef, forKey: "value_ref")
        case .menu(let labelKey, let items):
            try container.encode(labelKey, forKey: "label_key")
            try container.encode(items, forKey: "items")
        case .spacer(let space):
            try container.encode(space, forKey: "space")
        case .divider:
            break
        case .progress(let labelKey, let valueRef):
            try container.encodeIfPresent(labelKey, forKey: "label_key")
            try container.encode(valueRef, forKey: "value_ref")
        case .canvasSurface(let documentRef, let surfaceId, let cameraRef):
            try container.encode(documentRef, forKey: "document_ref")
            try container.encode(surfaceId, forKey: "surface_id")
            try container.encodeIfPresent(cameraRef, forKey: "camera_ref")
        case .poster(let resourceRef, let placeholder, let mediaType, let altKey):
            try container.encodeIfPresent(resourceRef, forKey: "resource_ref")
            try container.encodeIfPresent(placeholder, forKey: "placeholder")
            try container.encodeIfPresent(mediaType, forKey: "media_type")
            try container.encodeIfPresent(altKey, forKey: "alt_key")
        case .placeholder(let reasonKey, let detailKey, let iconId):
            try container.encode(reasonKey, forKey: "reason_key")
            try container.encodeIfPresent(detailKey, forKey: "detail_key")
            try container.encodeIfPresent(iconId, forKey: "icon_id")
        case .imageThumb(let documentRef, let resourceRef, let altKey):
            try container.encodeIfPresent(documentRef, forKey: "document_ref")
            try container.encodeIfPresent(resourceRef, forKey: "resource_ref")
            try container.encodeIfPresent(altKey, forKey: "alt_key")
        case .canvasPreview(let previewRef, let previewSize):
            try container.encode(previewRef, forKey: "preview_ref")
            try container.encode(previewSize, forKey: "preview_size")
        }
    }
}

extension LeafFields: Codable {
    private enum EnvelopeKeys: String, CodingKey {
        case kind
        case fields
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: EnvelopeKeys.self)
        let kind = try container.decode(LeafKind.self, forKey: .kind)
        let fields = try container.nestedContainer(keyedBy: DynamicCodingKey.self, forKey: .fields)
        self = try Self.decode(kind: kind, from: fields)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: EnvelopeKeys.self)
        try container.encode(kind, forKey: .kind)
        var fields = container.nestedContainer(keyedBy: DynamicCodingKey.self, forKey: .fields)
        try encodeFields(to: &fields)
    }
}
