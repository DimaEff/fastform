import Foundation
import XCTest
@testable import FastFormDemo

/// Real-device M5 probe measurements (`design/50 §12.1–12.2`,
/// `plan/60` Task 13).
///
/// The host counterparts live in `crates/fastform-conformance/tests/rc_bench.rs`
/// and are marked `proxy`; these tests run only on a physical iPad and write
/// `target=device` rows through the production probes. Simulator and host
/// runs skip instead of claiming device numbers.
final class DeviceProbeTests: XCTestCase {
    private static let restyleSamples = 5_000
    private static let restyleRuns = 30
    private static let restyleBudgetNs: UInt64 = 16_700_000
    private static let previewSamples = 2_000
    private static let previewFrames = 50
    private static let previewBudgetNs: UInt64 = 4_000_000
    private static let importBytes = 24 * 1024 * 1024
    private static let importRuns = 20
    private static let importBudgetNs: UInt64 = 16_700_000
    private static let pushBatchSamples = 480
    private static let pushesPerStroke = 30
    private static let measuredStrokes = 30
    private static let pushBudgetNs: UInt64 = 800_000

    // MARK: - Device gate and helpers

    private func requireDevice(_ name: String) throws {
        #if os(iOS) && !targetEnvironment(simulator)
        _ = name
        #else
        throw XCTSkip(
            "\(name) is a physical iPad device gate; simulator/host runs are proxy only"
        )
        #endif
    }

    private func budgetNs(_ milliseconds: Double) -> UInt64 {
        UInt64((milliseconds * 1_000_000).rounded())
    }

    private func documentsDirectory() throws -> URL {
        try XCTUnwrap(
            FileManager.default.urls(
                for: .documentDirectory,
                in: .userDomainMask
            ).first,
            "app Documents directory is available"
        )
    }

    private func metricsRows() throws -> [AcceptanceCsvRow] {
        let url = try documentsDirectory().appendingPathComponent("metrics.csv")
        guard FileManager.default.fileExists(atPath: url.path) else { return [] }
        let text = try String(contentsOf: url, encoding: .utf8)
        return try AcceptanceCsvSchema.parse(text)
    }

    private func newRows(since before: [AcceptanceCsvRow]) throws -> [AcceptanceCsvRow] {
        let after = try metricsRows()
        XCTAssertGreaterThanOrEqual(after.count, before.count, "metrics.csv only appends")
        return Array(after.dropFirst(before.count))
    }

    private func p95(_ durations: [UInt64]) -> UInt64 {
        PerformanceMetricsRecorder.percentile(durations, 0.95) ?? 0
    }

    private func p99(_ durations: [UInt64]) -> UInt64 {
        PerformanceMetricsRecorder.percentile(durations, 0.99) ?? 0
    }

    // MARK: - Synthetic input (mirrors host rc_bench)

    private struct SplitMix64 {
        var state: UInt64

        mutating func next() -> UInt64 {
            state = state &+ 0x9E37_79B9_7F4A_7C15
            var value = state
            value = (value ^ (value >> 30)) &* 0xBF58_476D_1CE4_E5B9
            value = (value ^ (value >> 27)) &* 0x94D0_49BB_1331_11EB
            return value ^ (value >> 31)
        }

        mutating func unit() -> Float {
            Float(next() >> 40) / 16_777_216.0
        }
    }

    private func triangle(_ index: UInt64, period: UInt64) -> Float {
        let period = max(period, 2)
        let half = period / 2
        let phase = index % period
        let rising = phase < half ? phase : period - phase
        return Float(rising) / Float(half)
    }

    private func syntheticSamples(count: Int, seed: UInt64) -> [FfSample] {
        let intervalUs = max(1_000_000 / UInt64(Self.pushBatchSamples), 1)
        var rng = SplitMix64(state: seed)
        let originY = 256.0 * rng.unit()
        let amplitude = 128.0 + 384.0 * rng.unit()
        let pressureBias = 0.15 + 0.25 * rng.unit()
        var samples: [FfSample] = []
        samples.reserveCapacity(count)
        for index in 0..<count {
            let value = UInt64(index)
            var sample = FfSample()
            sample.x = Float(index)
            sample.y = originY + amplitude * (triangle(value, period: 4_096) - 0.5)
            sample.pressure = min(
                max(pressureBias + 0.6 * triangle(value, period: 1_024), 0.0),
                1.0
            )
            sample.tilt_x = 0
            sample.tilt_y = 0
            sample._reserved = 0
            sample.t_micros = value.multipliedReportingOverflow(by: intervalUs).partialValue
            samples.append(sample)
        }
        return samples
    }

    private func slotSamples(from samples: [FfSample]) -> [SlotSample] {
        samples.map { sample in
            SlotSample(
                x: sample.x,
                y: sample.y,
                pressure: sample.pressure,
                tiltX: sample.tilt_x,
                tiltY: sample.tilt_y,
                tMicros: sample.t_micros
            )
        }
    }

    // MARK: - M5 restyle replay (T0, not W3)

    func testRestyleReplay5000P95Under16_7msOnDevice() throws {
        try requireDevice("testRestyleReplay5000P95Under16_7msOnDevice")
        let before = try metricsRows()
        let bridge = try FastForm(actor: 1)
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF00_0000
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: 7)
        let samples = syntheticSamples(count: Self.restyleSamples, seed: 0x5245_5354)
        var offset = 0
        while offset < samples.count {
            let end = min(offset + Self.pushBatchSamples, samples.count)
            try bridge.push(Array(samples[offset..<end]), into: stroke)
            offset = end
        }
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)

        let children = try bridge.children(of: .root)
        XCTAssertEqual(children.count, 1, "one 5000-sample stroke is committed")
        let id = try XCTUnwrap(children.last)

        let harness = AcceptanceHarness(mode: .active(.cold))
        let editing = DocumentEditingAdapter(bridge: bridge, acceptance: harness)
        for index in 0..<Self.restyleRuns {
            let even = index % 2 == 0
            let style = StrokeStylePatch(
                size: even ? 6 : 7,
                opacity: even ? 0.9 : 0.8,
                color: even ? 0x1122_3344 : 0x4433_2211
            )
            _ = try editing.apply(.restyle(ids: [id], style: style))
        }
        harness.flush()

        let rows = try newRows(since: before)
        XCTAssertEqual(rows.count, Self.restyleRuns, "one row per ff_edit_restyle call")
        XCTAssertTrue(
            rows.allSatisfy {
                $0.target == "device"
                    && $0.metric == "edit.restyle"
                    && $0.scope == "samples=5000"
            },
            "restyle rows carry target=device and scope=samples=5000"
        )
        let value = p95(rows.map(\.durationNs))
        XCTAssertLessThanOrEqual(
            value,
            Self.restyleBudgetNs,
            "device edit.restyle 5000-sample p95 \(value) ns exceeds 16.7 ms"
        )
    }

    // MARK: - M5 preview replay

    func testPreviewReplay2000P95Under4msOnDevice() throws {
        try requireDevice("testPreviewReplay2000P95Under4msOnDevice")
        let before = try metricsRows()
        let bridge = try FastForm(actor: 1)
        let harness = AcceptanceHarness(mode: .active(.cold))
        let scratch = StrokePreviewScratch(bridge: bridge, acceptance: harness)
        let samples = slotSamples(
            from: syntheticSamples(count: Self.previewSamples, seed: 0x5052_4556)
        )
        for _ in 0..<Self.previewFrames {
            let frame = try scratch.preview(
                common: .default,
                seed: 7,
                delivered: samples,
                tail: []
            )
            XCTAssertFalse(frame.vertices.isEmpty, "preview replay renders geometry")
        }
        harness.flush()

        let rows = try newRows(since: before)
        XCTAssertEqual(rows.count, Self.previewFrames, "one row per preview frame")
        XCTAssertTrue(
            rows.allSatisfy {
                $0.target == "device"
                    && $0.metric == "stroke.preview_replay"
                    && $0.scope == "samples=2000"
            },
            "preview rows carry target=device and scope=samples=2000"
        )
        let value = p95(rows.map(\.durationNs))
        XCTAssertLessThanOrEqual(
            value,
            Self.previewBudgetNs,
            "device stroke.preview_replay 2000-sample p95 \(value) ns exceeds 4 ms"
        )
    }

    // MARK: - M5 import finish

    private func pngFixture(size: Int) -> Data {
        var data = Data(count: size)
        let signature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        data.replaceSubrange(0..<signature.count, with: signature)
        var state: UInt64 = 0x9E37_79B9_7F4A_7C15
        data.withUnsafeMutableBytes { raw in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return }
            var offset = signature.count
            while offset + 8 <= size {
                state = state &+ 0x9E37_79B9_7F4A_7C15
                state = (state << 13) | (state >> 51)
                state = state &* 0xBF58_476D_1CE4_E5B9
                var encoded = state.littleEndian
                withUnsafeBytes(of: &encoded) { bytes in
                    for index in 0..<8 {
                        base[offset + index] = bytes[index]
                    }
                }
                offset += 8
            }
        }
        return data
    }

    @MainActor
    func testImportResourceFinish24MiBP95Under16_7msOnDevice() async throws {
        try requireDevice("testImportResourceFinish24MiBP95Under16_7msOnDevice")
        let before = try metricsRows()
        // Optional hold for Instruments Activity Monitor footprint traces
        // (default 0: normal timing runs measure the uninterrupted loop).
        let traceHoldMs = ProcessInfo.processInfo.environment[
            "FASTFORM_IMPORT_TRACE_HOLD_MS"
        ].flatMap { Double($0) } ?? 0
        if traceHoldMs > 0 {
            Thread.sleep(forTimeInterval: 8.0)
        }
        let data = pngFixture(size: Self.importBytes)
        XCTAssertEqual(data.count, Self.importBytes)
        let harness = AcceptanceHarness(mode: .active(.cold))
        var ids: [ResourceIdRef] = []
        ids.reserveCapacity(Self.importRuns)
        for _ in 0..<Self.importRuns {
            let bridge = try FastForm(actor: 1)
            let adapter = ResourceAddAdapter(bridge: bridge, acceptance: harness)
            let id = try await adapter.addResource(
                mediaType: "image/png",
                data: data,
                expectedSize: data.count
            )
            XCTAssertEqual(id.bytes.count, 32)
            ids.append(id)
            if traceHoldMs > 0 {
                // Let 1 s Activity Monitor samples catch the in-flight import
                // footprint while `data` and `bridge` are live.
                Thread.sleep(forTimeInterval: traceHoldMs / 1000)
            }
        }
        harness.flush()
        if traceHoldMs > 0 {
            withExtendedLifetime(data) {
                Thread.sleep(forTimeInterval: 8.0)
            }
        }

        XCTAssertEqual(Set(ids).count, 1, "same 24 MiB payload has one content id")
        let rows = try newRows(since: before)
        XCTAssertEqual(rows.count, Self.importRuns, "one row per finish call")
        XCTAssertTrue(
            rows.allSatisfy {
                $0.target == "device"
                    && $0.metric == "import.resource.finish"
                    && $0.scope == "import"
            },
            "import rows carry target=device and scope=import"
        )
        let value = p95(rows.map(\.durationNs))
        XCTAssertLessThanOrEqual(
            value,
            Self.importBudgetNs,
            "device import.resource.finish 24 MiB p95 \(value) ns exceeds 16.7 ms"
        )
    }

    // MARK: - T0 native push batch 480

    func testT0Push480P99Under0_8msOnDevice() throws {
        try requireDevice("testT0Push480P99Under0_8msOnDevice")
        let documents = try documentsDirectory()
        let url = documents.appendingPathComponent("push.csv")
        // `push.csv` is the dedicated T0 native-batch artifact
        // (`design/46 §4.3`, `reports/ios/README.md`). Regenerate it from this
        // measured T0 run so interactive acceptance strokes cannot mix their
        // non-T0 sample sizes into the gate file.
        try? FileManager.default.removeItem(at: url)
        let log = try XCTUnwrap(PushLog(directory: documents))
        let bridge = try FastForm(actor: 1)
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF00_0000
        params.reserved = 0
        let samplesPerStroke = Self.pushesPerStroke * Self.pushBatchSamples
        let samples = syntheticSamples(count: samplesPerStroke, seed: 0x544F_5F42)

        for strokeIndex in 0...Self.measuredStrokes {
            let stroke = try bridge.beginStroke(
                params: params,
                seed: UInt64(strokeIndex) + 1
            )
            if strokeIndex > 0 {
                log.beginStroke()
            }
            for pushIndex in 0..<Self.pushesPerStroke {
                let start = pushIndex * Self.pushBatchSamples
                let end = start + Self.pushBatchSamples
                try bridge.push(Array(samples[start..<end]), into: stroke)
                if strokeIndex > 0 {
                    log.record(
                        samples: Self.pushBatchSamples,
                        durationNs: ff_stroke_last_push_ns(stroke)
                    )
                }
            }
            bridge.abort(stroke)
            bridge.free(stroke)
        }

        let text = try String(contentsOf: url, encoding: .utf8)
        let rows = try PushCSVSchema.parse(text)
        XCTAssertEqual(
            rows.count,
            Self.measuredStrokes * Self.pushesPerStroke,
            "warmup stroke is excluded; measured strokes write every push"
        )
        XCTAssertTrue(
            rows.allSatisfy {
                $0.target == "device" && $0.samples == Self.pushBatchSamples
            },
            "gate rows are target=device and samples=480"
        )
        let value = p99(rows.map(\.durationNs))
        XCTAssertLessThanOrEqual(
            value,
            Self.pushBudgetNs,
            "device T0 push 480 p99 \(value) ns exceeds 0.8 ms"
        )
    }
}
