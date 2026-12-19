import Foundation

extension FfCode {
    static let notFound: Int32 = 8
    static let invalidArgument: Int32 = 2
    static let unsupported: Int32 = 3
}

/// Production brush registry over `ff_brush_list/info/name/icon_png/
/// params_schema/defaults` and `ff_brush_params_*` (`design/48 §4.1`,
/// `design/49 §5`).
///
/// Every byte buffer uses the FFI size-query/retry contract: a null/zero
/// query returns `BufferFull` with the required length (or `NotFound` for an
/// unknown brush, mapped to `nil`); the retry fills exactly that many bytes.
final class FfBrushCatalog: BrushCatalogSource {
    private static let maxBrushIdBytes = 96

    init() {}

    func listBrushes() throws -> [BrushIdentifier] {
        var count = 0
        var status = ff_brush_list(nil, 0, &count)
        guard status == FfCode.ok || status == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_brush_list", status: status)
        }
        guard count > 0 else { return [] }
        var raw = [FfBrushId](repeating: FfBrushId(), count: count)
        var filled = 0
        status = raw.withUnsafeMutableBufferPointer { buffer in
            ff_brush_list(buffer.baseAddress, buffer.count, &filled)
        }
        try Self.require(status, "ff_brush_list")
        return raw.prefix(max(0, min(filled, raw.count))).compactMap(Self.identifier)
    }

    func brushInfo(_ identifier: BrushIdentifier) throws -> BrushInfoSnapshot? {
        guard var raw = Self.makeId(identifier) else { return nil }
        var info = FfBrushInfo()
        let status = ff_brush_info(&raw, &info)
        if Self.isMissing(status) { return nil }
        try Self.require(status, "ff_brush_info")
        guard let resolved = Self.identifier(info.id) else { return nil }
        return BrushInfoSnapshot(
            identifier: resolved,
            capabilities: BrushCapabilities(rawValue: info.capabilities),
            defaultSize: info.default_size,
            defaultOpacity: info.default_opacity,
            defaultColor: info.default_color,
            apiLevel: info.api_level,
            nameLength: Int(info.name_len),
            iconLength: Int(info.icon_len),
            schemaLength: Int(info.schema_len),
            defaultsLength: Int(info.defaults_len)
        )
    }

    func brushName(_ identifier: BrushIdentifier) throws -> String? {
        guard let raw = Self.makeId(identifier) else { return nil }
        var rawId = raw
        let bytes = try Self.readBuffer(operation: "ff_brush_name") { buffer, cap, written in
            ff_brush_name(&rawId, buffer, cap, written)
        }
        guard let bytes else { return nil }
        return String(bytes: bytes, encoding: .utf8) ?? String(decoding: bytes, as: UTF8.self)
    }

    func brushIconPng(_ identifier: BrushIdentifier) throws -> [UInt8]? {
        guard let raw = Self.makeId(identifier) else { return nil }
        var rawId = raw
        return try Self.readBuffer(operation: "ff_brush_icon_png") { buffer, cap, written in
            ff_brush_icon_png(&rawId, buffer, cap, written)
        }
    }

    func brushParamsSchema(_ identifier: BrushIdentifier) throws -> [UInt8]? {
        guard let raw = Self.makeId(identifier) else { return nil }
        var rawId = raw
        return try Self.readBuffer(operation: "ff_brush_params_schema") { buffer, cap, written in
            ff_brush_params_schema(&rawId, buffer, cap, written)
        }
    }

    func brushDefaults(_ identifier: BrushIdentifier) throws -> [UInt8]? {
        guard let raw = Self.makeId(identifier) else { return nil }
        var rawId = raw
        return try Self.readBuffer(operation: "ff_brush_defaults") { buffer, cap, written in
            ff_brush_defaults(&rawId, buffer, cap, written)
        }
    }

    func isBundled(_ identifier: BrushIdentifier) -> Bool {
        // M4 registers only the bundled T0 brush; third-party tiers arrive
        // with M6 and supply their own trust metadata.
        _ = identifier
        return true
    }

    func makeParamsBuilder(_ identifier: BrushIdentifier) throws -> (any BrushParamsBuilding)? {
        guard var raw = Self.makeId(identifier) else { return nil }
        var out: OpaquePointer?
        let status = ff_brush_params_new(&raw, &out)
        if Self.isMissing(status) { return nil }
        try Self.require(status, "ff_brush_params_new")
        guard let out else {
            throw FastFormError(operation: "ff_brush_params_new", status: FfCode.poisoned)
        }
        return FfBrushParameterBuilder(handle: out)
    }

    // MARK: - Helpers

    private static func isMissing(_ status: Int32) -> Bool {
        status == FfCode.notFound || status == FfCode.invalidArgument || status == FfCode.unsupported
    }

    private static func require(_ status: Int32, _ operation: String) throws {
        guard status == FfCode.ok else {
            throw FastFormError(operation: operation, status: status)
        }
    }

    private static func makeId(_ identifier: BrushIdentifier) -> FfBrushId? {
        let bytes = Array(identifier.id.utf8)
        guard !bytes.isEmpty, bytes.count <= maxBrushIdBytes else { return nil }
        var raw = FfBrushId()
        raw.id_len = UInt32(bytes.count)
        raw.version.major = identifier.major
        raw.version.minor = identifier.minor
        raw.version.patch = identifier.patch
        raw.version._pad = 0
        withUnsafeMutableBytes(of: &raw.id) { destination in
            bytes.withUnsafeBytes { source in
                destination.copyMemory(from: source)
            }
        }
        return raw
    }

    private static func identifier(_ raw: FfBrushId) -> BrushIdentifier? {
        let length = Int(raw.id_len)
        guard length <= maxBrushIdBytes else { return nil }
        let bytes = withUnsafeBytes(of: raw.id) { Array($0.prefix(length)) }
        guard let text = String(bytes: bytes, encoding: .utf8) else { return nil }
        return BrushIdentifier(
            id: text,
            major: raw.version.major,
            minor: raw.version.minor,
            patch: raw.version.patch
        )
    }

    /// Reads one variable-length byte buffer with size-query/retry.
    ///
    /// Returns `nil` for an unknown brush (`NotFound`); other failures throw.
    private static func readBuffer(
        operation: String,
        _ call: (UnsafeMutablePointer<UInt8>?, Int, UnsafeMutablePointer<Int>) -> Int32
    ) throws -> [UInt8]? {
        var needed = 0
        let query = call(nil, 0, &needed)
        if isMissing(query) { return nil }
        if query == FfCode.ok, needed == 0 { return [] }
        guard query == FfCode.bufferFull || query == FfCode.ok else {
            throw FastFormError(operation: operation, status: query)
        }
        guard needed > 0 else { return [] }
        var buffer = [UInt8](repeating: 0, count: needed)
        var written = 0
        let status = buffer.withUnsafeMutableBufferPointer { bytes in
            call(bytes.baseAddress, bytes.count, &written)
        }
        try require(status, operation)
        return Array(buffer.prefix(max(0, min(written, buffer.count))))
    }
}

/// Owned `FfBrushParamsBuilder` handle implementing the typed protocol.
final class FfBrushParameterBuilder: BrushParamsBuilding {
    private var handle: OpaquePointer?

    init(handle: OpaquePointer) {
        self.handle = handle
    }

    deinit {
        if let handle {
            ff_brush_params_free(handle)
        }
    }

    func setSize(_ value: Float) throws {
        let handle = try requireHandle("ff_brush_params_set_size")
        try Self.require(
            ff_brush_params_set_size(handle, value),
            "ff_brush_params_set_size"
        )
    }

    func setOpacity(_ value: Float) throws {
        let handle = try requireHandle("ff_brush_params_set_opacity")
        try Self.require(
            ff_brush_params_set_opacity(handle, value),
            "ff_brush_params_set_opacity"
        )
    }

    func setColor(_ value: UInt32) throws {
        let handle = try requireHandle("ff_brush_params_set_color")
        try Self.require(
            ff_brush_params_set_color(handle, value),
            "ff_brush_params_set_color"
        )
    }

    func setF32(key: String, value: Float) throws {
        let handle = try requireHandle("ff_brush_params_set_f32")
        let bytes = Array(key.utf8)
        let status = bytes.withUnsafeBufferPointer { buffer in
            ff_brush_params_set_f32(handle, buffer.baseAddress, buffer.count, value)
        }
        try Self.require(status, "ff_brush_params_set_f32")
    }

    func setBool(key: String, value: Bool) throws {
        let handle = try requireHandle("ff_brush_params_set_bool")
        let bytes = Array(key.utf8)
        let status = bytes.withUnsafeBufferPointer { buffer in
            ff_brush_params_set_bool(handle, buffer.baseAddress, buffer.count, value ? 1 : 0)
        }
        try Self.require(status, "ff_brush_params_set_bool")
    }

    func setEnum(key: String, value: String) throws {
        let handle = try requireHandle("ff_brush_params_set_enum")
        let keyBytes = Array(key.utf8)
        let valueBytes = Array(value.utf8)
        let status = valueBytes.withUnsafeBufferPointer { valueBuffer in
            keyBytes.withUnsafeBufferPointer { keyBuffer in
                ff_brush_params_set_enum(
                    handle,
                    keyBuffer.baseAddress,
                    keyBuffer.count,
                    valueBuffer.baseAddress,
                    valueBuffer.count
                )
            }
        }
        try Self.require(status, "ff_brush_params_set_enum")
    }

    func resetDefaults() throws {
        let handle = try requireHandle("ff_brush_params_defaults")
        try Self.require(
            ff_brush_params_defaults(handle),
            "ff_brush_params_defaults"
        )
    }

    func finish() throws -> BuiltBrushParams {
        let handle = try requireHandle("ff_brush_params_finish")
        var common = FfBrushParams()
        var needed = 0
        var status = ff_brush_params_finish(handle, &common, nil, 0, &needed)
        if status == FfCode.ok {
            return BuiltBrushParams(
                size: common.size,
                opacity: common.opacity,
                color: common.color,
                extra: []
            )
        }
        guard status == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_brush_params_finish", status: status)
        }
        var extra = [UInt8](repeating: 0, count: max(0, needed))
        var written = 0
        status = extra.withUnsafeMutableBufferPointer { buffer in
            ff_brush_params_finish(handle, &common, buffer.baseAddress, buffer.count, &written)
        }
        try Self.require(status, "ff_brush_params_finish")
        return BuiltBrushParams(
            size: common.size,
            opacity: common.opacity,
            color: common.color,
            extra: Array(extra.prefix(max(0, min(written, extra.count))))
        )
    }

    private func requireHandle(_ operation: String) throws -> OpaquePointer {
        guard let handle else {
            throw FastFormError(operation: operation, status: FfCode.poisoned)
        }
        return handle
    }

    private static func require(_ status: Int32, _ operation: String) throws {
        guard status == FfCode.ok else {
            throw FastFormError(operation: operation, status: status)
        }
    }
}

extension FastForm {
    /// Starts a stroke with the active brush's common parameters and the
    /// canonical-CBOR `extra` map from `ff_brush_params_finish`.
    func beginStroke(common: BuiltBrushParams, seed: UInt64) throws -> OpaquePointer {
        var params = FfBrushParams()
        params.size = common.size
        params.opacity = common.opacity
        params.color = common.color
        params.reserved = 0
        var pointer: OpaquePointer?
        let status = common.extra.withUnsafeBufferPointer { buffer in
            ff_stroke_begin(
                &params,
                common.extra.isEmpty ? nil : buffer.baseAddress,
                buffer.count,
                seed,
                &pointer
            )
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_stroke_begin", status: status)
        }
        guard let pointer else {
            throw FastFormError(operation: "ff_stroke_begin", status: FfCode.poisoned)
        }
        return pointer
    }
}
