import Foundation

/// One selected stroke's style read through the neutral boundary
/// (`design/50 §6.3`, `§10.1`).
struct StrokeStyleInfo: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extraPresent: Bool
    var extraFields: [String: ControlValue]
    var enabled: Bool
    var disabledReasonKey: I18nKey?

    init(
        size: Float = 0,
        opacity: Float = 1,
        color: UInt32 = 0,
        extraPresent: Bool = false,
        extraFields: [String: ControlValue] = [:],
        enabled: Bool = true,
        disabledReasonKey: I18nKey? = nil
    ) {
        self.size = size
        self.opacity = opacity
        self.color = color
        self.extraPresent = extraPresent
        self.extraFields = extraFields
        self.enabled = enabled
        self.disabledReasonKey = disabledReasonKey
    }
}

/// Result of reading the style of one or more selected objects.
enum StrokeStyleReadResult: Equatable, Sendable {
    case single(StrokeStyleInfo)
    case mixed
    case unsupported
}

/// Neutral style reader implemented by `StrokeStyleAdapter` in `Shared/FFI`.
protocol StrokeStyleReading {
    func readStrokeStyle(_ ids: [ObjIdRef]) throws -> StrokeStyleReadResult
}

/// Brush identity used by the typed `extra` builder (`design/50 §6.3`).
struct BrushRef: Equatable, Hashable, Sendable {
    var id: String
    var version: String

    init(id: String, version: String) {
        self.id = id
        self.version = version
    }
}

/// Typed `extra` drafting through the Rust builder; Swift never encodes CBOR.
protocol BrushParamsDrafting {
    func draftExtra(brush: BrushRef, fields: [String: ControlValue]) throws -> Data
    func decodeExtra(brush: BrushRef, extra: Data) throws -> [String: ControlValue]
}

/// How `ff_edit_restyle` carries `extra` (`design/50 §6.3`).
enum ExtraPatch: Equatable, Sendable {
    case preserve
    case clear
    case bytes(Data)
}

/// One restyle request expressed with neutral DTOs.
struct StrokeStylePatch: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extra: ExtraPatch

    init(
        size: Float,
        opacity: Float,
        color: UInt32,
        extra: ExtraPatch = .preserve
    ) {
        self.size = size
        self.opacity = opacity
        self.color = color
        self.extra = extra
    }
}
