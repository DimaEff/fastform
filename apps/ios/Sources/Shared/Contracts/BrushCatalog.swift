import Foundation

/// Capability bits reported by `ff_brush_info` (`design/48 §1.6`, `§4.1`).
///
/// A clear bit hides the matching host-owned common control from the panel;
/// the bits are data, never a Swift list of brush names.
struct BrushCapabilities: OptionSet, Hashable, Sendable, Equatable {
    let rawValue: UInt32

    init(rawValue: UInt32) {
        self.rawValue = rawValue
    }

    /// The brush exposes the common `size` control.
    static let size = BrushCapabilities(rawValue: 1)
    /// The brush exposes the common `opacity` control.
    static let opacity = BrushCapabilities(rawValue: 2)
    /// The brush exposes the common `color` control.
    static let color = BrushCapabilities(rawValue: 4)
}

/// A brush identity from `ff_brush_list`: plugin id plus exact version.
struct BrushIdentifier: Equatable, Hashable, Sendable {
    var id: String
    var major: UInt16
    var minor: UInt16
    var patch: UInt16

    init(id: String, major: UInt16 = 0, minor: UInt16 = 1, patch: UInt16 = 0) {
        self.id = id
        self.major = major
        self.minor = minor
        self.patch = patch
    }
}

/// The fixed metadata block of one brush (`ff_brush_info` without buffers).
struct BrushInfoSnapshot: Equatable, Sendable {
    var identifier: BrushIdentifier
    var capabilities: BrushCapabilities
    var defaultSize: Float
    var defaultOpacity: Float
    var defaultColor: UInt32
    var apiLevel: UInt32
    var nameLength: Int
    var iconLength: Int
    var schemaLength: Int
    var defaultsLength: Int
}

/// Complete brush metadata read through `ff_brush_*` buffers.
struct BrushMetadata: Equatable, Sendable {
    var identifier: BrushIdentifier
    var name: String
    var iconPng: [UInt8]
    var paramsSchema: [UInt8]
    var defaults: [UInt8]
    var capabilities: BrushCapabilities
    var defaultSize: Float
    var defaultOpacity: Float
    var defaultColor: UInt32
    var apiLevel: UInt32
    var isBundled: Bool
}

/// The neutral common parameters plus canonical-CBOR `extra` bytes.
struct BuiltBrushParams: Equatable, Sendable {
    var size: Float
    var opacity: Float
    var color: UInt32
    var extra: [UInt8]

    init(size: Float, opacity: Float, color: UInt32, extra: [UInt8]) {
        self.size = size
        self.opacity = opacity
        self.color = color
        self.extra = extra
    }

    static let `default` = BuiltBrushParams(
        size: 4.0,
        opacity: 1.0,
        color: 0xFF1C1815,
        extra: []
    )
}

/// Typed parameter builder over `FfBrushParamsBuilder`
/// (`ff_brush_params_set_*`, `defaults`, `finish`).
///
/// The Rust builder validates every key and value against the brush's
/// `params_schema` and encodes the canonical-CBOR `extra`; Swift never builds
/// CBOR itself.
protocol BrushParamsBuilding: AnyObject {
    func setSize(_ value: Float) throws
    func setOpacity(_ value: Float) throws
    func setColor(_ value: UInt32) throws
    func setF32(key: String, value: Float) throws
    func setBool(key: String, value: Bool) throws
    func setEnum(key: String, value: String) throws
    func resetDefaults() throws
    func finish() throws -> BuiltBrushParams
}

/// The host-side brush registry seam over `ff_brush_list/info/name/icon_png/
/// params_schema/defaults` (`design/48 §4.1`).
///
/// The production `FfBrushCatalog` lives in `Shared/FFI`; `Entities/Panel`
/// and presenters see only these neutral DTOs.
protocol BrushCatalogSource: AnyObject {
    func listBrushes() throws -> [BrushIdentifier]
    func brushInfo(_ identifier: BrushIdentifier) throws -> BrushInfoSnapshot?
    func brushName(_ identifier: BrushIdentifier) throws -> String?
    func brushIconPng(_ identifier: BrushIdentifier) throws -> [UInt8]?
    func brushParamsSchema(_ identifier: BrushIdentifier) throws -> [UInt8]?
    func brushDefaults(_ identifier: BrushIdentifier) throws -> [UInt8]?
    func isBundled(_ identifier: BrushIdentifier) -> Bool
    func makeParamsBuilder(_ identifier: BrushIdentifier) throws -> (any BrushParamsBuilding)?
}

extension BrushCatalogSource {
    /// Reads the full metadata record with size-query/retry buffers.
    ///
    /// An unknown brush yields `nil` instead of a partial record.
    func metadata(for identifier: BrushIdentifier) throws -> BrushMetadata? {
        guard let info = try brushInfo(identifier),
              let name = try brushName(identifier),
              let icon = try brushIconPng(identifier),
              let schema = try brushParamsSchema(identifier),
              let defaults = try brushDefaults(identifier)
        else {
            return nil
        }
        return BrushMetadata(
            identifier: identifier,
            name: name,
            iconPng: icon,
            paramsSchema: schema,
            defaults: defaults,
            capabilities: info.capabilities,
            defaultSize: info.defaultSize,
            defaultOpacity: info.defaultOpacity,
            defaultColor: info.defaultColor,
            apiLevel: info.apiLevel,
            isBundled: isBundled(identifier)
        )
    }
}
