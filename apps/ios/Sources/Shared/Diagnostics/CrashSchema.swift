import Foundation

/// Closed crash-code dictionary (`design/50 §11.1`, `fastform.crash/1`).
///
/// The token set is checked token-for-token against
/// `contracts/schema/crash.json` by `CrashLogTests`. Unknown or unverified
/// tokens normalize to `crash.unknown`.
enum CrashCode: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case crashUnclean = "crash.unclean"
    case crashMetricKit = "crash.metrickit"
    case crashException = "crash.exception"
    case crashUnknown = "crash.unknown"
    case ffiPoisoned = "ffi.poisoned"
    case saveFailed = "save.failed"
    case storeOpenFailed = "store.open_failed"
    case storeFormatTooNew = "store.format_too_new"
    case storeLimitExceeded = "store.limit_exceeded"
    case importDecodeFailed = "import.decode_failed"
    case importTooLarge = "import.too_large"
    case exportRenderFailed = "export.render_failed"

    static let allTokens: [String] = allCases.map(\.rawValue)

    static func normalize(_ token: String) -> CrashCode {
        CrashCode(rawValue: token) ?? .crashUnknown
    }
}

/// Closed crash-kind dictionary (`unclean_exit|os_crash|panic|exception`).
enum CrashKind: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case uncleanExit = "unclean_exit"
    case osCrash = "os_crash"
    case panic
    case exception

    static let allTokens: [String] = allCases.map(\.rawValue)
}

/// Closed platform dictionary (not Apple-only); unknown strings normalize to
/// `unknown`.
enum CrashPlatform: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case ios
    case ipados
    case macos
    case android
    case windows
    case linux
    case web
    case unknown

    static let allTokens: [String] = allCases.map(\.rawValue)

    static func normalize(_ token: String) -> CrashPlatform {
        CrashPlatform(rawValue: token) ?? .unknown
    }
}

/// Optional lifecycle phase stored in a crash record.
enum CrashPhase: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case startup
    case idle
    case drawing
    case saving
    case exporting
    case importing
    case recovery

    static let allTokens: [String] = allCases.map(\.rawValue)
}

/// Optional active-tool token stored in a crash record.
enum CrashTool: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case none
    case brush
    case eraser
    case select

    static let allTokens: [String] = allCases.map(\.rawValue)
}

/// Closed document-size bucket stored in a crash record.
enum CrashDocumentBucket: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case empty
    case upTo100 = "1-100"
    case upTo1000 = "101-1000"
    case upTo10000 = "1001-10000"
    case over10000 = "10001+"

    static let allTokens: [String] = allCases.map(\.rawValue)

    static func bucket(for count: Int) -> CrashDocumentBucket {
        switch count {
        case ...0: .empty
        case 1...100: .upTo100
        case 101...1000: .upTo1000
        case 1001...10000: .upTo10000
        default: .over10000
        }
    }
}

/// Contract formats and PII guards shared by capture paths and the writer.
enum CrashSchemaRules {
    static let schemaVersion = "fastform.crash/1"
    static let maxRecordBytes = 2048
    static let maxOSVersionBytes = 32

    static func isASCIIDigit(_ byte: UInt8) -> Bool {
        byte >= 48 && byte <= 57
    }

    static func isNumeric(_ value: String) -> Bool {
        let bytes = value.utf8
        return !bytes.isEmpty && bytes.allSatisfy { isASCIIDigit($0) }
    }

    static func isSemanticVersion(_ value: String) -> Bool {
        let parts = value.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return false }
        return parts.allSatisfy { isNumeric(String($0)) }
    }

    static func isOSVersion(_ value: String) -> Bool {
        if value == "unknown" {
            return true
        }
        let bytes = value.utf8
        guard !bytes.isEmpty, bytes.count <= maxOSVersionBytes else { return false }
        let parts = value.split(separator: ".", omittingEmptySubsequences: false)
        return parts.allSatisfy { isNumeric(String($0)) }
    }

    /// Rejects path separators, `@`, backslashes and canonical UUIDs.
    static func hasPrivateText(_ value: String) -> Bool {
        for byte in value.utf8 where byte == 47 || byte == 64 || byte == 92 {
            return true
        }
        return containsUUID(value)
    }

    static func containsUUID(_ value: String) -> Bool {
        let bytes = Array(value.utf8)
        guard bytes.count >= 36 else { return false }
        let hyphens: [Int] = [8, 13, 18, 23]
        for start in 0...(bytes.count - 36) {
            var matches = true
            for offset in 0..<36 {
                let byte = bytes[start + offset]
                if hyphens.contains(offset) {
                    if byte != 45 {
                        matches = false
                        break
                    }
                } else if !isHex(byte) {
                    matches = false
                    break
                }
            }
            if matches {
                return true
            }
        }
        return false
    }

    private static func isHex(_ byte: UInt8) -> Bool {
        isASCIIDigit(byte)
            || (byte >= 65 && byte <= 70)
            || (byte >= 97 && byte <= 102)
    }

    static func sanitizedAppVersion(_ value: String?) -> String {
        guard let value,
              isSemanticVersion(value),
              !hasPrivateText(value) else {
            return "0.0.0"
        }
        return value
    }

    static func sanitizedBuild(_ value: String?) -> String {
        guard let value,
              isNumeric(value),
              !hasPrivateText(value) else {
            return "0"
        }
        return value
    }

    static func sanitizedOSVersion(_ value: String?) -> String {
        guard let value,
              isOSVersion(value),
              !hasPrivateText(value) else {
            return "unknown"
        }
        return value
    }
}
