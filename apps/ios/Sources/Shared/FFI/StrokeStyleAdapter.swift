import Foundation

/// Production `StrokeStyleReading`/`BrushParamsDrafting` over
/// `ff_doc_stroke_style` and `ff_brush_params_load/set/finish`
/// (`design/50 §6.3`, `§10.1`).
///
/// This is the only Swift code that calls those FFI symbols. Extra values are
/// always built and validated by the Rust builder; Swift only reads the
/// canonical CBOR map back into typed `ControlValue`s and never encodes CBOR.
final class StrokeStyleAdapter: StrokeStyleReading, BrushParamsDrafting {
    private static let missingBrushFlag: UInt32 = 1 << 4

    private let bridge: FastForm

    init(bridge: FastForm) {
        self.bridge = bridge
    }

    func readStrokeStyle(_ ids: [ObjIdRef]) throws -> StrokeStyleReadResult {
        guard !ids.isEmpty else {
            return .unsupported
        }
        guard let doc = bridge.doc else {
            throw FastFormError(operation: "ff_doc_stroke_style", status: FfCode.poisoned)
        }
        var firstKey: StyleKey?
        var firstInfo: StrokeStyleInfo?
        for id in ids {
            guard let (view, extra) = try readStyle(doc: doc, id: id) else {
                return .unsupported
            }
            let object = try bridge.objectInfo(id: id)
            let brush = BrushRef(id: object.brushId, version: object.brushVersion)
            let missingBrush = object.brushId.isEmpty
                || (object.flags & Self.missingBrushFlag) != 0
            let key = StyleKey(
                size: view.size,
                opacity: view.opacity,
                color: view.color,
                extra: extra,
                brush: brush
            )
            if let firstKey {
                if firstKey != key {
                    return .mixed
                }
                continue
            }
            var fields: [String: ControlValue] = [:]
            if !extra.isEmpty, !missingBrush {
                fields = try decodeExtraMap(extra)
            }
            firstKey = key
            firstInfo = StrokeStyleInfo(
                size: view.size,
                opacity: view.opacity,
                color: view.color,
                extraPresent: !extra.isEmpty,
                extraFields: fields,
                enabled: !missingBrush,
                disabledReasonKey: missingBrush ? "inspector.restyle.missing_brush" : nil
            )
        }
        if let firstInfo {
            return .single(firstInfo)
        }
        return .unsupported
    }

    func draftExtra(brush: BrushRef, fields: [String: ControlValue]) throws -> Data {
        var rawBrush = try brushId(brush, operation: "ff_brush_params_load")
        var builder: OpaquePointer?
        let loadStatus = ff_brush_params_load(&rawBrush, nil, 0, &builder)
        guard loadStatus == FfCode.ok, let builder else {
            throw FastFormError(operation: "ff_brush_params_load", status: loadStatus)
        }
        defer { ff_brush_params_free(builder) }

        for key in fields.keys.sorted() {
            guard let value = fields[key] else { continue }
            let keyBytes = Array(key.utf8)
            let status: Int32
            switch value {
            case .number(let number):
                status = keyBytes.withUnsafeBufferPointer { buffer in
                    ff_brush_params_set_f32(builder, buffer.baseAddress, buffer.count, Float(number))
                }
            case .integer(let integer):
                status = keyBytes.withUnsafeBufferPointer { buffer in
                    ff_brush_params_set_f32(
                        builder,
                        buffer.baseAddress,
                        buffer.count,
                        Float(integer)
                    )
                }
            case .bool(let flag):
                status = keyBytes.withUnsafeBufferPointer { buffer in
                    ff_brush_params_set_bool(
                        builder,
                        buffer.baseAddress,
                        buffer.count,
                        flag ? 1 : 0
                    )
                }
            case .string(let text):
                let valueBytes = Array(text.utf8)
                status = valueBytes.withUnsafeBufferPointer { valueBuffer in
                    keyBytes.withUnsafeBufferPointer { keyBuffer in
                        ff_brush_params_set_enum(
                            builder,
                            keyBuffer.baseAddress,
                            keyBuffer.count,
                            valueBuffer.baseAddress,
                            valueBuffer.count
                        )
                    }
                }
            }
            guard status == FfCode.ok else {
                throw FastFormError(operation: "ff_brush_params_set", status: status)
            }
        }

        var common = FfBrushParams()
        var needed = 0
        var status = ff_brush_params_finish(builder, &common, nil, 0, &needed)
        if status == FfCode.ok {
            return Data()
        }
        guard status == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_brush_params_finish", status: status)
        }
        var buffer = [UInt8](repeating: 0, count: max(0, needed))
        var written = 0
        status = buffer.withUnsafeMutableBufferPointer { bytes in
            ff_brush_params_finish(
                builder,
                &common,
                bytes.baseAddress,
                bytes.count,
                &written
            )
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_brush_params_finish", status: status)
        }
        return Data(buffer.prefix(max(0, min(written, buffer.count))))
    }

    func decodeExtra(brush: BrushRef, extra: Data) throws -> [String: ControlValue] {
        // Rust validates the schema and canonical-CBOR shape first.
        var rawBrush = try brushId(brush, operation: "ff_brush_params_load")
        let bytes = [UInt8](extra)
        var builder: OpaquePointer?
        let status = bytes.withUnsafeBufferPointer { buffer in
            ff_brush_params_load(
                &rawBrush,
                buffer.baseAddress,
                buffer.count,
                &builder
            )
        }
        if let builder {
            ff_brush_params_free(builder)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_brush_params_load", status: status)
        }
        return try decodeExtraMap(extra)
    }

    // MARK: - Helpers

    private struct StyleKey: Equatable {
        var size: Float
        var opacity: Float
        var color: UInt32
        var extra: Data
        var brush: BrushRef
    }

    private func brushId(_ brush: BrushRef, operation: String) throws -> FfBrushId {
        guard let raw = FfiMapping.ffBrushId(brush) else {
            throw FastFormError(operation: operation, status: FfCode.invalidArgument)
        }
        return raw
    }

    /// Reads one stroke style, returning `nil` for non-stroke or missing ids.
    private func readStyle(
        doc: OpaquePointer,
        id: ObjIdRef
    ) throws -> (FfStrokeStyleView, Data)? {
        var view = FfStrokeStyleView()
        var written = 0
        let query = ff_doc_stroke_style(
            doc,
            FfiMapping.ffObjId(id),
            &view,
            nil,
            0,
            &written
        )
        if query == FfCode.notFound || query == FfCode.unsupported {
            return nil
        }
        if query == FfCode.ok {
            return (view, Data())
        }
        guard query == FfCode.bufferFull else {
            throw FastFormError(operation: "ff_doc_stroke_style", status: query)
        }
        let needed = max(written, Int(view.extra_len))
        var buffer = [UInt8](repeating: 0, count: needed)
        var retryView = FfStrokeStyleView()
        var retryWritten = 0
        let status = buffer.withUnsafeMutableBufferPointer { bytes in
            ff_doc_stroke_style(
                doc,
                FfiMapping.ffObjId(id),
                &retryView,
                bytes.baseAddress,
                bytes.count,
                &retryWritten
            )
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_doc_stroke_style", status: status)
        }
        let count = max(0, min(retryWritten, buffer.count))
        return (retryView, Data(buffer.prefix(count)))
    }

    private func decodeExtraMap(_ data: Data) throws -> [String: ControlValue] {
        if data.isEmpty {
            return [:]
        }
        return try CanonicalCborMap.decode(data)
    }
}

/// Minimal canonical-CBOR map reader for brush `extra` values. It only
/// decodes schema-validated bytes (`ff_brush_params_load`) into typed DTOs;
/// Swift never encodes CBOR.
private enum CanonicalCborMap {
    private struct Reader {
        let bytes: [UInt8]
        var offset: Int = 0

        mutating func decodeMap() throws -> [String: ControlValue] {
            let header = try head()
            guard header.major == 5 else {
                throw CanonicalCborMap.invalid()
            }
            let count = try length(header)
            var result: [String: ControlValue] = [:]
            for _ in 0..<count {
                guard case .string(let key) = try value() else {
                    throw CanonicalCborMap.invalid()
                }
                result[key] = try value()
            }
            guard offset == bytes.count else {
                throw CanonicalCborMap.invalid()
            }
            return result
        }

        mutating func value() throws -> ControlValue {
            let header = try head()
            switch header.major {
            case 0:
                let raw = try length(header)
                guard let integer = Int(exactly: raw) else {
                    throw CanonicalCborMap.invalid()
                }
                return .integer(integer)
            case 1:
                let raw = try length(header)
                guard raw <= UInt64(Int.max) else {
                    throw CanonicalCborMap.invalid()
                }
                return .integer(-1 - Int(raw))
            case 3:
                let count = try length(header)
                guard count <= UInt64(bytes.count - offset) else {
                    throw CanonicalCborMap.invalid()
                }
                let length = Int(count)
                let slice = bytes[offset..<(offset + length)]
                offset += length
                guard let text = String(bytes: slice, encoding: .utf8) else {
                    throw CanonicalCborMap.invalid()
                }
                return .string(text)
            case 7:
                return try simple(header)
            default:
                throw CanonicalCborMap.invalid()
            }
        }

        private mutating func simple(_ header: Header) throws -> ControlValue {
            switch header.additional {
            case 20:
                return .bool(false)
            case 21:
                return .bool(true)
            case 25:
                let raw = try take(2)
                let bits = UInt16(raw[0]) << 8 | UInt16(raw[1])
                return .number(Double(Self.halfToFloat(bits)))
            case 26:
                let raw = try take(4)
                let bits = UInt32(raw[0]) << 24 | UInt32(raw[1]) << 16
                    | UInt32(raw[2]) << 8 | UInt32(raw[3])
                return .number(Double(Float(bitPattern: bits)))
            case 27:
                let raw = try take(8)
                var bits: UInt64 = 0
                for byte in raw {
                    bits = (bits << 8) | UInt64(byte)
                }
                return .number(Double(bitPattern: bits))
            default:
                throw CanonicalCborMap.invalid()
            }
        }

        private struct Header {
            var major: UInt8
            var additional: UInt8
        }

        private mutating func head() throws -> Header {
            guard offset < bytes.count else {
                throw CanonicalCborMap.invalid()
            }
            let byte = bytes[offset]
            offset += 1
            return Header(major: byte >> 5, additional: byte & 0x1F)
        }

        private mutating func length(_ header: Header) throws -> UInt64 {
            switch header.additional {
            case 0...23:
                return UInt64(header.additional)
            case 24:
                let raw = try take(1)
                return UInt64(raw[0])
            case 25:
                let raw = try take(2)
                return UInt64(raw[0]) << 8 | UInt64(raw[1])
            case 26:
                let raw = try take(4)
                return UInt64(raw[0]) << 24 | UInt64(raw[1]) << 16
                    | UInt64(raw[2]) << 8 | UInt64(raw[3])
            case 27:
                let raw = try take(8)
                var value: UInt64 = 0
                for byte in raw {
                    value = (value << 8) | UInt64(byte)
                }
                return value
            default:
                throw CanonicalCborMap.invalid()
            }
        }

        private mutating func take(_ count: Int) throws -> ArraySlice<UInt8> {
            guard count >= 0, count <= bytes.count - offset else {
                throw CanonicalCborMap.invalid()
            }
            let slice = bytes[offset..<(offset + count)]
            offset += count
            return slice
        }

        /// Converts an IEEE-754 binary16 value to float32.
        private static func halfToFloat(_ bits: UInt16) -> Float {
            let sign: UInt32 = bits & 0x8000 != 0 ? 0x8000_0000 : 0
            let exponent = Int((bits >> 10) & 0x1F)
            let fraction = Int(bits & 0x03FF)
            if exponent == 0 {
                if fraction == 0 { return Float(bitPattern: sign) }
                var value = Float(fraction) / 1024.0
                value *= pow(2.0, -14)
                return sign == 0 ? value : -value
            }
            if exponent == 31 {
                let bits = sign | 0x7F80_0000 | (UInt32(fraction) << 13)
                return Float(bitPattern: bits)
            }
            let bits = sign | (UInt32(exponent + 112) << 23) | (UInt32(fraction) << 13)
            return Float(bitPattern: bits)
        }
    }

    static func decode(_ data: Data) throws -> [String: ControlValue] {
        var reader = Reader(bytes: [UInt8](data))
        return try reader.decodeMap()
    }

    private static func invalid() -> FastFormError {
        FastFormError(operation: "ff_brush_params_load", status: FfCode.invalidArgument)
    }
}
