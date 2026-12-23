import Foundation
import XCTest
@testable import FastFormDemo

/// Acceptance probes and CSV metric schema (`design/50 §12.1`, M5b-02).
/// The tests inject time and the event sink, write into a temporary
/// directory, and never read a real clock or claim device numbers.
final class AcceptanceProbeTests: XCTestCase {
    private final class ScriptedClock {
        private var remaining: [UInt64]

        init(_ values: [UInt64]) {
            remaining = values
        }

        func next() -> UInt64 {
            precondition(!remaining.isEmpty, "clock script exhausted")
            return remaining.removeFirst()
        }
    }

    private final class EventCollector {
        var records: [AcceptanceSignpostRecord] = []
    }

    private func makeTempDirectory() -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
            "fastform-acceptance-\(UUID().uuidString)",
            isDirectory: true
        )
        try? FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true
        )
        return directory
    }

    private func readText(_ url: URL) throws -> String {
        try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - Named tests

    func testLatencyProbeEmitsCsvSchemaWithInjectedTimes() throws {
        let directory = makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let clock = ScriptedClock([
            1_000_000,
            251_000_000,
            300_000_000,
            320_000_000,
            350_000_000,
        ])
        let collector = EventCollector()
        var probe = AcceptanceProbe(
            directory: directory,
            clock: { clock.next() },
            emit: { collector.records.append($0) }
        )
        probe.beginLaunch()
        probe.markFirstFrame()
        probe.beginActivation()
        probe.markActivated()
        probe.markFirstInk()
        probe.recordW1ALatency(
            deliveredTouchNs: 400_000_000,
            presentedNs: 410_000_000,
            scope: AcceptanceScope.w1aCold
        )
        probe.recordW1ALatency(
            deliveredTouchNs: 420_000_000,
            presentedNs: 432_000_000,
            scope: AcceptanceScope.w1aWarm
        )
        probe.recordRestyle(startNs: 500_000_000, endNs: 512_000_000)
        probe.recordPreviewReplay(
            startNs: 600_000_000,
            endNs: 602_000_000,
            samples: 2000
        )
        probe.recordImportFinish(startNs: 700_000_000, endNs: 705_000_000)
        try probe.flush()

        let text = try readText(directory.appendingPathComponent("metrics.csv"))
        XCTAssertEqual(
            text.split(separator: "\n").first.map(String.init),
            "run,target,metric,scope,sample,duration_ns"
        )
        let rows = try AcceptanceCsvSchema.parse(text)
        XCTAssertEqual(
            Set(rows.map(\.metric)),
            [
                "w1a.latency",
                "w8.cold_start",
                "w8.activation",
                "w8.first_stroke",
                "edit.restyle",
                "stroke.preview_replay",
                "import.resource.finish",
            ]
        )
        XCTAssertEqual(rows.count, 8)

        for diagnostic in [
            "app.launch",
            "app.first_frame",
            "app.activation",
            "stroke.first_ink",
            "acceptance.w1a",
        ] {
            XCTAssertFalse(text.contains(diagnostic), "\(diagnostic) must not be in CSV")
        }

        let byMetric = Dictionary(grouping: rows, by: \.metric)
        XCTAssertEqual(byMetric["w8.cold_start"]?.map(\.durationNs), [250_000_000])
        XCTAssertEqual(byMetric["w8.activation"]?.map(\.durationNs), [20_000_000])
        XCTAssertEqual(byMetric["w8.first_stroke"]?.map(\.durationNs), [50_000_000])
        XCTAssertEqual(
            byMetric["w1a.latency"]?.map(\.durationNs),
            [10_000_000, 12_000_000]
        )
        XCTAssertEqual(byMetric["edit.restyle"]?.map(\.durationNs), [12_000_000])
        XCTAssertEqual(
            byMetric["stroke.preview_replay"]?.map(\.durationNs),
            [2_000_000]
        )
        XCTAssertEqual(
            byMetric["import.resource.finish"]?.map(\.durationNs),
            [5_000_000]
        )
        XCTAssertEqual(
            Set(rows.map(\.scope)),
            [
                AcceptanceScope.w1aCold,
                AcceptanceScope.w1aWarm,
                AcceptanceScope.w8ColdStart,
                AcceptanceScope.w8Activation,
                AcceptanceScope.w8FirstStroke,
                AcceptanceScope.editRestyle,
                AcceptanceScope.previewReplay,
                AcceptanceScope.importFinish,
            ]
        )
        XCTAssertEqual(Set(rows.map(\.target)), [PerformanceTarget.current])

        #if targetEnvironment(simulator) || !os(iOS)
        XCTAssertNotEqual(PerformanceTarget.current, "device")
        XCTAssertTrue(rows.allSatisfy { $0.target != "device" })
        #endif

        // An injected `device` target on a non-device is not fabricated.
        let guardedDirectory = makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: guardedDirectory) }
        var guarded = AcceptanceProbe(
            target: "device",
            directory: guardedDirectory,
            clock: { 1_000 },
            emit: { _ in }
        )
        guarded.recordImportFinish(startNs: 5_000, endNs: 6_000)
        try guarded.flush()
        let guardedRows = try AcceptanceCsvSchema.parse(
            try readText(guardedDirectory.appendingPathComponent("metrics.csv"))
        )
        XCTAssertEqual(guardedRows.count, 1)
        XCTAssertEqual(guardedRows[0].target, PerformanceTarget.effective("device"))
        #if targetEnvironment(simulator) || !os(iOS)
        XCTAssertNotEqual(guardedRows[0].target, "device")
        #endif
    }

    func testStartupProbeMeasurementsAndSignposts() throws {
        let directory = makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let clock = ScriptedClock([
            1_000_000,
            251_000_000,
            300_000_000,
            320_000_000,
            350_000_000,
        ])
        let collector = EventCollector()
        var probe = AcceptanceProbe(
            directory: directory,
            clock: { clock.next() },
            emit: { collector.records.append($0) }
        )
        probe.beginLaunch()
        probe.markFirstFrame()
        probe.beginActivation()
        probe.markActivated()
        probe.markFirstInk()
        try probe.flush()

        let records = collector.records
        XCTAssertEqual(records.count, 4)
        XCTAssertEqual(
            Set(records.map(\.name)),
            ["app.launch", "app.first_frame", "app.activation", "stroke.first_ink"]
        )
        let launch = try XCTUnwrap(records.first { $0.diagnostic == .appLaunch })
        XCTAssertEqual(launch.startNs, 1_000_000)
        XCTAssertEqual(launch.durationNs, 250_000_000)
        let firstFrame = try XCTUnwrap(records.first { $0.diagnostic == .appFirstFrame })
        XCTAssertEqual(firstFrame.startNs, 251_000_000)
        XCTAssertNil(firstFrame.durationNs, "app.first_frame is a point event")
        let activation = try XCTUnwrap(records.first { $0.diagnostic == .appActivation })
        XCTAssertEqual(activation.startNs, 300_000_000)
        XCTAssertEqual(activation.durationNs, 20_000_000)
        let firstInk = try XCTUnwrap(records.first { $0.diagnostic == .strokeFirstInk })
        XCTAssertEqual(firstInk.startNs, 300_000_000)
        XCTAssertEqual(firstInk.durationNs, 50_000_000)

        let text = try readText(directory.appendingPathComponent("metrics.csv"))
        XCTAssertFalse(text.contains("app.first_frame"), "diagnostic-only event has no CSV row")
        let rows = try AcceptanceCsvSchema.parse(text)
        XCTAssertEqual(
            rows.map(\.metric),
            ["w8.cold_start", "w8.activation", "w8.first_stroke"]
        )
        XCTAssertEqual(rows.map(\.durationNs), [250_000_000, 20_000_000, 50_000_000])
        XCTAssertEqual(
            rows.map(\.scope),
            [
                AcceptanceScope.w8ColdStart,
                AcceptanceScope.w8Activation,
                AcceptanceScope.w8FirstStroke,
            ]
        )

        let mapping: [(SignpostMetric, String, String)] = [
            (.w1aLatency, "w1a.latency", "acceptance.w1a"),
            (.w8ColdStart, "w8.cold_start", "app.launch"),
            (.w8Activation, "w8.activation", "app.activation"),
            (.w8FirstStroke, "w8.first_stroke", "stroke.first_ink"),
            (.editRestyle, "edit.restyle", "edit.restyle"),
            (.strokePreviewReplay, "stroke.preview_replay", "stroke.preview_replay"),
            (.importResourceFinish, "import.resource.finish", "import.resource.finish"),
            (.canvasFrame, "canvas.frame", "canvas.frame"),
            (.sceneBuild, "scene.build", "scene.build"),
        ]
        for (metric, csvName, diagnosticName) in mapping {
            XCTAssertEqual(metric.rawValue, csvName)
            XCTAssertEqual(metric.signpostName.description, diagnosticName)
        }
        XCTAssertEqual(DiagnosticMetric.appFirstFrame.rawValue, "app.first_frame")
        XCTAssertEqual(DiagnosticMetric.appFirstFrame.signpostName.description, "app.first_frame")
        XCTAssertEqual(
            AcceptanceProbe.csvMetric(for: .appLaunch),
            SignpostMetric.w8ColdStart
        )
        XCTAssertEqual(
            AcceptanceProbe.csvMetric(for: .strokeFirstInk),
            SignpostMetric.w8FirstStroke
        )
        XCTAssertNil(AcceptanceProbe.csvMetric(for: .appFirstFrame))
    }

    func testAcceptanceCsvSchemaMatchesReportReader() throws {
        let exactMetrics = [
            "w1a.latency",
            "w8.cold_start",
            "w8.activation",
            "w8.first_stroke",
            "canvas.frame",
            "scene.build",
            "scene.rebuild",
            "edit.incremental",
            "selection.preview",
            "hit_test",
            "tool.update",
            "doc.save",
            "doc.open",
            "edit.restyle",
            "stroke.preview_replay",
            "import.resource.finish",
            "export",
        ]
        let producerScopes: Set<String> = [
            "strokes=10000",
            "strokes=1000",
            "samples=2000",
            "samples=5000",
            "import",
        ]
        let diagnostics = [
            "acceptance.w1a",
            "app.launch",
            "app.activation",
            "stroke.first_ink",
            "app.first_frame",
        ]

        XCTAssertEqual(AcceptanceCsvSchema.header, PerformanceMetricsRecorder.header)
        XCTAssertEqual(AcceptanceCsvSchema.header, "run,target,metric,scope,sample,duration_ns")
        XCTAssertEqual(AcceptanceCsvSchema.metricNames, exactMetrics)
        XCTAssertEqual(Set(exactMetrics), Set(SignpostMetric.allCases.map(\.rawValue)))
        XCTAssertEqual(SignpostMetric.allCases.count, 17)
        XCTAssertEqual(AcceptanceCsvSchema.producerScopes, producerScopes)
        XCTAssertTrue(producerScopes.isSubset(of: AcceptanceCsvSchema.allowedScopes))
        XCTAssertTrue(
            Set([
                AcceptanceScope.w1aCold,
                AcceptanceScope.w1aWarm,
                AcceptanceScope.w8ColdStart,
                AcceptanceScope.w8Activation,
                AcceptanceScope.w8FirstStroke,
            ]).isSubset(of: AcceptanceCsvSchema.allowedScopes)
        )
        XCTAssertEqual(AcceptanceCsvSchema.diagnosticNames, Set(diagnostics))
        XCTAssertEqual(
            AcceptanceCsvSchema.diagnosticNames,
            Set(DiagnosticMetric.allCases.map(\.rawValue))
        )
        for name in diagnostics {
            XCTAssertFalse(exactMetrics.contains(name))
            XCTAssertTrue(AcceptanceCsvSchema.diagnosticNames.contains(name))
        }

        // Writer and reader agree on every metric and producer scope.
        let directory = makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let recorder = PerformanceMetricsRecorder(directory: directory, target: "host")
        let scopeForMetric: [SignpostMetric: String] = [
            .w1aLatency: "w1a.cold",
            .w8ColdStart: "w8.cold_start",
            .w8Activation: "w8.activation",
            .w8FirstStroke: "w8.first_stroke",
            .canvasFrame: "strokes=10000",
            .sceneBuild: "strokes=10000",
            .canvasRebuild: "strokes=10000",
            .incrementalEdit: "strokes=10000",
            .selectionPreview: "strokes=1000",
            .hitTest: "strokes=1000",
            .toolUpdate: "strokes=1000",
            .documentSave: "strokes=10000",
            .documentOpen: "strokes=10000",
            .export: "strokes=10000",
            .editRestyle: "samples=5000",
            .strokePreviewReplay: "samples=2000",
            .importResourceFinish: "import",
        ]
        for (index, metric) in SignpostMetric.allCases.enumerated() {
            let scope = try XCTUnwrap(scopeForMetric[metric], "scope for \(metric.rawValue)")
            recorder.record(metric, durationNs: UInt64(index + 1), scope: scope)
        }
        try recorder.flush()
        let text = try readText(directory.appendingPathComponent("metrics.csv"))
        let rows = try AcceptanceCsvSchema.parse(text)
        XCTAssertEqual(rows.count, 17)
        XCTAssertEqual(Set(rows.map(\.metric)), Set(exactMetrics))
        XCTAssertTrue(producerScopes.isSubset(of: Set(rows.map(\.scope))))
        for row in rows {
            XCTAssertNoThrow(try AcceptanceCsvSchema.validate(row))
        }

        let deviceRow = AcceptanceCsvRow(
            run: "run",
            target: "device",
            metric: "canvas.frame",
            scope: "strokes=10000",
            sample: 0,
            durationNs: 1
        )
        XCTAssertNoThrow(try AcceptanceCsvSchema.validate(deviceRow))
        XCTAssertTrue(AcceptanceCsvSchema.isDeviceGateTarget(deviceRow))
        XCTAssertTrue(rows.allSatisfy { !AcceptanceCsvSchema.isDeviceGateTarget($0) })

        for diagnostic in diagnostics {
            let csv = "run,target,metric,scope,sample,duration_ns\nrun,device,\(diagnostic),strokes=10000,0,1\n"
            XCTAssertThrowsError(try AcceptanceCsvSchema.parse(csv)) { error in
                XCTAssertEqual(error as? AcceptanceCSVError, .metric(diagnostic))
            }
            let row = AcceptanceCsvRow(
                run: "run",
                target: "device",
                metric: diagnostic,
                scope: "strokes=10000",
                sample: 0,
                durationNs: 1
            )
            XCTAssertThrowsError(try AcceptanceCsvSchema.validate(row)) { error in
                XCTAssertEqual(error as? AcceptanceCSVError, .metric(diagnostic))
            }
        }
        let unknownScope = "run,target,metric,scope,sample,duration_ns\nrun,device,canvas.frame,unknown,0,1\n"
        XCTAssertThrowsError(try AcceptanceCsvSchema.parse(unknownScope)) { error in
            XCTAssertEqual(error as? AcceptanceCSVError, .scope("unknown"))
        }
    }

    func testPushLogHeaderAndRows() throws {
        XCTAssertEqual(PushLog.header, "run,target,stroke,push,samples,duration_ns")
        XCTAssertEqual(PushCSVSchema.header, PushLog.header)

        let directory = makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let log = try XCTUnwrap(PushLog(directory: directory, target: "host"))
        log.beginStroke()
        log.record(samples: 480, durationNs: 123_456)
        log.record(samples: 480, durationNs: 234_567)
        log.beginStroke()
        log.record(samples: 480, durationNs: 345_678)

        let text = try readText(directory.appendingPathComponent("push.csv"))
        XCTAssertEqual(
            text.split(separator: "\n").first.map(String.init),
            "run,target,stroke,push,samples,duration_ns"
        )
        let rows = try PushCSVSchema.parse(text)
        XCTAssertEqual(rows.count, 3)
        XCTAssertFalse(rows[0].run.isEmpty)
        XCTAssertEqual(Set(rows.map(\.run)).count, 1)
        XCTAssertEqual(rows.map(\.target), ["host", "host", "host"])
        XCTAssertEqual(rows.map(\.stroke), [1, 1, 2])
        XCTAssertEqual(rows.map(\.push), [1, 2, 1])
        XCTAssertEqual(rows.map(\.samples), [480, 480, 480])
        XCTAssertEqual(rows.map(\.durationNs), [123_456, 234_567, 345_678])

        XCTAssertThrowsError(try PushCSVSchema.parse("wrong,header\nrow\n")) { error in
            XCTAssertEqual(error as? PushCSVError, .header)
        }
        XCTAssertThrowsError(
            try PushCSVSchema.parse("run,target,stroke,push,samples,duration_ns\nrun,host,x,1,480,1\n")
        )
    }
}
