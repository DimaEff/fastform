import Foundation
import XCTest
@testable import FastFormDemo

/// Pencil prediction tests (`design/50 §9.1`, `§9.3`). The scratch `FfStroke`
/// is representation-only; the document never receives a predicted sample.
final class PredictionTests: XCTestCase {
    private func samples(
        _ count: Int,
        from start: Int = 0,
        x: Float = 20,
        y: Float = 30
    ) -> [SlotSample] {
        (0..<count).map { index in
            let step = Float(index)
            return SlotSample(
                x: x + step,
                y: y + step * 0.5,
                pressure: 0.5,
                tiltX: 0,
                tiltY: 0,
                tMicros: UInt64(start + index + 1)
            )
        }
    }

    private func drawStroke(_ bridge: FastForm, samples: [SlotSample], seed: UInt64 = 7) throws {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: seed)
        try bridge.push(samples.map(FfiMapping.ffSample), into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
    }

    private func geometry(_ scratch: StrokePreviewScratch, samples: [SlotSample], chunk: Int? = nil) throws -> CanvasFrame {
        try scratch.begin(common: .default, seed: 7)
        defer { scratch.reset() }
        if let chunk {
            var index = 0
            while index < samples.count {
                let end = min(index + chunk, samples.count)
                try scratch.push(Array(samples[index..<end]))
                index = end
            }
        } else {
            try scratch.push(samples)
        }
        try scratch.flush()
        return try scratch.geometry()
    }

    func testPredictedTailNeverEntersSamplesOrDocument() throws {
        let delivered = samples(40)
        let predicted = samples(8, from: 40, x: 900, y: 900)

        let predictedBridge = try FastForm(actor: 1)
        let plainBridge = try FastForm(actor: 1)

        // Prediction-on path: the controller/preview sees the tail, the live
        // stroke receives delivered samples only.
        let controller = PencilPredictionController()
        controller.begin(kind: .pencil)
        let tail = controller.append(delivered: delivered, predicted: predicted)
        XCTAssertEqual(tail.count, 8)
        let scratch = StrokePreviewScratch(bridge: predictedBridge)
        let preview = try scratch.preview(
            common: .default,
            seed: 7,
            delivered: controller.delivered,
            tail: tail
        )
        XCTAssertFalse(preview.vertices.isEmpty)
        XCTAssertFalse(scratch.isActive, "scratch is aborted/freed after the frame")
        XCTAssertEqual(controller.delivered, delivered, "tail never enters delivered")
        _ = controller.end()
        try drawStroke(predictedBridge, samples: delivered)
        try drawStroke(plainBridge, samples: delivered)

        // Saved documents are byte-identical with prediction on/off; no tail.
        XCTAssertEqual(try predictedBridge.saveDocument(), try plainBridge.saveDocument())
        XCTAssertEqual(try predictedBridge.bounds(), try plainBridge.bounds())
        XCTAssertEqual(try predictedBridge.historyView().undoDepth, 1)
        XCTAssertEqual(try plainBridge.historyView().undoDepth, 1)
        XCTAssertEqual(predictedBridge.objectCount, 1)
    }

    func testPredictionScratchStrokeIsNeverFinishedOrApplied() throws {
        let bridge = try FastForm(actor: 1)
        let generation = bridge.generation
        let count = bridge.objectCount
        let saved = try bridge.saveDocument()
        let scratch = StrokePreviewScratch(bridge: bridge)
        let frame = try scratch.preview(
            common: .default,
            seed: 7,
            delivered: samples(10),
            tail: samples(4, from: 10, x: 300, y: 300)
        )
        XCTAssertFalse(frame.vertices.isEmpty)
        XCTAssertFalse(scratch.isActive)
        XCTAssertEqual(bridge.generation, generation)
        XCTAssertEqual(bridge.objectCount, count)
        XCTAssertEqual(try bridge.saveDocument(), saved)
        XCTAssertEqual(try bridge.historyView().undoDepth, 0)
        scratch.reset()
        scratch.reset()
        XCTAssertFalse(scratch.isActive)
    }

    func testPredictionScratchPushAcceptsBatchAbove480() throws {
        let delivered = samples(1984)
        let tail = samples(16, from: 1984, x: 500, y: 400)
        let combined = delivered + tail
        XCTAssertEqual(combined.count, 2000)
        let bridge = try FastForm(actor: 1)

        let scratch = StrokePreviewScratch(bridge: bridge)
        let preview = try scratch.preview(
            common: .default,
            seed: 7,
            delivered: delivered,
            tail: tail
        )
        let chunked = try geometry(StrokePreviewScratch(bridge: bridge), samples: combined, chunk: 480)
        XCTAssertEqual(preview.vertices.count, chunked.vertices.count, "chunked geometry matches")
        XCTAssertEqual(preview.indices, chunked.indices)
        XCTAssertEqual(preview.vertices, chunked.vertices)
        XCTAssertEqual(preview.bounds, chunked.bounds)
    }

    func testPredictedTailClearedOnLiftAndRebuildMatchesDelivered() throws {
        let delivered = samples(12)
        let predicted = samples(5, from: 12, x: 700, y: 700)
        let controller = PencilPredictionController()
        controller.begin(kind: .pencil)
        let tail = controller.append(delivered: delivered, predicted: predicted)
        XCTAssertEqual(tail.count, 5)
        XCTAssertEqual(controller.tail.count, 5)

        let bridge = try FastForm(actor: 1)
        let scratch = StrokePreviewScratch(bridge: bridge)
        let withTail = try scratch.preview(
            common: .default,
            seed: 7,
            delivered: controller.delivered,
            tail: controller.tail
        )
        let finalDelivered = controller.end()
        XCTAssertTrue(controller.tail.isEmpty, "tail is cleared on lift")
        XCTAssertEqual(finalDelivered, delivered)
        let rebuilt = try scratch.preview(
            common: .default,
            seed: 7,
            delivered: finalDelivered,
            tail: controller.tail
        )
        let deliveredOnly = try geometry(StrokePreviewScratch(bridge: bridge), samples: delivered)
        XCTAssertEqual(rebuilt.vertices, deliveredOnly.vertices)
        XCTAssertEqual(rebuilt.bounds, deliveredOnly.bounds)
        XCTAssertNotEqual(withTail.vertices, rebuilt.vertices, "tail was actually previewed before lift")
    }

    func testPredictionOnlyForPencilNotFinger() {
        let controller = PencilPredictionController()
        controller.begin(kind: .direct)
        let tail = controller.append(
            delivered: samples(4),
            predicted: samples(4, from: 4, x: 500, y: 500)
        )
        XCTAssertTrue(tail.isEmpty, ".direct touches never get a predicted tail")
        XCTAssertTrue(controller.tail.isEmpty)

        let policy = PencilPredictionPolicy(isEnabled: true)
        XCTAssertTrue(policy.tail(kind: .direct, deliveredCount: 4, predicted: samples(4)).isEmpty)
        XCTAssertEqual(policy.tail(kind: .pencil, deliveredCount: 4, predicted: samples(4)).count, 4)

        let offPolicy = PencilPredictionPolicy(isEnabled: false)
        XCTAssertTrue(offPolicy.tail(kind: .pencil, deliveredCount: 4, predicted: samples(4)).isEmpty)
        let offController = PencilPredictionController(policy: offPolicy)
        offController.begin(kind: .pencil)
        XCTAssertTrue(offController.append(delivered: samples(4), predicted: samples(4)).isEmpty)
    }

    func testPredictionSanitizesSamples() {
        var mixed: [SlotSample] = [
            SlotSample(x: .nan, y: 1, pressure: 0.5, tiltX: 0, tiltY: 0, tMicros: 1),
            SlotSample(x: 1, y: .infinity, pressure: 0.5, tiltX: 0, tiltY: 0, tMicros: 2),
            SlotSample(x: 1, y: 1, pressure: .nan, tiltX: 0, tiltY: 0, tMicros: 3),
            SlotSample(x: 1, y: 1, pressure: 0.5, tiltX: .infinity, tiltY: 0, tMicros: 4),
            SlotSample(x: 1, y: 1, pressure: 0.5, tiltX: 0, tiltY: 0, tMicros: 10),
            SlotSample(x: 2, y: 2, pressure: 0.5, tiltX: 0, tiltY: 0, tMicros: 9),
        ]
        mixed.append(contentsOf: samples(20, from: 100))
        let sanitized = StrokePreviewScratch.sanitizeTail(mixed)
        XCTAssertEqual(sanitized.count, 16, "tail cap is 16")
        for sample in sanitized {
            XCTAssertTrue(sample.x.isFinite)
            XCTAssertTrue(sample.y.isFinite)
            XCTAssertTrue(sample.pressure.isFinite)
            XCTAssertTrue(sample.tiltX.isFinite)
            XCTAssertTrue(sample.tiltY.isFinite)
            XCTAssertEqual(FfiMapping.ffSample(sample)._reserved, 0, "_reserved is always 0")
        }
        XCTAssertEqual(sanitized.first?.tMicros, 10, "NaN samples and the out-of-order sample are dropped")
        for index in 1..<sanitized.count {
            XCTAssertGreaterThanOrEqual(sanitized[index].tMicros, sanitized[index - 1].tMicros)
        }

        let policySanitized = PencilPredictionPolicy.sanitize(mixed)
        XCTAssertEqual(policySanitized, sanitized)
        XCTAssertEqual(
            PencilPredictionPolicy(isEnabled: true)
                .tail(kind: .pencil, deliveredCount: 0, predicted: mixed).count,
            16
        )
    }

    @MainActor
    func testPredictionSettingPersistsAndDisables() throws {
        let name = "dev.fastform.settings.prediction.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        XCTAssertEqual(SettingsPresenter.predictionKey, "settings.pencil_prediction")

        let first = SettingsPresenter(defaults: defaults, target: .pad)
        XCTAssertTrue(first.predictionEnabled, "prediction defaults to On (M5-D5(a))")
        first.setPredictionEnabled(false)
        XCTAssertFalse(first.predictionEnabled)
        XCTAssertEqual(defaults.object(forKey: SettingsPresenter.predictionKey) as? Bool, false)

        // Relaunch: a new presenter reads the persisted Off value.
        let relaunched = SettingsPresenter(defaults: defaults, target: .pad)
        XCTAssertFalse(relaunched.predictionEnabled)
        XCTAssertFalse(PencilPredictionPolicy(isEnabled: relaunched.predictionEnabled).isEnabled)
        XCTAssertTrue(SettingsPresenter.localizationKeys.contains("settings.pencil_prediction"))
        for key in ["settings.pencil_prediction", "settings.on", "settings.off"] {
            XCTAssertNotNil(Strings.en[key], "missing en \\(key)")
            XCTAssertNotNil(Strings.ru[key], "missing ru \\(key)")
        }

        // Off drives the M4 delivered-only path (no tail).
        let controller = PencilPredictionController(
            policy: PencilPredictionPolicy(isEnabled: relaunched.predictionEnabled)
        )
        controller.begin(kind: .pencil)
        XCTAssertTrue(controller.append(delivered: samples(3), predicted: samples(3, from: 3)).isEmpty)
        XCTAssertFalse(UiState(pencil: PencilPresentationState(predictionEnabled: false))
            .pencil.predictionEnabled)

        relaunched.setPredictionEnabled(true)
        let afterEnable = SettingsPresenter(defaults: defaults, target: .pad)
        XCTAssertTrue(afterEnable.predictionEnabled)
    }

    func testPredictionDisabledAboveSampleCap() {
        let controller = PencilPredictionController()
        controller.begin(kind: .pencil)
        let firstHalf = samples(2000)
        let tail = controller.append(delivered: firstHalf, predicted: samples(4, x: 800, y: 800))
        XCTAssertTrue(tail.isEmpty, "at the 2000 sample cap the tail is off")
        XCTAssertEqual(controller.delivered.count, 2000)
        let more = controller.append(delivered: samples(1, from: 2000), predicted: samples(4, x: 800, y: 800))
        XCTAssertTrue(more.isEmpty)
        XCTAssertTrue(controller.isPredictionSuppressed)
        XCTAssertTrue(controller.isAboveSampleCap)
        XCTAssertTrue(controller.tail.isEmpty)

        let policy = PencilPredictionPolicy(isEnabled: true)
        XCTAssertTrue(
            policy.tail(kind: .pencil, deliveredCount: 2001, predicted: samples(4)).isEmpty
        )
        XCTAssertEqual(PencilPredictionPolicy.maxSamples, 2000)
        XCTAssertEqual(SignpostMetric.previewReplay.rawValue, "stroke.preview_replay")
        XCTAssertEqual(SignpostMetric.previewReplay.signpostName.description, "stroke.preview_replay")
    }

    func testPencilInteractionAdapterMapsPreferredActionRawValues() throws {
        let expected: [(Int, PencilPreferredAction)] = [
            (0, .ignore),
            (1, .switchEraser),
            (2, .switchPrevious),
            (3, .showColorPalette),
            (4, .showInkAttributes),
            (5, .showContextualPalette),
            (6, .runSystemShortcut),
            (99, .unknown),
            (-1, .unknown),
        ]
        for (raw, action) in expected {
            XCTAssertEqual(PencilPreferredAction(sdkRawValue: raw), action, "sdk raw \\(raw)")
            XCTAssertEqual(PencilPreferredAction(sdkRawValue: raw).rawValue, action.rawValue)
        }

        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let contract = try String(
            contentsOf: root.appendingPathComponent("apps/ios/Sources/Shared/Contracts/PencilEvent.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(contract.contains("import UIKit"), "neutral Pencil DTOs are UIKit-free")
        let adapter = try String(
            contentsOf: root.appendingPathComponent(
                "apps/ios/Sources/Features/Drawing/Platform/PencilInteractionAdapter.swift"
            ),
            encoding: .utf8
        )
        XCTAssertTrue(adapter.contains("preferredTapAction"))
        XCTAssertTrue(adapter.contains("preferredSqueezeAction"))
        XCTAssertTrue(adapter.contains("didReceiveTap"))
        XCTAssertTrue(adapter.contains("didReceiveSqueeze"))
        XCTAssertTrue(adapter.contains("phase == .ended"))
        XCTAssertTrue(adapter.contains("rollAngle"))
        XCTAssertTrue(adapter.contains("#if canImport(UIKit)"))

        var tracker = PencilRollTracker()
        XCTAssertNil(tracker.update(angle: 0.25), "baseline has no delta")
        XCTAssertEqual(try XCTUnwrap(tracker.update(angle: 0.6)), 0.35, accuracy: 0.0001)
        XCTAssertNil(tracker.update(angle: 0.6), "noise below dead zone is ignored")
        XCTAssertEqual(try XCTUnwrap(tracker.update(angle: 0.2)), -0.4, accuracy: 0.0001)
        tracker.reset()
        XCTAssertNil(tracker.update(angle: 1.0))
    }
}
