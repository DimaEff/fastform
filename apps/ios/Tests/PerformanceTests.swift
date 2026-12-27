import Foundation
import XCTest
@testable import FastFormDemo

/// Device p95 acceptance for the 10k-stroke fixture (`plan/59` Task 22,
/// `design/48 §1.8`, `§1.13`, `§7.3–7.4`).
///
/// The numbers are device gates measured on a physical iPad Air with the
/// 10k fixture; a simulator or host run is a proxy only and skips here
/// instead of claiming a pass. The harness wraps every measured call in
/// `Signposts.measure` (`os_signpost` intervals) and appends raw samples to
/// `Documents/metrics.csv`; the human copies that CSV and the Metal System
/// Trace into `reports/ios/`.
final class PerformanceTests: XCTestCase {
    private static let sampleCount = 100
    private static let canvasRebuildBudgetMs = 16.7
    private static let incrementalEditBudgetMs = 16.7
    private static let selectionPreviewBudgetMs = 16.7
    private static let hitTestBudgetMs = 1.0
    private static let toolUpdateBudgetMs = 2.0
    private static let save1kBudgetMs = 16.7
    private static let save10kBudgetMs = 100.0
    private static let openParse10kBudgetMs = 100.0

    // MARK: - Trace holds

    /// Optional pre-suite hold so Instruments can attach before the first
    /// measured test starts (default 0: normal acceptance runs do not wait).
    override class func setUp() {
        super.setUp()
        let seconds = ProcessInfo.processInfo.environment[
            "FASTFORM_PERF_START_HOLD_S"
        ].flatMap { Double($0) } ?? 0
        if seconds > 0 {
            Thread.sleep(forTimeInterval: seconds)
        }
    }

    // MARK: - Device gate

    private func requireDevice(_ name: String, budgetMs: Double) throws {
        #if os(iOS) && !targetEnvironment(simulator)
        _ = (name, budgetMs)
        #else
        throw XCTSkip(
            "\(name) p95 \(budgetMs) ms is a physical iPad Air gate (Metal System Trace); simulator/host runs are a proxy only and cannot pass it (design/48 §7.3–7.4)"
        )
        #endif
    }

    private func budgetNs(_ milliseconds: Double) -> UInt64 {
        UInt64((milliseconds * 1_000_000).rounded())
    }

    private func p95(_ durations: [UInt64]) -> UInt64 {
        PerformanceMetricsRecorder.percentile(durations, 0.95) ?? 0
    }

    // MARK: - Fixture

    /// Loads the deterministic `.fastform` fixture produced by
    /// `xtask ios fixture` (an explicit env path or the default `target/`
    /// file), or builds the equivalent 10k-stroke document through the C
    /// ABI when the test runs self-contained on a device.
    private func fixture(strokes: Int) throws -> FastForm {
        let environmentKey = "FASTFORM_IOS_FIXTURE_\(strokes)"
        let fileName = "ios-fixture-\(strokes)-seed7.fastform"
        if let configured = ProcessInfo.processInfo.environment[environmentKey],
           !configured.isEmpty,
           FileManager.default.fileExists(atPath: configured) {
            let data = try Data(contentsOf: URL(fileURLWithPath: configured))
            return try FastForm.open(
                bytes: Array(data),
                replica: nil,
                documentId: UUID()
            )
        }
        if let inDocuments = FileManager.default.urls(
            for: .documentDirectory,
            in: .userDomainMask
        ).first?.appendingPathComponent(fileName),
           FileManager.default.fileExists(atPath: inDocuments.path) {
            let data = try Data(contentsOf: inDocuments)
            return try FastForm.open(
                bytes: Array(data),
                replica: nil,
                documentId: UUID()
            )
        }
        let inRepository = ConformanceRepo.root
            .appendingPathComponent("target/ios-fixture-\(strokes)-seed7.fastform")
        if FileManager.default.fileExists(atPath: inRepository.path) {
            let data = try Data(contentsOf: inRepository)
            return try FastForm.open(
                bytes: Array(data),
                replica: nil,
                documentId: UUID()
            )
        }
        return try makeFixture(strokes: strokes)
    }

    /// Deterministic fixture fallback over the public FFI stroke path.
    private func makeFixture(strokes: Int) throws -> FastForm {
        let bridge = try FastForm(actor: 1)
        var params = FfBrushParams()
        params.size = 3
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        for index in 0..<strokes {
            let column = Float(index % 100)
            let row = Float(index / 100)
            let stroke = try bridge.beginStroke(params: params, seed: 7)
            var samples: [FfSample] = []
            samples.reserveCapacity(4)
            for step in 0..<4 {
                var sample = FfSample()
                sample.x = column * 20 + Float(step) * 1.5
                sample.y = row * 20 + Float(step) * 1.0
                sample.pressure = 0.5
                sample.tilt_x = 0
                sample.tilt_y = 0
                sample._reserved = 0
                sample.t_micros = UInt64(index * 4 + step + 1) * 1_000
                samples.append(sample)
            }
            try bridge.push(samples, into: stroke)
            try bridge.flush(stroke)
            let bytes = try bridge.finish(stroke)
            bridge.free(stroke)
            try bridge.apply(bytes)
        }
        return bridge
    }

    private func viewport() -> RectRef {
        RectRef(x: 0, y: 0, w: 1_024, h: 1_366)
    }

    // MARK: - Device p95 budgets

    func testCanvasRebuildP95Under16_7msAt10k() throws {
        try requireDevice(
            "testCanvasRebuildP95Under16_7msAt10k",
            budgetMs: Self.canvasRebuildBudgetMs
        )
        let bridge = try fixture(strokes: 10_000)
        XCTAssertEqual(bridge.objectCount, 10_000)
        let viewport = viewport()
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)

        for _ in 0..<Self.sampleCount {
            // The committed frame rebuild is measured after a cache drop, as
            // on open/viewport change (`design/48 §1.8`).
            if let doc = bridge.doc {
                ff_scene_invalidate(doc)
            }
            let measured = try Signposts.measure(.canvasRebuild) {
                try bridge.buildScene(viewport: viewport)
            }
            durations.append(measured.durationNs)
            recorder.record(
                .canvasRebuild,
                durationNs: measured.durationNs,
                scope: "strokes=10000"
            )
            XCTAssertGreaterThan(measured.value.items.count, 0)
        }

        let value = p95(durations)
        XCTAssertLessThanOrEqual(
            value,
            budgetNs(Self.canvasRebuildBudgetMs),
            "ff_scene_build_v2 10k committed rebuild p95 \(value) ns exceeds 16.7 ms"
        )
    }

    func testIncrementalEditP95Under16_7msAt10k() throws {
        try requireDevice(
            "testIncrementalEditP95Under16_7msAt10k",
            budgetMs: Self.incrementalEditBudgetMs
        )
        let bridge = try fixture(strokes: 10_000)
        XCTAssertEqual(bridge.objectCount, 10_000)
        let editing = DocumentEditingAdapter(bridge: bridge)
        let viewport = viewport()
        _ = try bridge.buildScene(viewport: viewport)
        let object = ObjIdRef(actor: 1, counter: 2)
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)

        for index in 0..<Self.sampleCount {
            let intent = TransformIntent(
                kind: .translate,
                ids: [object],
                dx: 0.1 + Float(index) * 0.0001,
                dy: 0.05,
                sx: 1,
                sy: 1,
                scale: 1,
                angle: 0,
                pivot: nil
            )
            let measured = try Signposts.measure(.incrementalEdit) {
                _ = try editing.apply(.transform(intent))
                return try bridge.buildScene(viewport: viewport)
            }
            durations.append(measured.durationNs)
            recorder.record(
                .incrementalEdit,
                durationNs: measured.durationNs,
                scope: "strokes=10000"
            )
            XCTAssertGreaterThan(measured.value.generation, 0)
        }

        let value = p95(durations)
        XCTAssertLessThanOrEqual(
            value,
            budgetNs(Self.incrementalEditBudgetMs),
            "10k incremental edit + dirty rebuild p95 \(value) ns exceeds 16.7 ms"
        )
    }

    func testSelectionPreviewP95Under16_7msAt10k() throws {
        try requireDevice(
            "testSelectionPreviewP95Under16_7msAt10k",
            budgetMs: Self.selectionPreviewBudgetMs
        )
        let bridge = try fixture(strokes: 10_000)
        XCTAssertEqual(bridge.objectCount, 10_000)
        _ = try bridge.buildScene(viewport: viewport())
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)

        for index in 0..<Self.sampleCount {
            let object = ObjIdRef(actor: 1, counter: 2 + UInt64(index))
            let measured = try Signposts.measure(.selectionPreview) {
                try bridge.buildSelection(ids: [object])
            }
            durations.append(measured.durationNs)
            recorder.record(
                .selectionPreview,
                durationNs: measured.durationNs,
                scope: "strokes=10000"
            )
            XCTAssertNotNil(measured.value, "selection sub-frame is built")
        }

        let value = p95(durations)
        XCTAssertLessThanOrEqual(
            value,
            budgetNs(Self.selectionPreviewBudgetMs),
            "ff_scene_build_selection 10k p95 \(value) ns exceeds 16.7 ms"
        )
    }

    func testHitTestP95Under1msAt10k() throws {
        try requireDevice(
            "testHitTestP95Under1msAt10k",
            budgetMs: Self.hitTestBudgetMs
        )
        let bridge = try fixture(strokes: 10_000)
        XCTAssertEqual(bridge.objectCount, 10_000)
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)

        for index in 0..<Self.sampleCount {
            let column = Float(index % 100)
            let row = Float(index / 100)
            let measured = try Signposts.measure(.hitTest) {
                try bridge.hitTest(
                    x: column * 20 + 3,
                    y: row * 20 + 3,
                    tolerance: 8
                )
            }
            XCTAssertFalse(measured.value.isEmpty, "hit-test finds the stroke")
            durations.append(measured.durationNs)
            recorder.record(
                .hitTest,
                durationNs: measured.durationNs,
                scope: "strokes=10000"
            )
        }

        let value = p95(durations)
        XCTAssertLessThanOrEqual(
            value,
            budgetNs(Self.hitTestBudgetMs),
            "ff_doc_hit_test 10k p95 \(value) ns exceeds 1 ms"
        )
    }

    func testToolUpdateP95Under2ms() throws {
        try requireDevice(
            "testToolUpdateP95Under2ms",
            budgetMs: Self.toolUpdateBudgetMs
        )
        let bridge = try fixture(strokes: 10_000)
        XCTAssertEqual(bridge.objectCount, 10_000)
        let doc = try XCTUnwrap(bridge.doc)
        var params = FfToolParams()
        params.selection_mode = 0
        params.eraser_mode = 0
        params.tolerance = 8
        params.reserved = 0
        var tool: OpaquePointer?
        let beginStatus = ff_tool_begin(doc, FF_TOOL_ERASER, &params, &tool)
        XCTAssertEqual(beginStatus, FfCode.ok, "eraser session begins on the 10k fixture")
        let pointer = try XCTUnwrap(tool)
        defer { ff_tool_cancel(pointer) }
        var preview = FfToolPreview()
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)

        for index in 0..<Self.sampleCount {
            let column = Float(index % 100)
            let row = Float(index / 100)
            var sample = FfSample()
            sample.x = column * 20 + 3
            sample.y = row * 20 + 3
            sample.pressure = 0.5
            sample.tilt_x = 0
            sample.tilt_y = 0
            sample._reserved = 0
            sample.t_micros = UInt64(index + 1) * 1_000
            let batch = [sample]
            let measured = Signposts.measure(.toolUpdate) {
                batch.withUnsafeBufferPointer { buffer in
                    ff_tool_update(pointer, buffer.baseAddress, buffer.count, &preview)
                }
            }
            XCTAssertEqual(measured.value, FfCode.ok, "ff_tool_update succeeds")
            durations.append(measured.durationNs)
            recorder.record(
                .toolUpdate,
                durationNs: measured.durationNs,
                scope: "strokes=10000"
            )
        }

        let value = p95(durations)
        XCTAssertLessThanOrEqual(
            value,
            budgetNs(Self.toolUpdateBudgetMs),
            "ff_tool_update p95 \(value) ns exceeds 2 ms"
        )
        if let holdMs = ProcessInfo.processInfo.environment[
            "FASTFORM_PERF_END_HOLD_MS"
        ].flatMap({ Double($0) }), holdMs > 0 {
            withExtendedLifetime(bridge) {
                Thread.sleep(forTimeInterval: holdMs / 1000)
            }
        }
    }

    private func saveP95(
        _ bridge: FastForm,
        strokes: Int,
        recorder: PerformanceMetricsRecorder
    ) throws -> UInt64 {
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)
        for _ in 0..<Self.sampleCount {
            let measured = try Signposts.measure(.documentSave) {
                try bridge.saveDocument()
            }
            XCTAssertGreaterThan(measured.value.count, 0, "save writes a container")
            durations.append(measured.durationNs)
            recorder.record(
                .documentSave,
                durationNs: measured.durationNs,
                scope: "strokes=\(strokes)"
            )
        }
        return p95(durations)
    }

    func testSaveP95Under16_7msAt1kAnd100msAt10k() throws {
        try requireDevice(
            "testSaveP95Under16_7msAt1kAnd100msAt10k",
            budgetMs: Self.save10kBudgetMs
        )
        let bridge1k = try fixture(strokes: 1_000)
        let bridge10k = try fixture(strokes: 10_000)
        XCTAssertEqual(bridge1k.objectCount, 1_000)
        XCTAssertEqual(bridge10k.objectCount, 10_000)
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }

        let value1k = try saveP95(bridge1k, strokes: 1_000, recorder: recorder)
        let value10k = try saveP95(bridge10k, strokes: 10_000, recorder: recorder)
        XCTAssertLessThanOrEqual(
            value1k,
            budgetNs(Self.save1kBudgetMs),
            "ff_doc_save 1k p95 \(value1k) ns exceeds 16.7 ms"
        )
        XCTAssertLessThanOrEqual(
            value10k,
            budgetNs(Self.save10kBudgetMs),
            "ff_doc_save 10k p95 \(value10k) ns exceeds 100 ms"
        )
    }

    func testOpenParseP95Under100msAt10k() throws {
        try requireDevice(
            "testOpenParseP95Under100msAt10k",
            budgetMs: Self.openParse10kBudgetMs
        )
        let source = try fixture(strokes: 10_000)
        let saved = try source.saveDocument()
        XCTAssertGreaterThan(saved.count, 0, "10k fixture saves before reopen timing")
        let recorder = PerformanceMetricsRecorder()
        defer { try? recorder.flush() }
        var durations: [UInt64] = []
        durations.reserveCapacity(Self.sampleCount)

        var lastOpened: FastForm?
        for _ in 0..<Self.sampleCount {
            let measured = try Signposts.measure(.documentOpen) {
                try FastForm.open(
                    bytes: saved,
                    replica: nil,
                    documentId: UUID()
                )
            }
            XCTAssertEqual(measured.value.objectCount, 10_000)
            durations.append(measured.durationNs)
            recorder.record(
                .documentOpen,
                durationNs: measured.durationNs,
                scope: "strokes=10000"
            )
            lastOpened = measured.value
        }

        let value = p95(durations)
        XCTAssertLessThanOrEqual(
            value,
            budgetNs(Self.openParse10kBudgetMs),
            "ff_doc_create 10k open parse p95 \(value) ns exceeds 100 ms"
        )
        if let holdMs = ProcessInfo.processInfo.environment[
            "FASTFORM_PERF_TRACE_HOLD_MS"
        ].flatMap({ Double($0) }), holdMs > 0 {
            withExtendedLifetime((source, lastOpened)) {
                Thread.sleep(forTimeInterval: holdMs / 1000)
            }
        }
    }
}
