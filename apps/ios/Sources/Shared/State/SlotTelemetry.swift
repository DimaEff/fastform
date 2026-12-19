import Foundation

/// Closed telemetry outcomes (`design/48 §3.10`).
enum SlotOutcome: String, Codable, CaseIterable, Equatable, Hashable, Sendable {
    case ok
    case invalidInput = "invalid_input"
    case invalidOutput = "invalid_output"
    case invalidEffect = "invalid_effect"
    case denied
    case deadlineExceeded = "deadline_exceeded"
    case unresponsive
    case trap
    case limit
    case internalError = "internal"

    init(_ error: SlotError) {
        switch error {
        case .invalidInput: self = .invalidInput
        case .invalidOutput: self = .invalidOutput
        case .invalidEffect: self = .invalidEffect
        case .denied: self = .denied
        case .deadlineExceeded: self = .deadlineExceeded
        case .unresponsive: self = .unresponsive
        case .trap: self = .trap
        case .limit: self = .limit
        case .internalError: self = .internalError
        }
    }
}

/// One host-authoritative telemetry span. It carries only closed codes,
/// counts, sizes and bounded host-owned ids: no payload, PII, free strings,
/// object id lists or paths.
struct SlotSpan: Equatable, Sendable {
    static let telemetryFieldNames: [String] = [
        "trace_id", "span_id", "slot", "node", "kind", "origin",
        "plugin_id", "version", "cap_slot", "cap_generation", "deadline",
        "outcome", "duration_us", "error_code", "input_bytes", "output_bytes",
        "effect_count", "sampled",
    ]

    var traceID: UInt64
    var spanID: UInt64
    var slot: SlotId?
    var node: StableID
    var kind: SlotKind
    var origin: SlotOrigin
    var pluginID: PluginId?
    var version: AbiVersion?
    var capSlot: UInt32?
    var capGeneration: UInt32?
    var deadline: Duration
    var outcome: SlotOutcome
    var durationUs: UInt64
    var errorCode: String?
    var inputBytes: Int
    var outputBytes: Int
    var effectCount: Int
    var sampled: Bool

    var slotName: String { slot?.rawValue ?? "none" }
    var originName: String { origin.isHost ? "host" : "plugin" }

    /// Estimated encoded size used only for the 256 KiB local ring budget.
    var estimatedBytes: Int {
        var total = 128
        total += node.utf8.count
        total += slotName.utf8.count
        total += kind.rawValue.utf8.count
        total += originName.utf8.count
        total += pluginID?.rawValue.utf8.count ?? 0
        total += errorCode?.utf8.count ?? 0
        return total
    }
}

/// Draft span opened before validation and finished in `defer`.
struct SlotSpanDraft: Sendable {
    var traceID: UInt64
    var spanID: UInt64
    var slot: SlotId?
    var node: StableID
    var kind: SlotKind
    var origin: SlotOrigin
    var pluginID: PluginId?
    var version: AbiVersion?
    var capSlot: UInt32?
    var capGeneration: UInt32?
    var deadline: Duration
    var inputBytes: Int
}

/// Host telemetry bounds: 1024 spans / 256 KiB ring, local-only.
struct SlotTelemetryConfig: Equatable, Sendable {
    var maxSpans: Int
    var maxBytes: Int
    var successSamplePercent: Int
    var errorSamplePercent: Int

    static let debug = SlotTelemetryConfig(successSamplePercent: 100)
    static let release = SlotTelemetryConfig(successSamplePercent: 1)

    static var `default`: SlotTelemetryConfig {
        #if DEBUG
        return .debug
        #else
        return .release
        #endif
    }

    init(
        maxSpans: Int = 1024,
        maxBytes: Int = 256 * 1024,
        successSamplePercent: Int = SlotTelemetryConfig.defaultSuccessSamplePercent,
        errorSamplePercent: Int = 100
    ) {
        self.maxSpans = maxSpans
        self.maxBytes = maxBytes
        self.successSamplePercent = successSamplePercent
        self.errorSamplePercent = errorSamplePercent
    }

    static var defaultSuccessSamplePercent: Int {
        #if DEBUG
        return 100
        #else
        return 1
        #endif
    }
}

/// Host-owned, bounded, local-only slot telemetry.
///
/// The ring holds at most 1024 spans and 256 KiB, dropping the oldest span
/// and recording the drop count. Errors are always sampled; `ok` is sampled
/// at 1% in release and 100% in debug. No network path exists.
final class SlotTelemetry {
    let config: SlotTelemetryConfig
    private var ring: [SlotSpan] = []
    private var ringBytes = 0
    private var dropped = 0
    private var sampleCounter: UInt64 = 0
    private var nextSpanID: UInt64 = 1
    private var nextTraceID: UInt64 = 1

    init(config: SlotTelemetryConfig = .default) {
        self.config = config
        ring.reserveCapacity(min(config.maxSpans, 1024))
    }

    var spans: [SlotSpan] { ring }
    var droppedCount: Int { dropped }
    var ringByteCount: Int { ringBytes }

    func begin(
        slot: SlotId?,
        node: StableID,
        kind: SlotKind,
        origin: SlotOrigin,
        deadline: Duration,
        inputBytes: Int
    ) -> SlotSpanDraft {
        let spanID = nextSpanID
        let traceID = nextTraceID
        nextSpanID &+= 1
        nextTraceID &+= 1
        return SlotSpanDraft(
            traceID: traceID,
            spanID: spanID,
            slot: slot,
            node: node,
            kind: kind,
            origin: origin,
            pluginID: origin.pluginId,
            version: origin.version,
            capSlot: origin.capabilityToken?.slot,
            capGeneration: origin.capabilityToken?.generation,
            deadline: deadline,
            inputBytes: inputBytes
        )
    }

    @discardableResult
    func finish(
        _ draft: SlotSpanDraft,
        outcome: SlotOutcome,
        durationUs: UInt64,
        outputBytes: Int,
        effectCount: Int
    ) -> SlotSpan {
        let index = sampleCounter
        sampleCounter &+= 1
        let percent = outcome == .ok ? config.successSamplePercent : config.errorSamplePercent
        let sampled: Bool
        if percent >= 100 {
            sampled = true
        } else if percent <= 0 {
            sampled = false
        } else {
            sampled = Int(index % 100) < percent
        }
        let span = SlotSpan(
            traceID: draft.traceID,
            spanID: draft.spanID,
            slot: draft.slot,
            node: draft.node,
            kind: draft.kind,
            origin: draft.origin,
            pluginID: draft.pluginID,
            version: draft.version,
            capSlot: draft.capSlot,
            capGeneration: draft.capGeneration,
            deadline: draft.deadline,
            outcome: outcome,
            durationUs: durationUs,
            errorCode: outcome == .ok ? nil : outcome.rawValue,
            inputBytes: draft.inputBytes,
            outputBytes: outputBytes,
            effectCount: effectCount,
            sampled: sampled
        )
        if sampled {
            record(span)
        }
        return span
    }

    func record(_ span: SlotSpan) {
        let bytes = span.estimatedBytes
        ring.append(span)
        ringBytes += bytes
        while ring.count > config.maxSpans || ringBytes > config.maxBytes {
            guard !ring.isEmpty else { break }
            let removed = ring.removeFirst()
            ringBytes -= removed.estimatedBytes
            if ringBytes < 0 { ringBytes = 0 }
            dropped += 1
        }
    }
}
