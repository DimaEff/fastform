import Foundation

/// Failures when binding declarative panel events to the typed builder.
enum PanelBindingError: Error, Equatable, CustomStringConvertible {
    case unknownNode(StableID)
    case unsupportedControl(StableID)
    case missingValue(StableID)
    case invalidValue(StableID)

    var description: String {
        switch self {
        case .unknownNode(let id):
            "panel event references unknown node `\(id)`"
        case .unsupportedControl(let id):
            "panel control `\(id)` does not accept this event"
        case .missingValue(let id):
            "panel event for `\(id)` carries no value"
        case .invalidValue(let id):
            "panel event for `\(id)` carries an invalid value"
        }
    }
}

/// Binds declarative `change`/`press` panel events to the typed
/// `ff_brush_params_*` builder (`plan/59` Task 17, `design/48 §4.1–§4.2`).
///
/// The binding never builds CBOR or knows field names: it resolves the event
/// node to its normalized control, dispatches to the common or schema typed
/// setter, and finishes with `ff_brush_params_finish`. Reset goes through
/// `ff_brush_params_defaults` (`ff_brush_defaults` schema defaults).
final class PanelBinding {
    static let resetNodeID: StableID = "panel.brush.reset"

    let store: PanelStore
    private let builder: any BrushParamsBuilding
    private(set) var lastBuilt: BuiltBrushParams?

    init(store: PanelStore, builder: any BrushParamsBuilding) {
        self.store = store
        self.builder = builder
    }

    /// Seeds/reset the builder from `ff_brush_params_defaults` and returns
    /// the resulting common parameters plus canonical-CBOR `extra`.
    @discardableResult
    func resetToDefaults() throws -> BuiltBrushParams {
        try builder.resetDefaults()
        return try finish()
    }

    /// Applies one declarative event and returns the finished params.
    @discardableResult
    func handle(_ event: PanelEvent) throws -> BuiltBrushParams {
        if event.nodeId == Self.resetNodeID, event.kind == .press {
            return try resetToDefaults()
        }
        guard let control = store.control(nodeId: event.nodeId) else {
            throw PanelBindingError.unknownNode(event.nodeId)
        }
        let nodeID = control.element.id ?? event.nodeId
        guard let value = try resolveValue(event, control: control, nodeID: nodeID) else {
            throw PanelBindingError.missingValue(nodeID)
        }
        try apply(value, event: event, control: control, nodeID: nodeID)
        return try finish()
    }

    // MARK: - Value resolution

    private func resolveValue(
        _ event: PanelEvent,
        control: PanelControl,
        nodeID: StableID
    ) throws -> SegmentedValue? {
        if let value = event.value {
            return value
        }
        if let options = control.element.options {
            return options.first { $0.id == event.nodeId }?.value
        }
        if let items = control.element.items,
           items.contains(where: { $0.id == event.nodeId })
        {
            // Menu item ids encode their option token; integer tokens parse
            // in the Rust enum setter and string tokens match exactly.
            let base = "\(nodeID)."
            let suffix = event.nodeId.hasPrefix(base)
                ? String(event.nodeId.dropFirst(base.count))
                : event.nodeId
            return .string(suffix)
        }
        return nil
    }

    // MARK: - Typed dispatch

    private func apply(
        _ value: SegmentedValue,
        event: PanelEvent,
        control: PanelControl,
        nodeID: StableID
    ) throws {
        if let capability = control.capability {
            guard event.kind == .change else {
                throw PanelBindingError.unsupportedControl(nodeID)
            }
            switch capability {
            case .size:
                try builder.setSize(try floatValue(value, nodeID: nodeID))
            case .opacity:
                try builder.setOpacity(try floatValue(value, nodeID: nodeID))
            case .color:
                try builder.setColor(try colorValue(value, nodeID: nodeID))
            default:
                throw PanelBindingError.unsupportedControl(nodeID)
            }
            return
        }
        guard let key = control.fieldKey else {
            throw PanelBindingError.unsupportedControl(nodeID)
        }
        switch control.element.kind {
        case .slider:
            guard event.kind == .change else {
                throw PanelBindingError.unsupportedControl(nodeID)
            }
            try builder.setF32(
                key: key,
                value: try floatValue(value, nodeID: nodeID)
            )
        case .toggle:
            guard event.kind == .change || event.kind == .press else {
                throw PanelBindingError.unsupportedControl(nodeID)
            }
            try builder.setBool(
                key: key,
                value: try boolValue(value, nodeID: nodeID)
            )
        case .segmented, .menu, .row, .colorSwatch:
            guard event.kind == .change || event.kind == .press else {
                throw PanelBindingError.unsupportedControl(nodeID)
            }
            try builder.setEnum(
                key: key,
                value: enumString(value)
            )
        case .column, .text, .button, .canvasPreview, .placeholder, .colorPicker:
            throw PanelBindingError.unsupportedControl(nodeID)
        }
    }

    private func finish() throws -> BuiltBrushParams {
        let built = try builder.finish()
        lastBuilt = built
        return built
    }

    // MARK: - Scalar coercion

    private func floatValue(_ value: SegmentedValue, nodeID: StableID) throws -> Float {
        switch value {
        case .number(let number) where number.isFinite:
            return Float(number)
        case .integer(let integer):
            return Float(integer)
        default:
            throw PanelBindingError.invalidValue(nodeID)
        }
    }

    private func boolValue(_ value: SegmentedValue, nodeID: StableID) throws -> Bool {
        switch value {
        case .boolean(let flag):
            return flag
        case .integer(0):
            return false
        case .integer(1):
            return true
        default:
            throw PanelBindingError.invalidValue(nodeID)
        }
    }

    private func colorValue(_ value: SegmentedValue, nodeID: StableID) throws -> UInt32 {
        switch value {
        case .integer(let integer):
            guard let color = UInt32(exactly: integer) else {
                throw PanelBindingError.invalidValue(nodeID)
            }
            return color
        case .number(let number):
            guard number.isFinite, number >= 0, number <= Double(UInt32.max),
                  number == number.rounded(),
                  let color = UInt32(exactly: Int(number))
            else {
                throw PanelBindingError.invalidValue(nodeID)
            }
            return color
        case .string(let text):
            var hex = text.trimmingCharacters(in: .whitespaces)
            if hex.hasPrefix("#") {
                hex.removeFirst()
            }
            guard hex.count == 6 || hex.count == 8,
                  let raw = UInt32(hex, radix: 16)
            else {
                throw PanelBindingError.invalidValue(nodeID)
            }
            return hex.count == 6 ? (raw | 0xFF00_0000) : raw
        case .boolean:
            throw PanelBindingError.invalidValue(nodeID)
        }
    }

    private func enumString(_ value: SegmentedValue) -> String {
        switch value {
        case .string(let text):
            return text
        case .integer(let integer):
            return String(integer)
        case .number(let number):
            if number.isFinite, number == number.rounded() {
                return String(Int(number))
            }
            return String(number)
        case .boolean(let flag):
            return flag ? "true" : "false"
        }
    }
}
