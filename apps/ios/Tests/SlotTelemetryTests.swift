import XCTest
import Dispatch
@testable import FastFormDemo

private struct SecretInput: SlotInput, Sendable {
    var inputContract: InputContract { .commandInput }
    var byteCount: Int { 42 }
    var secret: String
}

final class SlotTelemetryTests: XCTestCase {
    func testTelemetryCoversEveryOutcome() {
        XCTAssertEqual(SlotOutcome.allCases.count, 10)
        XCTAssertEqual(SlotSpan.telemetryFieldNames, [
            "trace_id", "span_id", "slot", "node", "kind", "origin",
            "plugin_id", "version", "cap_slot", "cap_generation", "deadline",
            "outcome", "duration_us", "error_code", "input_bytes", "output_bytes",
            "effect_count", "sampled",
        ])

        let telemetry = SlotTelemetry(config: .debug)
        for (index, outcome) in SlotOutcome.allCases.enumerated() {
            let draft = telemetry.begin(
                slot: nil,
                node: "slot.node.\(index)",
                kind: .command,
                origin: .host,
                deadline: .milliseconds(50),
                inputBytes: 10
            )
            let span = telemetry.finish(
                draft,
                outcome: outcome,
                durationUs: 7,
                outputBytes: 20,
                effectCount: 1
            )
            XCTAssertEqual(span.outcome, outcome)
            XCTAssertEqual(span.errorCode, outcome == .ok ? nil : outcome.rawValue)
            XCTAssertEqual(span.slotName, "none")
            XCTAssertEqual(span.originName, "host")
            XCTAssertEqual(span.inputBytes, 10)
            XCTAssertEqual(span.outputBytes, 20)
            XCTAssertEqual(span.effectCount, 1)
            XCTAssertEqual(telemetry.spans.count, index + 1)
        }
        XCTAssertEqual(telemetry.spans.map(\.outcome), SlotOutcome.allCases)
    }

    func testTelemetryIsHostAuthoritativeAndCannotBeSpoofed() {
        let authority = CapabilityAuthority()
        let token = authority.issue(needs: [.documentWrite])
        let options = Mirror(reflecting: SlotOutput(
            value: TestOutput(outputContract: .commandResult),
            effects: [],
            diagnostic: nil
        )).children.map(\.label)
        XCTAssertEqual(Set(options.compactMap { $0 }), ["value", "effects", "diagnostic"])
        XCTAssertFalse(options.contains("telemetry"))

        let spanLabels = Set(Mirror(reflecting: SlotSpan(
            traceID: 0, spanID: 0, slot: nil, node: "n", kind: .command, origin: .host,
            pluginID: nil, version: nil, capSlot: nil, capGeneration: nil,
            deadline: .zero, outcome: .ok, durationUs: 0, errorCode: nil,
            inputBytes: 0, outputBytes: 0, effectCount: 0, sampled: false
        )).children.compactMap(\.label))
        XCTAssertFalse(spanLabels.contains("payload"))
        XCTAssertFalse(spanLabels.contains("pii"))
        XCTAssertFalse(spanLabels.contains("strings"))

        let document = FakeDocumentEditing()
        let ui = RecordingUIApplier()
        let runtime = SlotRuntime(
            document: document,
            ui: ui,
            authority: authority
        )
        let origin = pluginOrigin(
            "com.example.hosted",
            version: AbiVersion(major: 1, minor: 2, patch: 3),
            token: token
        )
        let spoofDiagnostic = SlotDiagnostic(
            code: .malformed,
            severity: .error,
            fields: [
                DiagnosticField(key: "plugin_id", value: .code("com.evil")),
                DiagnosticField(key: "trace_id", value: .integer(1)),
            ]
        )
        XCTAssertTrue(spoofDiagnostic.sanitized().fields.isEmpty)

        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [.applyEdit(.group([testObjID]))],
                diagnostic: spoofDiagnostic
            )
        }
        let call = makeSlotCall(
            kind: .command,
            allowed: [.applyEdit],
            origin: origin
        )
        XCTAssertEqual(runtime.invoke(call, using: handler).failureError, .invalidOutput)
        XCTAssertEqual(document.generation, 0, "spoofed output applies no effects")

        let span = runtime.telemetry.spans.last
        XCTAssertEqual(span?.pluginID, PluginId("com.example.hosted"))
        XCTAssertEqual(span?.version, AbiVersion(major: 1, minor: 2, patch: 3))
        XCTAssertEqual(span?.capSlot, token.slot)
        XCTAssertEqual(span?.capGeneration, token.generation)
        XCTAssertEqual(span?.originName, "plugin")
        XCTAssertEqual(span?.outcome, .invalidOutput)

        // A valid diagnostic is sanitized and never feeds telemetry fields.
        let safeHandler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [.applyEdit(.group([testObjID]))],
                diagnostic: SlotDiagnostic(
                    code: .invalidArgument,
                    severity: .warning,
                    messageKey: "slot.rejected_arg",
                    fields: [DiagnosticField(key: "reason", value: .code("empty_selection"))]
                )
            )
        }
        guard case .success(let output) = runtime.invoke(call, using: safeHandler) else {
            return XCTFail("valid host-authoritative call must succeed")
        }
        XCTAssertEqual(output.diagnostic?.fields.map(\.key), ["reason"])
        let latest = runtime.telemetry.spans.last
        XCTAssertEqual(latest?.pluginID, PluginId("com.example.hosted"))
        XCTAssertEqual(latest?.version, AbiVersion(major: 1, minor: 2, patch: 3))
        XCTAssertEqual(latest?.capSlot, token.slot)
        XCTAssertEqual(latest?.capGeneration, token.generation)
        XCTAssertNotEqual(latest?.pluginID?.rawValue, "com.evil")
    }

    func testTelemetryContainsNoPayloadPiiOrStrings() {
        let document = FakeDocumentEditing()
        let runtime = SlotRuntime(document: document)
        let secret = "secret@example.com"
        let input = SecretInput(secret: secret)
        let call = SlotCall<SecretInput, TestOutput>(
            slot: .toolbar,
            node: "toolbar.fit",
            kind: .command,
            input: input,
            output: .commandResult,
            allowedEffects: [],
            deadline: .milliseconds(50),
            origin: .host
        )
        let handler = TestSlotHandler<SecretInput, TestOutput> { _ in
            .success(SlotOutput(value: TestOutput(outputContract: .commandResult, byteCount: 128)))
        }
        XCTAssertNil(runtime.invoke(call, using: handler).failureError)
        let span = try! XCTUnwrap(runtime.telemetry.spans.last)
        XCTAssertEqual(span.inputBytes, 42)
        XCTAssertEqual(span.outputBytes, 128)
        XCTAssertEqual(span.effectCount, 0)
        XCTAssertEqual(span.node, "toolbar.fit")
        XCTAssertEqual(span.kind, .command)
        XCTAssertEqual(span.originName, "host")

        let strings = Self.strings(in: span)
        XCTAssertFalse(strings.isEmpty)
        for value in strings {
            XCTAssertFalse(value.contains(secret), "PII leaked: \(value)")
            XCTAssertFalse(value.contains("@"), "PII-like socket leaked: \(value)")
            XCTAssertFalse(value.contains("/"), "path leaked: \(value)")
            XCTAssertFalse(value.contains("\\"), "path leaked: \(value)")
            XCTAssertFalse(value.contains(" "), "free text leaked: \(value)")
        }
        XCTAssertFalse(SlotSpan.telemetryFieldNames.contains("payload"))
        XCTAssertFalse(SlotSpan.telemetryFieldNames.contains("pii"))
        XCTAssertFalse(SlotSpan.telemetryFieldNames.contains("obj_ids"))
        XCTAssertFalse(SlotSpan.telemetryFieldNames.contains("path"))

        let piiDiagnostic = SlotDiagnostic(
            code: .malformed,
            severity: .error,
            fields: [DiagnosticField(key: "note", value: .code(secret))]
        )
        XCTAssertFalse(piiDiagnostic.isValid)
        let piiHandler = TestSlotHandler<SecretInput, TestOutput> { _ in
            .success(
                SlotOutput(
                    value: TestOutput(outputContract: .commandResult),
                    diagnostic: piiDiagnostic
                )
            )
        }
        XCTAssertEqual(runtime.invoke(call, using: piiHandler).failureError, .invalidOutput)
        let failureSpan = try! XCTUnwrap(runtime.telemetry.spans.last)
        XCTAssertEqual(failureSpan.outcome, .invalidOutput)
        for value in Self.strings(in: failureSpan) {
            XCTAssertFalse(value.contains(secret))
            XCTAssertFalse(value.contains("@"))
        }
    }

    func testTelemetrySamplingAllErrorsAndOnePercentOk() {
        XCTAssertEqual(SlotTelemetryConfig.debug.successSamplePercent, 100)
        XCTAssertEqual(SlotTelemetryConfig.release.successSamplePercent, 1)
        XCTAssertEqual(SlotTelemetryConfig.debug.errorSamplePercent, 100)
        XCTAssertEqual(SlotTelemetryConfig.release.errorSamplePercent, 100)
        #if DEBUG
        XCTAssertEqual(SlotTelemetryConfig.default.successSamplePercent, 100)
        #endif

        let release = SlotTelemetry(config: SlotTelemetryConfig.release)
        for index in 0..<1_000 {
            let draft = release.begin(
                slot: nil,
                node: "ok.\(index)",
                kind: .command,
                origin: .host,
                deadline: .milliseconds(50),
                inputBytes: 0
            )
            release.finish(draft, outcome: .ok, durationUs: 1, outputBytes: 0, effectCount: 0)
        }
        let sampledOk = release.spans.filter { $0.outcome == .ok }
        XCTAssertEqual(sampledOk.count, 10, "1% of 1000 ok spans sampled in release")
        XCTAssertTrue(sampledOk.allSatisfy(\.sampled))

        for index in 0..<50 {
            let draft = release.begin(
                slot: nil,
                node: "err.\(index)",
                kind: .command,
                origin: .host,
                deadline: .milliseconds(50),
                inputBytes: 0
            )
            release.finish(draft, outcome: .denied, durationUs: 1, outputBytes: 0, effectCount: 0)
        }
        let errors = release.spans.filter { $0.outcome == .denied }
        XCTAssertEqual(errors.count, 50, "100% of errors are sampled")
        XCTAssertTrue(errors.allSatisfy(\.sampled))

        let debug = SlotTelemetry(config: .debug)
        for index in 0..<100 {
            let draft = debug.begin(
                slot: nil,
                node: "debug.\(index)",
                kind: .command,
                origin: .host,
                deadline: .milliseconds(50),
                inputBytes: 0
            )
            debug.finish(draft, outcome: .ok, durationUs: 1, outputBytes: 0, effectCount: 0)
        }
        XCTAssertEqual(debug.spans.count, 100, "100% ok in debug")
    }

    func testTelemetryRingDropsOldestAtCapacity() {
        let config = SlotTelemetryConfig.debug
        XCTAssertEqual(config.maxSpans, 1024)
        XCTAssertEqual(config.maxBytes, 256 * 1024)

        let telemetry = SlotTelemetry(config: .debug)
        for index in 0..<1_025 {
            let draft = telemetry.begin(
                slot: nil,
                node: "node.\(index)",
                kind: .command,
                origin: .host,
                deadline: .milliseconds(50),
                inputBytes: 0
            )
            telemetry.finish(draft, outcome: .ok, durationUs: 1, outputBytes: 0, effectCount: 0)
        }
        XCTAssertEqual(telemetry.spans.count, 1024)
        XCTAssertEqual(telemetry.droppedCount, 1)
        XCTAssertEqual(telemetry.spans.first?.node, "node.1")
        XCTAssertEqual(telemetry.spans.last?.node, "node.1024")

        let small = SlotTelemetry(
            config: SlotTelemetryConfig(
                maxSpans: 1024,
                maxBytes: 700,
                successSamplePercent: 100,
                errorSamplePercent: 100
            )
        )
        for index in 0..<20 {
            let draft = small.begin(
                slot: nil,
                node: "byte.node.\(index).\(String(repeating: "x", count: 40))",
                kind: .command,
                origin: .host,
                deadline: .milliseconds(50),
                inputBytes: 0
            )
            small.finish(draft, outcome: .ok, durationUs: 1, outputBytes: 0, effectCount: 0)
        }
        XCTAssertLessThanOrEqual(small.ringByteCount, 700)
        XCTAssertGreaterThan(small.droppedCount, 0, "byte cap drops oldest spans and records the drop")
        XCTAssertEqual(small.spans.last?.node.contains("byte.node.19"), true)
    }

    func testWrapperP99Under0_3msAndToolUnder0_2ms() throws {
        #if os(iOS)
        throw XCTSkip("wrapper p99 is a device measurement (Task 22); host proxy runs on macOS")
        #else
        let runtime = SlotRuntime(document: FakeDocumentEditing())
        let commandHandler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(contract: .commandResult)
        }
        let commandCall = makeSlotCall(
            kind: .command,
            slot: .toolbar,
            allowed: [],
            deadline: .milliseconds(50)
        )
        let toolHandler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(contract: .toolResult)
        }
        let toolCall = makeSlotCall(
            kind: .tool,
            slot: .canvas,
            allowed: [],
            deadline: .milliseconds(50)
        )

        // Warm-up so the first allocation is not the p99 sample.
        for _ in 0..<200 {
            _ = runtime.invoke(commandCall, using: commandHandler)
            _ = runtime.invoke(toolCall, using: toolHandler)
        }
        runtime.telemetry.record(SlotSpan(
            traceID: 0, spanID: 0, slot: nil, node: "warm", kind: .command, origin: .host,
            pluginID: nil, version: nil, capSlot: nil, capGeneration: nil,
            deadline: .zero, outcome: .ok, durationUs: 0, errorCode: nil,
            inputBytes: 0, outputBytes: 0, effectCount: 0, sampled: false
        ))

        let commandSamples = Self.latencies(2_000) {
            _ = runtime.invoke(commandCall, using: commandHandler)
        }
        let toolSamples = Self.latencies(2_000) {
            _ = runtime.invoke(toolCall, using: toolHandler)
        }
        let commandP99 = Self.percentile(commandSamples, 0.99)
        let toolP99 = Self.percentile(toolSamples, 0.99)
        XCTAssertLessThanOrEqual(
            commandP99,
            300_000,
            "host-proxy wrapper p99 \(commandP99) ns exceeds 0.3 ms"
        )
        XCTAssertLessThanOrEqual(
            toolP99,
            200_000,
            "host-proxy tool wrapper p99 \(toolP99) ns exceeds 0.2 ms"
        )
        #endif
    }

    private static func latencies(_ count: Int, _ body: () -> Void) -> [UInt64] {
        var samples: [UInt64] = []
        samples.reserveCapacity(count)
        for _ in 0..<count {
            let start = DispatchTime.now().uptimeNanoseconds
            body()
            let end = DispatchTime.now().uptimeNanoseconds
            samples.append(end >= start ? end - start : 0)
        }
        samples.sort()
        return samples
    }

    private static func percentile(_ sorted: [UInt64], _ fraction: Double) -> UInt64 {
        guard !sorted.isEmpty else { return 0 }
        let index = min(sorted.count - 1, Int(Double(sorted.count - 1) * fraction))
        return sorted[index]
    }

    private static func strings(in value: Any) -> [String] {
        var found: [String] = []
        if let string = value as? String {
            found.append(string)
        }
        for child in Mirror(reflecting: value).children {
            found.append(contentsOf: strings(in: child.value))
        }
        return found
    }
}
