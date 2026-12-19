import Foundation

/// State of the brush panel store; any failure yields a placeholder instead
/// of a partial panel (`design/48 §3.7`, `§4.2`).
enum PanelStoreState: Equatable, Sendable {
    case ready
    case placeholder(reasonKey: I18nKey)
}

/// One normalized control plus the metadata the binding needs to route a
/// declarative event into the typed parameter builder.
struct PanelControl: Equatable, Sendable {
    var element: PanelElement
    /// The original property key from the brush `params_schema`, if the
    /// control came from the schema.
    var fieldKey: String?
    /// `x-fastform-advanced: true` always moves to the host More sheet.
    var isAdvanced: Bool
    /// The capability bit for host-owned common controls; nil for schema
    /// controls.
    var capability: BrushCapabilities?

    init(
        element: PanelElement,
        fieldKey: String? = nil,
        isAdvanced: Bool = false,
        capability: BrushCapabilities? = nil
    ) {
        self.element = element
        self.fieldKey = fieldKey
        self.isAdvanced = isAdvanced
        self.capability = capability
    }
}

/// The complete normalized panel plus flat control metadata.
struct NormalizedBrushPanel: Equatable, Sendable {
    var panel: PanelNode
    var controls: [PanelControl]
}

/// Failures that turn a brush panel into a host placeholder (`design/48 §4.2`).
enum PanelNormalizationError: Error, Equatable, CustomStringConvertible {
    case malformedSchema
    case pixelHeightForbidden
    case invalidPreviewSize(String)
    case validationFailed

    var description: String {
        switch self {
        case .malformedSchema:
            "brush params_schema is not a JSON Schema object with properties"
        case .pixelHeightForbidden:
            "panel schema must not declare a pixel `height`"
        case .invalidPreviewSize(let value):
            "canvas-preview size must be a preview.size token, got `\(value)`"
        case .validationFailed:
            "normalized panel failed PanelNode validation"
        }
    }
}

/// Normalizes a brush's JSON Schema into the `PanelNode` subset
/// (`design/48 §3.9`, `§4.2`).
///
/// Common `size`/`opacity`/`color` controls are host-owned and ordered from
/// `capabilities`; schema controls follow by `x-fastform-order` then
/// declaration order. Unknown or ambiguous shapes become placeholder
/// elements; pixel `height` is rejected. No property name is hardcoded.
enum BrushPanelNormalizer {
    static let commonSizeRange: ClosedRange<Double> = 1...64
    static let commonOpacityRange: ClosedRange<Double> = 0...1
    static let defaultNumericStep = 0.01

    static func normalize(metadata: BrushMetadata) throws -> NormalizedBrushPanel {
        guard let text = String(bytes: metadata.paramsSchema, encoding: .utf8) else {
            throw PanelNormalizationError.malformedSchema
        }
        let root: OrderedJSON.Value
        do {
            root = try OrderedJSON.parse(text)
        } catch {
            throw PanelNormalizationError.malformedSchema
        }
        guard let rootEntries = root.objectEntries else {
            throw PanelNormalizationError.malformedSchema
        }
        if root.containsKeyDeep("height") {
            throw PanelNormalizationError.pixelHeightForbidden
        }
        guard let properties = root.first("properties")?.objectEntries else {
            throw PanelNormalizationError.malformedSchema
        }

        var controls: [PanelControl] = commonControls(metadata)

        struct RawExtra {
            var control: PanelControl
            var order: Int?
            var declaration: Int
        }
        var extras: [RawExtra] = []
        for (declaration, entry) in properties.enumerated() {
            let key = entry.0
            let path = [sanitizeSegment(key)]
            guard let normalized = try normalizeProperty(
                key: key,
                path: path,
                value: entry.1,
                metadata: metadata
            ) else {
                continue
            }
            extras.append(
                RawExtra(
                    control: normalized.control,
                    order: normalized.order,
                    declaration: declaration
                )
            )
        }
        extras.sort { lhs, rhs in
            let leftOrder = lhs.order ?? Int.max
            let rightOrder = rhs.order ?? Int.max
            if leftOrder != rightOrder { return leftOrder < rightOrder }
            return lhs.declaration < rhs.declaration
        }
        controls.append(contentsOf: extras.map(\.control))

        let rootElement = PanelElement(
            kind: .column,
            id: "panel.root",
            gap: .space2,
            children: controls.map(\.element)
        )
        let panel = PanelNode(
            zone: .toolOptions,
            titleKey: "panel.brush.title",
            root: rootElement
        )
        try validate(panel)
        return NormalizedBrushPanel(panel: panel, controls: controls)
    }

    // MARK: - Common capability controls

    private static func commonControls(_ metadata: BrushMetadata) -> [PanelControl] {
        var controls: [PanelControl] = []
        if metadata.capabilities.contains(.size) {
            controls.append(PanelControl(
                element: PanelElement(
                    kind: .slider,
                    id: "panel.brush.size",
                    labelKey: "panel.brush.size",
                    valueRef: "panel.brush.size",
                    min: commonSizeRange.lowerBound,
                    max: commonSizeRange.upperBound,
                    step: 1
                ),
                capability: .size
            ))
        }
        if metadata.capabilities.contains(.opacity) {
            controls.append(PanelControl(
                element: PanelElement(
                    kind: .slider,
                    id: "panel.brush.opacity",
                    labelKey: "panel.brush.opacity",
                    valueRef: "panel.brush.opacity",
                    min: commonOpacityRange.lowerBound,
                    max: commonOpacityRange.upperBound,
                    step: defaultNumericStep
                ),
                capability: .opacity
            ))
        }
        if metadata.capabilities.contains(.color) {
            controls.append(PanelControl(
                element: PanelElement(
                    kind: .colorSwatch,
                    id: "panel.brush.color",
                    labelKey: "panel.brush.color",
                    valueRef: "panel.brush.color"
                ),
                capability: .color
            ))
        }
        return controls
    }

    // MARK: - Schema properties

    private struct NormalizedProperty {
        var control: PanelControl
        var order: Int?
        var advanced: Bool
    }

    private static func normalizeProperty(
        key: String,
        path: [String],
        value: OrderedJSON.Value,
        metadata: BrushMetadata
    ) throws -> NormalizedProperty? {
        guard let entries = value.objectEntries else {
            return placeholderProperty(key: key, path: path, metadata: metadata)
        }
        let control = value.first("x-fastform-control")?.stringValue
        // Capability markers are deduplicated by capability, never by name:
        // the host common control wins and an unsupported capability stays
        // hidden.
        if let control, ["size", "opacity", "color"].contains(control) {
            return nil
        }

        let advanced = value.first("x-fastform-advanced")?.boolValue ?? false
        let order = value.first("x-fastform-order")?.intValue
        let nodeID = elementID(path)
        let labelKey = labelKey(path)
        let labelText = metadata.isBundled ? nil : fallbackText(for: value, key: key)
        let bundledLabel = metadata.isBundled ? labelKey : nil
        let valueRef = elementID(path)

        if let control {
            guard control == "canvas-preview" else {
                return placeholderProperty(key: key, path: path, metadata: metadata)
            }
            let sizeToken: PreviewSizeToken
            if let defaultValue = value.first("default") {
                switch defaultValue {
                case .string(let text):
                    guard let token = PreviewSizeToken(rawValue: text) else {
                        throw PanelNormalizationError.invalidPreviewSize(text)
                    }
                    sizeToken = token
                case .number:
                    throw PanelNormalizationError.invalidPreviewSize("numeric")
                default:
                    throw PanelNormalizationError.invalidPreviewSize("invalid")
                }
            } else {
                sizeToken = .m
            }
            let element = PanelElement(
                kind: .canvasPreview,
                id: nodeID,
                labelKey: bundledLabel,
                labelText: labelText,
                previewRef: "selection",
                previewSize: sizeToken
            )
            return NormalizedProperty(
                control: PanelControl(element: element, fieldKey: key, isAdvanced: advanced),
                order: order,
                advanced: advanced
            )
        }

        let type = value.first("type")?.stringValue
        let element: PanelElement
        switch type {
        case "object":
            guard let properties = value.first("properties")?.objectEntries else {
                return placeholderProperty(key: key, path: path, metadata: metadata, advanced: advanced, order: order)
            }
            let children = try normalizeNestedProperties(
                properties,
                parentPath: path,
                metadata: metadata
            )
            element = PanelElement(
                kind: .column,
                id: nodeID,
                labelKey: bundledLabel,
                labelText: labelText,
                valueRef: valueRef,
                children: children
            )
        case "boolean":
            element = PanelElement(
                kind: .toggle,
                id: nodeID,
                labelKey: bundledLabel,
                labelText: labelText,
                valueRef: valueRef
            )
        case "number", "integer":
            if let enumValues = enumValues(in: value) {
                element = try enumElement(
                    values: enumValues,
                    path: path,
                    nodeID: nodeID,
                    bundledLabel: bundledLabel,
                    labelText: labelText,
                    valueRef: valueRef,
                    isInteger: type == "integer"
                )
            } else {
                guard let lower = numericBound(in: value, keys: ["minimum", "exclusiveMinimum"]),
                      let upper = numericBound(in: value, keys: ["maximum", "exclusiveMaximum"]),
                      lower.isFinite, upper.isFinite, upper > lower
                else {
                    return placeholderProperty(key: key, path: path, metadata: metadata, advanced: advanced, order: order)
                }
                let step: Double
                if let multiple = value.first("multipleOf")?.doubleValue, multiple > 0 {
                    step = multiple
                } else if let explicit = value.first("x-fastform-step")?.doubleValue, explicit > 0 {
                    step = explicit
                } else {
                    step = type == "integer" ? 1 : defaultNumericStep
                }
                element = PanelElement(
                    kind: .slider,
                    id: nodeID,
                    labelKey: bundledLabel,
                    labelText: labelText,
                    valueRef: valueRef,
                    min: lower,
                    max: upper,
                    step: step
                )
            }
        case "string":
            if value.first("format")?.stringValue == "color" {
                element = PanelElement(
                    kind: .colorSwatch,
                    id: nodeID,
                    labelKey: bundledLabel,
                    labelText: labelText,
                    valueRef: valueRef
                )
            } else if let enumValues = enumValues(in: value) {
                element = try enumElement(
                    values: enumValues,
                    path: path,
                    nodeID: nodeID,
                    bundledLabel: bundledLabel,
                    labelText: labelText,
                    valueRef: valueRef,
                    isInteger: false
                )
            } else {
                return placeholderProperty(key: key, path: path, metadata: metadata, advanced: advanced, order: order)
            }
        case "array":
            guard let itemType = value.first("items")?.first("type")?.stringValue,
                  ["string", "number", "integer", "boolean"].contains(itemType),
                  let defaults = value.first("default")?.arrayValues,
                  (1...8).contains(defaults.count)
            else {
                return placeholderProperty(key: key, path: path, metadata: metadata, advanced: advanced, order: order)
            }
            let options = defaults.enumerated().compactMap { index, entry -> SegmentedOption? in
                guard let scalar = segmentedValue(entry) else { return nil }
                let token = optionToken(scalar, index: index)
                return SegmentedOption(
                    id: "\(nodeID).\(token)",
                    labelKey: "\(labelKey).\(token)",
                    value: scalar
                )
            }
            guard options.count == defaults.count else {
                return placeholderProperty(key: key, path: path, metadata: metadata, advanced: advanced, order: order)
            }
            element = PanelElement(
                kind: .row,
                id: nodeID,
                labelKey: bundledLabel,
                labelText: labelText,
                valueRef: valueRef,
                options: options
            )
        default:
            if type == nil, value.first("properties") != nil {
                let children = try normalizeNestedProperties(
                    value.first("properties")?.objectEntries ?? [],
                    parentPath: path,
                    metadata: metadata
                )
                element = PanelElement(
                    kind: .column,
                    id: nodeID,
                    labelKey: bundledLabel,
                    labelText: labelText,
                    valueRef: valueRef,
                    children: children
                )
            } else {
                return placeholderProperty(key: key, path: path, metadata: metadata, advanced: advanced, order: order)
            }
        }
        return NormalizedProperty(
            control: PanelControl(element: element, fieldKey: key, isAdvanced: advanced),
            order: order,
            advanced: advanced
        )
    }

    private static func normalizeNestedProperties(
        _ entries: [(String, OrderedJSON.Value)],
        parentPath: [String],
        metadata: BrushMetadata
    ) throws -> [PanelElement] {
        struct Nested {
            var element: PanelElement
            var order: Int?
            var declaration: Int
        }
        var nested: [Nested] = []
        for (declaration, entry) in entries.enumerated() {
            let path = parentPath + [sanitizeSegment(entry.0)]
            guard let normalized = try normalizeProperty(
                key: entry.0,
                path: path,
                value: entry.1,
                metadata: metadata
            ) else {
                continue
            }
            nested.append(
                Nested(
                    element: normalized.control.element,
                    order: normalized.order,
                    declaration: declaration
                )
            )
        }
        nested.sort { lhs, rhs in
            let leftOrder = lhs.order ?? Int.max
            let rightOrder = rhs.order ?? Int.max
            if leftOrder != rightOrder { return leftOrder < rightOrder }
            return lhs.declaration < rhs.declaration
        }
        return nested.map(\.element)
    }

    private static func enumElement(
        values: [SegmentedValue],
        path: [String],
        nodeID: String,
        bundledLabel: I18nKey?,
        labelText: String?,
        valueRef: ValueRef,
        isInteger: Bool
    ) throws -> PanelElement {
        let baseLabel = labelKey(path)
        if values.count <= 4 {
            let options = values.enumerated().map { index, value -> SegmentedOption in
                let token = optionToken(value, index: index)
                return SegmentedOption(
                    id: "\(nodeID).\(token)",
                    labelKey: "\(baseLabel).\(token)",
                    value: normalizedEnumValue(value, isInteger: isInteger)
                )
            }
            return PanelElement(
                kind: .segmented,
                id: nodeID,
                labelKey: bundledLabel,
                labelText: labelText,
                valueRef: valueRef,
                options: options
            )
        }
        let items = values.enumerated().map { index, value -> PanelMenuItem in
            let token = optionToken(value, index: index)
            return PanelMenuItem(
                id: "\(nodeID).\(token)",
                labelKey: "\(baseLabel).\(token)"
            )
        }
        return PanelElement(
            kind: .menu,
            id: nodeID,
            labelKey: bundledLabel,
            labelText: labelText,
            valueRef: valueRef,
            items: items
        )
    }

    private static func placeholderProperty(
        key: String,
        path: [String],
        metadata: BrushMetadata,
        advanced: Bool = false,
        order: Int? = nil
    ) -> NormalizedProperty {
        let nodeID = elementID(path)
        let labelKey = labelKey(path)
        let labelText = metadata.isBundled ? nil : sanitizeText(key)
        let element = PanelElement(
            kind: .placeholder,
            id: nodeID,
            labelKey: metadata.isBundled ? labelKey : nil,
            labelText: labelText,
            reasonKey: PanelPlaceholderKey.unknownKind
        )
        return NormalizedProperty(
            control: PanelControl(element: element, fieldKey: key, isAdvanced: advanced),
            order: order,
            advanced: advanced
        )
    }

    // MARK: - Value helpers

    private static func numericBound(in value: OrderedJSON.Value, keys: [String]) -> Double? {
        for key in keys {
            if let number = value.first(key)?.doubleValue {
                return number
            }
        }
        return nil
    }

    private static func enumValues(in value: OrderedJSON.Value) -> [SegmentedValue]? {
        guard let entries = value.first("enum")?.arrayValues, !entries.isEmpty else {
            return nil
        }
        var result: [SegmentedValue] = []
        for entry in entries {
            guard let scalar = segmentedValue(entry) else { return nil }
            result.append(scalar)
        }
        return result
    }

    private static func segmentedValue(_ value: OrderedJSON.Value) -> SegmentedValue? {
        switch value {
        case .string(let text):
            return .string(text)
        case .number(let number):
            if number.isFinite, number == number.rounded(),
               number >= Double(Int.min), number < Double(Int.max)
            {
                return .integer(Int(number))
            }
            return number.isFinite ? .number(number) : nil
        case .bool(let flag):
            return .boolean(flag)
        default:
            return nil
        }
    }

    private static func normalizedEnumValue(
        _ value: SegmentedValue,
        isInteger: Bool
    ) -> SegmentedValue {
        if isInteger, case .number(let number) = value,
           number.isFinite, number == number.rounded()
        {
            return .integer(Int(number))
        }
        return value
    }

    private static func optionToken(_ value: SegmentedValue, index: Int) -> String {
        switch value {
        case .string(let text):
            let token = sanitizeSegment(text)
            return token.isEmpty ? "v\(index)" : token
        case .integer(let number):
            return String(number)
        case .number(let number):
            return sanitizeSegment(String(number))
        case .boolean(let flag):
            return flag ? "true" : "false"
        }
    }

    private static func fallbackText(for value: OrderedJSON.Value, key: String) -> String {
        if let title = value.first("title")?.stringValue, !title.isEmpty {
            return sanitizeText(title)
        }
        return sanitizeText(key)
    }

    private static func sanitizeText(_ text: String) -> String {
        var scalars: [Unicode.Scalar] = []
        for scalar in text.unicodeScalars {
            if scalar.value < 0x20 || scalar.value == 0x7F { continue }
            // Bidi overrides and isolates.
            if (0x202A...0x202E).contains(scalar.value)
                || (0x2066...0x2069).contains(scalar.value)
                || scalar.value == 0x200E || scalar.value == 0x200F
            {
                continue
            }
            // No HTML/code in a label.
            if scalar == "<" || scalar == ">" { continue }
            scalars.append(scalar)
        }
        let cleaned = String(String.UnicodeScalarView(scalars)).trimmingCharacters(in: .whitespaces)
        let fallback = cleaned.isEmpty ? "field" : cleaned
        return String(fallback.prefix(64))
    }

    private static func sanitizeSegment(_ raw: String) -> String {
        var result = ""
        for scalar in raw.lowercased().unicodeScalars {
            if scalar.isASCII {
                let value = scalar.value
                let isLetter = (0x61...0x7A).contains(value)
                let isDigit = (0x30...0x39).contains(value)
                if isLetter || isDigit || scalar == "_" || scalar == "-" || scalar == "." {
                    result.unicodeScalars.append(scalar)
                } else {
                    result.append("_")
                }
            } else {
                result.append("_")
            }
        }
        let trimmed = result.trimmingCharacters(in: CharacterSet(charactersIn: "."))
        return trimmed.isEmpty ? "field" : trimmed
    }

    private static func pathString(_ path: [String]) -> String {
        path.joined(separator: ".")
    }

    private static func elementID(_ path: [String]) -> StableID {
        "panel.brush.\(pathString(path))"
    }

    private static func labelKey(_ path: [String]) -> I18nKey {
        "panel.brush.\(pathString(path))"
    }

    private static func validate(_ panel: PanelNode) throws {
        let probe = UiNode(
            id: "panel.normalized.probe",
            slot: .pluginPanelToolOptions,
            content: .pluginPanel(
                zone: .toolOptions,
                pluginInstance: "p1",
                panel: panel
            )
        )
        do {
            try UiNodeValidator.validate(probe)
        } catch {
            throw PanelNormalizationError.validationFailed
        }
    }
}

/// Owns the selected brush's normalized panel and its `ff_brush_*` metadata
/// (`plan/59` Task 17, `design/48 §4.1`).
final class PanelStore {
    let catalog: BrushCatalogSource

    private(set) var identifier: BrushIdentifier?
    private(set) var metadata: BrushMetadata?
    private(set) var normalized: NormalizedBrushPanel?
    private(set) var selectedBrushId: String?
    private(set) var state: PanelStoreState = .placeholder(reasonKey: PanelPlaceholderKey.unknownBrush)
    private(set) var placeholderReasonKey: I18nKey? = PanelPlaceholderKey.unknownBrush

    init(catalog: BrushCatalogSource, brushId: String? = nil) {
        self.catalog = catalog
        select(brushId)
    }

    /// Selects a brush by plugin id, or the first registered brush when
    /// `brushId` is nil. Unknown ids and rejected schemas reset to a
    /// placeholder panel.
    func select(_ brushId: String?) {
        identifier = nil
        metadata = nil
        normalized = nil
        selectedBrushId = nil
        do {
            let identifiers = try catalog.listBrushes()
            let chosen: BrushIdentifier?
            if let brushId {
                chosen = identifiers.first { $0.id == brushId }
            } else {
                chosen = identifiers.first
            }
            guard let chosen else {
                setPlaceholder(PanelPlaceholderKey.unknownBrush)
                return
            }
            guard let metadata = try catalog.metadata(for: chosen) else {
                setPlaceholder(PanelPlaceholderKey.unknownBrush)
                return
            }
            let normalized = try BrushPanelNormalizer.normalize(metadata: metadata)
            self.identifier = chosen
            self.metadata = metadata
            self.normalized = normalized
            self.selectedBrushId = chosen.id
            self.state = .ready
            self.placeholderReasonKey = nil
        } catch let error as PanelNormalizationError {
            _ = error
            setPlaceholder(PanelPlaceholderKey.error)
        } catch {
            setPlaceholder(PanelPlaceholderKey.error)
        }
    }

    /// The full normalized panel (all controls before the host split), or the
    /// placeholder panel when the brush cannot be mounted.
    var panel: PanelNode {
        if let normalized {
            return normalized.panel
        }
        return Self.placeholderPanel(reasonKey: placeholderReasonKey ?? PanelPlaceholderKey.error)
    }

    var controls: [PanelControl] {
        normalized?.controls ?? []
    }

    /// Finds the control owning `nodeId`; menu/option item ids resolve to
    /// their parent control.
    func control(nodeId: StableID) -> PanelControl? {
        let controls = self.controls
        if let direct = controls.first(where: { $0.element.id == nodeId }) {
            return direct
        }
        for control in controls {
            if let options = control.element.options, options.contains(where: { $0.id == nodeId }) {
                return control
            }
            if let items = control.element.items, items.contains(where: { $0.id == nodeId }) {
                return control
            }
            if let children = control.element.children,
               containsElement(nodeId, in: children)
            {
                return control
            }
        }
        return nil
    }

    private func containsElement(_ nodeId: StableID, in elements: [PanelElement]) -> Bool {
        for element in elements {
            if element.id == nodeId { return true }
            if let options = element.options, options.contains(where: { $0.id == nodeId }) {
                return true
            }
            if let items = element.items, items.contains(where: { $0.id == nodeId }) {
                return true
            }
            if let children = element.children, containsElement(nodeId, in: children) {
                return true
            }
        }
        return false
    }

    private func setPlaceholder(_ reasonKey: I18nKey) {
        identifier = nil
        metadata = nil
        normalized = nil
        selectedBrushId = nil
        state = .placeholder(reasonKey: reasonKey)
        placeholderReasonKey = reasonKey
    }

    static func placeholderPanel(reasonKey: I18nKey, zone: PanelZone = .toolOptions) -> PanelNode {
        PanelNode(
            zone: zone,
            root: PanelElement(
                kind: .placeholder,
                id: "panel.placeholder",
                reasonKey: reasonKey
            )
        )
    }
}

// MARK: - Ordered JSON parser

/// Minimal JSON parser that preserves object key declaration order, which
/// `JSONSerialization` does not guarantee for schema properties.
enum OrderedJSON {
    indirect enum Value {
        case object([(String, Value)])
        case array([Value])
        case string(String)
        case number(Double)
        case bool(Bool)
        case null

        var objectEntries: [(String, Value)]? {
            if case .object(let entries) = self { return entries }
            return nil
        }

        var arrayValues: [Value]? {
            if case .array(let values) = self { return values }
            return nil
        }

        var stringValue: String? {
            if case .string(let value) = self { return value }
            return nil
        }

        var doubleValue: Double? {
            if case .number(let value) = self { return value }
            return nil
        }

        var intValue: Int? {
            guard let value = doubleValue, value.isFinite, value == value.rounded(),
                  value >= Double(Int.min), value < Double(Int.max)
            else { return nil }
            return Int(value)
        }

        var boolValue: Bool? {
            if case .bool(let value) = self { return value }
            return nil
        }

        func first(_ key: String) -> Value? {
            objectEntries?.first { $0.0 == key }?.1
        }

        func containsKeyDeep(_ key: String) -> Bool {
            switch self {
            case .object(let entries):
                return entries.contains { $0.0 == key || $0.1.containsKeyDeep(key) }
            case .array(let values):
                return values.contains { $0.containsKeyDeep(key) }
            case .string, .number, .bool, .null:
                return false
            }
        }
    }

    struct ParseError: Error {}

    static func parse(_ text: String) throws -> Value {
        var parser = Parser(text)
        return try parser.parse()
    }

    private struct Parser {
        private let scalars: [Unicode.Scalar]
        private var index = 0

        init(_ text: String) {
            scalars = Array(text.unicodeScalars)
        }

        mutating func parse() throws -> Value {
            skipWhitespace()
            let value = try parseValue()
            skipWhitespace()
            guard index == scalars.count else { throw ParseError() }
            return value
        }

        private mutating func skipWhitespace() {
            while index < scalars.count {
                let scalar = scalars[index]
                if scalar == " " || scalar == "\n" || scalar == "\r" || scalar == "\t" {
                    index += 1
                } else {
                    break
                }
            }
        }

        private mutating func parseValue() throws -> Value {
            skipWhitespace()
            guard index < scalars.count else { throw ParseError() }
            let scalar = scalars[index]
            switch scalar {
            case "{":
                return try parseObject()
            case "[":
                return try parseArray()
            case "\"":
                return .string(try parseString())
            case "t":
                try expect("true")
                return .bool(true)
            case "f":
                try expect("false")
                return .bool(false)
            case "n":
                try expect("null")
                return .null
            default:
                return .number(try parseNumber())
            }
        }

        private mutating func expect(_ literal: String) throws {
            for expected in literal.unicodeScalars {
                guard index < scalars.count, scalars[index] == expected else {
                    throw ParseError()
                }
                index += 1
            }
        }

        private mutating func parseObject() throws -> Value {
            index += 1
            skipWhitespace()
            var entries: [(String, Value)] = []
            if index < scalars.count, scalars[index] == "}" {
                index += 1
                return .object(entries)
            }
            while true {
                skipWhitespace()
                guard index < scalars.count, scalars[index] == "\"" else { throw ParseError() }
                let key = try parseString()
                skipWhitespace()
                guard index < scalars.count, scalars[index] == ":" else { throw ParseError() }
                index += 1
                let value = try parseValue()
                entries.append((key, value))
                skipWhitespace()
                guard index < scalars.count else { throw ParseError() }
                if scalars[index] == "," {
                    index += 1
                    continue
                }
                if scalars[index] == "}" {
                    index += 1
                    return .object(entries)
                }
                throw ParseError()
            }
        }

        private mutating func parseArray() throws -> Value {
            index += 1
            skipWhitespace()
            var values: [Value] = []
            if index < scalars.count, scalars[index] == "]" {
                index += 1
                return .array(values)
            }
            while true {
                values.append(try parseValue())
                skipWhitespace()
                guard index < scalars.count else { throw ParseError() }
                if scalars[index] == "," {
                    index += 1
                    continue
                }
                if scalars[index] == "]" {
                    index += 1
                    return .array(values)
                }
                throw ParseError()
            }
        }

        private mutating func parseString() throws -> String {
            index += 1
            var result = String.UnicodeScalarView()
            while index < scalars.count {
                let scalar = scalars[index]
                index += 1
                if scalar == "\"" {
                    return String(result)
                }
                if scalar == "\\" {
                    guard index < scalars.count else { throw ParseError() }
                    let escaped = scalars[index]
                    index += 1
                    switch escaped {
                    case "\"": result.append("\"")
                    case "\\": result.append("\\")
                    case "/": result.append("/")
                    case "b": result.append(Unicode.Scalar(0x08)!)
                    case "f": result.append(Unicode.Scalar(0x0C)!)
                    case "n": result.append("\n")
                    case "r": result.append("\r")
                    case "t": result.append("\t")
                    case "u":
                        let first = try parseHex4()
                        if (0xD800...0xDBFF).contains(first) {
                            guard index + 1 < scalars.count,
                                  scalars[index] == "\\", scalars[index + 1] == "u"
                            else { throw ParseError() }
                            index += 2
                            let second = try parseHex4()
                            guard (0xDC00...0xDFFF).contains(second) else { throw ParseError() }
                            let combined = 0x10000
                                + ((first - 0xD800) << 10)
                                + (second - 0xDC00)
                            guard let decoded = Unicode.Scalar(combined) else { throw ParseError() }
                            result.append(decoded)
                        } else if let decoded = Unicode.Scalar(first) {
                            result.append(decoded)
                        } else {
                            result.append("\u{FFFD}")
                        }
                    default:
                        throw ParseError()
                    }
                    continue
                }
                if scalar.value < 0x20 { throw ParseError() }
                result.append(scalar)
            }
            throw ParseError()
        }

        private mutating func parseHex4() throws -> UInt32 {
            var value: UInt32 = 0
            for _ in 0..<4 {
                guard index < scalars.count else { throw ParseError() }
                let scalar = scalars[index]
                index += 1
                let digit: UInt32
                switch scalar.value {
                case 0x30...0x39: digit = scalar.value - 0x30
                case 0x41...0x46: digit = scalar.value - 0x41 + 10
                case 0x61...0x66: digit = scalar.value - 0x61 + 10
                default: throw ParseError()
                }
                value = (value << 4) | digit
            }
            return value
        }

        private mutating func parseNumber() throws -> Double {
            var text = String.UnicodeScalarView()
            while index < scalars.count {
                let scalar = scalars[index]
                if (0x30...0x39).contains(scalar.value)
                    || scalar == "+" || scalar == "-" || scalar == "." || scalar == "e" || scalar == "E"
                {
                    text.append(scalar)
                    index += 1
                } else {
                    break
                }
            }
            guard !text.isEmpty, let value = Double(String(text)), value.isFinite else {
                throw ParseError()
            }
            return value
        }
    }
}
