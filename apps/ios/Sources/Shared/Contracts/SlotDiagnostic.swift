import Foundation

/// Closed diagnostic codes (`design/48 §3.10`).
enum DiagnosticCode: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case invalidArgument = "invalid_argument"
    case limit
    case denied
    case conflict
    case malformed
    case unsupported
    case internalError = "internal"
}

/// Diagnostic severity.
enum Severity: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case info
    case warning
    case error
}

/// One bounded diagnostic field scalar: a code token, an integer, a number or
/// a boolean, never free text or a payload (`design/48 §3.10`).
enum DiagnosticScalar: Equatable, Hashable, Sendable {
    static let maxCodeLength = 128

    case code(String)
    case integer(Int64)
    case number(Double)
    case flag(Bool)

    var isValid: Bool {
        switch self {
        case .code(let value):
            guard (1...Self.maxCodeLength).contains(value.count) else { return false }
            return value.allSatisfy(Self.isCodeCharacter)
        case .number(let value):
            return value.isFinite
        case .integer, .flag:
            return true
        }
    }

    static func isCodeCharacter(_ character: Character) -> Bool {
        guard character.isASCII else { return false }
        return character.isLetter || character.isNumber
            || character == "_" || character == "-" || character == "."
            || character == ":" || character == "+"
    }
}

extension DiagnosticScalar: Codable {
    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let value = try? container.decode(Bool.self) {
            self = .flag(value)
        } else if let value = try? container.decode(Int64.self) {
            self = .integer(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .code(value)
        } else {
            throw DecodingError.typeMismatch(
                DiagnosticScalar.self,
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "diagnostic scalar must be a string, integer, number or boolean"
                )
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .code(let value): try container.encode(value)
        case .integer(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .flag(let value): try container.encode(value)
        }
    }
}

/// One bounded key/value diagnostic field.
struct DiagnosticField: Equatable, Hashable, Sendable {
    static let maxKeyLength = 32
    static let maxValueLength = DiagnosticScalar.maxCodeLength

    /// Keys the host owns in telemetry; a diagnostic may carry them in memory
    /// but the host strips them before presentation or logging.
    static let reservedKeys: Set<String> = [
        "trace_id", "span_id", "slot", "node", "kind", "origin",
        "plugin_id", "version", "plugin_version", "cap_slot", "cap_generation",
        "deadline", "outcome", "duration_us", "error_code", "input_bytes",
        "output_bytes", "effect_count", "sampled", "payload", "pii",
    ]

    var key: String
    var value: DiagnosticScalar

    var isReserved: Bool { Self.reservedKeys.contains(key) }

    var isValid: Bool {
        guard !isReserved else { return false }
        guard (1...Self.maxKeyLength).contains(key.count),
              let first = key.first,
              first.isASCII, first.isLowercase, first.isLetter
        else { return false }
        guard key.allSatisfy({ character in
            character.isASCII
                && (character.isLetter || character.isNumber || character == "_" || character == ".")
        }) else { return false }
        return value.isValid
    }

    /// Estimated encoded size used to bound the 64 KiB diagnostic budget.
    var estimatedBytes: Int {
        switch value {
        case .code(let text): 8 + key.utf8.count + text.utf8.count
        case .integer, .number, .flag: 8 + key.utf8.count + 9
        }
    }
}

/// Host-owned bounded diagnostic attached to a call or output.
///
/// Diagnostics carry a closed code, severity, an optional i18n key (never free
/// text) and bounded fields. `validate()` rejects payload/PII-like strings and
/// out-of-bounds fields; `sanitized()` strips reserved telemetry keys before
/// the host exposes the diagnostic.
struct SlotDiagnostic: Equatable, Hashable, Sendable {
    static let maxMessageKeyLength = 128

    var code: DiagnosticCode
    var severity: Severity
    var messageKey: String?
    var fields: [DiagnosticField]

    init(
        code: DiagnosticCode,
        severity: Severity,
        messageKey: String? = nil,
        fields: [DiagnosticField] = []
    ) {
        self.code = code
        self.severity = severity
        self.messageKey = messageKey
        self.fields = fields
    }

    var isValid: Bool {
        if let messageKey {
            guard (1...Self.maxMessageKeyLength).contains(messageKey.count),
                  let first = messageKey.first,
                  first.isASCII, first.isLowercase, first.isLetter
            else { return false }
            guard messageKey.allSatisfy({ character in
                character.isASCII
                    && (character.isLetter || character.isNumber
                        || character == "." || character == "_" || character == "-")
            }) else { return false }
        }
        guard fields.count <= SlotContractLimits.maxDiagnosticFields else { return false }
        guard fields.allSatisfy(\.isValid) else { return false }
        return estimatedBytes <= SlotContractLimits.maxDiagnosticBytes
    }

    var estimatedBytes: Int {
        var total = 16
        if let messageKey { total += messageKey.utf8.count }
        for field in fields { total += field.estimatedBytes }
        return total
    }

    /// Removes host-reserved fields so a plugin diagnostic can never spoof
    /// telemetry keys; bounds were validated before this step.
    func sanitized() -> SlotDiagnostic {
        SlotDiagnostic(
            code: code,
            severity: severity,
            messageKey: messageKey,
            fields: fields.filter { !$0.isReserved }
        )
    }
}

extension SlotDiagnostic: Codable {
    private enum CodingKeys: String, CodingKey {
        case code, severity, messageKey, fields
    }

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["code", "severity", "message_key", "fields"])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        code = try container.decode(DiagnosticCode.self, forKey: "code")
        severity = try container.decode(Severity.self, forKey: "severity")
        messageKey = try container.decodeIfPresent(String.self, forKey: "message_key")
        fields = try container.decodeIfPresent([DiagnosticField].self, forKey: "fields") ?? []
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(code, forKey: "code")
        try container.encode(severity, forKey: "severity")
        try container.encodeIfPresent(messageKey, forKey: "message_key")
        try container.encode(fields, forKey: "fields")
    }
}

extension DiagnosticField: Codable {
    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: ["key", "value"])
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        key = try container.decode(String.self, forKey: "key")
        value = try container.decode(DiagnosticScalar.self, forKey: "value")
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: DynamicCodingKey.self)
        try container.encode(key, forKey: "key")
        try container.encode(value, forKey: "value")
    }
}
