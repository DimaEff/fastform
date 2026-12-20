import Foundation

/// The closed outcomes of `fastform.boot-report/1` (`design/48 §1.7`,
/// ADR-0003 §1). The store decides the outcome; the UI renders it verbatim.
enum BootReportOutcome: String, Equatable, Sendable, Codable {
    case normal
    case safeMode = "safe_mode"
    case recovery
}

/// Closed `actions[].action` vocabulary from ADR-0003 §2.
///
/// The array is part of the report shape for the host/CLI; D5(a) renders no
/// recovery action controls, so the UI never turns these entries into buttons.
enum BootReportActionKind: String, Equatable, Sendable, Codable {
    case disableThirdParty = "disable_third_party"
    case rollbackLastGood = "rollback_last_good"
    case exportDiagnostics = "export_diagnostics"
}

/// One `failed[]` element: a last failure or a quarantine entry
/// (ADR-0003 §2).
struct BootReportFailed: Equatable, Sendable {
    var id: String
    var version: String
    var code: String
    var detail: String
    var attempts: UInt32
    var generation: UInt32?
    var at: String?
}

/// One `pending[]` element (ADR-0003 §2); the read-only store report emits
/// an empty array and reserves the shape for the host merge.
struct BootReportPending: Equatable, Sendable {
    var id: String
    var awaitingCapability: String
}

/// One `skipped[]` element (ADR-0003 §2).
struct BootReportSkipped: Equatable, Sendable {
    var id: String
    var version: String
    var reason: String
}

/// One `warnings[]` element (ADR-0003 §2).
struct BootReportWarning: Equatable, Sendable {
    var code: String
    var detail: String
}

/// One `actions[]` element (ADR-0003 §2). Availability is store data, not a
/// UI control decision under D5(a).
struct BootReportAction: Equatable, Sendable {
    var action: BootReportActionKind
    var available: Bool
    var unavailableReason: String?
}

/// Why a `fastform.boot-report/1` document was rejected.
enum BootReportError: Error, Equatable, Sendable, CustomStringConvertible {
    case tooLarge(Int)
    case unsupportedSchema(String)
    case invalidField(String)

    var description: String {
        switch self {
        case .tooLarge(let bytes):
            return "boot report exceeds \(BootReport.maxBytes) bytes: \(bytes)"
        case .unsupportedSchema(let schema):
            return "unsupported boot report schema `\(schema)`"
        case .invalidField(let field):
            return "invalid boot report field `\(field)`"
        }
    }
}

/// The neutral `fastform.boot-report/1` DTO (`design/48 §1.7`, ADR-0003).
///
/// Decoding is strict: the schema string is checked, unknown keys are
/// rejected (so no path/secret field can be smuggled through), strings are
/// bounded to 4 KiB and arrays to 256 entries, and the total document is at
/// most 64 KiB. The fixture `contracts/fixtures/boot_report_v1.json` is
/// embedded byte-for-byte for the pre-M3-gate recovery path.
struct BootReport: Equatable, Sendable {
    /// Schema identifier emitted by `ff_boot_report`.
    static let schemaVersion = "fastform.boot-report/1"
    /// Integer schema version returned by `ff_boot_report_schema`.
    static let schemaNumber: UInt32 = 1
    /// Largest serialized report in bytes (`design/48 §1.7`).
    static let maxBytes = 64 * 1024
    /// Largest number of entries in one array.
    static let maxArrayCount = 256
    /// Longest string value in UTF-8 bytes.
    static let maxStringBytes = 4 * 1024

    var schema: String
    var outcome: BootReportOutcome
    var reason: String
    var failed: [BootReportFailed]
    var pending: [BootReportPending]
    var skipped: [BootReportSkipped]
    var warnings: [BootReportWarning]
    var actions: [BootReportAction]
    var truncated: Bool
    var diagnosticsPath: String?
    var generation: UInt32?
    var current: UInt32?
    var lastGood: UInt32?

    /// Decodes one bounded `fastform.boot-report/1` document.
    static func decode(_ data: Data) throws -> BootReport {
        guard data.count <= maxBytes else {
            throw BootReportError.tooLarge(data.count)
        }
        do {
            return try JSONDecoder().decode(BootReport.self, from: data)
        } catch let error as BootReportError {
            throw error
        } catch {
            throw BootReportError.invalidField("json")
        }
    }
}

extension BootReport: Decodable {
    private static let allowedKeys: Set<String> = [
        "schema", "outcome", "reason", "failed", "pending", "skipped",
        "warnings", "actions", "truncated", "diagnostics_path", "generation",
        "current", "last_good",
    ]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)

        let schema = try container.decode(String.self, forKey: "schema")
        guard schema == Self.schemaVersion else {
            throw BootReportError.unsupportedSchema(schema)
        }
        self.schema = schema

        let outcomeRaw = try container.decode(String.self, forKey: "outcome")
        guard let outcome = BootReportOutcome(rawValue: outcomeRaw) else {
            throw BootReportError.invalidField("outcome")
        }
        self.outcome = outcome

        let reason = try container.decode(String.self, forKey: "reason")
        try Self.validateString(reason, field: "reason", allowEmpty: false)
        self.reason = reason

        let failed = try container.decode([BootReportFailed].self, forKey: "failed")
        try Self.validateArray(failed, field: "failed")
        self.failed = failed

        let pending = try container.decode([BootReportPending].self, forKey: "pending")
        try Self.validateArray(pending, field: "pending")
        self.pending = pending

        let skipped = try container.decode([BootReportSkipped].self, forKey: "skipped")
        try Self.validateArray(skipped, field: "skipped")
        self.skipped = skipped

        let warnings = try container.decode([BootReportWarning].self, forKey: "warnings")
        try Self.validateArray(warnings, field: "warnings")
        self.warnings = warnings

        let actions = try container.decode([BootReportAction].self, forKey: "actions")
        try Self.validateArray(actions, field: "actions")
        self.actions = actions

        self.truncated = try container.decode(Bool.self, forKey: "truncated")

        if let path = try container.decodeIfPresent(String.self, forKey: "diagnostics_path") {
            try Self.validateDiagnosticsPath(path)
            diagnosticsPath = path
        } else {
            diagnosticsPath = nil
        }
        generation = try container.decodeIfPresent(UInt32.self, forKey: "generation")
        current = try container.decodeIfPresent(UInt32.self, forKey: "current")
        lastGood = try container.decodeIfPresent(UInt32.self, forKey: "last_good")
    }

    private static func validateArray<T>(_ values: [T], field: String) throws {
        guard values.count <= maxArrayCount else {
            throw BootReportError.invalidField(field)
        }
    }

    fileprivate static func validateString(
        _ value: String,
        field: String,
        allowEmpty: Bool = true
    ) throws {
        guard value.utf8.count <= maxStringBytes else {
            throw BootReportError.invalidField(field)
        }
        if !allowEmpty, value.isEmpty {
            throw BootReportError.invalidField(field)
        }
    }

    /// `diagnostics_path` is reserved for a host-derived relative name of an
    /// already exported diagnostics file; absolute, home-relative, traversal
    /// or scheme-bearing paths are rejected so they never reach the copy
    /// action (`design/48 §1.7`, ADR-0003 §1).
    private static func validateDiagnosticsPath(_ path: String) throws {
        try validateString(path, field: "diagnostics_path", allowEmpty: false)
        let components = path.split(separator: "/", omittingEmptySubsequences: false)
        guard !path.hasPrefix("/"), !path.hasPrefix("~"), !path.hasPrefix("\\"),
              !path.contains("\\"), !path.contains("\0"), !path.contains(":"),
              !components.contains(".."),
              !path.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) })
        else {
            throw BootReportError.invalidField("diagnostics_path")
        }
    }
}

extension BootReportFailed: Decodable {
    private static let allowedKeys: Set<String> = [
        "id", "version", "code", "detail", "attempts", "generation", "at",
    ]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        id = try container.decode(String.self, forKey: "id")
        version = try container.decode(String.self, forKey: "version")
        code = try container.decode(String.self, forKey: "code")
        detail = try container.decode(String.self, forKey: "detail")
        attempts = try container.decode(UInt32.self, forKey: "attempts")
        generation = try container.decodeIfPresent(UInt32.self, forKey: "generation")
        at = try container.decodeIfPresent(String.self, forKey: "at")
        try BootReport.validateString(id, field: "failed.id")
        try BootReport.validateString(version, field: "failed.version")
        try BootReport.validateString(code, field: "failed.code")
        try BootReport.validateString(detail, field: "failed.detail")
        if let at {
            try BootReport.validateString(at, field: "failed.at")
        }
    }
}

extension BootReportPending: Decodable {
    private static let allowedKeys: Set<String> = ["id", "awaiting_capability"]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        id = try container.decode(String.self, forKey: "id")
        awaitingCapability = try container.decode(String.self, forKey: "awaiting_capability")
        try BootReport.validateString(id, field: "pending.id")
        try BootReport.validateString(
            awaitingCapability,
            field: "pending.awaiting_capability"
        )
    }
}

extension BootReportSkipped: Decodable {
    private static let allowedKeys: Set<String> = ["id", "version", "reason"]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        id = try container.decode(String.self, forKey: "id")
        version = try container.decode(String.self, forKey: "version")
        reason = try container.decode(String.self, forKey: "reason")
        try BootReport.validateString(id, field: "skipped.id")
        try BootReport.validateString(version, field: "skipped.version")
        try BootReport.validateString(reason, field: "skipped.reason")
    }
}

extension BootReportWarning: Decodable {
    private static let allowedKeys: Set<String> = ["code", "detail"]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        code = try container.decode(String.self, forKey: "code")
        detail = try container.decode(String.self, forKey: "detail")
        try BootReport.validateString(code, field: "warnings.code")
        try BootReport.validateString(detail, field: "warnings.detail")
    }
}

extension BootReportAction: Decodable {
    private static let allowedKeys: Set<String> = [
        "action", "available", "unavailable_reason",
    ]

    init(from decoder: Decoder) throws {
        try decoder.rejectUnknownKeys(allowed: Self.allowedKeys)
        let container = try decoder.container(keyedBy: DynamicCodingKey.self)
        let rawAction = try container.decode(String.self, forKey: "action")
        guard let action = BootReportActionKind(rawValue: rawAction) else {
            throw BootReportError.invalidField("actions.action")
        }
        self.action = action
        available = try container.decode(Bool.self, forKey: "available")
        guard container.contains("unavailable_reason") else {
            throw BootReportError.invalidField("actions.unavailable_reason")
        }
        let reason = try container.decodeIfPresent(String.self, forKey: "unavailable_reason")
        if let reason {
            try BootReport.validateString(reason, field: "actions.unavailable_reason")
        }
        unavailableReason = reason
    }
}

/// The decoded report paired with the exact store-rendered JSON bytes.
///
/// "Copy diagnostics" copies `rawJSON` verbatim: it is the bounded store
/// output (`ff_boot_report`), never a Swift-re-encoded document and never
/// raw paths or secrets (`design/48 §1.7`, `§2.7`).
struct BootReportDocument: Equatable, Sendable {
    let report: BootReport
    let rawJSON: String

    init(report: BootReport, rawJSON: String) {
        self.report = report
        self.rawJSON = rawJSON
    }

    static func decode(_ data: Data) throws -> BootReportDocument {
        let report = try BootReport.decode(data)
        return BootReportDocument(
            report: report,
            rawJSON: String(decoding: data, as: UTF8.self)
        )
    }
}

extension BootReport {
    /// Committed pinned fixture `contracts/fixtures/boot_report_v1.json`,
    /// embedded byte-for-byte for the recovery path before M3 is accepted
    /// (ADR-0003 §5, `plan/59-m4-ui.md` P7a gate).
    static let pinnedFixtureJSON: String = #"{"schema":"fastform.boot-report/1","outcome":"safe_mode","reason":"crash_loop","failed":[{"id":"com.example.brush.pencil-texture","version":"1.3.0","code":"store.activation.health","detail":"health check failed","attempts":2,"generation":7,"at":"2026-09-21T00:00:00Z"},{"id":"com.example.brush.pencil-texture","version":"1.3.0","code":"quarantined.health_failed","detail":"","attempts":2}],"pending":[],"skipped":[],"warnings":[],"actions":[{"action":"disable_third_party","available":false,"unavailable_reason":"no_third_party"},{"action":"rollback_last_good","available":true,"unavailable_reason":null},{"action":"export_diagnostics","available":true,"unavailable_reason":null}],"truncated":false,"generation":7,"current":7,"last_good":6}"#

    /// Decodes the embedded pinned fixture; equality with the committed file
    /// is asserted by the named Swift test.
    static func pinnedFixtureDocument() throws -> BootReportDocument {
        try BootReportDocument.decode(Data(pinnedFixtureJSON.utf8))
    }
}

/// Read-only live store bridge over `ff_store_open`/`ff_boot_report`
/// (`design/48 §1.7`, ADR-0003 §4).
///
/// `ff_store_open` opens through `Store::open_for_report`: no lock, no write
/// and no generation activation. Before the M3 gate this wrapper is not
/// called by the recovery screen; the pinned fixture is used instead.
final class BootReportStore {
    let root: String

    init(root: String) {
        self.root = root
    }

    convenience init(root: URL) {
        self.init(root: root.path)
    }

    func read() throws -> BootReportDocument {
        let rootBytes = Array(root.utf8)
        guard !root.isEmpty, rootBytes.count + 1 <= 4096, !rootBytes.contains(0) else {
            throw FastFormError(operation: "ff_store_open", status: FfCode.invalidArgument)
        }

        var store: OpaquePointer?
        let openStatus = root.withCString { pointer in
            ff_store_open(pointer, &store)
        }
        guard openStatus == FfCode.ok, let store else {
            if let store {
                ff_store_close(store)
            }
            throw FastFormError(operation: "ff_store_open", status: openStatus)
        }
        defer { ff_store_close(store) }

        var needed = 0
        let query = ff_boot_report(store, nil, 0, &needed)
        guard query == FfCode.bufferFull || query == FfCode.ok else {
            throw FastFormError(operation: "ff_boot_report", status: query)
        }
        guard needed > 0 else {
            throw FastFormError(operation: "ff_boot_report", status: FfCode.poisoned)
        }
        guard needed <= BootReport.maxBytes else {
            throw FastFormError(operation: "ff_boot_report", status: FfCode.limitExceeded)
        }

        var buffer = [UInt8](repeating: 0, count: needed)
        var written = 0
        let status = buffer.withUnsafeMutableBufferPointer { bytes in
            ff_boot_report(store, bytes.baseAddress, bytes.count, &written)
        }
        guard status == FfCode.ok else {
            throw FastFormError(operation: "ff_boot_report", status: status)
        }
        let data = Data(buffer.prefix(min(written, buffer.count)))
        return try BootReportDocument.decode(data)
    }
}
