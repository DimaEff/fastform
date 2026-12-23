import Foundation
import XCTest
@testable import FastFormDemo

/// Crash log C10 (`design/50 §11`): schema/dictionary parity, writer
/// rotation/serialization/failure isolation, unclean marker transitions,
/// exception marker, MetricKit and poisoned status capture.
final class CrashLogTests: XCTestCase {
    // MARK: - Helpers

    private static let repositoryRoot: URL = {
        if let root = ProcessInfo.processInfo.environment["FASTFORM_REPO_ROOT"] {
            return URL(fileURLWithPath: root)
        }
        return URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }()

    private func makeTempRoot() -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(
            "fastform-crash-\(UUID().uuidString)",
            isDirectory: true
        )
        try? FileManager.default.createDirectory(
            at: root,
            withIntermediateDirectories: true
        )
        return root
    }

    private func cleanup(_ root: URL) {
        try? FileManager.default.removeItem(at: root)
    }

    private func makeContext() -> CrashContext {
        CrashContext(
            app: CrashApp(version: "0.5.0", build: "42", apiVersion: 3),
            os: CrashOs(platform: .ios, version: "27.2")
        )
    }

    private func makeRecord(
        kind: CrashKind = .uncleanExit,
        atUnix: Int64,
        code: CrashCode = .crashUnclean,
        state: CrashState? = nil,
        version: String = "0.5.0"
    ) -> CrashRecord {
        CrashRecord(
            kind: kind,
            atUnix: atUnix,
            app: CrashApp(version: version, build: "42", apiVersion: 3),
            os: CrashOs(platform: .ios, version: "27.2"),
            state: state,
            code: code
        )
    }

    private func flush(_ writer: CrashLogWriter) {
        let done = expectation(description: "crash writer flush")
        writer.flush { done.fulfill() }
        wait(for: [done], timeout: 5)
    }

    private func waitForWrite(
        _ writer: CrashLogWriter,
        _ record: CrashRecord
    ) -> CrashLogWriteError? {
        let done = expectation(description: "crash writer completion")
        var failure: CrashLogWriteError?
        writer.enqueue(record) { result in
            if case let .failure(error) = result {
                failure = error
            }
            done.fulfill()
        }
        wait(for: [done], timeout: 5)
        return failure
    }

    private func readLines(_ writer: CrashLogWriter) throws -> [String] {
        guard FileManager.default.fileExists(atPath: writer.fileURL.path) else {
            return []
        }
        let text = try String(contentsOf: writer.fileURL, encoding: .utf8)
        XCTAssertTrue(text.hasSuffix("\n"), "each record ends with a newline")
        return text.split(separator: "\n", omittingEmptySubsequences: false)
            .dropLast()
            .map(String.init)
    }

    private func readRecords(_ writer: CrashLogWriter) throws -> [CrashRecord] {
        try readLines(writer).map { line in
            try CrashRecordCodec.decode(Data(line.utf8))
        }
    }

    private func readMarker(_ writer: CrashLogWriter) throws -> CrashSessionMarker? {
        let url = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.sessionMarkerFileName
        )
        guard FileManager.default.fileExists(atPath: url.path) else {
            return nil
        }
        let data = try Data(contentsOf: url)
        return try JSONDecoder().decode(CrashSessionMarker.self, from: data)
    }

    private func assertRecordHasNoPrivateText(
        _ record: CrashRecord,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        guard let data = try? CrashRecordCodec.encodeCompact(record),
              let text = String(data: data, encoding: .utf8) else {
            XCTFail("record must encode as compact JSON", file: file, line: line)
            return
        }
        XCTAssertTrue(CrashRecordCodec.validate(record), file: file, line: line)
        XCTAssertLessThanOrEqual(data.count, CrashLogWriter.maxRecordBytes, file: file, line: line)
        XCTAssertEqual(text.filter { $0 == "/" }.count, 1, "only schema slash", file: file, line: line)
        XCTAssertTrue(text.contains("\"schema\":\"fastform.crash/1\""), file: file, line: line)
        XCTAssertFalse(text.contains("@"), file: file, line: line)
        XCTAssertFalse(text.contains("\\"), file: file, line: line)
        XCTAssertFalse(text.contains("Users"), file: file, line: line)
        XCTAssertFalse(text.contains(".fastform"), file: file, line: line)
        XCTAssertFalse(text.contains("alice"), file: file, line: line)
        XCTAssertFalse(CrashSchemaRules.containsUUID(text), file: file, line: line)
    }

    private final class FailingCrashStorage: CrashLogStorage {
        func readIfPresent(_ url: URL) throws -> Data? { nil }

        func writeAtomically(_ data: Data, to url: URL) throws {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(EACCES))
        }

        func remove(_ url: URL) throws {}
        func exists(_ url: URL) -> Bool { false }
    }

    private final class BlockingCrashStorage: CrashLogStorage {
        let started = DispatchSemaphore(value: 0)
        let release = DispatchSemaphore(value: 0)

        func readIfPresent(_ url: URL) throws -> Data? { nil }

        func writeAtomically(_ data: Data, to url: URL) throws {
            started.signal()
            _ = release.wait(timeout: .now() + 5)
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(EIO))
        }

        func remove(_ url: URL) throws {}
        func exists(_ url: URL) -> Bool { false }
    }

    // MARK: - Schema and dictionary

    func testCrashRecordNeverContainsPiiOrPathsAllPaths() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let clock = FixedClock(1_766_400_000)
        let hostile = CrashContext(
            appVersion: "1.2.3/Users/alice/secret.fastform",
            build: "42@example.com",
            apiVersion: 3,
            osPlatform: "ios/../../Users/alice",
            osVersion: "27.2\"/Users/alice/notes.fastform"
        )
        let capture = CrashCapture(writer: writer, clock: clock, context: hostile)
        let state = CrashState(phase: .drawing, tool: .brush, documentBucket: .upTo100)

        let unclean = capture.recordUnclean()
        let metricKit = capture.recordMetricKit(
            payload: "/Users/alice/Library/notes.fastform alice@example.com",
            stack: "0 CoreFoundation 1 FastForm 11111111-2222-3333-4444-555555555555",
            exceptionType: "CustomSecretException"
        )
        let poisoned = try XCTUnwrap(capture.recordPoisoned(
            status: CrashCapture.poisonedStatus,
            message: "/Users/alice panic alice@example.com",
            state: state
        ))

        let markerURL = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.exceptionMarkerFileName
        )
        let marker = try XCTUnwrap(ExceptionMarkerWriter(url: markerURL))
        XCTAssertTrue(marker.record(exceptionClass: "/Users/alice/CustomException"))
        let exception = try XCTUnwrap(capture.recordExceptionMarker(markerURL: markerURL))

        let records = [unclean, metricKit, poisoned, exception]
        XCTAssertEqual(records.count, 4)
        for record in records {
            assertRecordHasNoPrivateText(record)
        }
        XCTAssertEqual(unclean.code, .crashUnclean)
        XCTAssertEqual(metricKit.kind, .osCrash)
        XCTAssertEqual(metricKit.code, .crashMetricKit)
        XCTAssertEqual(poisoned.kind, .panic)
        XCTAssertEqual(poisoned.code, .ffiPoisoned)
        XCTAssertEqual(exception.kind, .exception)
        XCTAssertEqual(exception.code, .crashUnknown)

        flush(writer)
        let raw = try String(contentsOf: writer.fileURL, encoding: .utf8)
        XCTAssertFalse(raw.contains("@"))
        XCTAssertFalse(raw.contains("Users"))
        XCTAssertFalse(raw.contains(".fastform"))
        XCTAssertFalse(raw.contains("alice"))
        XCTAssertFalse(raw.contains("CustomSecretException"))
        XCTAssertFalse(raw.contains("11111111-2222-3333-4444-555555555555"))
        XCTAssertEqual(try readRecords(writer).count, 4)
    }

    func testCrashSwiftDictionaryMatchesJsonSchema() throws {
        let schemaURL = Self.repositoryRoot.appendingPathComponent(
            "contracts/schema/crash.json"
        )
        let data = try Data(contentsOf: schemaURL)
        let root = try XCTUnwrap(
            JSONSerialization.jsonObject(with: data) as? [String: Any]
        )
        let defs = try XCTUnwrap(root["$defs"] as? [String: Any])

        func tokens(_ defName: String) throws -> Set<String> {
            let def = try XCTUnwrap(defs[defName] as? [String: Any])
            let choices = try XCTUnwrap(def["oneOf"] as? [[String: Any]])
            return Set(choices.compactMap { $0["const"] as? String })
        }

        XCTAssertEqual(try tokens("CrashCode"), Set(CrashCode.allTokens))
        XCTAssertEqual(try tokens("CrashKind"), Set(CrashKind.allTokens))
        XCTAssertEqual(try tokens("CrashPlatform"), Set(CrashPlatform.allTokens))
        XCTAssertEqual(try tokens("CrashPhase"), Set(CrashPhase.allTokens))
        XCTAssertEqual(try tokens("CrashTool"), Set(CrashTool.allTokens))
        XCTAssertEqual(try tokens("CrashDocumentBucket"), Set(CrashDocumentBucket.allTokens))

        XCTAssertEqual(CrashCode.normalize("crash.unclean"), .crashUnclean)
        XCTAssertEqual(CrashCode.normalize("made.up"), .crashUnknown)
        XCTAssertEqual(CrashCode.normalize("/Users/alice"), .crashUnknown)
        XCTAssertEqual(CrashPlatform.normalize("ios"), .ios)
        XCTAssertEqual(CrashPlatform.normalize("visionos"), .unknown)
        XCTAssertEqual(CrashPlatform.normalize(""), .unknown)
        XCTAssertEqual(CrashCode.allTokens.count, 12)
    }

    // MARK: - Writer

    func testCrashLogRotationBoundsRecordsAndBytes() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)

        // Record-count bound: 40 compact records keep only the newest 32.
        for index in 0..<40 {
            let failure = waitForWrite(writer, makeRecord(atUnix: Int64(index)))
            XCTAssertNil(failure, "record \(index) is accepted")
        }
        var records = try readRecords(writer)
        XCTAssertEqual(records.count, CrashLogWriter.maxRecords)
        XCTAssertEqual(records.map(\.atUnix), Array(8..<40).map(Int64.init))
        XCTAssertLessThanOrEqual(
            try Data(contentsOf: writer.fileURL).count,
            CrashLogWriter.maxFileBytes
        )

        // File-byte bound: 32 records of exactly 2048 bytes exceed 64 KiB.
        let byteRoot = makeTempRoot()
        defer { cleanup(byteRoot) }
        let byteWriter = CrashLogWriter(rootURL: byteRoot)
        var padding = 1800
        var template = makeRecord(
            atUnix: 1_000,
            version: "1.0." + String(repeating: "9", count: padding)
        )
        while try CrashRecordCodec.encodeCompact(template).count < CrashLogWriter.maxRecordBytes {
            padding += 1
            template = makeRecord(
                atUnix: 1_000,
                version: "1.0." + String(repeating: "9", count: padding)
            )
        }
        XCTAssertEqual(
            try CrashRecordCodec.encodeCompact(template).count,
            CrashLogWriter.maxRecordBytes
        )

        for index in 0..<32 {
            let oversizedVersion = "1.0." + String(repeating: "9", count: padding)
            let record = makeRecord(atUnix: 1_000 + Int64(index), version: oversizedVersion)
            XCTAssertEqual(
                try CrashRecordCodec.encodeCompact(record).count,
                CrashLogWriter.maxRecordBytes
            )
            XCTAssertNil(waitForWrite(byteWriter, record))
        }
        let byteRecords = try readRecords(byteWriter)
        let fileBytes = try Data(contentsOf: byteWriter.fileURL).count
        XCTAssertEqual(byteRecords.count, 31, "byte ceiling drops the oldest record first")
        XCTAssertEqual(byteRecords.first?.atUnix, 1_001)
        XCTAssertEqual(byteRecords.last?.atUnix, 1_031)
        XCTAssertLessThanOrEqual(fileBytes, CrashLogWriter.maxFileBytes)
        XCTAssertEqual(fileBytes, 31 * (CrashLogWriter.maxRecordBytes + 1))
        for record in byteRecords {
            XCTAssertLessThanOrEqual(
                try CrashRecordCodec.encodeCompact(record).count,
                CrashLogWriter.maxRecordBytes
            )
        }

        // Atomic temp -> fsync -> rename leaves no temporary files behind.
        let directoryEntries = try FileManager.default.contentsOfDirectory(
            atPath: byteWriter.directoryURL.path
        )
        XCTAssertEqual(directoryEntries, [CrashLogWriter.crashLogFileName])

        let directoryAttributes = try FileManager.default.attributesOfItem(
            atPath: byteWriter.directoryURL.path
        )
        let fileAttributes = try FileManager.default.attributesOfItem(
            atPath: byteWriter.fileURL.path
        )
        XCTAssertEqual(
            (directoryAttributes[.posixPermissions] as? NSNumber)?.intValue,
            0o700
        )
        XCTAssertEqual(
            (fileAttributes[.posixPermissions] as? NSNumber)?.intValue,
            0o600
        )
    }

    func testCrashLogConcurrentWritesAreSerialized() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)

        let producers = DispatchGroup()
        let workers = 8
        let perWorker = 5
        for worker in 0..<workers {
            producers.enter()
            DispatchQueue.global(qos: .userInitiated).async {
                for offset in 0..<perWorker {
                    let index = worker * perWorker + offset
                    writer.enqueue(self.makeRecord(atUnix: Int64(index)))
                }
                producers.leave()
            }
        }
        XCTAssertEqual(producers.wait(timeout: .now() + 5), .success)
        flush(writer)

        let lines = try readLines(writer)
        XCTAssertEqual(lines.count, CrashLogWriter.maxRecords)
        let records = try readRecords(writer)
        XCTAssertEqual(records.map(\.atUnix), Array(8..<40).map(Int64.init))
        XCTAssertEqual(Set(records.map(\.atUnix)).count, 32)
        let fileBytes = try Data(contentsOf: writer.fileURL).count
        XCTAssertLessThanOrEqual(fileBytes, CrashLogWriter.maxFileBytes)
        XCTAssertEqual(
            try FileManager.default.contentsOfDirectory(atPath: writer.directoryURL.path),
            [CrashLogWriter.crashLogFileName]
        )
        for line in lines {
            let decoded = try CrashRecordCodec.decode(Data(line.utf8))
            XCTAssertTrue(CrashRecordCodec.validate(decoded))
        }
    }

    func testCrashWriterFailureDoesNotCrashOrBlock() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }

        let failing = CrashLogWriter(rootURL: root, storage: FailingCrashStorage())
        let failed = waitForWrite(failing, makeRecord(atUnix: 1))
        XCTAssertEqual(failed, .storageFailed)
        XCTAssertFalse(FileManager.default.fileExists(atPath: failing.fileURL.path))

        let blockingWriter = CrashLogWriter(
            rootURL: makeTempRoot(),
            storage: BlockingCrashStorage()
        )
        defer { cleanup(blockingWriter.rootURL) }

        // The caller returns immediately even while the serial queue is stuck
        // inside a storage call (UI and startup are never blocked).
        let storage = try XCTUnwrap(blockingWriter.storage as? BlockingCrashStorage)
        let done = expectation(description: "blocked write completes")
        let started = Date()
        blockingWriter.enqueue(makeRecord(atUnix: 2)) { result in
            if case let .failure(error) = result {
                XCTAssertEqual(error, .storageFailed)
            } else {
                XCTFail("blocked storage write must report storageFailed")
            }
            done.fulfill()
        }
        let enqueueDuration = Date().timeIntervalSince(started)
        XCTAssertLessThan(enqueueDuration, 0.25, "enqueue must not block the caller")
        XCTAssertEqual(storage.started.wait(timeout: .now() + 2), .success)
        storage.release.signal()
        wait(for: [done], timeout: 5)
    }

    // MARK: - Unclean marker lifecycle

    func testUncleanMarkerStateTransitions() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let clock = FixedClock(1_766_400_000)
        var saves = 0
        let coordinator = CrashLifecycleCoordinator(
            writer: writer,
            clock: clock,
            context: makeContext(),
            bootID: "boot-1",
            saveHook: {
                saves += 1
                return true
            }
        )

        coordinator.record(.launch)
        XCTAssertNil(try readMarker(writer))

        coordinator.record(.documentOpened)
        XCTAssertEqual(try readMarker(writer)?.state, .active)
        XCTAssertEqual(try readMarker(writer)?.bootID, "boot-1")
        XCTAssertEqual(try readMarker(writer)?.atUnix, 1_766_400_000)

        clock.advance(by: 5)
        coordinator.record(.sceneDidEnterBackground)
        XCTAssertEqual(try readMarker(writer)?.state, .backgrounded)
        XCTAssertEqual(try readMarker(writer)?.atUnix, 1_766_400_005)
        XCTAssertEqual(saves, 1)

        clock.advance(by: 5)
        coordinator.record(.sceneWillEnterForeground)
        XCTAssertEqual(try readMarker(writer)?.state, .active)

        coordinator.record(.sceneDidEnterBackground)
        coordinator.record(.sceneDidBecomeActive)
        XCTAssertEqual(try readMarker(writer)?.state, .active)

        clock.advance(by: 5)
        coordinator.record(.willTerminate)
        XCTAssertEqual(try readMarker(writer)?.state, .clean)
        XCTAssertEqual(saves, 3)

        // A clean previous marker produces no crash record on next launch.
        flush(writer)
        XCTAssertTrue(try readRecords(writer).isEmpty)
        let rebooted = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_766_500_000),
            context: makeContext(),
            bootID: "boot-2"
        )
        rebooted.record(.launch)
        XCTAssertNil(try readMarker(writer))
        flush(writer)
        XCTAssertTrue(try readRecords(writer).isEmpty)
    }

    func testUncleanMarkerBackgroundedKillIsNotUnclean() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let first = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1"
        )
        first.record(.launch)
        first.record(.documentOpened)
        first.record(.sceneDidEnterBackground)
        XCTAssertEqual(try readMarker(writer)?.state, .backgrounded)

        // Process is killed in background: no willTerminate, no clean marker.
        let second = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(2_000),
            context: makeContext(),
            bootID: "boot-2"
        )
        second.record(.launch)
        flush(writer)
        let records = try readRecords(writer)
        XCTAssertFalse(records.contains { $0.kind == .uncleanExit })
        XCTAssertTrue(records.isEmpty)
        XCTAssertNil(try readMarker(writer))

        // Explicit termination is the only clean write.
        second.record(.documentOpened)
        second.record(.willTerminate)
        XCTAssertEqual(try readMarker(writer)?.state, .clean)
        let third = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(3_000),
            context: makeContext(),
            bootID: "boot-3"
        )
        third.record(.launch)
        flush(writer)
        XCTAssertTrue(try readRecords(writer).isEmpty)
    }

    func testUncleanMarkerActiveKillIsUnclean() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let first = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1"
        )
        first.record(.launch)
        first.record(.documentOpened)
        XCTAssertEqual(try readMarker(writer)?.state, .active)

        // Killed while active: marker stays `active`.
        let second = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(2_000),
            context: makeContext(),
            bootID: "boot-2"
        )
        second.record(.launch)
        flush(writer)
        var records = try readRecords(writer)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.kind, .uncleanExit)
        XCTAssertEqual(records.first?.code, .crashUnclean)
        XCTAssertEqual(records.first?.atUnix, 2_000)
        XCTAssertEqual(records.first?.state?.phase, .startup)
        XCTAssertNil(try readMarker(writer))

        // Corrupt marker from a previous session is also unclean.
        try FileManager.default.createDirectory(
            at: writer.directoryURL,
            withIntermediateDirectories: true
        )
        let markerURL = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.sessionMarkerFileName
        )
        try Data("{not-json".utf8).write(to: markerURL)
        let third = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(3_000),
            context: makeContext(),
            bootID: "boot-3"
        )
        third.record(.launch)
        flush(writer)
        records = try readRecords(writer)
        XCTAssertEqual(records.count, 2)
        XCTAssertEqual(records.last?.kind, .uncleanExit)
        XCTAssertEqual(records.last?.code, .crashUnclean)
        XCTAssertNil(try readMarker(writer))
    }

    func testUncleanMarkerNoDocumentDoesNotCreateRecord() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let first = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1"
        )
        first.record(.launch)
        first.record(.sceneDidEnterBackground)
        first.record(.sceneWillEnterForeground)
        first.record(.sceneDidBecomeActive)
        first.record(.willTerminate)
        XCTAssertNil(try readMarker(writer))

        // Closing the document removes the marker; background/kill after that
        // must not produce an unclean record.
        first.record(.documentOpened)
        XCTAssertEqual(try readMarker(writer)?.state, .active)
        first.record(.documentClosed)
        XCTAssertNil(try readMarker(writer))
        first.record(.sceneDidEnterBackground)

        let second = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(2_000),
            context: makeContext(),
            bootID: "boot-2"
        )
        second.record(.launch)
        flush(writer)
        XCTAssertTrue(try readRecords(writer).isEmpty)
        XCTAssertNil(try readMarker(writer))
    }

    func testCleanWrittenOnlyOnExplicitTermination() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let coordinator = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1"
        )
        coordinator.record(.launch)
        coordinator.record(.documentOpened)
        coordinator.record(.sceneDidEnterBackground)
        XCTAssertNotEqual(try readMarker(writer)?.state, .clean)
        XCTAssertEqual(try readMarker(writer)?.state, .backgrounded)

        coordinator.record(.sceneWillEnterForeground)
        XCTAssertNotEqual(try readMarker(writer)?.state, .clean)
        XCTAssertEqual(try readMarker(writer)?.state, .active)

        coordinator.record(.willTerminate)
        XCTAssertEqual(try readMarker(writer)?.state, .clean)

        // A later background event after termination cannot overwrite `clean`.
        coordinator.record(.sceneDidEnterBackground)
        XCTAssertEqual(try readMarker(writer)?.state, .clean)
    }

    func testBackgroundAlwaysWritesBackgroundedEvenWhenSaveFails() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        var saveAttempts = 0
        let coordinator = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1",
            saveHook: {
                saveAttempts += 1
                return false
            }
        )
        coordinator.record(.launch)
        coordinator.record(.documentOpened)
        coordinator.record(.sceneDidEnterBackground)
        XCTAssertEqual(saveAttempts, 1)
        XCTAssertEqual(try readMarker(writer)?.state, .backgrounded)
        flush(writer)
        let records = try readRecords(writer)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.code, .saveFailed)
        XCTAssertEqual(records.first?.state?.phase, .saving)

        // Background kill after the failed save is still not unclean.
        let rebooted = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(2_000),
            context: makeContext(),
            bootID: "boot-2"
        )
        rebooted.record(.launch)
        flush(writer)
        let afterReboot = try readRecords(writer)
        XCTAssertEqual(afterReboot.count, 1)
        XCTAssertFalse(afterReboot.contains { $0.kind == .uncleanExit })
        XCTAssertFalse(afterReboot.contains { $0.code == .crashUnclean })
    }

    // MARK: - Capture paths

    func testExceptionMarkerIsFixedSizeAndSignalSafe() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let markerURL = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.exceptionMarkerFileName
        )

        let marker = try XCTUnwrap(ExceptionMarkerWriter(url: markerURL))
        let initialData = try Data(contentsOf: markerURL)
        XCTAssertEqual(initialData.count, ExceptionMarkerLayout.byteCount)
        XCTAssertEqual(initialData.count, 16)

        XCTAssertTrue(marker.record(exceptionClass: "NSRangeException"))
        let written = try Data(contentsOf: markerURL)
        XCTAssertEqual(written.count, ExceptionMarkerLayout.byteCount)
        XCTAssertEqual(ExceptionMarkerReader.readToken(at: markerURL), 3)
        XCTAssertFalse(
            String(decoding: written, as: UTF8.self).contains("NSRange")
        )
        XCTAssertFalse(
            String(decoding: written, as: UTF8.self).contains("Exception")
        )

        let capture = CrashCapture(
            writer: writer,
            clock: FixedClock(1_500),
            context: makeContext()
        )
        let known = try XCTUnwrap(capture.recordExceptionMarker(markerURL: markerURL))
        XCTAssertEqual(known.kind, .exception)
        XCTAssertEqual(known.code, .crashException)
        XCTAssertFalse(FileManager.default.fileExists(atPath: markerURL.path))

        let unknownMarker = try XCTUnwrap(ExceptionMarkerWriter(url: markerURL))
        XCTAssertTrue(unknownMarker.record(exceptionClass: "CustomSecretException"))
        XCTAssertEqual(try Data(contentsOf: markerURL).count, 16)
        let unknown = try XCTUnwrap(capture.recordExceptionMarker(markerURL: markerURL))
        XCTAssertEqual(unknown.kind, .exception)
        XCTAssertEqual(unknown.code, .crashUnknown)

        // Unknown numeric token is normalized to crash.unknown; short/corrupt
        // marker is ignored entirely.
        let rawMarker = try XCTUnwrap(ExceptionMarkerWriter(url: markerURL))
        XCTAssertTrue(rawMarker.record(token: 200))
        let raw = try XCTUnwrap(capture.recordExceptionMarker(markerURL: markerURL))
        XCTAssertEqual(raw.code, .crashUnknown)

        try Data([0x46, 0x46, 0x45]).write(to: markerURL)
        XCTAssertNil(ExceptionMarkerReader.readToken(at: markerURL))
        XCTAssertNil(capture.recordExceptionMarker(markerURL: markerURL))
        XCTAssertFalse(FileManager.default.fileExists(atPath: markerURL.path))

        flush(writer)
        let records = try readRecords(writer)
        XCTAssertEqual(records.count, 3)
        XCTAssertTrue(records.allSatisfy { $0.kind == .exception })
        let rawText = try String(contentsOf: writer.fileURL, encoding: .utf8)
        XCTAssertFalse(rawText.contains("NSRange"))
        XCTAssertFalse(rawText.contains("CustomSecret"))
    }

    func testMetricKitCaptureStoresNoPayload() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let capture = CrashCapture(
            writer: writer,
            clock: FixedClock(1_700),
            context: makeContext()
        )
        let record = capture.recordMetricKit(
            payload: "METRICKIT_PAYLOAD_SECRET /Users/alice/notes.fastform",
            stack: "STACK_FRAME_THREAD_0 alice@example.com",
            exceptionType: "NSInternalInconsistencyException"
        )
        XCTAssertEqual(record.kind, .osCrash)
        XCTAssertEqual(record.code, .crashMetricKit)
        XCTAssertNil(record.state)
        XCTAssertEqual(record.atUnix, 1_700)

        flush(writer)
        let records = try readRecords(writer)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.kind, .osCrash)
        XCTAssertEqual(records.first?.code, .crashMetricKit)
        let raw = try String(contentsOf: writer.fileURL, encoding: .utf8)
        for forbidden in [
            "METRICKIT_PAYLOAD_SECRET",
            "STACK_FRAME_THREAD_0",
            "NSInternalInconsistencyException",
            "alice",
            ".fastform",
        ] {
            XCTAssertFalse(raw.contains(forbidden), "payload leaked: \(forbidden)")
        }
    }

    func testPoisonedStatusWritesPanicCodeWithoutStrings() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let writer = CrashLogWriter(rootURL: root)
        let capture = CrashCapture(
            writer: writer,
            clock: FixedClock(1_800),
            context: makeContext()
        )
        let record = try XCTUnwrap(capture.recordPoisoned(
            status: CrashCapture.poisonedStatus,
            message: "PANIC_MESSAGE_SECRET alice@example.com",
            state: CrashState(phase: .saving, tool: .eraser)
        ))
        XCTAssertEqual(record.kind, .panic)
        XCTAssertEqual(record.code, .ffiPoisoned)
        XCTAssertEqual(record.state?.phase, .saving)
        XCTAssertEqual(record.state?.tool, .eraser)

        // Any other status is not a poisoned FFI boundary and writes nothing.
        XCTAssertNil(capture.recordPoisoned(status: 0, message: "ignored"))
        XCTAssertNil(capture.recordPoisoned(status: 3, message: "ignored"))

        flush(writer)
        let records = try readRecords(writer)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records.first?.kind, .panic)
        XCTAssertEqual(records.first?.code, .ffiPoisoned)
        let raw = try String(contentsOf: writer.fileURL, encoding: .utf8)
        XCTAssertFalse(raw.contains("PANIC_MESSAGE_SECRET"))
        XCTAssertFalse(raw.contains("alice"))
    }

    func testCrashLogDoesNotTouchStoreBootOrDocument() throws {
        let root = makeTempRoot()
        defer { cleanup(root) }
        let fileManager = FileManager.default
        let protected: [(String, Data)] = [
            ("boot.json", Data("{\"boot\":true}".utf8)),
            ("store/trial.json", Data("{\"trial\":3}".utf8)),
            ("store/.fastform", Data("store-format-bytes".utf8)),
            ("documents/notes.fastform", Data("FASTFORM_DOCUMENT_BYTES".utf8)),
            ("exports/page.png", Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])),
            ("exports/page.pdf", Data("%PDF-1.7 page bytes".utf8)),
        ]
        for (relative, data) in protected {
            let url = root.appendingPathComponent(relative)
            try fileManager.createDirectory(
                at: url.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            try data.write(to: url)
        }

        let writer = CrashLogWriter(rootURL: root)
        let capture = CrashCapture(
            writer: writer,
            clock: FixedClock(1_900),
            context: makeContext()
        )
        capture.recordUnclean()
        capture.recordMetricKit(payload: "ignored")
        capture.recordPoisoned(status: CrashCapture.poisonedStatus, message: "ignored")

        let coordinator = CrashLifecycleCoordinator(
            writer: writer,
            clock: FixedClock(1_900),
            context: makeContext(),
            bootID: "boot-1"
        )
        coordinator.record(.documentOpened)
        coordinator.record(.sceneDidEnterBackground)
        coordinator.record(.sceneWillEnterForeground)
        coordinator.record(.willTerminate)
        flush(writer)

        for (relative, expected) in protected {
            let actual = try Data(contentsOf: root.appendingPathComponent(relative))
            XCTAssertEqual(actual, expected, "\(relative) must not change")
        }
        let enumerator = try XCTUnwrap(fileManager.enumerator(atPath: root.path))
        var addedOutsideDiagnostics: [String] = []
        while case let path as String = enumerator.nextObject() {
            let isOriginal = protected.contains { $0.0 == path }
            let isDirectory = protected.contains { $0.0.hasPrefix(path + "/") }
            if !isOriginal && !isDirectory && !path.hasPrefix("diagnostics") {
                addedOutsideDiagnostics.append(path)
            }
        }
        XCTAssertTrue(
            addedOutsideDiagnostics.isEmpty,
            "only diagnostics may be added: \(addedOutsideDiagnostics)"
        )
        XCTAssertTrue(
            fileManager.fileExists(
                atPath: writer.fileURL.path
            ),
            "crash log lives under $APP_DATA/diagnostics"
        )
    }
}
