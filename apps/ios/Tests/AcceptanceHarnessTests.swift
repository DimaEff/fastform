import Foundation
import XCTest
@testable import FastFormDemo

/// Acceptance-mode gating, W1-A scope validation, probe wiring and the
/// app-lifecycle wrapper over the crash coordinator (`design/50 §11.2`,
/// `§12.2–12.3`). Every test uses a temporary directory and injected
/// time/emitter; no test reads a real clock or claims device numbers.
final class AcceptanceHarnessTests: XCTestCase {
    private final class ScriptedClock {
        private var remaining: [UInt64]
        private let lock = NSLock()

        init(_ values: [UInt64]) {
            remaining = values
        }

        func next() -> UInt64 {
            lock.lock()
            defer { lock.unlock() }
            precondition(!remaining.isEmpty, "clock script exhausted")
            return remaining.removeFirst()
        }
    }

    private final class EventCollector {
        private let lock = NSLock()
        private var storage: [AcceptanceSignpostRecord] = []

        func append(_ record: AcceptanceSignpostRecord) {
            lock.lock()
            storage.append(record)
            lock.unlock()
        }

        var records: [AcceptanceSignpostRecord] {
            lock.lock()
            defer { lock.unlock() }
            return storage
        }
    }

    private func makeTempDirectory(_ prefix: String = "fastform-acceptance-harness") -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
            "\(prefix)-\(UUID().uuidString)",
            isDirectory: true
        )
        try? FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true
        )
        addTeardownBlock {
            try? FileManager.default.removeItem(at: directory)
        }
        return directory
    }

    private func readText(_ url: URL) throws -> String {
        try String(contentsOf: url, encoding: .utf8)
    }

    private func rows(in directory: URL) throws -> [AcceptanceCsvRow] {
        let url = directory.appendingPathComponent("metrics.csv")
        guard FileManager.default.fileExists(atPath: url.path) else { return [] }
        return try AcceptanceCsvSchema.parse(try readText(url))
    }

    private func makeContext() -> CrashContext {
        CrashContext(
            app: CrashApp(version: "0.5.0", build: "5", apiVersion: 3),
            os: CrashOs(platform: .ios, version: "27.2")
        )
    }

    private func flush(_ writer: CrashLogWriter) {
        let done = expectation(description: "crash writer flush")
        writer.flush { done.fulfill() }
        wait(for: [done], timeout: 5)
    }

    private func readRecords(_ writer: CrashLogWriter) throws -> [CrashRecord] {
        guard FileManager.default.fileExists(atPath: writer.fileURL.path) else {
            return []
        }
        let text = try String(contentsOf: writer.fileURL, encoding: .utf8)
        return try text.split(separator: "\n").map { line in
            try CrashRecordCodec.decode(Data(line.utf8))
        }
    }

    private func readMarker(_ writer: CrashLogWriter) throws -> CrashSessionMarker? {
        let url = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.sessionMarkerFileName
        )
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try JSONDecoder().decode(CrashSessionMarker.self, from: Data(contentsOf: url))
    }

    private func writeMarker(
        _ marker: CrashSessionMarker,
        to writer: CrashLogWriter
    ) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        try LocalCrashLogStorage().writeAtomically(
            try encoder.encode(marker),
            to: writer.directoryURL.appendingPathComponent(
                CrashLogWriter.sessionMarkerFileName
            )
        )
    }

    // MARK: - Mode gating and W1-A scope

    func testAcceptanceModeRequiresExplicitOptInAndInactiveWritesNoCsv() throws {
        XCTAssertEqual(
            AcceptanceHarness.resolveMode(environment: [:], arguments: []),
            .inactive
        )
        XCTAssertEqual(
            AcceptanceHarness.resolveMode(
                environment: [AcceptanceHarness.acceptanceEnvironmentKey: "0"],
                arguments: []
            ),
            .inactive
        )
        XCTAssertEqual(
            AcceptanceHarness.resolveMode(
                environment: [AcceptanceHarness.acceptanceEnvironmentKey: "1"],
                arguments: []
            ),
            .active(.cold)
        )
        XCTAssertEqual(
            AcceptanceHarness.resolveMode(
                environment: [:],
                arguments: [AcceptanceHarness.acceptanceArgument]
            ),
            .active(.cold)
        )
        XCTAssertEqual(
            AcceptanceHarness.resolveMode(
                environment: [
                    AcceptanceHarness.acceptanceEnvironmentKey: "1",
                    AcceptanceHarness.w1aScopeEnvironmentKey: "w1a.warm",
                ],
                arguments: []
            ),
            .active(.warm)
        )
        XCTAssertEqual(
            AcceptanceHarness.resolveMode(
                environment: [
                    AcceptanceHarness.acceptanceEnvironmentKey: "1",
                    AcceptanceHarness.w1aScopeEnvironmentKey: "w1a.other",
                ],
                arguments: []
            ),
            .inactive,
            "an unknown W1-A scope must fail closed"
        )

        let directory = makeTempDirectory()
        let harness = AcceptanceHarness(
            mode: .inactive,
            directory: directory,
            clock: { 1_000 }
        )
        XCTAssertFalse(harness.isActive)
        XCTAssertNil(harness.activeW1AScope)
        XCTAssertNil(harness.beginMeasurement())
        XCTAssertNil(harness.timestamp())
        harness.beginLaunch()
        harness.markFirstFrame()
        harness.beginActivation()
        harness.markActivated()
        harness.markFirstInk()
        harness.recordW1ALatency(deliveredTouchNs: 1, presentedNs: 10)
        harness.recordRestyle(startNs: 1, endNs: 10)
        harness.recordPreviewReplay(startNs: 1, endNs: 10, samples: 10)
        harness.recordImportFinish(startNs: 1, endNs: 10)
        harness.flush()
        XCTAssertFalse(
            FileManager.default.fileExists(
                atPath: directory.appendingPathComponent("metrics.csv").path
            ),
            "inactive normal runs must not create metrics.csv"
        )
    }

    func testW1AScopeIsClosedEnumAndConfiguredScopeSelectsRow() throws {
        XCTAssertEqual(AcceptanceW1AScope.allCases, [.cold, .warm])
        XCTAssertEqual(AcceptanceW1AScope.cold.rawValue, "w1a.cold")
        XCTAssertEqual(AcceptanceW1AScope.warm.rawValue, "w1a.warm")
        XCTAssertEqual(AcceptanceScope.w1aCold, "w1a.cold")
        XCTAssertEqual(AcceptanceScope.w1aWarm, "w1a.warm")

        let coldDirectory = makeTempDirectory()
        let cold = AcceptanceHarness(
            mode: .active(.cold),
            directory: coldDirectory,
            clock: { 1_000 },
            emit: { _ in }
        )
        XCTAssertEqual(cold.activeW1AScope, .cold)
        cold.recordW1ALatency(deliveredTouchNs: 100, presentedNs: 350)
        let coldRows = try rows(in: coldDirectory)
        XCTAssertEqual(coldRows.count, 1)
        XCTAssertEqual(coldRows[0].metric, "w1a.latency")
        XCTAssertEqual(coldRows[0].scope, "w1a.cold")
        XCTAssertEqual(coldRows[0].durationNs, 250)

        let warmDirectory = makeTempDirectory()
        let warm = AcceptanceHarness(
            mode: .active(.warm),
            directory: warmDirectory,
            clock: { 1_000 },
            emit: { _ in }
        )
        XCTAssertEqual(warm.activeW1AScope, .warm)
        warm.recordW1ALatency(deliveredTouchNs: 100, presentedNs: 350)
        let warmRows = try rows(in: warmDirectory)
        XCTAssertEqual(warmRows.count, 1)
        XCTAssertEqual(warmRows[0].scope, "w1a.warm")
        XCTAssertEqual(warmRows[0].durationNs, 250)
    }

    func testActiveHarnessWiresW8AndProbeMetricsWithInjectedClock() throws {
        let directory = makeTempDirectory()
        let clock = ScriptedClock([
            1_000_000,
            251_000_000,
            300_000_000,
            320_000_000,
            350_000_000,
        ])
        let collector = EventCollector()
        let harness = AcceptanceHarness(
            mode: .active(.cold),
            directory: directory,
            target: "proxy",
            clock: { clock.next() },
            emit: { collector.append($0) }
        )
        harness.beginLaunch()
        harness.markFirstFrame()
        harness.beginActivation()
        harness.markActivated()
        harness.markFirstInk()
        harness.recordW1ALatency(deliveredTouchNs: 400_000_000, presentedNs: 410_000_000)
        harness.recordRestyle(startNs: 500_000_000, endNs: 512_000_000)
        harness.recordPreviewReplay(startNs: 600_000_000, endNs: 602_000_000, samples: 2000)
        harness.recordImportFinish(startNs: 700_000_000, endNs: 705_000_000)

        let records = collector.records
        XCTAssertEqual(
            Set(records.map(\.name)),
            [
                "app.first_frame",
                "app.launch",
                "app.activation",
                "stroke.first_ink",
                "acceptance.w1a",
                "edit.restyle",
                "stroke.preview_replay",
                "import.resource.finish",
            ]
        )
        let csvRows = try rows(in: directory)
        XCTAssertEqual(csvRows.count, 7)
        XCTAssertEqual(Set(csvRows.map(\.metric)), [
            "w1a.latency",
            "w8.cold_start",
            "w8.activation",
            "w8.first_stroke",
            "edit.restyle",
            "stroke.preview_replay",
            "import.resource.finish",
        ])
        XCTAssertEqual(Set(csvRows.map(\.target)), ["proxy"])
        let byMetric = Dictionary(grouping: csvRows, by: \.metric)
        XCTAssertEqual(byMetric["w8.cold_start"]?.map(\.durationNs), [250_000_000])
        XCTAssertEqual(byMetric["w8.activation"]?.map(\.durationNs), [20_000_000])
        XCTAssertEqual(byMetric["w8.first_stroke"]?.map(\.durationNs), [50_000_000])
        XCTAssertEqual(byMetric["w1a.latency"]?.map(\.durationNs), [10_000_000])
        XCTAssertEqual(byMetric["edit.restyle"]?.map(\.durationNs), [12_000_000])
        XCTAssertEqual(byMetric["stroke.preview_replay"]?.map(\.durationNs), [2_000_000])
        XCTAssertEqual(byMetric["import.resource.finish"]?.map(\.durationNs), [5_000_000])
        for row in csvRows {
            XCTAssertNoThrow(try AcceptanceCsvSchema.validate(row))
        }
    }

    func testProxyTargetAcceptedAndUnknownTargetFallsBack() throws {
        XCTAssertTrue(AcceptanceCsvSchema.allowedTargets.contains("proxy"))
        XCTAssertEqual(PerformanceTarget.effective("proxy"), "proxy")
        XCTAssertEqual(
            PerformanceTarget.effective("not-a-target"),
            PerformanceTarget.current
        )
        XCTAssertEqual(
            PerformanceTarget.effective(nil),
            PerformanceTarget.current
        )

        let directory = makeTempDirectory()
        let recorder = PerformanceMetricsRecorder(directory: directory, target: "proxy")
        recorder.record(.importResourceFinish, durationNs: 42, scope: "import")
        try recorder.flush()
        let proxyRows = try rows(in: directory)
        XCTAssertEqual(proxyRows.count, 1)
        XCTAssertEqual(proxyRows[0].target, "proxy")
        XCTAssertNoThrow(try AcceptanceCsvSchema.validate(proxyRows[0]))

        let fallbackDirectory = makeTempDirectory()
        let fallback = PerformanceMetricsRecorder(
            directory: fallbackDirectory,
            target: "bogus"
        )
        fallback.record(.importResourceFinish, durationNs: 42, scope: "import")
        try fallback.flush()
        let fallbackRows = try rows(in: fallbackDirectory)
        XCTAssertEqual(fallbackRows.count, 1)
        XCTAssertEqual(fallbackRows[0].target, PerformanceTarget.current)
        XCTAssertNoThrow(try AcceptanceCsvSchema.validate(fallbackRows[0]))
    }

    func testProbeWiringRejectsInvalidPreviewSamplesAndBounds() throws {
        let directory = makeTempDirectory()
        let harness = AcceptanceHarness(
            mode: .active(.cold),
            directory: directory,
            clock: { 1_000 },
            emit: { _ in }
        )
        harness.recordPreviewReplay(startNs: 1, endNs: 2, samples: 0)
        harness.recordPreviewReplay(startNs: 1, endNs: 2, samples: 2001)
        XCTAssertTrue(try rows(in: directory).isEmpty)

        harness.recordPreviewReplay(startNs: 10, endNs: 14, samples: 1)
        harness.recordPreviewReplay(startNs: 20, endNs: 25, samples: 2000)
        let csvRows = try rows(in: directory)
        XCTAssertEqual(csvRows.count, 2)
        XCTAssertEqual(csvRows.map(\.durationNs), [4, 5])
        XCTAssertEqual(Set(csvRows.map(\.scope)), ["samples=2000"])
    }

    func testActivationOrderingAndW8Idempotence() throws {
        let directory = makeTempDirectory()
        let clock = ScriptedClock([100, 150, 200])
        let harness = AcceptanceHarness(
            mode: .active(.cold),
            directory: directory,
            clock: { clock.next() },
            emit: { _ in }
        )
        harness.markFirstInk()
        harness.markActivated()
        harness.beginActivation()
        XCTAssertEqual(try rows(in: directory).map(\.metric), ["w8.activation"])
        XCTAssertEqual(try rows(in: directory)[0].durationNs, 50)
        harness.markFirstInk()
        XCTAssertEqual(try rows(in: directory).map(\.metric), ["w8.activation", "w8.first_stroke"])
        XCTAssertEqual(try rows(in: directory)[1].durationNs, 100)

        // Repeated calls are idempotent and must not consume more clock ticks.
        harness.beginActivation()
        harness.markActivated()
        harness.markFirstInk()
        XCTAssertEqual(try rows(in: directory).count, 2)

        let pointDirectory = makeTempDirectory()
        let pointHarness = AcceptanceHarness(
            mode: .active(.cold),
            directory: pointDirectory,
            clock: { 500 },
            emit: { _ in }
        )
        pointHarness.markFirstFrame()
        XCTAssertTrue(try rows(in: pointDirectory).isEmpty)
        pointHarness.beginLaunch()
        pointHarness.markFirstFrame()
        XCTAssertTrue(
            try rows(in: pointDirectory).isEmpty,
            "markFirstFrame only closes an interval after beginLaunch and runs once"
        )
    }

    func testConcurrentProbeRecordsAreSerialized() throws {
        let directory = makeTempDirectory()
        let harness = AcceptanceHarness(
            mode: .active(.cold),
            directory: directory,
            clock: { 1_000 },
            emit: { _ in }
        )
        DispatchQueue.concurrentPerform(iterations: 50) { index in
            harness.recordW1ALatency(
                deliveredTouchNs: UInt64(100 + index),
                presentedNs: UInt64(110 + index)
            )
        }
        let csvRows = try rows(in: directory)
        XCTAssertEqual(csvRows.count, 50)
        XCTAssertEqual(Set(csvRows.map(\.metric)), ["w1a.latency"])
        XCTAssertEqual(Set(csvRows.map(\.sample)).count, 50)
        XCTAssertTrue(csvRows.allSatisfy { $0.durationNs == 10 })
    }

    // MARK: - Wired producers

    func testPreviewRestyleAndImportAdaptersRecordRealTimingsWhenActive() async throws {
        // StrokePreviewScratch.preview: real sample count and measured span.
        let previewDirectory = makeTempDirectory()
        let previewClock = ScriptedClock([1_000, 1_200])
        let previewHarness = AcceptanceHarness(
            mode: .active(.cold),
            directory: previewDirectory,
            clock: { previewClock.next() },
            emit: { _ in }
        )
        let previewBridge = try FastForm(actor: 1)
        let scratch = StrokePreviewScratch(bridge: previewBridge, acceptance: previewHarness)
        let samples = (0..<10).map { index in
            SlotSample(
                x: 20 + Float(index),
                y: 30 + Float(index),
                pressure: 0.5,
                tiltX: 0,
                tiltY: 0,
                tMicros: UInt64(index + 1)
            )
        }
        let tail = (0..<4).map { index in
            SlotSample(
                x: 100 + Float(index),
                y: 100 + Float(index),
                pressure: 0.5,
                tiltX: 0,
                tiltY: 0,
                tMicros: UInt64(index + 11)
            )
        }
        let frame = try scratch.preview(
            common: .default,
            seed: 7,
            delivered: samples,
            tail: tail
        )
        XCTAssertFalse(frame.vertices.isEmpty)
        let previewRows = try rows(in: previewDirectory)
        XCTAssertEqual(previewRows.map(\.metric), ["stroke.preview_replay"])
        XCTAssertEqual(previewRows[0].durationNs, 200)
        XCTAssertEqual(previewRows[0].scope, "samples=2000")

        // DocumentEditingAdapter.restyle: measured ff_edit_restyle.
        let restyleDirectory = makeTempDirectory()
        let restyleClock = ScriptedClock([2_000, 2_075])
        let restyleHarness = AcceptanceHarness(
            mode: .active(.cold),
            directory: restyleDirectory,
            clock: { restyleClock.next() },
            emit: { _ in }
        )
        let support = try SelectionTestSupport()
        let strokeId = try support.addStroke(from: (10, 10), to: (30, 10))
        let editing = DocumentEditingAdapter(
            bridge: support.bridge,
            acceptance: restyleHarness
        )
        _ = try editing.apply(.restyle(
            ids: [strokeId],
            style: StrokeStylePatch(size: 8, opacity: 0.5, color: 0xFF0000FF)
        ))
        let restyleRows = try rows(in: restyleDirectory)
        XCTAssertEqual(restyleRows.map(\.metric), ["edit.restyle"])
        XCTAssertEqual(restyleRows[0].durationNs, 75)
        XCTAssertEqual(restyleRows[0].scope, "samples=5000")

        // ResourceAddAdapter: measured ff_resource_add_finish.
        let importDirectory = makeTempDirectory()
        let importClock = ScriptedClock([3_000, 3_090])
        let importHarness = AcceptanceHarness(
            mode: .active(.cold),
            directory: importDirectory,
            clock: { importClock.next() },
            emit: { _ in }
        )
        let importBridge = try FastForm(actor: 1)
        let adapter = ResourceAddAdapter(bridge: importBridge, acceptance: importHarness)
        let payload = Data([1, 2, 3, 4, 5, 6, 7, 8])
        _ = try await adapter.addResource(
            mediaType: "image/png",
            data: payload,
            expectedSize: payload.count
        )
        let importRows = try rows(in: importDirectory)
        XCTAssertEqual(importRows.map(\.metric), ["import.resource.finish"])
        XCTAssertEqual(importRows[0].durationNs, 90)
        XCTAssertEqual(importRows[0].scope, "import")
    }

    // MARK: - App lifecycle wrapper

    func testAppEnvironmentLaunchWithoutDocumentCreatesNoMarkerOrUncleanRecord() throws {
        let root = makeTempDirectory("fastform-env-root")
        let environment = AppEnvironment(
            acceptance: .inactive,
            rootURL: root,
            crashStorage: LocalCrashLogStorage(),
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1",
            registerMetricKit: false
        )
        let writer = environment.crashWriter
        environment.start()
        environment.start()
        environment.sceneDidBecomeActive()
        environment.sceneDidEnterBackground()
        environment.sceneWillEnterForeground()
        environment.sceneDidBecomeActive()
        environment.willTerminate()
        flush(writer)

        XCTAssertNil(try readMarker(writer))
        XCTAssertTrue(try readRecords(writer).isEmpty)
    }

    func testAppEnvironmentConsumesExceptionMarkerAndDetectsUncleanLaunch() throws {
        let root = makeTempDirectory("fastform-env-root")
        let environment = AppEnvironment(
            acceptance: .inactive,
            rootURL: root,
            crashStorage: LocalCrashLogStorage(),
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-2",
            registerMetricKit: false
        )
        let writer = environment.crashWriter
        try writeMarker(
            CrashSessionMarker(state: .active, bootID: "prev-boot", atUnix: 900),
            to: writer
        )
        let exceptionURL = writer.directoryURL.appendingPathComponent(
            CrashLogWriter.exceptionMarkerFileName
        )
        let exceptionMarker = try XCTUnwrap(ExceptionMarkerWriter(url: exceptionURL))
        XCTAssertTrue(exceptionMarker.record(exceptionClass: "NSRangeException"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: exceptionURL.path))

        environment.start()
        flush(writer)

        XCTAssertFalse(
            FileManager.default.fileExists(atPath: exceptionURL.path),
            "exception marker is removed after inspection"
        )
        XCTAssertNil(try readMarker(writer), "active marker is removed after launch check")
        let records = try readRecords(writer)
        XCTAssertEqual(records.count, 2)
        XCTAssertTrue(records.contains {
            $0.kind == .uncleanExit && $0.code == .crashUnclean
        })
        XCTAssertTrue(records.contains {
            $0.kind == .exception && $0.code == .crashException
        })
    }

    func testAppEnvironmentBackgroundSaveFailureWritesBackgroundedAndSaveFailed() throws {
        let root = makeTempDirectory("fastform-env-root")
        let environment = AppEnvironment(
            acceptance: .inactive,
            rootURL: root,
            crashStorage: LocalCrashLogStorage(),
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1",
            registerMetricKit: false
        )
        let writer = environment.crashWriter
        environment.start()
        var saveAttempts = 0
        environment.documentSessionOpened {
            saveAttempts += 1
            return false
        }
        XCTAssertEqual(try readMarker(writer)?.state, .active)
        environment.sceneDidEnterBackground()
        XCTAssertEqual(saveAttempts, 1)
        XCTAssertEqual(try readMarker(writer)?.state, .backgrounded)
        flush(writer)
        let records = try readRecords(writer)
        XCTAssertEqual(records.count, 1)
        XCTAssertEqual(records[0].kind, .exception)
        XCTAssertEqual(records[0].code, .saveFailed)
        XCTAssertEqual(records[0].state?.phase, .saving)

        // Backgrounded is not unclean on the next launch.
        let rebooted = AppEnvironment(
            acceptance: .inactive,
            rootURL: root,
            crashStorage: LocalCrashLogStorage(),
            clock: FixedClock(2_000),
            context: makeContext(),
            bootID: "boot-2",
            registerMetricKit: false
        )
        let rebootedWriter = rebooted.crashWriter
        rebooted.start()
        flush(rebootedWriter)
        XCTAssertFalse(try readRecords(rebootedWriter).contains { $0.kind == .uncleanExit })
    }

    func testAppEnvironmentBackgroundSaveSuccessAndDocumentCloseLifecycle() throws {
        let root = makeTempDirectory("fastform-env-root")
        let environment = AppEnvironment(
            acceptance: .inactive,
            rootURL: root,
            crashStorage: LocalCrashLogStorage(),
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1",
            registerMetricKit: false
        )
        let writer = environment.crashWriter
        environment.start()
        var saveAttempts = 0
        environment.documentSessionOpened {
            saveAttempts += 1
            return true
        }
        environment.sceneDidEnterBackground()
        environment.sceneWillEnterForeground()
        XCTAssertEqual(try readMarker(writer)?.state, .active)
        environment.sceneDidBecomeActive()
        XCTAssertEqual(try readMarker(writer)?.state, .active)
        environment.willTerminate()
        XCTAssertEqual(saveAttempts, 2)
        XCTAssertEqual(try readMarker(writer)?.state, .clean)
        flush(writer)
        XCTAssertTrue(try readRecords(writer).isEmpty)

        // Closing a document removes its marker and clears the save hook.
        environment.documentSessionOpened {
            saveAttempts += 1
            return false
        }
        XCTAssertNotNil(try readMarker(writer))
        environment.documentSessionClosed()
        XCTAssertNil(try readMarker(writer))
        environment.sceneDidEnterBackground()
        XCTAssertEqual(saveAttempts, 2, "closed document hook is not called")
        XCTAssertNil(try readMarker(writer))
        flush(writer)
        XCTAssertTrue(try readRecords(writer).isEmpty)
    }

    func testAppEnvironmentActiveHarnessStartsLaunchAndActivation() throws {
        let root = makeTempDirectory("fastform-env-root")
        let acceptanceDirectory = makeTempDirectory("fastform-env-acceptance")
        let clock = ScriptedClock([
            1_000, 151_000, 200_000, 230_000, 280_000,
        ])
        let harness = AcceptanceHarness(
            mode: .active(.cold),
            directory: acceptanceDirectory,
            clock: { clock.next() },
            emit: { _ in }
        )
        let environment = AppEnvironment(
            acceptance: harness,
            rootURL: root,
            crashStorage: LocalCrashLogStorage(),
            clock: FixedClock(1_000),
            context: makeContext(),
            bootID: "boot-1",
            registerMetricKit: false
        )
        environment.start()
        environment.sceneDidBecomeActive()
        XCTAssertEqual(try rows(in: acceptanceDirectory).map(\.metric), [])

        harness.markFirstFrame()
        harness.markActivated()
        harness.markFirstInk()
        let csvRows = try rows(in: acceptanceDirectory)
        XCTAssertEqual(
            csvRows.map(\.metric),
            ["w8.cold_start", "w8.activation", "w8.first_stroke"]
        )
        XCTAssertEqual(
            csvRows.map(\.durationNs),
            [
                199_000, // first frame 200_000 - launch start 1_000
                79_000, // activated 230_000 - activation start 151_000
                129_000, // first ink 280_000 - activation start 151_000
            ]
        )
    }

    // MARK: - Document lifecycle save

    private final class ImmediateLifecycleScheduler: DocumentScheduling {
        private final class Token: DocumentCancelToken {
            var isCancelled = false
            func cancel() { isCancelled = true }
        }

        var now: TimeInterval = 0

        func schedule(
            after delay: TimeInterval,
            _ work: @escaping () -> Void
        ) -> DocumentCancelToken {
            Token()
        }
    }

    private final class InlineLifecycleIO: DocumentIOExecutor {
        func execute(
            _ work: @escaping () throws -> Void,
            completion: @escaping (Result<Void, Error>) -> Void
        ) {
            do {
                try work()
                completion(.success(()))
            } catch {
                completion(.failure(error))
            }
        }

        func executeAndWait<T>(_ work: @escaping () throws -> T) throws -> T {
            try work()
        }
    }

    private func addStroke(to bridge: FastForm, seed: UInt64 = 7) throws {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: seed)
        var first = FfSample()
        first.x = 10
        first.y = 10
        first.pressure = 0.5
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 30
        second.y = 10
        second.pressure = 0.5
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
    }

    private func makeSession(
        bridge: FastForm,
        root: URL,
        fileSystem: DocumentFileSystem = LocalDocumentFileSystem(),
        io: DocumentIOExecutor = InlineLifecycleIO(),
        failsEncode: Bool = false
    ) -> DocumentSession {
        let meta = DocumentMeta(
            id: DocumentId(),
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        return DocumentSession(
            meta: meta,
            libraryRoot: root,
            encodeDocument: {
                if failsEncode {
                    throw NSError(domain: "AcceptanceHarnessTests", code: 1)
                }
                return try bridge.saveDocument()
            },
            readReplica: {
                let raw = try bridge.replicaValue()
                return DocumentReplica(
                    actor: raw.actor,
                    nextSeq: raw.next_seq,
                    nextOp: raw.next_op
                )
            },
            readGeneration: { bridge.generation },
            readBounds: { try? bridge.bounds() },
            fileSystem: fileSystem,
            scheduler: ImmediateLifecycleScheduler(),
            io: io,
            errorKey: { ($0 as? FastFormError)?.key ?? "error.internal" },
            errorStatus: { ($0 as? FastFormError)?.status }
        )
    }

    func testDocumentSessionSaveForLifecyclePersistsAndReportsFailure() throws {
        let root = makeTempDirectory("fastform-lifecycle-save")
        let bridge = try FastForm(actor: 1)
        let session = makeSession(bridge: bridge, root: root)
        try addStroke(to: bridge)
        session.markMutated()
        XCTAssertTrue(session.saveForLifecycle())
        XCTAssertEqual(session.state, .clean)
        XCTAssertEqual(session.saveCount, 1)
        XCTAssertTrue(
            FileManager.default.fileExists(
                atPath: session.meta.documentFileURL(in: root).path
            )
        )
        XCTAssertTrue(session.saveForLifecycle(), "clean lifecycle save is a no-op success")
        XCTAssertEqual(session.saveCount, 1)

        let failingBridge = try FastForm(actor: 1)
        let failing = makeSession(bridge: failingBridge, root: root, failsEncode: true)
        try addStroke(to: failingBridge)
        failing.markMutated()
        XCTAssertFalse(failing.saveForLifecycle())
        XCTAssertEqual(failing.state, .failed)
    }

    func testDocumentSessionSaveForLifecycleSettlesInFlightSave() throws {
        let root = makeTempDirectory("fastform-lifecycle-save")
        let bridge = try FastForm(actor: 1)
        let session = makeSession(
            bridge: bridge,
            root: root,
            io: DispatchDocumentIOExecutor(label: "fastform.tests.lifecycle.io")
        )
        try addStroke(to: bridge)
        session.markMutated()
        session.saveNow()
        XCTAssertTrue(session.saveForLifecycle())
        XCTAssertEqual(session.state, .clean)
        XCTAssertEqual(session.saveCount, 1)
        XCTAssertTrue(
            FileManager.default.fileExists(
                atPath: session.meta.documentFileURL(in: root).path
            )
        )
    }

    func testCanvasPresenterNotifiesDocumentSessionHooks() throws {
        let root = makeTempDirectory("fastform-presenter-hooks")
        let bridge = try FastForm(actor: 1)
        let session = makeSession(bridge: bridge, root: root)
        var openedHooks: [(()->Bool)] = []
        var closedCount = 0
        let presenter = CanvasPresenter(
            bridge: bridge,
            cameraStore: UserDefaults(
                suiteName: "acceptance.presenter.tests.\(UUID().uuidString)"
            )!,
            onDocumentSessionOpened: { hook in openedHooks.append(hook) },
            onDocumentSessionClosed: { closedCount += 1 }
        )
        presenter.attach(documentSession: session)
        XCTAssertEqual(openedHooks.count, 1)
        XCTAssertEqual(closedCount, 0)

        let secondBridge = try FastForm(actor: 1)
        let second = makeSession(bridge: secondBridge, root: root)
        presenter.openDocument(secondBridge)
        XCTAssertEqual(closedCount, 1, "switching documents closes the previous session")
        presenter.attach(documentSession: second)
        XCTAssertEqual(openedHooks.count, 2)
        XCTAssertEqual(closedCount, 1)

        presenter.clear()
        XCTAssertEqual(closedCount, 2, "clearing the document closes its session")
        XCTAssertTrue(presenter.saveForLifecycle(), "no session is a no-op success")
    }
}
