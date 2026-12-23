import Darwin
import Dispatch
import Foundation
import os
#if canImport(MetricKit)
import MetricKit
#endif

private let crashLog = Logger(subsystem: "dev.fastform.spike", category: "crashlog")

// MARK: - Record types (`fastform.crash/1`)

/// App identity. Free-form inputs are sanitized to the contract formats.
struct CrashApp: Codable, Equatable, Sendable {
    static let currentAPIVersion: UInt32 = 3

    let version: String
    let build: String
    let apiVersion: UInt32

    enum CodingKeys: String, CodingKey {
        case version
        case build
        case apiVersion = "api_version"
    }

    init(
        version: String,
        build: String,
        apiVersion: UInt32 = CrashApp.currentAPIVersion
    ) {
        self.version = CrashSchemaRules.sanitizedAppVersion(version)
        self.build = CrashSchemaRules.sanitizedBuild(build)
        self.apiVersion = apiVersion
    }

    init(bundle: Bundle = .main) {
        let info = bundle.infoDictionary ?? [:]
        let version = info["CFBundleShortVersionString"] as? String
        let build = info["CFBundleVersion"] as? String
        self.init(version: version ?? "0.0.0", build: build ?? "0")
    }
}

/// OS identity. Unknown platform tokens normalize to `unknown`; an invalid
/// or oversized version becomes `unknown`.
struct CrashOs: Codable, Equatable, Sendable {
    let platform: CrashPlatform
    let version: String

    init(platform: CrashPlatform, version: String) {
        self.platform = platform
        self.version = CrashSchemaRules.sanitizedOSVersion(version)
    }

    init(platformToken: String, version: String) {
        self.init(
            platform: CrashPlatform.normalize(platformToken),
            version: version
        )
    }

    static func current(processInfo: ProcessInfo = .processInfo) -> CrashOs {
        let version = processInfo.operatingSystemVersion
        let text = "\(version.majorVersion).\(version.minorVersion).\(version.patchVersion)"
        let platform: CrashPlatform
        #if os(iOS)
        #if targetEnvironment(macCatalyst)
        platform = .macos
        #else
        platform = .ios
        #endif
        #elseif os(macOS)
        platform = .macos
        #elseif os(Android)
        platform = .android
        #elseif os(Windows)
        platform = .windows
        #elseif os(Linux)
        platform = .linux
        #else
        platform = .unknown
        #endif
        return CrashOs(platform: platform, version: text)
    }
}

/// Optional, non-identifying application state.
struct CrashState: Codable, Equatable, Sendable {
    let phase: CrashPhase?
    let tool: CrashTool?
    let documentBucket: CrashDocumentBucket?

    enum CodingKeys: String, CodingKey {
        case phase
        case tool
        case documentBucket = "document_bucket"
    }

    init(
        phase: CrashPhase? = nil,
        tool: CrashTool? = nil,
        documentBucket: CrashDocumentBucket? = nil
    ) {
        self.phase = phase
        self.tool = tool
        self.documentBucket = documentBucket
    }
}

/// One compact crash-log record. The `state` key is always emitted (as
/// `null` when absent) and is required when decoding.
struct CrashRecord: Codable, Equatable, Sendable {
    let schema: String
    let kind: CrashKind
    let atUnix: Int64
    let app: CrashApp
    let os: CrashOs
    let state: CrashState?
    let code: CrashCode

    enum CodingKeys: String, CodingKey {
        case schema
        case kind
        case atUnix = "at_unix"
        case app
        case os
        case state
        case code
    }

    init(
        kind: CrashKind,
        atUnix: Int64,
        app: CrashApp,
        os: CrashOs,
        state: CrashState? = nil,
        code: CrashCode,
        schema: String = CrashSchemaRules.schemaVersion
    ) {
        self.schema = schema
        self.kind = kind
        self.atUnix = atUnix
        self.app = app
        self.os = os
        self.state = state
        self.code = code
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        schema = try container.decode(String.self, forKey: .schema)
        kind = try container.decode(CrashKind.self, forKey: .kind)
        atUnix = try container.decode(Int64.self, forKey: .atUnix)
        app = try container.decode(CrashApp.self, forKey: .app)
        os = try container.decode(CrashOs.self, forKey: .os)
        guard container.contains(.state) else {
            throw DecodingError.keyNotFound(
                CodingKeys.state,
                DecodingError.Context(
                    codingPath: decoder.codingPath,
                    debugDescription: "state is required"
                )
            )
        }
        state = try container.decodeNil(forKey: .state)
            ? nil
            : container.decode(CrashState.self, forKey: .state)
        code = try container.decode(CrashCode.self, forKey: .code)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(schema, forKey: .schema)
        try container.encode(kind, forKey: .kind)
        try container.encode(atUnix, forKey: .atUnix)
        try container.encode(app, forKey: .app)
        try container.encode(os, forKey: .os)
        if let state {
            try container.encode(state, forKey: .state)
        } else {
            try container.encodeNil(forKey: .state)
        }
        try container.encode(code, forKey: .code)
    }
}

/// Sanitized identity attached to every captured record.
struct CrashContext: Equatable, Sendable {
    let app: CrashApp
    let os: CrashOs

    init(app: CrashApp, os: CrashOs) {
        self.app = app
        self.os = os
    }

    init(
        appVersion: String?,
        build: String?,
        apiVersion: UInt32 = CrashApp.currentAPIVersion,
        osPlatform: String?,
        osVersion: String?
    ) {
        app = CrashApp(
            version: appVersion ?? "",
            build: build ?? "",
            apiVersion: apiVersion
        )
        os = CrashOs(
            platform: CrashPlatform.normalize(osPlatform ?? ""),
            version: osVersion ?? ""
        )
    }

    static func current(
        bundle: Bundle = .main,
        processInfo: ProcessInfo = .processInfo
    ) -> CrashContext {
        CrashContext(app: CrashApp(bundle: bundle), os: CrashOs.current(processInfo: processInfo))
    }
}

/// Compact serialization and contract validation shared by capture and writer.
enum CrashRecordCodec {
    static func encodeCompact(_ record: CrashRecord) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(record)
    }

    static func decode(_ data: Data) throws -> CrashRecord {
        try JSONDecoder().decode(CrashRecord.self, from: data)
    }

    /// Validates formats, privacy guards and the 2048-byte compact ceiling.
    static func validate(_ record: CrashRecord) -> Bool {
        guard record.schema == CrashSchemaRules.schemaVersion else { return false }
        guard CrashSchemaRules.isSemanticVersion(record.app.version),
              !CrashSchemaRules.hasPrivateText(record.app.version) else {
            return false
        }
        guard CrashSchemaRules.isNumeric(record.app.build),
              !CrashSchemaRules.hasPrivateText(record.app.build) else {
            return false
        }
        guard CrashSchemaRules.isOSVersion(record.os.version),
              !CrashSchemaRules.hasPrivateText(record.os.version) else {
            return false
        }
        guard let data = try? encodeCompact(record),
              data.count <= CrashSchemaRules.maxRecordBytes,
              let text = String(data: data, encoding: .utf8) else {
            return false
        }
        let slashes = text.utf8.filter { $0 == 47 }.count
        guard slashes == 1,
              text.contains("\"schema\":\"\(CrashSchemaRules.schemaVersion)\""),
              !text.contains("@"),
              !text.contains("\\"),
              !CrashSchemaRules.containsUUID(text) else {
            return false
        }
        return true
    }
}

// MARK: - Storage seam

/// File operations used by the crash writer and session marker. The default
/// implementation performs atomic temp → fsync → rename writes with `0700`
/// directories and `0600` files.
protocol CrashLogFileSystem: AnyObject {
    func createDirectory(at url: URL) throws
    func makeTemporaryURL(in directory: URL) throws -> URL
    func write(_ data: Data, to url: URL) throws
    func fsync(_ url: URL) throws
    func rename(_ source: URL, to destination: URL) throws
    func remove(_ url: URL) throws
    func read(_ url: URL) throws -> Data
    func exists(_ url: URL) -> Bool
    func setPermissions(_ mode: Int, at url: URL) throws
    func setProtection(at url: URL) throws
}

final class LocalCrashLogFileSystem: CrashLogFileSystem {
    private let manager = FileManager.default

    func createDirectory(at url: URL) throws {
        try manager.createDirectory(
            at: url,
            withIntermediateDirectories: true,
            attributes: nil
        )
        try manager.setAttributes(
            [.posixPermissions: NSNumber(value: 0o700)],
            ofItemAtPath: url.path
        )
    }

    func makeTemporaryURL(in directory: URL) throws -> URL {
        directory.appendingPathComponent(".\(UUID().uuidString).tmp")
    }

    func write(_ data: Data, to url: URL) throws {
        try data.write(to: url, options: [])
    }

    func fsync(_ url: URL) throws {
        let handle = try FileHandle(forUpdating: url)
        defer { try? handle.close() }
        try handle.synchronize()
    }

    func rename(_ source: URL, to destination: URL) throws {
        let result = source.withUnsafeFileSystemRepresentation { sourcePath in
            destination.withUnsafeFileSystemRepresentation { destinationPath in
                guard let sourcePath, let destinationPath else { return Int32(-1) }
                return Darwin.rename(sourcePath, destinationPath)
            }
        }
        if result != 0 {
            throw NSError(
                domain: NSPOSIXErrorDomain,
                code: Int(errno),
                userInfo: [NSFilePathErrorKey: source.path]
            )
        }
    }

    func remove(_ url: URL) throws {
        if manager.fileExists(atPath: url.path) {
            try manager.removeItem(at: url)
        }
    }

    func read(_ url: URL) throws -> Data {
        try Data(contentsOf: url)
    }

    func exists(_ url: URL) -> Bool {
        manager.fileExists(atPath: url.path)
    }

    func setPermissions(_ mode: Int, at url: URL) throws {
        try manager.setAttributes(
            [.posixPermissions: NSNumber(value: mode)],
            ofItemAtPath: url.path
        )
    }

    func setProtection(at url: URL) throws {
        #if os(iOS)
        try manager.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: url.path
        )
        #endif
    }
}

protocol CrashLogStorage: AnyObject {
    func readIfPresent(_ url: URL) throws -> Data?
    func writeAtomically(_ data: Data, to url: URL) throws
    func remove(_ url: URL) throws
    func exists(_ url: URL) -> Bool
}

final class LocalCrashLogStorage: CrashLogStorage {
    let fileSystem: CrashLogFileSystem

    init(fileSystem: CrashLogFileSystem = LocalCrashLogFileSystem()) {
        self.fileSystem = fileSystem
    }

    func readIfPresent(_ url: URL) throws -> Data? {
        guard fileSystem.exists(url) else { return nil }
        return try fileSystem.read(url)
    }

    func writeAtomically(_ data: Data, to url: URL) throws {
        let directory = url.deletingLastPathComponent()
        try fileSystem.createDirectory(at: directory)
        let temporary = try fileSystem.makeTemporaryURL(in: directory)
        do {
            try fileSystem.write(data, to: temporary)
            try fileSystem.setPermissions(0o600, at: temporary)
            try fileSystem.setProtection(at: temporary)
            try fileSystem.fsync(temporary)
            try fileSystem.rename(temporary, to: url)
            try? fileSystem.setPermissions(0o600, at: url)
            try? fileSystem.setProtection(at: url)
        } catch {
            try? fileSystem.remove(temporary)
            throw error
        }
    }

    func remove(_ url: URL) throws {
        try fileSystem.remove(url)
    }

    func exists(_ url: URL) -> Bool {
        fileSystem.exists(url)
    }
}

// MARK: - Writer

typealias CrashLogCompletion = (Result<Void, CrashLogWriteError>) -> Void

enum CrashLogWriteError: Error, Equatable {
    case invalidRecord
    case storageFailed
}

/// The single Swift crash-log writer (`design/50 §11.3`).
///
/// All file access is serialized on one utility `DispatchQueue`; `enqueue`
/// returns immediately. Rotation keeps at most `maxRecords` records and
/// `maxFileBytes` bytes, dropping the oldest by `(at_unix, arrival order)`.
/// Every persistence step is a whole-file atomic temp → fsync → rename.
final class CrashLogWriter {
    static let maxRecords = 32
    static let maxFileBytes = 64 * 1024
    static let maxRecordBytes = CrashSchemaRules.maxRecordBytes
    static let diagnosticsDirectoryName = "diagnostics"
    static let crashLogFileName = "crashes.jsonl"
    static let sessionMarkerFileName = "session.json"
    static let exceptionMarkerFileName = "exception_marker.bin"

    let rootURL: URL
    let directoryURL: URL
    let fileURL: URL
    let storage: CrashLogStorage

    private let queue = DispatchQueue(
        label: "dev.fastform.crashlog.writer",
        qos: .utility
    )

    private struct Entry {
        let data: Data
        let atUnix: Int64
        let sequence: Int
    }

    private var cached: [Entry]?

    /// `$APP_DATA` is `Library/Application Support/FastForm` on iOS
    /// (`design/47 §2.1`).
    static func defaultRootURL(fileManager: FileManager = .default) -> URL {
        let base = fileManager.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        ).first ?? fileManager.urls(
            for: .documentDirectory,
            in: .userDomainMask
        ).first ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        return base.appendingPathComponent("FastForm", isDirectory: true)
    }

    init(
        rootURL: URL = CrashLogWriter.defaultRootURL(),
        storage: CrashLogStorage = LocalCrashLogStorage()
    ) {
        self.rootURL = rootURL
        directoryURL = rootURL.appendingPathComponent(
            Self.diagnosticsDirectoryName,
            isDirectory: true
        )
        fileURL = directoryURL.appendingPathComponent(Self.crashLogFileName)
        self.storage = storage
    }

    /// Enqueues one record; the completion runs on the writer's serial queue.
    func enqueue(
        _ record: CrashRecord,
        completion: CrashLogCompletion? = nil
    ) {
        queue.async { [weak self] in
            guard let self else {
                completion?(.failure(.storageFailed))
                return
            }
            let result = self.append(record)
            completion?(result)
        }
    }

    /// Runs `completion` after all previously enqueued writes.
    func flush(completion: @escaping () -> Void) {
        queue.async(execute: completion)
    }

    private func append(_ record: CrashRecord) -> Result<Void, CrashLogWriteError> {
        guard CrashRecordCodec.validate(record),
              let encoded = try? CrashRecordCodec.encodeCompact(record),
              encoded.count <= Self.maxRecordBytes else {
            crashLog.error("crash log record rejected")
            return .failure(.invalidRecord)
        }
        do {
            let existing: [Entry]
            if let cached {
                existing = cached
            } else {
                existing = try loadEntries()
            }
            let nextSequence = (existing.map(\.sequence).max() ?? -1) + 1
            var candidate = existing
            candidate.append(Entry(
                data: encoded,
                atUnix: record.atUnix,
                sequence: nextSequence
            ))
            candidate.sort {
                if $0.atUnix != $1.atUnix {
                    return $0.atUnix < $1.atUnix
                }
                return $0.sequence < $1.sequence
            }
            while candidate.count > Self.maxRecords
                || Self.lineBytes(candidate) > Self.maxFileBytes {
                candidate.removeFirst()
            }
            guard let payload = Self.encodeLines(candidate) else {
                return .failure(.invalidRecord)
            }
            try storage.writeAtomically(payload, to: fileURL)
            cached = candidate
            return .success(())
        } catch {
            crashLog.error("crash log write failed")
            return .failure(.storageFailed)
        }
    }

    private func loadEntries() throws -> [Entry] {
        guard let data = try storage.readIfPresent(fileURL) else {
            return []
        }
        var entries: [Entry] = []
        for rawLine in data.split(separator: 0x0A, omittingEmptySubsequences: true) {
            guard rawLine.count <= Self.maxRecordBytes else { continue }
            let lineData = Data(rawLine)
            guard let record = try? CrashRecordCodec.decode(lineData),
                  CrashRecordCodec.validate(record),
                  record.atUnix >= 0 else {
                continue
            }
            entries.append(Entry(
                data: lineData,
                atUnix: record.atUnix,
                sequence: entries.count
            ))
        }
        entries.sort {
            if $0.atUnix != $1.atUnix {
                return $0.atUnix < $1.atUnix
            }
            return $0.sequence < $1.sequence
        }
        return entries
    }

    private static func lineBytes(_ entries: [Entry]) -> Int {
        entries.reduce(0) { $0 + $1.data.count + 1 }
    }

    private static func encodeLines(_ entries: [Entry]) -> Data? {
        var data = Data()
        data.reserveCapacity(lineBytes(entries))
        for entry in entries {
            data.append(entry.data)
            data.append(0x0A)
        }
        return data
    }
}

// MARK: - Capture hooks

protocol CrashClock: AnyObject {
    var nowUnix: Int64 { get }
}

final class FixedClock: CrashClock {
    private(set) var nowUnix: Int64

    init(nowUnix: Int64) {
        self.nowUnix = nowUnix
    }

    convenience init(_ nowUnix: Int64) {
        self.init(nowUnix: nowUnix)
    }

    func advance(by seconds: Int64) {
        nowUnix += seconds
    }

    func set(_ value: Int64) {
        nowUnix = value
    }
}

final class SystemClock: CrashClock {
    var nowUnix: Int64 {
        Int64(Date().timeIntervalSince1970)
    }
}

/// Closed, numeric exception-class dictionary. Marker bytes store the
/// numeric token only; class names never reach the marker or crash record.
enum ExceptionClassToken {
    private static let classes: [String: UInt8] = [
        "NSException": 1,
        "NSInvalidArgumentException": 2,
        "NSRangeException": 3,
        "NSInternalInconsistencyException": 4,
        "NSGenericException": 5,
        "NSObjectInaccessibleException": 6,
        "NSMallocException": 7,
    ]

    static func token(forClassName name: String?) -> UInt8 {
        guard let name else { return 0 }
        return classes[name] ?? 0
    }

    static func isKnown(_ token: UInt8) -> Bool {
        classes.values.contains(token)
    }
}

/// Fixed 16-byte exception marker layout (`FFEXC001`, version, token, pad).
enum ExceptionMarkerLayout {
    static let byteCount = 16
    static let version: UInt8 = 1
    static let tokenOffset = 9
    static let magic: [UInt8] = [0x46, 0x46, 0x45, 0x58, 0x43, 0x30, 0x30, 0x31]
}

/// Preallocated exception marker. After `init` preallocates the file, fd and
/// fixed 16-byte buffer, `record(token:)` performs only fixed stores and
/// `pwrite(2)`: no allocation, ObjC, Swift strings, locks or JSON. It is the
/// path intended for a signal-safe handler. `record(exceptionClass:)` does
/// the non-signal-safe class-name lookup up front and then calls it.
final class ExceptionMarkerWriter {
    private let fd: Int32
    private let buffer: UnsafeMutableRawPointer
    private let url: URL

    init?(url: URL) {
        let directory = url.deletingLastPathComponent()
        do {
            try LocalCrashLogFileSystem().createDirectory(at: directory)
        } catch {
            return nil
        }
        let opened = url.withUnsafeFileSystemRepresentation { path -> Int32 in
            guard let path else { return -1 }
            return Darwin.open(
                path,
                O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC,
                0o600
            )
        }
        guard opened >= 0 else { return nil }
        let buffer = UnsafeMutableRawPointer.allocate(
            byteCount: ExceptionMarkerLayout.byteCount,
            alignment: 1
        )
        buffer.initializeMemory(as: UInt8.self, repeating: 0, count: ExceptionMarkerLayout.byteCount)
        for (index, byte) in ExceptionMarkerLayout.magic.enumerated() {
            buffer.storeBytes(of: byte, toByteOffset: index, as: UInt8.self)
        }
        buffer.storeBytes(
            of: ExceptionMarkerLayout.version,
            toByteOffset: 8,
            as: UInt8.self
        )
        let zero = Data(count: ExceptionMarkerLayout.byteCount)
        let written = zero.withUnsafeBytes { raw -> Int in
            guard let base = raw.baseAddress else { return -1 }
            return Darwin.pwrite(opened, base, ExceptionMarkerLayout.byteCount, 0)
        }
        let synced = Darwin.fsync(opened)
        _ = Darwin.fchmod(opened, 0o600)
        #if os(iOS)
        try? FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: url.path
        )
        #endif
        guard written == ExceptionMarkerLayout.byteCount, synced == 0 else {
            Darwin.close(opened)
            buffer.deallocate()
            return nil
        }
        fd = opened
        self.buffer = buffer
        self.url = url
    }

    deinit {
        Darwin.close(fd)
        buffer.deallocate()
    }

    /// Signal-safe write path: stores the token and rewrites the fixed 16-byte
    /// buffer at offset 0 through the pre-opened descriptor.
    @discardableResult
    func record(token: UInt8) -> Bool {
        buffer.storeBytes(
            of: token,
            toByteOffset: ExceptionMarkerLayout.tokenOffset,
            as: UInt8.self
        )
        let written = Darwin.pwrite(fd, buffer, ExceptionMarkerLayout.byteCount, 0)
        return written == ExceptionMarkerLayout.byteCount
    }

    /// Class-name helper for callers outside a signal context; the marker
    /// still contains only the numeric token.
    @discardableResult
    func record(exceptionClass: String?) -> Bool {
        record(token: ExceptionClassToken.token(forClassName: exceptionClass))
    }

    var markerURL: URL { url }
}

enum ExceptionMarkerReader {
    /// Returns the token for a complete marker with valid magic/version;
    /// missing, zeroed (prepared but unwritten) or corrupt files return nil.
    static func readToken(at url: URL) -> UInt8? {
        guard let data = try? Data(contentsOf: url),
              data.count == ExceptionMarkerLayout.byteCount else {
            return nil
        }
        let bytes = [UInt8](data)
        guard Array(bytes[0..<8]) == ExceptionMarkerLayout.magic,
              bytes[8] == ExceptionMarkerLayout.version else {
            return nil
        }
        return bytes[ExceptionMarkerLayout.tokenOffset]
    }
}

/// Builds sanitized records for every capture path and submits them to the
/// one writer.
final class CrashCapture {
    /// Numeric `FfStatus` value of `Poisoned` (contracts/ffi/fastform.h).
    static let poisonedStatus: Int32 = 7

    let writer: CrashLogWriter
    let clock: CrashClock
    let context: CrashContext

    init(
        writer: CrashLogWriter,
        clock: CrashClock = SystemClock(),
        context: CrashContext = .current()
    ) {
        self.writer = writer
        self.clock = clock
        self.context = context
    }

    private func enqueue(
        _ record: CrashRecord,
        completion: CrashLogCompletion?
    ) {
        writer.enqueue(record, completion: completion)
    }

    @discardableResult
    func recordUnclean(
        atUnix: Int64? = nil,
        completion: CrashLogCompletion? = nil
    ) -> CrashRecord {
        let record = CrashRecord(
            kind: .uncleanExit,
            atUnix: atUnix ?? clock.nowUnix,
            app: context.app,
            os: context.os,
            state: CrashState(phase: .startup),
            code: .crashUnclean
        )
        enqueue(record, completion: completion)
        return record
    }

    /// MetricKit diagnostic delivery: payload, stack and exception strings are
    /// intentionally accepted but never read or stored.
    @discardableResult
    func recordMetricKit(
        payload: String? = nil,
        stack: String? = nil,
        exceptionType: String? = nil,
        atUnix: Int64? = nil,
        completion: CrashLogCompletion? = nil
    ) -> CrashRecord {
        _ = payload
        _ = stack
        _ = exceptionType
        let record = CrashRecord(
            kind: .osCrash,
            atUnix: atUnix ?? clock.nowUnix,
            app: context.app,
            os: context.os,
            state: nil,
            code: .crashMetricKit
        )
        enqueue(record, completion: completion)
        return record
    }

    /// Records `panic/ffi.poisoned` when `status == Poisoned`; the panic
    /// message is intentionally ignored.
    @discardableResult
    func recordPoisoned(
        status: Int32,
        message: String? = nil,
        state: CrashState? = nil,
        atUnix: Int64? = nil,
        completion: CrashLogCompletion? = nil
    ) -> CrashRecord? {
        _ = message
        guard status == Self.poisonedStatus else { return nil }
        let record = CrashRecord(
            kind: .panic,
            atUnix: atUnix ?? clock.nowUnix,
            app: context.app,
            os: context.os,
            state: state,
            code: .ffiPoisoned
        )
        enqueue(record, completion: completion)
        return record
    }

    /// Records a caught save failure as `exception/save.failed`. The schema's
    /// closed `kind` set has no dedicated save value, so the caught error is
    /// classified as `exception` while the code carries the failure identity.
    @discardableResult
    func recordSaveFailed(
        atUnix: Int64? = nil,
        completion: CrashLogCompletion? = nil
    ) -> CrashRecord {
        let record = CrashRecord(
            kind: .exception,
            atUnix: atUnix ?? clock.nowUnix,
            app: context.app,
            os: context.os,
            state: CrashState(phase: .saving),
            code: .saveFailed
        )
        enqueue(record, completion: completion)
        return record
    }

    /// Consumes `exception_marker.bin` on the next launch. A known closed
    /// class token yields `crash.exception`; any other valid token yields
    /// `crash.unknown`. The marker is removed after inspection.
    @discardableResult
    func recordExceptionMarker(
        markerURL: URL? = nil,
        atUnix: Int64? = nil,
        completion: CrashLogCompletion? = nil
    ) -> CrashRecord? {
        let url = markerURL
            ?? writer.directoryURL.appendingPathComponent(CrashLogWriter.exceptionMarkerFileName)
        let token = ExceptionMarkerReader.readToken(at: url)
        if writer.storage.exists(url) {
            try? writer.storage.remove(url)
        }
        guard let token else { return nil }
        let code: CrashCode = ExceptionClassToken.isKnown(token)
            ? .crashException
            : .crashUnknown
        let record = CrashRecord(
            kind: .exception,
            atUnix: atUnix ?? clock.nowUnix,
            app: context.app,
            os: context.os,
            state: nil,
            code: code
        )
        enqueue(record, completion: completion)
        return record
    }
}

#if canImport(MetricKit)
/// Registers MetricKit delivery with `CrashCapture`. Only the presence of
/// crash diagnostics matters; payload contents are never inspected or stored.
final class CrashMetricKitSubscriber: NSObject, MXMetricManagerSubscriber {
    private let capture: CrashCapture

    init(capture: CrashCapture) {
        self.capture = capture
        super.init()
    }

    func didReceive(_ payloads: [MXMetricPayload]) {}

    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        let hasCrash = payloads.contains { payload in
            guard let crashes = payload.crashDiagnostics else { return false }
            return !crashes.isEmpty
        }
        if hasCrash {
            capture.recordMetricKit()
        }
    }
}
#endif

// MARK: - Session marker lifecycle

/// Injectable lifecycle seam (`design/50 §11.2`). The app shell forwards
/// scene/document events; tests call the events directly.
enum LifecycleEvent: Equatable {
    case launch
    case documentOpened
    case documentClosed
    case sceneDidEnterBackground
    case sceneWillEnterForeground
    case sceneDidBecomeActive
    case willTerminate
}

protocol LifecycleEvents: AnyObject {
    func record(_ event: LifecycleEvent)
}

enum CrashSessionMarkerState: String, Codable, Equatable, Sendable {
    case active
    case backgrounded
    case clean
}

/// `$APP_DATA/diagnostics/session.json` contents.
struct CrashSessionMarker: Codable, Equatable, Sendable {
    let state: CrashSessionMarkerState
    let bootID: String
    let atUnix: Int64

    enum CodingKeys: String, CodingKey {
        case state
        case bootID = "boot_id"
        case atUnix = "at_unix"
    }
}

/// Owns the unclean-exit marker transitions. Marker exists only while a
/// document session is open; `backgrounded` is always persisted after the
/// save attempt, independent of save success.
final class CrashLifecycleCoordinator: LifecycleEvents {
    let writer: CrashLogWriter
    let clock: CrashClock
    let capture: CrashCapture
    let bootID: String
    let markerURL: URL

    private let saveHook: () -> Bool
    private let storage: CrashLogStorage
    private(set) var documentSessionOpen = false

    init(
        writer: CrashLogWriter,
        clock: CrashClock = SystemClock(),
        context: CrashContext = .current(),
        bootID: String = UUID().uuidString,
        saveHook: @escaping () -> Bool = { true }
    ) {
        self.writer = writer
        self.clock = clock
        capture = CrashCapture(writer: writer, clock: clock, context: context)
        self.bootID = bootID
        markerURL = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.sessionMarkerFileName
        )
        self.saveHook = saveHook
        storage = writer.storage
    }

    func record(_ event: LifecycleEvent) {
        switch event {
        case .launch:
            processLaunch()
        case .documentOpened:
            documentSessionOpen = true
            writeMarker(.active)
        case .documentClosed:
            documentSessionOpen = false
            try? storage.remove(markerURL)
        case .sceneDidEnterBackground:
            enterBackground()
        case .sceneWillEnterForeground, .sceneDidBecomeActive:
            guard documentSessionOpen else { return }
            writeMarker(.active)
        case .willTerminate:
            terminate()
        }
    }

    private enum PreviousMarker {
        case absent
        case valid(CrashSessionMarker)
        case corrupt
    }

    private func processLaunch() {
        documentSessionOpen = false
        switch previousMarker() {
        case .absent:
            break
        case .valid(let marker):
            if marker.state == .active {
                capture.recordUnclean()
            }
            try? storage.remove(markerURL)
        case .corrupt:
            capture.recordUnclean()
            try? storage.remove(markerURL)
        }
    }

    private func previousMarker() -> PreviousMarker {
        guard storage.exists(markerURL) else { return .absent }
        do {
            guard let data = try storage.readIfPresent(markerURL) else {
                return .absent
            }
            guard !data.isEmpty else { return .corrupt }
            let marker = try JSONDecoder().decode(CrashSessionMarker.self, from: data)
            return .valid(marker)
        } catch {
            return .corrupt
        }
    }

    private func enterBackground() {
        guard documentSessionOpen else { return }
        let saved = saveHook()
        if !saved {
            capture.recordSaveFailed()
        }
        writeMarker(.backgrounded)
    }

    private func terminate() {
        guard documentSessionOpen else { return }
        let saved = saveHook()
        if !saved {
            capture.recordSaveFailed()
        }
        writeMarker(.clean)
        documentSessionOpen = false
    }

    private func writeMarker(_ state: CrashSessionMarkerState) {
        let marker = CrashSessionMarker(
            state: state,
            bootID: bootID,
            atUnix: clock.nowUnix
        )
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(marker) else {
            crashLog.error("crash log session marker encode failed")
            return
        }
        do {
            try storage.writeAtomically(data, to: markerURL)
        } catch {
            crashLog.error("crash log session marker write failed")
        }
    }
}
